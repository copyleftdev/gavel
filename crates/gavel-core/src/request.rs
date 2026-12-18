//! The one Jev request `jif` sends per record, and its cache key.

use hoa::core::json::{self, Value};
use sha2::{Digest, Sha256};

/// The question's name in every request and answer.
pub const NAME: &str = "keep";

/// Longest option name, so names stay usable as `--split` file names [B].
pub const MAX_LABEL: usize = 64;
/// Options a choice may have, as HOA checks them [P: hoa-jev-types `CHOICE_CRITERIA`].
pub const CHOICE_OPTIONS: core::ops::RangeInclusive<usize> = 1..=255;
/// Levels a score may have [P: hoa-jev-types `SCORE_CRITERIA`].
pub const SCORE_LEVELS: core::ops::RangeInclusive<usize> = 1..=10;

/// What kind of answer is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Keep or drop, with optional descriptions of yes (`--yes`) and no (`--no`).
    Noul {
        /// When the answer is yes.
        yes: Option<String>,
        /// When the answer is no.
        no: Option<String>,
    },
    /// One option by name (`--choice NAME=DESCRIPTION`), in the order given.
    Choice(Vec<(String, String)>),
    /// A level (`--score DESCRIPTION`), lowest first.
    Score(Vec<String>),
}

/// One question, asked of every record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    /// The pinned model, such as `jev-1.14.0`.
    pub model: String,
    /// What is asked.
    pub instructions: String,
    /// The kind of answer.
    pub kind: Kind,
}

/// True for an option name `jif` accepts: 1 to [`MAX_LABEL`] ASCII letters, digits, `_` or `-`,
/// so that it is safe as a file name and in a tab-separated line.
#[must_use]
pub fn valid_label(name: &str) -> bool {
    (1..=MAX_LABEL).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn quoted(text: &str) -> String {
    String::from_utf8_lossy(&json::encode(&Value::String(text.into()))).into_owned()
}

impl Question {
    /// The request for one record's text, with fields in a fixed order so that equal inputs
    /// give equal bytes and equal cache keys.
    #[must_use]
    pub fn request(&self, state: &str) -> Vec<u8> {
        let (kind, criteria) = match &self.kind {
            Kind::Noul { yes, no } => {
                let mut c = Vec::new();
                if let Some(yes) = yes {
                    c.push(format!("\"true\":{}", quoted(yes)));
                }
                if let Some(no) = no {
                    c.push(format!("\"false\":{}", quoted(no)));
                }
                let c = if c.is_empty() {
                    String::new()
                } else {
                    format!(",\"criteria\":{{{}}}", c.join(","))
                };
                ("noul", c)
            }
            Kind::Choice(options) => {
                let c: Vec<String> = options
                    .iter()
                    .map(|(name, text)| format!("{}:{}", quoted(name), quoted(text)))
                    .collect();
                ("choice", format!(",\"criteria\":{{{}}}", c.join(",")))
            }
            Kind::Score(levels) => {
                let c: Vec<String> = levels.iter().map(|text| quoted(text)).collect();
                ("score", format!(",\"criteria\":[{}]", c.join(",")))
            }
        };
        format!(
            "{{\"model\":{},\"state\":{},\"questions\":{{\"{NAME}\":{{\"type\":\"{kind}\",\
             \"instructions\":{}{criteria}}}}}}}",
            quoted(&self.model),
            quoted(state),
            quoted(&self.instructions),
        )
        .into_bytes()
    }
}

/// Lower-case hex SHA-256.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        out.push(hex(byte >> 4));
        out.push(hex(byte & 0x0f));
    }
    out
}

fn hex(nibble: u8) -> char {
    char::from_digit(u32::from(nibble), 16).unwrap_or('0')
}

#[cfg(test)]
mod tests {
    use super::*;
    use hoa::jev::types::{RequestOptions, validate_request};

    fn with(kind: Kind) -> Question {
        Question {
            model: "jev-1.14.0".into(),
            instructions: "Is it \"bad\"?".into(),
            kind,
        }
    }

    fn q(yes: Option<&str>, no: Option<&str>) -> Question {
        with(Kind::Noul {
            yes: yes.map(Into::into),
            no: no.map(Into::into),
        })
    }

    #[test]
    fn requests_validate_with_and_without_criteria() {
        for question in [
            q(None, None),
            q(Some("y"), None),
            q(None, Some("n")),
            q(Some("y"), Some("n")),
        ] {
            let raw = question.request("line\twith \"quotes\" and é");
            assert!(
                validate_request(&raw, RequestOptions::default()).is_ok(),
                "{raw:?}"
            );
        }
        let raw = String::from_utf8(q(Some("y"), Some("n")).request("s")).unwrap();
        assert_eq!(
            raw,
            "{\"model\":\"jev-1.14.0\",\"state\":\"s\",\"questions\":{\"keep\":{\"type\":\"noul\",\
             \"instructions\":\"Is it \\\"bad\\\"?\",\"criteria\":{\"true\":\"y\",\"false\":\"n\"}}}}"
        );
    }

    #[test]
    fn choice_and_score_requests() {
        let choice = with(Kind::Choice(vec![
            ("b".into(), "second \"one\"".into()),
            ("a".into(), "first".into()),
        ]));
        let raw = choice.request("s");
        assert!(validate_request(&raw, RequestOptions::default()).is_ok());
        assert_eq!(
            String::from_utf8(raw).unwrap(),
            "{\"model\":\"jev-1.14.0\",\"state\":\"s\",\"questions\":{\"keep\":{\"type\":\"choice\",\
             \"instructions\":\"Is it \\\"bad\\\"?\",\"criteria\":{\"b\":\"second \\\"one\\\"\",\"a\":\"first\"}}}}"
        );
        let score = with(Kind::Score(vec!["low".into(), "high".into()]));
        let raw = score.request("s");
        assert!(validate_request(&raw, RequestOptions::default()).is_ok());
        assert!(
            String::from_utf8(raw)
                .unwrap()
                .contains("\"type\":\"score\",\"instructions\":\"Is it \\\"bad\\\"?\",\"criteria\":[\"low\",\"high\"]}")
        );
    }

    #[test]
    fn labels() {
        assert!(valid_label("storage-network"));
        assert!(valid_label("a_1"));
        assert!(valid_label(&"x".repeat(MAX_LABEL)));
        assert!(!valid_label(&"x".repeat(MAX_LABEL + 1)));
        assert!(!valid_label(""));
        assert!(!valid_label("a b"));
        assert!(!valid_label("../etc"));
        assert!(!valid_label("a\tb"));
        assert!(!valid_label("é"));
    }

    #[test]
    fn sha256_is_standard() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
