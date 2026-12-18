//! Seeded simulation: random inputs, limits, flags and question kinds (noul, choice, score,
//! choice with `--split`) through the engine against a fake Jev that faults, sends malformed
//! answers (a choice outside the options among them) and answers as the wrong model. Properties are asserted here;
//! every run is also written to `$GAVEL_SIM_OUT` (if set) for `tools/model.py`, an independent
//! model that must predict stdout, rejects, exit code and call count byte for byte.

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::struct_excessive_bools,
    reason = "a test harness: a failed unwrap is a failed test"
)]

use core::num::{NonZeroU64, NonZeroUsize};
use std::collections::HashSet;
use std::fmt::Write as _;
use std::io::Write as _;

use gavel_core::cache::Cache;
use gavel_core::files::Records;
use gavel_core::frame::Framer;
use gavel_core::request::{Kind, Question, sha256_hex};
use gavel_core::run::{Emit, Oracle, Settings, Sinks, Split, Tally, run};
use gavel_core::secret;

const RUNS: u64 = 5_000; // [B] an evaluation budget
const MODEL: &str = "jev-1.14.0";

/// Records the fake Jev is asked about; secrets and non-UTF-8 are marked by construction.
const PLAIN: [&[u8]; 9] = [
    b"disk failure on sda",
    b"all good",
    b"",
    b"fan speed nominal",
    b"kernel panic - not syncing",
    b"user logged in",
    b"x",
    b"tab\there",
    b"quote \" and \\ slash",
];
const SECRET: &[u8] = b"password=hunter2hunter2";
const NOT_UTF8: &[u8] = b"bad \xff\xfe bytes";
const NUL_ONLY: &[u8] = b"two\nlines";

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Option names for a choice, and the values a score can take (each prints as written).
const LABELS: [&str; 3] = ["a", "b", "c"];
const SCORES: [&str; 6] = ["0", "0.25", "1", "1.5", "2", "2.75"];

/// What the fake Jev answers: the value (a probability or a score) and, for a choice, the label.
fn outcome(salt: u64, payload: &str) -> Result<(usize, &'static str, &'static str), &'static str> {
    let h = sha256_hex(format!("{salt}:{payload}").as_bytes());
    let b0 = u8::from_str_radix(&h[0..2], 16).unwrap();
    let b1 = u8::from_str_radix(&h[2..4], 16).unwrap();
    let b3 = usize::from(u8::from_str_radix(&h[6..8], 16).unwrap());
    let model = if b1.is_multiple_of(13) {
        "jev-1.16.0"
    } else {
        MODEL
    };
    match b0 % 8 {
        k @ 0..=5 => Ok((usize::from(k), LABELS[b3 % 3], model)),
        6 => Err("fault"),
        _ => Err("malformed"),
    }
}

const P: [&str; 6] = ["0", "0.3", "0.5", "0.51", "0.9", "1"];

/// A reply of the case's kind. `k` indexes [`P`] or [`SCORES`]; `label` may be outside the
/// options, which makes a malformed choice.
fn reply(kind: u8, k: usize, label: &str, model: &str) -> Vec<u8> {
    let answer = match kind {
        0 => format!("{{\"type\":\"noul\",\"noul\":{}}}", P[k]),
        1 => {
            let probs: Vec<String> = LABELS
                .iter()
                .map(|l| format!("\"{l}\":{}", if *l == label { P[k] } else { "0" }))
                .collect();
            format!(
                "{{\"type\":\"choice\",\"choice\":\"{label}\",\"probabilities\":{{{}}},\
                 \"confidence\":0.9}}",
                probs.join(",")
            )
        }
        _ => format!(
            "{{\"type\":\"score\",\"score\":{},\"probabilities\":{{\"0\":0.2,\"1\":0.3,\"2\":0.5}},\
             \"legend\":{{\"0\":\"lo\",\"1\":\"mid\",\"2\":\"hi\"}},\"confidence\":0.9}}",
            SCORES[k]
        ),
    };
    format!(
        "{{\"model\":\"{model}\",\"answers\":{{\"keep\":{answer}}},\
         \"usage\":{{\"input_tokens\":10,\"output_tokens\":1}}}}"
    )
    .into_bytes()
}

fn kind_of(request: &[u8]) -> u8 {
    let text = String::from_utf8_lossy(request);
    if text.contains("\"type\":\"choice\"") {
        1
    } else if text.contains("\"type\":\"score\"") {
        2
    } else {
        0
    }
}

fn payload_of(request: &[u8]) -> String {
    let text = String::from_utf8(request.to_vec()).unwrap();
    let start = text.find("\"state\":").unwrap() + 8;
    let end = text.find(",\"questions\"").unwrap();
    match hoa::core::json::decode(
        &text.as_bytes()[start..end],
        hoa::core::ResourceLimits::JEV_REQUEST,
    ) {
        Ok(hoa::core::json::Value::String(s)) => s.into(),
        _ => panic!("state is not a string"),
    }
}

#[derive(Default)]
struct Fake {
    salt: u64,
    asked: Vec<String>,
}

impl Oracle for Fake {
    fn ask(&mut self, requests: &[Vec<u8>]) -> Vec<Result<Vec<u8>, String>> {
        requests
            .iter()
            .map(|r| {
                let payload = payload_of(r);
                self.asked.push(payload.clone());
                let kind = kind_of(r);
                match outcome(self.salt, &payload) {
                    Ok((k, label, model)) => Ok(reply(kind, k, label, model)),
                    Err("fault") => Err("Transport".into()),
                    Err(_) if kind == 1 => Ok(reply(1, 4, "zzz", MODEL)),
                    Err(_) => Ok(b"{\"model\":\"jev-1.14.0\"}".to_vec()),
                }
            })
            .collect()
    }
}

/// `--split`: what went to each label, as `label<TAB>record` in write order.
#[derive(Default)]
struct Splits(Vec<u8>);

impl Split for Splits {
    fn write(&mut self, label: &str, record: &[u8]) -> std::io::Result<()> {
        self.0.extend_from_slice(label.as_bytes());
        self.0.push(b'\t');
        self.0.extend_from_slice(record);
        Ok(())
    }
}

struct Case {
    input: Vec<u8>,
    kind: u8,
    split: bool,
    sep: u8,
    window: usize,
    invert: bool,
    probability: bool,
    replay: bool,
    seeded: bool,
    max_records: u64,
    max_bytes: usize,
}

fn case(rng: &mut Rng) -> Case {
    let sep = if rng.below(3) == 0 { 0 } else { b'\n' };
    let n = rng.below(25);
    let mut input = Vec::new();
    for i in 0..n {
        let r = match rng.below(14) {
            0 => SECRET,
            1 => NOT_UTF8,
            2 if sep == 0 => NUL_ONLY,
            k => PLAIN[usize::try_from(k).unwrap() % PLAIN.len()],
        };
        input.extend_from_slice(r);
        if i + 1 < n || rng.below(2) == 0 {
            input.push(sep);
        }
    }
    let replay = rng.below(5) == 0;
    let kind = u8::try_from(rng.below(3)).unwrap();
    Case {
        input,
        kind,
        split: kind == 1 && rng.below(2) == 0,
        sep,
        window: usize::try_from(1 + rng.below(6)).unwrap(),
        invert: kind == 0 && rng.below(4) == 0,
        probability: rng.below(4) == 0,
        replay,
        seeded: replay || rng.below(3) == 0,
        max_records: [3, 10, 50][usize::try_from(rng.below(3)).unwrap()],
        max_bytes: if rng.below(6) == 0 { 5 } else { 64 },
    }
}

fn question(kind: u8) -> Question {
    Question {
        model: MODEL.into(),
        instructions: "Is it a fault?".into(),
        kind: match kind {
            0 => Kind::Noul {
                yes: None,
                no: None,
            },
            1 => Kind::Choice(LABELS.iter().map(|l| ((*l).into(), "x".into())).collect()),
            _ => Kind::Score(vec!["lo".into(), "mid".into(), "hi".into()]),
        },
    }
}

/// Valid answers for about half of the distinct payloads, when `seeded`.
fn seed_cache(c: &Case, salt: u64) -> Cache {
    let mut cache = Cache::default();
    if !c.seeded {
        return cache;
    }
    for record in c.input.split(|&b| b == c.sep) {
        let Ok(text) = core::str::from_utf8(record) else {
            continue;
        };
        let h = sha256_hex(format!("{salt}:{text}").as_bytes());
        if u8::from_str_radix(&h[4..6], 16).unwrap().is_multiple_of(2) {
            let key = sha256_hex(&question(c.kind).request(text));
            let _line = cache.put(&key, &reply(c.kind, 4, "c", MODEL));
        }
    }
    cache
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn check(c: &Case, out: &[u8], tally: &Tally, fake: &Fake) {
    let input: Vec<&[u8]> = c.input.split(|&b| b == c.sep).collect();
    // Fail closed: nothing that is not a valid answer reaches stdout, and nothing unsendable is sent.
    for sent in &fake.asked {
        assert!(
            !secret::likely(sent) && sent.as_bytes() != SECRET,
            "sent a secret"
        );
    }
    assert!(secret::likely(core::str::from_utf8(SECRET).unwrap()));
    for p in PLAIN {
        assert!(!secret::likely(core::str::from_utf8(p).unwrap()));
    }
    if !c.probability {
        for record in out.split(|&b| b == c.sep).filter(|r| !r.is_empty()) {
            assert!(
                record != SECRET && record != NOT_UTF8,
                "a refused record was printed"
            );
        }
    }
    // Replay never calls; a limit stops calls; no key is asked twice unless it faulted.
    if c.replay {
        assert_eq!(tally.calls, 0);
    }
    assert!(u64::try_from(fake.asked.len()).unwrap() <= c.max_records);
    let mut seen = HashSet::new();
    for a in &fake.asked {
        if outcome(fake.salt, a).is_ok_and(|o| o.2 == MODEL) {
            assert!(seen.insert(a.clone()), "asked twice for an answered record");
        }
    }
    assert!(tally.selected <= tally.answered);
    assert!(input.len() + 1 >= usize::try_from(tally.answered + tally.rejected).unwrap());
    let code = tally.exit_code();
    assert_eq!(code == 2, tally.stopped.is_some() || tally.rejected > 0);
    assert_eq!(code == 0, code != 2 && tally.selected > 0);
}

/// One run of the engine on a case: stdout, rejects, the tally and what the fake was asked.
fn one(c: &Case, run_no: u64) -> (Vec<u8>, Vec<u8>, Vec<u8>, Tally, Fake) {
    let mut cache = seed_cache(c, run_no);
    let settings = Settings {
        question: question(c.kind),
        emit: if c.probability {
            Emit::Probability
        } else {
            Emit::Records
        },
        invert: c.invert,
        separator: c.sep,
        window: NonZeroUsize::new(c.window).unwrap(),
        replay: c.replay,
        max_reply_bytes: 4096,
        max_windows: c.max_records + 1,
    };
    let framer = Framer::new(
        c.input.as_slice(),
        c.sep,
        NonZeroU64::new(c.max_records).unwrap(),
        NonZeroUsize::new(c.max_bytes).unwrap(),
    );
    let (mut out, mut rejects, mut cache_out) = (Vec::new(), Vec::new(), Vec::new());
    let mut fake = Fake {
        salt: run_no,
        asked: Vec::new(),
    };
    let mut tally = Tally::default();
    let mut splits = Splits::default();
    let mut sinks = Sinks {
        out: &mut out,
        rejects: &mut rejects,
        receipts: None,
        cache_out: Some(&mut cache_out),
        split: if c.split { Some(&mut splits) } else { None },
    };
    run(
        &mut Records(framer),
        &mut fake,
        &mut cache,
        &settings,
        &mut sinks,
        &mut tally,
    )
    .unwrap();
    (out, rejects, splits.0, tally, fake)
}

fn log_line(c: &Case, run_no: u64, outs: [&[u8]; 3], tally: &Tally) -> String {
    let [out, rejects, split] = outs;
    format!(
        "{{\"run\":{run_no},\"kind\":{},\"split\":{},\"split_out\":\"{}\",\"input\":\"{}\",\"sep\":{},\"window\":{},\"invert\":{},\
         \"probability\":{},\"replay\":{},\"seeded\":{},\"max_records\":{},\"max_bytes\":{},\
         \"secret\":\"{}\",\"stdout\":\"{}\",\"rejects\":\"{}\",\"exit\":{},\"calls\":{},\
         \"stopped\":\"{:?}\"}}",
        c.kind,
        c.split,
        hex(split),
        hex(&c.input),
        c.sep,
        c.window,
        c.invert,
        c.probability,
        c.replay,
        c.seeded,
        c.max_records,
        c.max_bytes,
        hex(SECRET),
        hex(out),
        hex(rejects),
        tally.exit_code(),
        tally.calls,
        tally.stopped,
    )
}

#[test]
fn simulation() {
    let path = std::env::var_os("GAVEL_SIM_OUT").map_or_else(
        || std::env::temp_dir().join(format!("gavel-sim-{}.jsonl", std::process::id())),
        std::path::PathBuf::from,
    );
    let mut log = std::fs::File::create(&path).unwrap();
    let mut rng = Rng(20_261_217);
    for run_no in 0..RUNS {
        let c = case(&mut rng);
        let (out, rejects, split, tally, fake) = one(&c, run_no);
        check(&c, &out, &tally, &fake);
        if c.split {
            assert!(out.is_empty(), "--split wrote to stdout");
        }
        writeln!(
            log,
            "{}",
            log_line(&c, run_no, [&out, &rejects, &split], &tally)
        )
        .unwrap();
    }
    drop(log);
    let model = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tools/model.py");
    let status = std::process::Command::new("python3")
        .arg(model)
        .arg(&path)
        .status()
        .unwrap();
    assert!(status.success(), "tools/model.py disagrees with the engine");
}
