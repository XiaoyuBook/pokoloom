//! Shared JSON boundary. Check decoded keys before a map can overwrite them.
use crate::codes::IssueCode;
use serde::de::{self, DeserializeSeed, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};
use std::fmt;

const MAX_DEPTH: usize = 64;

pub(crate) fn parse(text: &str) -> Result<Value, IssueCode> {
    let mut de = serde_json::Deserializer::from_str(text.strip_prefix('\u{feff}').unwrap_or(text));
    let mut code = IssueCode::InvalidJson;
    let value = Strict {
        depth: 0,
        code: &mut code,
    }
    .deserialize(&mut de)
    .map_err(|err| {
        // serde_json rejects unpaired UTF-16 escapes before the visitor sees them.
        let message = err.to_string();
        if message.contains("surrogate")
            || message.contains("unicode code point")
            || message.contains("end of hex escape")
        {
            IssueCode::InvalidUnicode
        } else {
            code
        }
    })?;
    de.end().map_err(|_| IssueCode::InvalidJson)?;
    if !value.is_object() || !valid_arrays(&value) {
        return Err(IssueCode::SchemaKeyMismatch);
    }
    Ok(value)
}

// Serde accepts positional arrays for named structs. Neither asset format does.
// Only the listed fields are arrays in v1; no arrays directly contain arrays.
fn valid_arrays(value: &Value) -> bool {
    let Value::Object(fields) = value else {
        return true;
    };
    fields.iter().all(|(key, field)| match field {
        Value::Array(items) => {
            matches!(
                key.as_str(),
                "sources"
                    | "placeables"
                    | "items"
                    | "recipes"
                    | "ingredients"
                    | "recipe_ids"
                    | "axes"
                    | "rotations_deg"
                    | "allowed_rotations"
                    | "paint_parts"
                    | "pattern_parts"
                    | "tags"
                    | "fills"
                    | "entities"
                    | "zones"
                    | "paint"
            ) && items
                .iter()
                .all(|item| !item.is_array() && valid_arrays(item))
        }
        // Non-empty extension maps have their own compliance diagnostic.
        Value::Object(_) if key == "unknown_fields" => true,
        _ => valid_arrays(field),
    })
}

struct Strict<'a> {
    depth: usize,
    code: &'a mut IssueCode,
}
impl Strict<'_> {
    fn child(&mut self) -> Strict<'_> {
        Strict {
            depth: self.depth + 1,
            code: self.code,
        }
    }
}
impl<'de> DeserializeSeed<'de> for Strict<'_> {
    type Value = Value;
    fn deserialize<D: de::Deserializer<'de>>(self, de: D) -> Result<Value, D::Error> {
        if self.depth > MAX_DEPTH {
            *self.code = IssueCode::JsonDepth;
            return Err(de::Error::custom(self.code.as_str()));
        }
        de.deserialize_any(self)
    }
}
impl<'de> Visitor<'de> for Strict<'_> {
    type Value = Value;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON value")
    }
    fn visit_unit<E>(self) -> Result<Value, E> {
        Ok(Value::Null)
    }
    fn visit_bool<E>(self, v: bool) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_u64<E>(self, v: u64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_i64<E>(self, v: i64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_f64<E>(self, v: f64) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_str<E>(self, v: &str) -> Result<Value, E> {
        Ok(v.into())
    }
    fn visit_seq<A: SeqAccess<'de>>(mut self, mut seq: A) -> Result<Value, A::Error> {
        let mut values = Vec::new();
        while let Some(v) = seq.next_element_seed(self.child())? {
            values.push(v);
        }
        Ok(Value::Array(values))
    }
    fn visit_map<A: MapAccess<'de>>(mut self, mut map: A) -> Result<Value, A::Error> {
        let mut values = Map::new();
        while let Some(key) = map.next_key::<String>()? {
            if values.contains_key(&key) {
                *self.code = IssueCode::DuplicateJsonKey;
                return Err(de::Error::custom(self.code.as_str()));
            }
            values.insert(key, map.next_value_seed(self.child())?);
        }
        Ok(Value::Object(values))
    }
}

// Same word boundary as the Catalog tool: e.g. .svg? is forbidden, .svg_name is not.
pub(crate) fn forbidden(text: &str) -> bool {
    const MEDIA: &[&str] = &[
        "png", "jpg", "jpeg", "webp", "gif", "svg", "bmp", "ico", "glb", "gltf", "obj", "fbx",
        "dae", "mp4", "webm", "wav", "mp3", "ogg",
    ];
    let lower = text.to_ascii_lowercase();
    lower.contains("http://")
        || lower.contains("https://")
        || lower.match_indices('.').any(|(pos, _)| {
            let tail = &lower[pos + 1..];
            MEDIA.iter().any(|ext| {
                tail.strip_prefix(ext).is_some_and(|rest| {
                    rest.chars()
                        .next()
                        .is_none_or(|c| c != '_' && !c.is_alphanumeric())
                })
            })
        })
}

pub(crate) fn redline(value: &Value) -> bool {
    match value {
        Value::String(s) => forbidden(s),
        Value::Array(a) => a.iter().any(redline),
        Value::Object(o) => o.iter().any(|(k, v)| forbidden(k) || redline(v)),
        _ => false,
    }
}
