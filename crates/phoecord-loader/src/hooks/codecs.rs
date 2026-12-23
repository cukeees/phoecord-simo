//! StreamCodecSelector: which codecs your outgoing stream offers .
//!
//! Third-party code (EUPL-1.2): see LICENSES/.
//!
//! When Phoenix joins a voice connection or changes its codecs (`SELECT_PROTOCOL`, op 1, and the
//! codec update, op 14), it turns its `Vec<Codec>` into JSON with one function
//! (`phoecord_sigs::locate::codecs`, the `codec_list` layout). The detour hands that function a
//! copy of the list instead: reordered so the preferred video codec comes first (then the
//! fallback), with the priorities renumbered and, when the choice is forced, the encoder of every
//! other codec of that kind turned off. Phoenix's own list never changes, and the copy owns
//! nothing: its strings stay the list's. Only codecs the client already offers are used: a
//! choice it cannot encode is left as it is.
//!
//! This is the voice connection's payload, written by the client itself, so it is rewritten in
//! the client (the proxy only sees the gateway, not the voice server). Windows x64 and Linux
//! x86-64; not on macOS yet. `[plugins.stream_codec_selector]`, off by default; read when the
//! client starts, so a change needs a client restart. Settings: `videoCodec` (`auto`, `AV1`,
//! `H265`, `H264`, `VP9`, `VP8`), `fallbackVideoCodec` (`none` or one of those), `audioCodec`
//! (`auto`, `opus`, `G722`) and `forceCodec` (default on).

use std::str::FromStr;

/// The plugin's table in `config.toml`.
pub const ID: &str = "stream_codec_selector";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferences {
    video: Option<&'static str>,
    fallback: Option<&'static str>,
    audio: Option<&'static str>,
    force: bool,
}

impl FromStr for Preferences {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, ()> {
        let mut parts = value.split(':');
        let video = |s: &str| {
            ["AV1", "H265", "H264", "VP9", "VP8"]
                .into_iter()
                .find(|&name| name == s)
                .ok_or(())
        };
        let primary = match parts.next().ok_or(())? {
            "auto" => None,
            name => Some(video(name)?),
        };
        let fallback = match parts.next().ok_or(())? {
            "none" => None,
            name => Some(video(name)?),
        };
        let audio = match parts.next().ok_or(())? {
            "auto" => None,
            "opus" => Some("opus"),
            "G722" => Some("G722"),
            _ => return Err(()),
        };
        let force = parts.next().ok_or(())?.parse().map_err(drop)?;
        if parts.next().is_some() {
            return Err(());
        }
        Ok(Self {
            video: primary,
            fallback,
            audio,
            force,
        })
    }
}

/// One codec of the client's own list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Codec<'a> {
    pub name: &'a str,
    /// `"audio"` or `"video"`.
    pub kind: &'a str,
    pub encode: Option<bool>,
    pub decode: Option<bool>,
    /// Lower is preferred.
    pub priority: u32,
}

/// A slot of the list to advertise: advertised codec `index`, with `priority`
/// and `encode` in place of its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pick {
    pub index: usize,
    pub priority: u32,
    pub encode: Option<bool>,
}

impl Codec<'_> {
    fn sends(&self, kind: &str) -> bool {
        // Repair formats, comfort noise and DTMF accompany the selected encoder.
        const AUXILIARY: &[&str] = &[
            "rtx",
            "red",
            "ulpfec",
            "flexfec-03",
            "cn",
            "telephone-event",
        ];
        self.kind == kind
            && self.encode != Some(false)
            && !AUXILIARY
                .iter()
                .any(|name| self.name.eq_ignore_ascii_case(name))
    }
}

fn prefer(
    entries: &mut Vec<(usize, Codec<'_>)>,
    kind: &str,
    primary: &str,
    fallback: Option<&str>,
    force: bool,
) -> bool {
    let rank = |entry: &Codec<'_>| {
        if entry.name.eq_ignore_ascii_case(primary) {
            0
        } else if fallback.is_some_and(|s| entry.name.eq_ignore_ascii_case(s)) {
            1
        } else {
            2
        }
    };
    if !entries
        .iter()
        .any(|(_, entry)| entry.sends(kind) && rank(entry) < 2)
    {
        return false;
    }
    // Disabling an encoder must not remove the matching decoder or its RTX mapping.
    if force {
        entries.retain_mut(|(_, entry)| {
            if !entry.sends(kind) || rank(entry) < 2 {
                return true;
            }
            if entry.decode == Some(false) {
                return false;
            }
            entry.encode = Some(false);
            true
        });
    }
    let mut selected: Vec<_> = entries
        .iter()
        .filter(|(_, entry)| entry.sends(kind))
        .copied()
        .collect();
    selected.sort_by_key(|(_, entry)| rank(entry));
    let slots = entries.iter_mut().filter(|(_, entry)| entry.sends(kind));
    for ((slot, mut entry), priority) in slots.zip(selected).zip(1_u32..) {
        entry.1.priority = priority.saturating_mul(1000);
        *slot = entry;
    }
    true
}

impl Preferences {
    #[must_use]
    pub fn select(self, advertised: &[Codec<'_>]) -> Option<Vec<Pick>> {
        if advertised.len() > 256 || (self.video.is_none() && self.audio.is_none()) {
            return None;
        }
        let mut entries = advertised.iter().copied().enumerate().collect::<Vec<_>>();
        let video = self
            .video
            .is_some_and(|name| prefer(&mut entries, "video", name, self.fallback, self.force));
        let audio = self
            .audio
            .is_some_and(|name| prefer(&mut entries, "audio", name, None, self.force));
        let unchanged = entries.len() == advertised.len()
            && entries
                .iter()
                .enumerate()
                .all(|(at, &(index, entry))| index == at && entry == advertised[at]);
        ((video || audio) && !unchanged).then(|| {
            entries
                .into_iter()
                .map(|(index, entry)| Pick {
                    index,
                    priority: entry.priority,
                    encode: entry.encode,
                })
                .collect()
        })
    }
}

impl Preferences {
    /// The preferences of `[plugins.stream_codec_selector]`, or `None` when the plugin is off or
    /// the choices change nothing (`auto` for both kinds).
    pub fn from_table(table: Option<&toml::Table>) -> Option<Preferences> {
        let table = table?;
        if !table
            .get("enabled")
            .and_then(|v| v.as_bool())
            .unwrap_or(false)
        {
            return None;
        }
        let text = |key: &str, default: &'static str| -> String {
            table
                .get(key)
                .and_then(|v| v.as_str())
                .unwrap_or(default)
                .to_owned()
        };
        let force = table
            .get("forceCodec")
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let line = format!(
            "{}:{}:{}:{force}",
            text("videoCodec", "auto"),
            text("fallbackVideoCodec", "none"),
            text("audioCodec", "auto"),
        );
        let found = line.parse::<Preferences>().ok()?;
        (found.video.is_some() || found.audio.is_some()).then_some(found)
    }
}

#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
pub use install::prepare;

#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
mod install {
    use super::{Codec, Preferences};
    use crate::hook::{HookError, HookSet};
    use phoecord_sigs::locate::codecs::CodecList;
    use std::ffi::c_void;
    use std::panic::{self, AssertUnwindSafe};
    use std::ptr;
    use std::slice;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// Rust's `Vec` as the client lays it out: capacity, pointer, length.
    #[repr(C)]
    struct RawVec {
        cap: usize,
        ptr: *const u8,
        len: usize,
    }

    /// `fn(out, &Vec<Codec>) -> out`: the output slot first, as Rust returns the JSON value.
    type SerializeFn = unsafe extern "C-unwind" fn(*mut c_void, *const RawVec) -> *mut c_void;

    /// Phoenix advertises about a dozen codecs.
    const MOST_CODECS: usize = 64;
    const MOST_NAME: usize = 64;

    struct State {
        original: usize,
        at: CodecList,
        preferences: Preferences,
    }

    static STATE: OnceLock<State> = OnceLock::new();
    static LOGGED: AtomicBool = AtomicBool::new(false);

    /// Prepares the detour over the codec list's serializer; the caller installs the set.
    ///
    /// # Safety
    /// `at.serialize` (absolute) must be the codec list serializer located in this image, and
    /// `at`'s offsets the codec struct's layout on this build.
    pub unsafe fn prepare(
        set: &mut HookSet,
        at: CodecList,
        preferences: Preferences,
    ) -> Result<(), HookError> {
        // SAFETY: forwarded from the caller; `serialize` takes the serializer's two arguments in
        // the platform's order and returns its output slot.
        let hook = unsafe {
            set.add(
                at.serialize as *const (),
                serialize as SerializeFn as *const (),
            )
        }?;
        let _ = STATE.set(State {
            original: hook.original() as usize,
            at,
            preferences,
        });
        Ok(())
    }

    unsafe extern "C-unwind" fn serialize(out: *mut c_void, list: *const RawVec) -> *mut c_void {
        let Some(state) = STATE.get() else {
            return out;
        };
        // SAFETY: stored by `prepare` before the hook was installed.
        let original: SerializeFn = unsafe { std::mem::transmute(state.original) };
        // SAFETY: Phoenix passes its live list, which nobody changes while it serializes.
        let copy = panic::catch_unwind(AssertUnwindSafe(|| unsafe { rewrite(state, &*list) }))
            .ok()
            .flatten();
        let Some((mut words, len)) = copy else {
            // SAFETY: Phoenix's own arguments.
            return unsafe { original(out, list) };
        };
        let copied = RawVec {
            cap: len,
            ptr: words.as_mut_ptr().cast(),
            len,
        };
        // SAFETY: `copied` holds `len` codecs laid out as Phoenix's, which the serializer only
        // reads; `words` outlives the call.
        unsafe { original(out, &raw const copied) }
    }

    /// The list's bytes as the preferences pick them, in words, and how many codecs they hold, or
    /// `None` to send Phoenix's own list.
    ///
    /// # Safety
    /// `list` is Phoenix's live `Vec<Codec>`, laid out as `state.at` says.
    unsafe fn rewrite(state: &State, list: &RawVec) -> Option<(Vec<u64>, usize)> {
        let at = &state.at;
        if list.ptr.is_null()
            || list.len > MOST_CODECS
            || at.size == 0
            || !at.size.is_multiple_of(8)
        {
            return None;
        }
        // SAFETY: the list holds `len` codecs of `size` bytes.
        let bytes = unsafe { slice::from_raw_parts(list.ptr, list.len * at.size) };
        let views = bytes
            .chunks_exact(at.size)
            // SAFETY: each chunk is one live codec.
            .map(|codec| unsafe { view(at, codec) })
            .collect::<Option<Vec<_>>>()?;
        let picks = state.preferences.select(&views)?;
        if !LOGGED.swap(true, Ordering::Relaxed) {
            crate::log::Logger::from_env().log(&format!(
                "stream codecs: advertising {}",
                picks
                    .iter()
                    .map(|pick| format!("{} {}", views[pick.index].name, pick.priority))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        let mut words = vec![0_u64; picks.len() * at.size / 8];
        let out = words.as_mut_ptr().cast::<u8>();
        for (slot, pick) in picks.iter().enumerate() {
            let codec = &bytes[pick.index * at.size..][..at.size];
            // SAFETY: `words` has room for `picks.len()` codecs, and the fields sit inside one.
            unsafe {
                let to = out.add(slot * at.size);
                ptr::copy_nonoverlapping(codec.as_ptr(), to, at.size);
                to.add(at.priority)
                    .cast::<u32>()
                    .write_unaligned(pick.priority);
                to.add(at.encode).write(pick.encode.map_or(2, u8::from));
            }
        }
        Some((words, picks.len()))
    }

    /// # Safety
    /// `codec` is one live codec laid out as `at` says.
    unsafe fn view<'a>(at: &CodecList, codec: &'a [u8]) -> Option<Codec<'a>> {
        let word = |offset: usize| {
            Some(usize::from_ne_bytes(
                codec.get(offset..offset + 8)?.try_into().ok()?,
            ))
        };
        let text = |offset: usize| -> Option<&'a str> {
            let (data, len) = (word(offset + 8)?, word(offset + 16)?);
            if data == 0 || len > MOST_NAME {
                return None;
            }
            // SAFETY: a live `String`'s buffer, owned by the codec.
            std::str::from_utf8(unsafe { slice::from_raw_parts(data as *const u8, len) }).ok()
        };
        let flag = |offset: usize| match codec.get(offset)? {
            0 => Some(Some(false)),
            1 => Some(Some(true)),
            2 => Some(None),
            _ => None,
        };
        Some(Codec {
            name: text(at.name)?,
            kind: text(at.kind)?,
            encode: flag(at.encode)?,
            decode: flag(at.decode)?,
            priority: u32::from_ne_bytes(codec.get(at.priority..at.priority + 4)?.try_into().ok()?),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn codec(
        name: &'static str,
        kind: &'static str,
        priority: u32,
        encode: Option<bool>,
        decode: Option<bool>,
    ) -> Codec<'static> {
        Codec {
            name,
            kind,
            encode,
            decode,
            priority,
        }
    }

    const OFFER: [Codec<'static>; 6] = [
        codec("VP8", "video", 1, Some(false), Some(true)),
        codec("H264", "video", 2, None, None),
        codec("opus", "audio", 3, None, None),
        codec("av1", "video", 4, None, None),
        codec("RTX", "video", 5, None, None),
        codec("VP9", "video", 6, None, Some(false)),
    ];

    fn apply(options: &str, offer: &[Codec<'static>]) -> Option<Vec<Codec<'static>>> {
        let picks = options.parse::<Preferences>().unwrap().select(offer)?;
        Some(
            picks
                .into_iter()
                .map(|pick| Codec {
                    priority: pick.priority,
                    encode: pick.encode,
                    ..offer[pick.index]
                })
                .collect(),
        )
    }

    #[test]
    fn forced_selection_preserves_decoding_and_other_media() {
        let entries = apply("AV1:none:auto:true", &OFFER).unwrap();
        assert_eq!(entries.len(), 5);
        assert_eq!(entries[0].encode, Some(false));
        assert_eq!(entries[1].encode, Some(false));
        assert_eq!(entries[2].priority, 3);
        assert_eq!(entries[3].name, "av1");
        assert_eq!(entries[3].priority, 1000);
        assert_eq!(entries[4].name, "RTX");
    }

    #[test]
    fn fallback_and_auto_do_not_invent_encoders() {
        for options in [
            "auto:H264:auto:true",
            "VP8:none:auto:true",
            "H265:none:G722:false",
        ] {
            assert!(apply(options, &OFFER).is_none());
        }
        let entries = apply("H265:H264:auto:true", &OFFER).unwrap();
        assert_eq!(entries[1].name, "H264");
        assert_eq!(entries[1].priority, 1000);
        let entries = apply("AV1:H264:auto:false", &OFFER).unwrap();
        assert_eq!(entries[1].name, "av1");
        assert_eq!(entries[3].name, "H264");
        assert_eq!(entries[5].name, "VP9");
        assert_eq!(entries[2].priority, 3);
    }

    #[test]
    fn audio_preference_does_not_reorder_video() {
        let offer = [
            codec("G722", "audio", 1, None, Some(true)),
            codec("VP9", "video", 50, None, None),
            codec("OPUS", "audio", 2, None, None),
        ];
        let entries = apply("auto:none:opus:false", &offer).unwrap();
        assert_eq!(entries[0].name, "OPUS");
        assert_eq!(entries[1].name, "VP9");
        assert_eq!(entries[1].priority, 50);
        assert_eq!(entries[2].name, "G722");
        let entries = apply("auto:none:opus:true", &offer).unwrap();
        assert_eq!(entries[0].encode, Some(false));
        assert_eq!(entries[0].decode, Some(true));
    }

    #[test]
    fn forcing_media_keeps_repair_formats_and_dtmf() {
        let mut offer = vec![
            codec("AV1", "video", 1, None, None),
            codec("opus", "audio", 2, None, None),
        ];
        for name in [
            "RTX",
            "red",
            "ulpfec",
            "flexfec-03",
            "CN",
            "telephone-event",
        ] {
            let kind = if matches!(name, "CN" | "telephone-event") {
                "audio"
            } else {
                "video"
            };
            offer.push(codec(name, kind, 3, None, Some(false)));
        }
        let selected = apply("AV1:none:opus:true", &offer).unwrap();
        assert_eq!(selected[2..], offer[2..]);
        assert!(apply("AV1:none:opus:true", &selected).is_none());
    }

    #[test]
    fn malformed_options_pass_through() {
        assert!("AV1:none:auto:true:extra".parse::<Preferences>().is_err());
        assert!("invalid:none:auto:false".parse::<Preferences>().is_err());
    }
}

#[cfg(test)]
mod config_tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        text.parse().unwrap()
    }

    #[test]
    fn off_or_auto_means_no_preferences() {
        assert!(Preferences::from_table(None).is_none());
        assert!(Preferences::from_table(Some(&table("videoCodec = \"AV1\""))).is_none());
        assert!(Preferences::from_table(Some(&table("enabled = true"))).is_none());
    }

    #[test]
    fn a_choice_reads_with_the_default_force() {
        let on = table("enabled = true\nvideoCodec = \"H264\"\nfallbackVideoCodec = \"VP8\"");
        let found = Preferences::from_table(Some(&on)).unwrap();
        assert_eq!(found, "H264:VP8:auto:true".parse().unwrap());
        let loose = table("enabled = true\naudioCodec = \"opus\"\nforceCodec = false");
        let found = Preferences::from_table(Some(&loose)).unwrap();
        assert_eq!(found, "auto:none:opus:false".parse().unwrap());
        assert!(
            Preferences::from_table(Some(&table("enabled = true\nvideoCodec = \"x\""))).is_none()
        );
    }
}
