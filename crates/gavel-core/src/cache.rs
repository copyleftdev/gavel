//! Answers already received, keyed by the SHA-256 of the exact request bytes. A rerun asks Jev
//! only for what it has not answered yet, and `--replay` asks nothing at all.
//!
//! On disk: one `{"key":"<hex>","reply":"<reply JSON as a string>"}` per line, appended.

use std::collections::HashMap;

use hoa::core::ResourceLimits;
use hoa::core::json::{self, Value};

/// Most entries loaded from one cache file: a memory budget [B], about 16.7 million answers.
pub const MAX_ENTRIES: usize = 1 << 24;

/// Why a cache file was refused. A bad cache ends the run before any call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CacheError {
    /// The line (from 1) is not a cache entry.
    BadLine(usize),
    /// More than [`MAX_ENTRIES`] entries.
    TooLarge,
}

/// The answers, in memory.
#[derive(Debug, Default)]
pub struct Cache {
    map: HashMap<String, Vec<u8>>,
}

fn field<'a>(value: &'a Value, name: &str) -> Option<&'a str> {
    match value {
        Value::Object(o) => match o.get(name) {
            Some(Value::String(s)) => Some(s),
            _ => None,
        },
        _ => None,
    }
}

impl Cache {
    /// Reads a cache file's text. Blank lines are skipped; a later entry for a key wins.
    ///
    /// # Errors
    /// [`CacheError`].
    pub fn load(text: &str) -> Result<Self, CacheError> {
        Self::load_capped(text, MAX_ENTRIES)
    }

    /// [`Cache::load`] holding at most `cap` answers.
    fn load_capped(text: &str, cap: usize) -> Result<Self, CacheError> {
        let mut map = HashMap::new();
        for (n, line) in text.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let bad = CacheError::BadLine(n.saturating_add(1));
            let value =
                json::decode(line.as_bytes(), ResourceLimits::JEV_REQUEST).map_err(|_| bad)?;
            let (Some(key), Some(reply)) = (field(&value, "key"), field(&value, "reply")) else {
                return Err(bad);
            };
            if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(bad);
            }
            let _old = map.insert(key.to_owned(), reply.as_bytes().to_vec());
            if map.len() > cap {
                return Err(CacheError::TooLarge);
            }
        }
        Ok(Self { map })
    }

    /// The answer stored for `key`.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.map.get(key).map(Vec::as_slice)
    }

    /// Stores an answer; returns the line to append to the cache file, or `None` when the key
    /// was already there or the reply is not UTF-8.
    pub fn put(&mut self, key: &str, reply: &[u8]) -> Option<String> {
        if self.map.contains_key(key) || self.map.len() >= MAX_ENTRIES {
            return None;
        }
        let text = core::str::from_utf8(reply).ok()?;
        let _old = self.map.insert(key.to_owned(), reply.to_vec());
        let encoded = json::encode(&Value::String(text.into()));
        Some(format!(
            "{{\"key\":\"{key}\",\"reply\":{}}}\n",
            String::from_utf8_lossy(&encoded)
        ))
    }

    /// Number of answers held.
    #[must_use]
    pub fn len(&self) -> usize {
        self.map.len()
    }

    /// True when no answer is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: &str = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

    #[test]
    fn round_trip() {
        let mut c = Cache::default();
        let line = c.put(K, b"{\"model\":\"m\",\"x\":\"a\\\"b\"}").unwrap();
        assert!(c.put(K, b"{}").is_none());
        let back = Cache::load(&line).unwrap();
        assert_eq!(
            back.get(K),
            Some(&b"{\"model\":\"m\",\"x\":\"a\\\"b\"}"[..])
        );
        assert_eq!(back.len(), 1);
        assert!(!back.is_empty());
        assert!(Cache::default().is_empty());
    }

    #[test]
    fn refuses_bad_lines() {
        assert_eq!(
            Cache::load("\n{\"key\":\"x\",\"reply\":\"{}\"}").unwrap_err(),
            CacheError::BadLine(2)
        );
        assert_eq!(Cache::load("nope").unwrap_err(), CacheError::BadLine(1));
        assert_eq!(
            Cache::load(&format!("{{\"key\":\"{K}\"}}")).unwrap_err(),
            CacheError::BadLine(1)
        );
        let upper = K.replace('b', "g");
        assert_eq!(
            Cache::load(&format!("{{\"key\":\"{upper}\",\"reply\":\"{{}}\"}}")).unwrap_err(),
            CacheError::BadLine(1)
        );
        assert!(Cache::load("\n  \n").unwrap().is_empty());
    }

    #[test]
    fn cap_counts_distinct_keys() {
        let k2 = K.replace('b', "c");
        let line = |k: &str| format!("{{\"key\":\"{k}\",\"reply\":\"{{}}\"}}\n");
        let two = format!("{}{}{}", line(K), line(&k2), line(K));
        let c = Cache::load_capped(&two, 2).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(
            Cache::load_capped(&two, 1).unwrap_err(),
            CacheError::TooLarge
        );
    }

    #[test]
    fn put_refuses_non_utf8() {
        assert!(Cache::default().put(K, &[0xff]).is_none());
    }
}
