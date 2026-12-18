//! Turns a Jev reply into an answer (keep/drop, an option, or a score) or a refusal. Anything that is not a valid answer from the
//! pinned model is refused, and a refused record is never passed.

use hoa::jev::types::{Answer, RequestOptions, validate_request, validate_response};

/// The keep rule: p > 0.5, the Bayes decision under symmetric loss [T].
pub const THRESHOLD: f64 = 0.5;

/// True when a record with probability `p` is kept.
#[must_use]
pub fn keeps(p: f64) -> bool {
    p > THRESHOLD
}

/// Why a record got no answer. Each one makes the run end with exit 2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The record is not UTF-8, so it cannot be a JSON string.
    NotUtf8,
    /// The record looks like it holds a secret, so it was not sent.
    Secret,
    /// `--file`: the file could not be read.
    Unreadable,
    /// The call failed; the HOA error kind.
    Fault(String),
    /// The reply is not a valid answer to the request.
    Malformed,
    /// The reply came from a model other than the pinned one.
    WrongModel,
    /// `--replay` and the cache holds no answer.
    ReplayMiss,
}

impl Reason {
    /// A short name for the rejects stream and receipts.
    #[must_use]
    pub fn name(&self) -> String {
        match self {
            Self::NotUtf8 => "not-utf8".into(),
            Self::Secret => "secret".into(),
            Self::Unreadable => "unreadable".into(),
            Self::Fault(kind) => format!("fault:{kind}"),
            Self::Malformed => "malformed".into(),
            Self::WrongModel => "wrong-model".into(),
            Self::ReplayMiss => "replay-miss".into(),
        }
    }
}

/// A valid answer, of the kind the request asked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// The probability of yes.
    Noul(f64),
    /// The option Jev chose, and the probability Jev gave that option.
    Choice {
        /// The chosen option's name.
        label: String,
        /// Its probability.
        p: f64,
    },
    /// The score, as received.
    Score(f64),
}

/// The answer in `reply`, checked against `request` and the pinned `model`. A choice is Jev's
/// own `choice` field, not the most probable option: the two can differ, and the answer is
/// what Jev chose.
///
/// # Errors
/// [`Reason::Malformed`] or [`Reason::WrongModel`].
pub fn read_reply(
    request: &[u8],
    reply: &[u8],
    model: &str,
    max_reply_bytes: usize,
) -> Result<Verdict, Reason> {
    let request =
        validate_request(request, RequestOptions::default()).map_err(|_| Reason::Malformed)?;
    let response = validate_response(&request, reply.to_vec(), max_reply_bytes)
        .map_err(|_| Reason::Malformed)?;
    if response.model().as_str() != model {
        return Err(Reason::WrongModel);
    }
    response
        .answers()
        .find_map(|(_, answer)| match answer {
            Answer::Noul { noul } => Some(Verdict::Noul(noul.get())),
            Answer::Choice {
                choice,
                probabilities,
                ..
            } => probabilities
                .iter()
                .find(|(name, _)| name == choice)
                .map(|(_, p)| Verdict::Choice {
                    label: choice.to_string(),
                    p: p.get(),
                }),
            Answer::Score { score, .. } => Some(Verdict::Score(*score)),
            _ => None,
        })
        .ok_or(Reason::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::request::{Kind, Question};

    fn ask(kind: Kind) -> Vec<u8> {
        Question {
            model: "jev-1.14.0".into(),
            instructions: "q".into(),
            kind,
        }
        .request("s")
    }

    fn req() -> Vec<u8> {
        ask(Kind::Noul {
            yes: None,
            no: None,
        })
    }

    fn answer(body: &str) -> Vec<u8> {
        format!("{{\"model\":\"jev-1.14.0\",\"answers\":{{\"keep\":{body}}},\"usage\":{{\"input_tokens\":3,\"output_tokens\":1}}}}").into_bytes()
    }

    #[test]
    fn choices_and_scores() {
        let choice = ask(Kind::Choice(vec![
            ("a".into(), "A".into()),
            ("b".into(), "B".into()),
        ]));
        let good = answer(
            "{\"type\":\"choice\",\"choice\":\"b\",\"probabilities\":{\"a\":0.7,\"b\":0.3},\"confidence\":0.9}",
        );
        assert_eq!(
            read_reply(&choice, &good, "jev-1.14.0", 4096),
            Ok(Verdict::Choice {
                label: "b".into(),
                p: 0.3
            })
        );
        let outside = answer(
            "{\"type\":\"choice\",\"choice\":\"z\",\"probabilities\":{\"a\":0.7,\"b\":0.3},\"confidence\":0.9}",
        );
        assert_eq!(
            read_reply(&choice, &outside, "jev-1.14.0", 4096),
            Err(Reason::Malformed)
        );
        assert_eq!(
            read_reply(&req(), &good, "jev-1.14.0", 4096),
            Err(Reason::Malformed)
        );
        let score = ask(Kind::Score(vec!["lo".into(), "hi".into()]));
        let good = answer(
            "{\"type\":\"score\",\"score\":1.25,\"probabilities\":{\"0\":0.2,\"1\":0.8},\"legend\":{\"0\":\"lo\",\"1\":\"hi\"},\"confidence\":0.9}",
        );
        assert_eq!(
            read_reply(&score, &good, "jev-1.14.0", 4096),
            Ok(Verdict::Score(1.25))
        );
    }

    fn reply(model: &str, p: &str) -> Vec<u8> {
        format!("{{\"model\":\"{model}\",\"answers\":{{\"keep\":{{\"type\":\"noul\",\"noul\":{p}}}}},\"usage\":{{\"input_tokens\":322,\"output_tokens\":20}}}}").into_bytes()
    }

    #[test]
    fn threshold_is_strict() {
        assert!(keeps(0.51));
        assert!(!keeps(0.5));
        assert!(!keeps(0.0));
        assert!(keeps(1.0));
    }

    #[test]
    fn replies() {
        assert_eq!(
            read_reply(&req(), &reply("jev-1.14.0", "0.92"), "jev-1.14.0", 4096),
            Ok(Verdict::Noul(0.92))
        );
        assert_eq!(
            read_reply(&req(), &reply("jev-1.16.0", "0.92"), "jev-1.14.0", 4096),
            Err(Reason::WrongModel)
        );
        assert_eq!(
            read_reply(&req(), &reply("jev-1.14.0", "1.5"), "jev-1.14.0", 4096),
            Err(Reason::Malformed)
        );
        assert_eq!(
            read_reply(&req(), b"{}", "jev-1.14.0", 4096),
            Err(Reason::Malformed)
        );
        assert_eq!(
            read_reply(&req(), b"not json", "jev-1.14.0", 4096),
            Err(Reason::Malformed)
        );
        assert_eq!(
            read_reply(&req(), &reply("jev-1.14.0", "0.92"), "jev-1.14.0", 10),
            Err(Reason::Malformed)
        );
    }

    #[test]
    fn names() {
        assert_eq!(Reason::Fault("Transport".into()).name(), "fault:Transport");
        assert_eq!(Reason::ReplayMiss.name(), "replay-miss");
    }
}
