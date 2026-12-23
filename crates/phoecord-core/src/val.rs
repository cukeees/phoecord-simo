//! One value type for both gateway encodings (JSON and Erlang ETF), so plugins are written once.
//!
//! ETF keeps details JSON doesn't have (atoms vs binaries, 64-bit integers instead of string snowflakes).
//! Values remember those details, so a payload decoded from ETF encodes back to the same shape.

use serde::de::{Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde::ser::{Serialize, SerializeMap, Serializer};

#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Null,
    Bool(bool),
    Int(i64),
    Big(i128),
    Float(f64),
    Str(String),
    Atom(String),
    Bin(Vec<u8>),
    Charlist(Vec<u8>),
    List(Vec<Val>),
    Tuple(Vec<Val>),
    Map(Vec<(Val, Val)>),
}

impl Val {
    pub fn map() -> Val {
        Val::Map(Vec::new())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Val::Str(s) | Val::Atom(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Val::Int(n) => Some(*n),
            Val::Big(n) => i64::try_from(*n).ok(),
            Val::Float(f) if f.fract() == 0.0 => Some(*f as i64),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Val::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Discord IDs: strings in JSON, integers in ETF.
    pub fn snowflake(&self) -> Option<u64> {
        match self {
            Val::Str(s) => s.parse().ok(),
            Val::Int(n) => u64::try_from(*n).ok(),
            Val::Big(n) => u64::try_from(*n).ok(),
            _ => None,
        }
    }

    pub fn as_list(&self) -> &[Val] {
        match self {
            Val::List(v) | Val::Tuple(v) => v,
            _ => &[],
        }
    }

    pub fn as_list_mut(&mut self) -> Option<&mut Vec<Val>> {
        match self {
            Val::List(v) => Some(v),
            _ => None,
        }
    }

    fn key_is(k: &Val, key: &str) -> bool {
        match k {
            Val::Str(s) | Val::Atom(s) => s == key,
            Val::Bin(b) => b == key.as_bytes(),
            _ => false,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Val> {
        match self {
            Val::Map(m) => m.iter().find(|(k, _)| Self::key_is(k, key)).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Val> {
        match self {
            Val::Map(m) => m
                .iter_mut()
                .find(|(k, _)| Self::key_is(k, key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    /// Path lookup: `v.at(&["d", "user", "id"])`.
    pub fn at(&self, path: &[&str]) -> Option<&Val> {
        path.iter().try_fold(self, |v, k| v.get(k))
    }

    pub fn str_at(&self, path: &[&str]) -> Option<&str> {
        self.at(path).and_then(Val::as_str)
    }

    pub fn id_at(&self, path: &[&str]) -> Option<u64> {
        self.at(path).and_then(Val::snowflake)
    }

    /// Set a key in a map, keeping the key style (atom or string) the map already uses.
    pub fn set(&mut self, key: &str, val: Val) {
        if let Val::Map(m) = self {
            if let Some(slot) = m.iter_mut().find(|(k, _)| Self::key_is(k, key)) {
                slot.1 = val;
                return;
            }
            let k = match m.first() {
                Some((Val::Atom(_), _)) => Val::Atom(key.into()),
                _ => Val::Str(key.into()),
            };
            m.push((k, val));
        }
    }

    /// Remove a key from a map; `true` when it was there.
    pub fn remove(&mut self, key: &str) -> bool {
        if let Val::Map(m) = self
            && let Some(i) = m.iter().position(|(k, _)| Self::key_is(k, key))
        {
            m.remove(i);
            return true;
        }
        false
    }

    /// A string of the same kind as `self` (an atom stays an atom), for replacing e.g. the event name.
    pub fn str_like(&self, s: &str) -> Val {
        match self {
            Val::Atom(_) => Val::Atom(s.into()),
            _ => Val::Str(s.into()),
        }
    }

    pub fn from_json(v: serde_json::Value) -> Val {
        use serde_json::Value as J;
        match v {
            J::Null => Val::Null,
            J::Bool(b) => Val::Bool(b),
            J::Number(n) => {
                if let Some(i) = n.as_i64() {
                    Val::Int(i)
                } else if let Some(u) = n.as_u64() {
                    Val::Big(u as i128)
                } else {
                    Val::Float(n.as_f64().unwrap_or(0.0))
                }
            }
            J::String(s) => Val::Str(s),
            J::Array(a) => Val::List(a.into_iter().map(Val::from_json).collect()),
            J::Object(o) => Val::Map(
                o.into_iter()
                    .map(|(k, v)| (Val::Str(k), Val::from_json(v)))
                    .collect(),
            ),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        use serde_json::Value as J;
        match self {
            Val::Null => J::Null,
            Val::Bool(b) => J::Bool(*b),
            Val::Int(n) => J::from(*n),
            Val::Big(n) => u64::try_from(*n)
                .map(J::from)
                .unwrap_or_else(|_| J::String(n.to_string())),
            Val::Float(f) => serde_json::Number::from_f64(*f)
                .map(J::Number)
                .unwrap_or(J::Null),
            Val::Str(s) | Val::Atom(s) => J::String(s.clone()),
            Val::Bin(b) | Val::Charlist(b) => J::String(String::from_utf8_lossy(b).into_owned()),
            Val::List(v) | Val::Tuple(v) => J::Array(v.iter().map(Val::to_json).collect()),
            Val::Map(m) => J::Object(
                m.iter()
                    .map(|(k, v)| {
                        let key = match k {
                            Val::Str(s) | Val::Atom(s) => s.clone(),
                            other => other.to_json().to_string(),
                        };
                        (key, v.to_json())
                    })
                    .collect(),
            ),
        }
    }
}

/// The JSON of [`Val::to_json`], without building that tree first (a `READY` is megabytes).
impl Serialize for Val {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Val::Null => s.serialize_unit(),
            Val::Bool(b) => s.serialize_bool(*b),
            Val::Int(n) => s.serialize_i64(*n),
            Val::Big(n) => match u64::try_from(*n) {
                Ok(n) => s.serialize_u64(n),
                Err(_) => s.collect_str(n),
            },
            Val::Float(f) if f.is_finite() => s.serialize_f64(*f),
            Val::Float(_) => s.serialize_unit(),
            Val::Str(t) | Val::Atom(t) => s.serialize_str(t),
            Val::Bin(b) | Val::Charlist(b) => s.serialize_str(&String::from_utf8_lossy(b)),
            Val::List(v) | Val::Tuple(v) => s.collect_seq(v),
            Val::Map(m) => {
                let mut map = s.serialize_map(Some(m.len()))?;
                for (k, v) in m {
                    match k {
                        Val::Str(k) | Val::Atom(k) => map.serialize_entry(k, v)?,
                        other => map.serialize_entry(&other.to_json().to_string(), v)?,
                    }
                }
                map.end()
            }
        }
    }
}

/// What [`Val::from_json`] makes of the parsed text, without building that tree first.
impl<'de> Deserialize<'de> for Val {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Val, D::Error> {
        struct Build;

        impl<'de> Visitor<'de> for Build {
            type Value = Val;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a JSON value")
            }
            fn visit_unit<E>(self) -> Result<Val, E> {
                Ok(Val::Null)
            }
            fn visit_bool<E>(self, b: bool) -> Result<Val, E> {
                Ok(Val::Bool(b))
            }
            fn visit_i64<E>(self, n: i64) -> Result<Val, E> {
                Ok(Val::Int(n))
            }
            fn visit_u64<E>(self, n: u64) -> Result<Val, E> {
                Ok(i64::try_from(n).map_or(Val::Big(n.into()), Val::Int))
            }
            fn visit_f64<E>(self, n: f64) -> Result<Val, E> {
                Ok(Val::Float(n))
            }
            fn visit_str<E>(self, t: &str) -> Result<Val, E> {
                Ok(Val::Str(t.to_owned()))
            }
            fn visit_string<E>(self, t: String) -> Result<Val, E> {
                Ok(Val::Str(t))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut a: A) -> Result<Val, A::Error> {
                let mut list = Vec::new();
                while let Some(v) = a.next_element()? {
                    list.push(v);
                }
                Ok(Val::List(list))
            }
            fn visit_map<A: MapAccess<'de>>(self, mut a: A) -> Result<Val, A::Error> {
                let mut map: Vec<(Val, Val)> = Vec::new();
                while let Some(k) = a.next_key::<String>()? {
                    map.push((Val::Str(k), a.next_value()?));
                }
                last_of_each_key(&mut map);
                Ok(Val::Map(map))
            }
        }

        d.deserialize_any(Build)
    }
}

/// A key that came twice keeps its first place and its last value, as in a JSON object.
fn last_of_each_key(map: &mut Vec<(Val, Val)>) {
    let twice = if map.len() <= 32 {
        (1..map.len()).any(|i| map[..i].iter().any(|(k, _)| *k == map[i].0))
    } else {
        let mut seen = std::collections::HashSet::with_capacity(map.len());
        !map.iter().all(|(k, _)| seen.insert(k.as_str()))
    };
    if twice {
        let mut out = Val::map();
        for (k, v) in std::mem::take(map) {
            out.set(k.as_str().unwrap_or_default(), v);
        }
        if let Val::Map(m) = out {
            *map = m;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Reading and writing without the tree between gives what going through it did.
    #[test]
    fn the_direct_codec_is_the_one_through_a_json_tree() {
        let many: String = (0..50).map(|i| format!("\"k{i}\":{i},")).collect();
        for text in [
            r#"{"op":0,"s":null,"t":"X","d":{"id":"1170000000000000000","n":1.5,"b":true}}"#,
            r#"[0,-1,9223372036854775807,9223372036854775808,18446744073709551615]"#,
            r#"[-9223372036854775808,-9223372036854775809,1e400,1e3,0.1,-0.0,-0,100000000000000000000]"#,
            r#"{"a":1,"b":2,"a":3,"":{},"c":[]}"#,
            &format!("{{{many}\"k7\":\"again\",\"z\":[[],{{}}]}}"),
            r#""\u0000\ud83d\ude00 \"q\" \\ \n ü""#,
            r#""\ud800""#,
            r#"{"a":1}x"#,
            "",
            &"[".repeat(200),
            &format!("{}{}", "[".repeat(120), "]".repeat(120)),
        ] {
            let tree = serde_json::from_str::<serde_json::Value>(text).map(Val::from_json);
            let direct = serde_json::from_str::<Val>(text);
            assert_eq!(direct.is_ok(), tree.is_ok(), "{text}");
            let (Ok(tree), Ok(direct)) = (tree, direct) else {
                continue;
            };
            assert_eq!(direct, tree, "{text}");
            assert_eq!(
                serde_json::to_string(&direct).unwrap(),
                tree.to_json().to_string()
            );
        }
        let odd = Val::Map(vec![
            (Val::Atom("a".into()), Val::Float(f64::NAN)),
            (Val::Int(7), Val::Big(-(1i128 << 100))),
            (Val::Bin(vec![0x61, 0xff]), Val::Charlist(vec![0x62])),
            (Val::Null, Val::Tuple(vec![Val::Big(5), Val::Null])),
        ]);
        assert_eq!(
            serde_json::to_string(&odd).unwrap(),
            odd.to_json().to_string()
        );
    }

    #[test]
    fn json_roundtrip_keeps_order_and_ids() {
        let src = r#"{"op":0,"t":"MESSAGE_CREATE","d":{"id":"1170000000000000000","n":1.5}}"#;
        let v = Val::from_json(serde_json::from_str(src).unwrap());
        assert_eq!(v.id_at(&["d", "id"]), Some(1170000000000000000));
        assert_eq!(serde_json::to_string(&v.to_json()).unwrap(), src);
    }

    #[test]
    fn remove_takes_a_key_out() {
        let mut m = Val::Map(vec![(Val::Str("a".into()), Val::Int(1))]);
        assert!(m.remove("a"));
        assert!(!m.remove("a"));
        assert!(m.get("a").is_none());
    }

    #[test]
    fn set_keeps_key_style() {
        let mut m = Val::Map(vec![(Val::Atom("a".into()), Val::Int(1))]);
        m.set("b", Val::Int(2));
        assert!(matches!(m, Val::Map(ref v) if v[1].0 == Val::Atom("b".into())));
        m.set("a", Val::Int(3));
        assert_eq!(m.get("a"), Some(&Val::Int(3)));
    }
}
