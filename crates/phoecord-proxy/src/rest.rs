//! HTTPS requests to Discord's API (everything that isn't the gateway websocket).

use crate::pool::HostPool;
use crate::timing;
use crate::{Proxy, RequestOutcome};
use anyhow::Result;
use bytes::Bytes;
use http_body_util::{BodyExt, Empty, Full, combinators::BoxBody};
use hyper::body::Incoming;
use hyper::header::{self, HeaderMap, HeaderValue};
use hyper::{Request, Response, StatusCode};
use phoecord_core::Val;
use phoecord_core::route::route_of;
use std::convert::Infallible;
use std::io::Read;
use std::sync::Arc;
use std::time::Instant;

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;
pub type Body = BoxBody<Bytes, BoxError>;

pub fn full(b: impl Into<Bytes>) -> Body {
    Full::new(b.into()).map_err(|e| match e {}).boxed()
}

pub fn empty() -> Body {
    Empty::new().map_err(|e| match e {}).boxed()
}

pub fn incoming(b: Incoming) -> Body {
    b.map_err(|e| Box::new(e) as BoxError).boxed()
}

const HOP_BY_HOP: &[&str] = &[
    "connection",
    "keep-alive",
    "proxy-connection",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];

fn strip_hop_by_hop(h: &mut HeaderMap) {
    for name in HOP_BY_HOP {
        h.remove(*name);
    }
}

/// The `payload_json` part of a `multipart/form-data` body: how the client sends slash command
/// interactions. `None` when the content type or the part is missing, or the part is not JSON.
pub fn multipart_payload_json(content_type: &str, body: &[u8]) -> Option<Val> {
    let ct = content_type.trim();
    if !ct.to_ascii_lowercase().starts_with("multipart/form-data") {
        return None;
    }
    let boundary = ct.split(';').skip(1).find_map(|p| {
        let (k, v) = p.trim().split_once('=')?;
        k.eq_ignore_ascii_case("boundary")
            .then(|| v.trim_matches('"').to_string())
    })?;
    let delim = format!("--{boundary}");
    let text = String::from_utf8_lossy(body);
    text.split(delim.as_str()).find_map(|part| {
        let (head, data) = part.split_once("\r\n\r\n")?;
        if !head.contains("name=\"payload_json\"") {
            return None;
        }
        let json = data.strip_suffix("\r\n").unwrap_or(data);
        serde_json::from_str(json).ok().map(Val::from_json)
    })
}

/// Largest multipart message body read into memory for plugins (larger uploads stream through
/// untouched; their `payload_json` is then not seen).
const MAX_MULTIPART: u64 = 64 * 1024 * 1024;

/// `POST /channels/{id}/messages` or `PATCH /channels/{id}/messages/{id}`.
fn is_message_write(method: &str, route: &str) -> bool {
    let segs: Vec<&str> = route.trim_matches('/').split('/').collect();
    matches!(
        (method, segs.as_slice()),
        ("POST", ["channels", _, "messages"]) | ("PATCH", ["channels", _, "messages", _])
    )
}

fn content_length(h: &HeaderMap) -> Option<u64> {
    h.get(header::CONTENT_LENGTH)?
        .to_str()
        .ok()?
        .trim()
        .parse()
        .ok()
}

fn is_json(h: &HeaderMap) -> bool {
    h.get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| {
            let v = v.trim().to_ascii_lowercase();
            v.starts_with("application/json") || v.contains("+json") || v.starts_with("text/json")
        })
}

/// The biggest body of a message write that has no JSON or multipart content type that is read
/// to look for JSON (a message's JSON is a few KiB).
const MAX_SNIFF: u64 = 1024 * 1024;

/// A one-line description of a request body's framing, for the log (never its content).
fn framing(h: &HeaderMap) -> String {
    let get = |n: header::HeaderName| {
        h.get(n)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("-")
            .to_string()
    };
    format!(
        "content-type {:?}, content-length {}, content-encoding {}",
        get(header::CONTENT_TYPE),
        get(header::CONTENT_LENGTH),
        get(header::CONTENT_ENCODING)
    )
}

/// A response made here instead of by Discord: a plugin's `Reply` (JSON body optional).
fn local_reply(status: u16, body: Option<Val>) -> Response<Body> {
    let mut r = match body.map(|v| serde_json::to_vec(&v.to_json())) {
        Some(Ok(b)) => {
            let mut r = Response::new(full(b));
            r.headers_mut().insert(
                header::CONTENT_TYPE,
                HeaderValue::from_static("application/json"),
            );
            r
        }
        _ => Response::new(empty()),
    };
    *r.status_mut() = StatusCode::from_u16(status).unwrap_or(StatusCode::NO_CONTENT);
    r
}

pub async fn handle(
    app: Arc<Proxy>,
    up: Arc<HostPool>,
    req: Request<Incoming>,
) -> Result<Response<Body>, Infallible> {
    let what = format!("{} {}", req.method(), req.uri().path());
    match forward(app, up, req).await {
        Ok(r) => Ok(r),
        Err(e) => {
            tracing::warn!("{what}: {e:#}");
            let mut r = Response::new(full("PhoeCord could not reach Discord"));
            *r.status_mut() = StatusCode::BAD_GATEWAY;
            Ok(r)
        }
    }
}

async fn forward(
    app: Arc<Proxy>,
    up: Arc<HostPool>,
    req: Request<Incoming>,
) -> Result<Response<Body>> {
    let started = Instant::now();
    let (mut parts, body) = req.into_parts();
    // ShowConnections' bundled icons (2.4.17): answered here, never sent to Discord.
    if parts.method == hyper::Method::GET
        && up.host() == "discord.com"
        && let Some(png) = phoecord_plugins::show_connections::local_icon(parts.uri.path())
    {
        let mut r = Response::new(full(Bytes::from_static(png)));
        r.headers_mut()
            .insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
        r.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=86400"),
        );
        return Ok(r);
    }
    // Keep the client's session headers in memory, for `Host::rest`.
    app.net.observe(up.host(), parts.uri.path(), &parts.headers);
    let method = parts.method.as_str().to_string();
    let route = route_of(parts.uri.path());
    // The account of the token this request carries (several accounts share this proxy).
    let session = parts
        .headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(phoecord_transport::account::token_user_id);
    // Plugins see the path as `route` and the query only through `Host::request_query`.
    let query = parts.uri.query().map(str::to_string);

    let mut kept: Option<Bytes> = None;
    let mut stream = Some(body);
    let mut json = None;
    let mut multipart = false;
    let mut sniffed = false;
    // A message send or edit with files (2.4.2 a): plugins see and may change `payload_json`.
    let mut form: Option<crate::multipart::Form> = None;
    if app.wants_request(&method, &route) {
        let ct = parts
            .headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        if is_json(&parts.headers) {
            let b = stream.take().unwrap().collect().await?.to_bytes();
            json = serde_json::from_slice(&b).ok().map(Val::from_json);
            kept = Some(b);
        } else if is_message_write(&method, &route)
            && ct.to_ascii_lowercase().starts_with("multipart/")
            && content_length(&parts.headers).is_some_and(|n| n <= MAX_MULTIPART)
        {
            let b = stream.take().unwrap().collect().await?.to_bytes();
            form = crate::multipart::Form::parse(&ct, &b);
            json = form.as_ref().and_then(crate::multipart::Form::payload_json);
            multipart = json.is_some();
            if json.is_none() {
                // Plugins that read message sends (NoReplyMention, TextReplace...) see nothing
                // of this one: say what it looks like.
                let names = form.as_ref().map_or_else(
                    || "unparsed".to_string(),
                    |f| {
                        f.parts
                            .iter()
                            .map(|p| p.name().unwrap_or_else(|| "?".into()))
                            .collect::<Vec<_>>()
                            .join(", ")
                    },
                );
                tracing::info!(
                    "message write body not read: {method} {route}: multipart without payload_json (parts: {names}); {}",
                    framing(&parts.headers)
                );
            }
            kept = Some(b);
        } else if is_message_write(&method, &route)
            && !ct.to_ascii_lowercase().starts_with("multipart/")
            && content_length(&parts.headers).is_none_or(|n| n <= MAX_SNIFF)
        {
            // A message write that does not say it is JSON: look at the body (Phoenix's client
            // may leave the content type out). JSON found is read as if it had said so.
            let b = stream.take().unwrap().collect().await?.to_bytes();
            json = serde_json::from_slice(&b).ok().map(Val::from_json);
            if json.is_some() {
                sniffed = true;
                tracing::info!(
                    "message write body read as JSON without a JSON content type: {method} {route}; {}",
                    framing(&parts.headers)
                );
            } else {
                tracing::info!(
                    "message write body not read: {method} {route}: {} bytes that are no JSON; {}",
                    b.len(),
                    framing(&parts.headers)
                );
            }
            kept = Some(b);
        } else if method == "POST" && route == "/interactions" && ct.starts_with("multipart/") {
            // Slash command interactions: plugins read `payload_json`; the body is never edited.
            let b = stream.take().unwrap().collect().await?.to_bytes();
            json = multipart_payload_json(&ct, &b);
            multipart = true;
            kept = Some(b);
        }
    }

    let read = started.elapsed();
    let chain_at = Instant::now();
    let changed = match app.on_request_as(session, &method, &route, query.as_deref(), &mut json) {
        RequestOutcome::Reply { status, body } => return Ok(local_reply(status, body)),
        RequestOutcome::Forward { changed } => changed,
    };
    let chain = chain_at.elapsed();

    let rebuilt = match (&form, &json) {
        (Some(f), Some(v)) if changed && multipart => f.rebuild(v),
        _ => None,
    };
    let out: Body = match (changed && !multipart, json, kept, stream) {
        _ if rebuilt.is_some() => {
            let b = rebuilt.unwrap();
            parts
                .headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(b.len()));
            full(b)
        }
        (true, Some(v), _, _) => {
            let b = serde_json::to_vec(&v.to_json())?;
            parts
                .headers
                .insert(header::CONTENT_LENGTH, HeaderValue::from(b.len()));
            if sniffed {
                parts.headers.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("application/json"),
                );
            }
            full(b)
        }
        (_, _, Some(b), _) => full(b),
        (_, _, None, Some(s)) => incoming(s),
        _ => empty(),
    };

    strip_hop_by_hop(&mut parts.headers);
    let path = parts.uri.path().to_string();
    let pq = parts
        .uri
        .path_and_query()
        .map(|p| p.as_str().to_string())
        .unwrap_or_else(|| "/".into());
    parts.uri = pq.parse()?;
    let wants_response = app.wants_response(&method, &route);
    if wants_response {
        parts
            .headers
            .insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
    }

    let (resp, sent) = up.send(Request::from_parts(parts, out)).await?;
    let (mut rp, rb) = resp.into_parts();
    let status = rp.status.as_u16();
    let log = |answer: Option<std::time::Duration>| {
        timing::rest(&timing::Rest {
            method: &method,
            route: &route,
            status,
            total: started.elapsed(),
            read,
            chain,
            sent,
            answer,
        })
    };
    strip_hop_by_hop(&mut rp.headers);

    if wants_response && rp.status.is_success() && is_json(&rp.headers) {
        let answer_at = Instant::now();
        let raw = rb.collect().await?.to_bytes();
        let gz = rp
            .headers
            .get(header::CONTENT_ENCODING)
            .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(b"gzip"));
        let plain = if gz {
            let mut out = Vec::new();
            flate2::read::GzDecoder::new(&raw[..]).read_to_end(&mut out)?;
            Bytes::from(out)
        } else {
            raw
        };
        let mut plain = plain;
        if let Ok(mut v) = serde_json::from_slice::<Val>(&plain) {
            if app.on_response_as(session, &method, &route, query.as_deref(), status, &mut v) {
                plain = Bytes::from(serde_json::to_vec(&v)?);
            }
            crate::profile_cache::remember(&path, query.as_deref(), &v);
        }
        rp.headers.remove(header::CONTENT_ENCODING);
        rp.headers
            .insert(header::CONTENT_LENGTH, HeaderValue::from(plain.len()));
        log(Some(answer_at.elapsed()));
        return Ok(Response::from_parts(rp, full(plain)));
    }
    log(None);
    Ok(Response::from_parts(rp, incoming(rb)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_type(ct: Option<&str>) -> HeaderMap {
        let mut h = HeaderMap::new();
        if let Some(ct) = ct {
            h.insert(header::CONTENT_TYPE, HeaderValue::from_str(ct).unwrap());
        }
        h
    }

    #[test]
    fn json_content_types_in_any_case_and_form() {
        for ct in [
            "application/json",
            "application/json; charset=utf-8",
            "Application/JSON",
            "application/vnd.discord+json",
        ] {
            assert!(is_json(&with_type(Some(ct))), "{ct}");
        }
        for ct in [
            None,
            Some("text/plain"),
            Some("multipart/form-data; boundary=x"),
        ] {
            assert!(!is_json(&with_type(ct)), "{ct:?}");
        }
    }

    #[test]
    fn framing_names_the_headers_and_never_the_body() {
        let mut h = with_type(Some("application/octet-stream"));
        h.insert(header::CONTENT_LENGTH, HeaderValue::from(42));
        let f = framing(&h);
        assert!(
            f.contains("application/octet-stream") && f.contains("42"),
            "{f}"
        );
        assert!(framing(&HeaderMap::new()).contains("content-type \"-\""));
    }

    #[test]
    fn reads_payload_json_from_multipart() {
        let body = "--xyz\r\nContent-Disposition: form-data; name=\"payload_json\"\r\n\r\n{\"type\":2,\"nonce\":\"1\"}\r\n--xyz--\r\n";
        let v = multipart_payload_json("multipart/form-data; boundary=xyz", body.as_bytes())
            .expect("payload_json");
        assert_eq!(v.str_at(&["nonce"]), Some("1"));
        assert!(multipart_payload_json("application/json", body.as_bytes()).is_none());
        assert!(
            multipart_payload_json("multipart/form-data; boundary=zzz", body.as_bytes()).is_none()
        );
        let other =
            "--xyz\r\nContent-Disposition: form-data; name=\"file\"\r\n\r\nabc\r\n--xyz--\r\n";
        assert!(
            multipart_payload_json("multipart/form-data; boundary=xyz", other.as_bytes()).is_none()
        );
    }

    #[test]
    fn message_writes_are_sends_and_edits() {
        assert!(is_message_write("POST", "/channels/1/messages"));
        assert!(is_message_write("PATCH", "/channels/1/messages/2"));
        assert!(!is_message_write("GET", "/channels/1/messages"));
        assert!(!is_message_write(
            "POST",
            "/channels/1/messages/2/reactions"
        ));
        assert!(!is_message_write("POST", "/interactions"));
    }
}
