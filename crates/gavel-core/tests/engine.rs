//! Engine behaviours the simulation does not pin down: how records are grouped into windows
//! for a buffered input and a slow stream, and the receipt lines.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test harness: a failed unwrap is a failed test"
)]

use core::num::{NonZeroU64, NonZeroUsize};

use gavel_core::cache::Cache;
use gavel_core::decide::Reason;
use gavel_core::files::Records;
use gavel_core::frame::{FrameError, Framer};
use gavel_core::request::{Kind, Question, sha256_hex};
use gavel_core::run::{Emit, Item, Oracle, Settings, Sinks, Source, Tally, run};

const MODEL: &str = "jev-1.14.0";
const REPLY: &str = "{\"model\":\"jev-1.14.0\",\"answers\":{\"keep\":{\"type\":\"noul\",\"noul\":0.9}},\
                     \"usage\":{\"input_tokens\":10,\"output_tokens\":1}}";

/// Says yes to everything and records the size of each batch it is asked.
#[derive(Default)]
struct Yes {
    batches: Vec<usize>,
}

impl Oracle for Yes {
    fn ask(&mut self, requests: &[Vec<u8>]) -> Vec<Result<Vec<u8>, String>> {
        self.batches.push(requests.len());
        requests
            .iter()
            .map(|_| Ok(REPLY.as_bytes().to_vec()))
            .collect()
    }
}

/// A stream that never has the next record buffered, like `tail -f`.
struct Slow(Vec<&'static str>);

impl Source for Slow {
    fn next_item(&mut self) -> Result<Option<Item>, FrameError> {
        if self.0.is_empty() {
            return Ok(None);
        }
        let t = self.0.remove(0);
        Ok(Some(Item {
            display: t.as_bytes().to_vec(),
            payload: Ok::<String, Reason>(t.into()),
        }))
    }

    fn ready(&self) -> bool {
        false
    }
}

fn settings() -> Settings {
    Settings {
        question: Question {
            model: MODEL.into(),
            instructions: "Is it a fault?".into(),
            kind: Kind::Noul {
                yes: None,
                no: None,
            },
        },
        emit: Emit::Records,
        invert: false,
        separator: b'\n',
        window: NonZeroUsize::new(8).unwrap(),
        replay: false,
        max_reply_bytes: 4096,
        max_windows: 11,
    }
}

fn go(source: &mut dyn Source, receipts: bool) -> (Vec<u8>, Vec<u8>, Vec<usize>) {
    let (mut out, mut rejects, mut log) = (Vec::new(), Vec::new(), Vec::new());
    let mut oracle = Yes::default();
    let mut tally = Tally::default();
    let mut sinks = Sinks {
        out: &mut out,
        rejects: &mut rejects,
        receipts: if receipts { Some(&mut log) } else { None },
        cache_out: None,
        split: None,
    };
    run(
        source,
        &mut oracle,
        &mut Cache::default(),
        &settings(),
        &mut sinks,
        &mut tally,
    )
    .unwrap();
    assert_eq!(tally.exit_code(), 0);
    (out, log, oracle.batches)
}

#[test]
fn buffered_input_fills_the_window() {
    let framer = Framer::new(
        &b"a\nb\nc\n"[..],
        b'\n',
        NonZeroU64::new(10).unwrap(),
        NonZeroUsize::new(10).unwrap(),
    );
    let (out, _, batches) = go(&mut Records(framer), false);
    assert_eq!(out, b"a\nb\nc\n");
    assert_eq!(batches, vec![3]);
}

#[test]
fn a_slow_stream_is_not_held_back() {
    let (out, _, batches) = go(&mut Slow(vec!["a", "b", "c"]), false);
    assert_eq!(out, b"a\nb\nc\n");
    assert_eq!(batches, vec![1, 1, 1]);
}

#[test]
fn receipts_record_every_decision() {
    let (_, log, _) = go(&mut Slow(vec!["a"]), true);
    let log = String::from_utf8(log).unwrap();
    let fields: Vec<&str> = log.trim_end().split('\t').collect();
    assert_eq!(fields.len(), 5, "{log}");
    assert_eq!(fields.first(), Some(&sha256_hex(b"a").as_str()));
    assert_eq!(fields.get(1..4), Some(&["0.9", "keep", MODEL][..]));
    assert_eq!(fields.get(4).map(|k| k.len()), Some(64));
}
