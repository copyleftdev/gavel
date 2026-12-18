//! Command-line arguments. No defaults hide a limit: `--max-records` and `--max-bytes` are
//! required, as `--max-bars` is in talib-tool.

use core::num::{NonZeroU64, NonZeroUsize};
use std::path::PathBuf;

use gavel_core::request::{CHOICE_OPTIONS, Kind, SCORE_LEVELS, valid_label};
use gavel_core::run::Emit;

/// The model gavel's evaluation measured [M]. Another model must be named on purpose.
pub const MODEL: &str = "jev-1.14.0";
/// Calls in flight: the evaluation ran 8 workers against Jev with no rate-limit refusal [M].
const JOBS: usize = 8;
/// Per-call time limit: the 120 s the evaluation's runner used [M].
const TIMEOUT_MS: u64 = 120_000;
/// Largest reply accepted: 64 KiB, far above M0's largest noul reply (under 200 bytes) [M].
pub const MAX_REPLY_BYTES: usize = 65_536;

pub const USAGE: &str = "usage: jif --max-records N --max-bytes N [options] QUESTION

Reads records from stdin, asks Jev QUESTION about each, prints the records it answers yes to.
With --choice, labels each record with one option; with --score, scores it.
Exit: 0 something selected (or labelled, or scored), 1 nothing, 2 any error (a refused record
included).

  --max-records N   most records read; more input is an error (required)
  --max-bytes N     longest record; with --file, bytes read from each file (required)
  -z                records end with NUL, not newline (find -print0, xargs -0)
  --file            records are paths; judge each file's first --max-bytes, print the path
  -v                print the records Jev answers no to
  --emit p          print p<TAB>record for every answered record (pipe to sort -rn);
                    with --choice, p<TAB>label<TAB>record, p being the chosen option's
  --yes TEXT        when the answer is yes (criteria)
  --no TEXT         when the answer is no (criteria)
  --choice N=TEXT   an option, repeated for each (1-255); prints label<TAB>record.
                    N is letters, digits, _ or -, at most 64
  --split DIR       with --choice: append each record to DIR/N instead (files must be new)
  --score TEXT      a level, repeated for each (1-10), lowest first; prints score<TAB>record
  --model ID        default jev-1.14.0, the model gavel's M0 measured
  --cache FILE      answers by request hash; reruns only ask what is new
  --replay          use --cache only, never the network; a miss is an error
  --receipt FILE    one TSV line per record: sha256, p, decision, model, request hash
  --rejects FILE    refused records (default stderr)
  --jobs N          calls in flight (default 8)
  --key-file FILE   file with TYPESAFE_API_KEY= (default: the TYPESAFE_API_KEY variable)
  --ca-bundle FILE  default /etc/ssl/certs/ca-certificates.crt
  --timeout-ms N    per call (default 120000)";

/// Parsed arguments: each flag is an independent switch, so they stay plain bools.
#[derive(Debug)]
#[allow(clippy::struct_excessive_bools)]
pub struct Args {
    pub question: String,
    pub max_records: NonZeroU64,
    pub max_bytes: NonZeroUsize,
    pub nul: bool,
    pub file: bool,
    pub invert: bool,
    pub emit: Emit,
    pub kind: Kind,
    pub split: Option<PathBuf>,
    pub model: String,
    pub cache: Option<PathBuf>,
    pub replay: bool,
    pub receipt: Option<PathBuf>,
    pub rejects: Option<PathBuf>,
    pub jobs: NonZeroUsize,
    pub key_file: Option<PathBuf>,
    pub ca_bundle: PathBuf,
    pub timeout_ms: u64,
}

#[derive(Default)]
struct Raw {
    question: Option<String>,
    max_records: Option<NonZeroU64>,
    max_bytes: Option<NonZeroUsize>,
    flags: [bool; 4],
    emit: Option<String>,
    yes: Option<String>,
    no: Option<String>,
    choice: Vec<(String, String)>,
    score: Vec<String>,
    model: Option<String>,
    paths: [Option<PathBuf>; 6],
    jobs: Option<NonZeroUsize>,
    timeout_ms: Option<u64>,
}

fn number<T: core::str::FromStr>(name: &str, value: Option<String>) -> Result<T, String> {
    value
        .and_then(|v| v.parse().ok())
        .ok_or(format!("{name} needs a positive whole number"))
}

impl Raw {
    fn flag(&mut self, arg: &str) -> bool {
        let at = match arg {
            "-z" => 0,
            "--file" => 1,
            "-v" => 2,
            "--replay" => 3,
            _ => return false,
        };
        if let Some(f) = self.flags.get_mut(at) {
            *f = true;
        }
        true
    }

    fn path(&mut self, arg: &str, value: Option<String>) -> Result<bool, String> {
        let at = match arg {
            "--cache" => 0,
            "--receipt" => 1,
            "--rejects" => 2,
            "--key-file" => 3,
            "--ca-bundle" => 4,
            "--split" => 5,
            _ => return Ok(false),
        };
        let value = value.ok_or(format!("{arg} needs a path"))?;
        if let Some(p) = self.paths.get_mut(at) {
            *p = Some(PathBuf::from(value));
        }
        Ok(true)
    }

    fn option(&mut self, arg: &str, value: Option<String>) -> Result<(), String> {
        match arg {
            "--max-records" => self.max_records = Some(number(arg, value)?),
            "--max-bytes" => self.max_bytes = Some(number(arg, value)?),
            "--jobs" => self.jobs = Some(number(arg, value)?),
            "--timeout-ms" => self.timeout_ms = Some(number::<NonZeroU64>(arg, value)?.get()),
            "--emit" => self.emit = Some(value.ok_or("--emit takes p, label or score")?),
            "--choice" => {
                let value = value.ok_or("--choice needs NAME=TEXT")?;
                let (name, text) = value.split_once('=').ok_or("--choice needs NAME=TEXT")?;
                self.choice.push((name.to_owned(), text.to_owned()));
            }
            "--score" => self.score.push(value.ok_or("--score needs text")?),
            "--yes" => self.yes = Some(value.ok_or("--yes needs text")?),
            "--no" => self.no = Some(value.ok_or("--no needs text")?),
            "--model" => self.model = Some(value.ok_or("--model needs an id")?),
            _ if self.path(arg, value)? => {}
            _ => return Err(format!("unknown option {arg}")),
        }
        Ok(())
    }
}

/// Parses `argv` without the program name.
///
/// # Errors
/// A message for stderr.
pub fn parse(argv: Vec<String>) -> Result<Args, String> {
    let mut raw = Raw::default();
    let mut rest = argv.into_iter();
    // Each pass consumes at least one argument, so the loop ends with the arguments.
    while let Some(arg) = rest.next() {
        if raw.flag(&arg) {
            continue;
        }
        if arg.starts_with('-') && arg.len() > 1 {
            raw.option(&arg, rest.next())?;
        } else if raw.question.replace(arg).is_some() {
            return Err("give one QUESTION (quote it)".into());
        }
    }
    finish(raw)
}

/// The question kind, checked: options and levels in HOA's ranges, option names safe as file
/// names and distinct, no flag that belongs to another kind.
fn kind(raw: &mut Raw, invert: bool) -> Result<Kind, String> {
    let choice = core::mem::take(&mut raw.choice);
    let score = core::mem::take(&mut raw.score);
    let noul_only = invert || raw.yes.is_some() || raw.no.is_some();
    match (choice.is_empty(), score.is_empty()) {
        (true, true) => Ok(Kind::Noul {
            yes: raw.yes.take(),
            no: raw.no.take(),
        }),
        (false, false) => Err("give --choice or --score, not both".into()),
        _ if noul_only => Err("-v, --yes and --no are for yes/no questions only".into()),
        (false, true) => {
            if !CHOICE_OPTIONS.contains(&choice.len()) {
                return Err("--choice takes 1 to 255 options".into());
            }
            let mut names: Vec<&str> = choice.iter().map(|(n, _)| n.as_str()).collect();
            if let Some(bad) = names.iter().find(|n| !valid_label(n)) {
                return Err(format!(
                    "bad --choice name {bad:?}: letters, digits, _ or -"
                ));
            }
            names.sort_unstable();
            names.dedup();
            if names.len() != choice.len() {
                return Err("--choice names must differ".into());
            }
            if choice.iter().any(|(_, t)| t.trim().is_empty()) {
                return Err("--choice needs text after =".into());
            }
            Ok(Kind::Choice(choice))
        }
        (true, false) => {
            if !SCORE_LEVELS.contains(&score.len()) {
                return Err("--score takes 1 to 10 levels".into());
            }
            if score.iter().any(|t| t.trim().is_empty()) {
                return Err("--score needs text".into());
            }
            Ok(Kind::Score(score))
        }
    }
}

/// `--emit` and `--split` for the kind.
fn emit(raw: &Raw, kind: &Kind, split: bool) -> Result<Emit, String> {
    let emit = match (raw.emit.as_deref(), kind) {
        (None, _) | (Some("label"), Kind::Choice(_)) | (Some("score"), Kind::Score(_)) => {
            Emit::Records
        }
        (Some("p"), Kind::Noul { .. } | Kind::Choice(_)) => Emit::Probability,
        (Some(e), _) => return Err(format!("--emit {e} does not fit this question")),
    };
    if split && (!matches!(kind, Kind::Choice(_)) || emit != Emit::Records) {
        return Err("--split is for --choice, without --emit p".into());
    }
    Ok(emit)
}

fn finish(mut raw: Raw) -> Result<Args, String> {
    let [nul, file, invert, replay] = raw.flags;
    let kind = kind(&mut raw, invert)?;
    let split = raw.paths.get(5).is_some_and(Option::is_some);
    let emit = emit(&raw, &kind, split)?;
    let [cache, receipt, rejects, key_file, ca_bundle, split] = raw.paths;
    if replay && cache.is_none() {
        return Err("--replay needs --cache".into());
    }
    Ok(Args {
        question: raw
            .question
            .filter(|q| !q.trim().is_empty())
            .ok_or("QUESTION is required")?,
        max_records: raw.max_records.ok_or("--max-records is required")?,
        max_bytes: raw.max_bytes.ok_or("--max-bytes is required")?,
        nul,
        file,
        invert,
        emit,
        kind,
        split,
        model: raw.model.unwrap_or_else(|| MODEL.into()),
        cache,
        replay,
        receipt,
        rejects,
        jobs: raw
            .jobs
            .unwrap_or(NonZeroUsize::MIN.saturating_add(JOBS.saturating_sub(1))),
        key_file,
        ca_bundle: ca_bundle.unwrap_or_else(|| "/etc/ssl/certs/ca-certificates.crt".into()),
        timeout_ms: raw.timeout_ms.unwrap_or(TIMEOUT_MS),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(a: &[&str]) -> Result<Args, String> {
        parse(a.iter().map(|s| (*s).to_owned()).collect())
    }

    #[test]
    fn limits_are_required() {
        assert!(p(&["q"]).unwrap_err().contains("--max-records"));
        assert!(
            p(&["--max-records", "5", "q"])
                .unwrap_err()
                .contains("--max-bytes")
        );
        assert!(p(&["--max-records", "0", "--max-bytes", "9", "q"]).is_err());
        assert!(
            p(&["--max-records", "5", "--max-bytes", "9"])
                .unwrap_err()
                .contains("QUESTION")
        );
    }

    #[test]
    fn full() {
        let a = p(&[
            "--max-records",
            "5",
            "--max-bytes",
            "9",
            "-z",
            "-v",
            "--emit",
            "p",
            "--cache",
            "c",
            "--replay",
            "--yes",
            "y",
            "is it?",
        ])
        .unwrap();
        assert!(a.nul && a.invert && a.replay && !a.file);
        assert_eq!(a.emit, Emit::Probability);
        assert_eq!(a.question, "is it?");
        assert_eq!(a.model, MODEL);
        assert_eq!(a.jobs.get(), 8);
        assert_eq!(a.timeout_ms, 120_000);
        assert_eq!(
            a.kind,
            Kind::Noul {
                yes: Some("y".into()),
                no: None
            }
        );
        assert!(p(&["--max-records", "5", "--max-bytes", "9", "--replay", "q"]).is_err());
        assert!(p(&["--max-records", "5", "--max-bytes", "9", "a", "b"]).is_err());
        assert!(
            p(&[
                "--max-records",
                "5",
                "--max-bytes",
                "9",
                "--bogus",
                "x",
                "q"
            ])
            .is_err()
        );
    }

    const L: [&str; 4] = ["--max-records", "5", "--max-bytes", "9"];

    fn with(extra: &[&str]) -> Result<Args, String> {
        let mut a: Vec<&str> = L.to_vec();
        a.extend_from_slice(extra);
        a.push("q");
        p(&a)
    }

    #[test]
    fn choices() {
        let a = with(&["--choice", "a=first", "--choice", "b-2=x=y", "--split", "d"]).unwrap();
        assert_eq!(
            a.kind,
            Kind::Choice(vec![
                ("a".into(), "first".into()),
                ("b-2".into(), "x=y".into())
            ])
        );
        assert_eq!(a.emit, Emit::Records);
        assert_eq!(a.split, Some(PathBuf::from("d")));
        assert_eq!(
            with(&["--choice", "a=x", "--emit", "p"]).unwrap().emit,
            Emit::Probability
        );
        assert_eq!(
            with(&["--choice", "a=x", "--emit", "label"]).unwrap().emit,
            Emit::Records
        );
        for bad in [
            &["--choice", "a"][..],
            &["--choice", "a="],
            &["--choice", "../x=y"],
            &["--choice", "a=x", "--choice", "a=y"],
            &["--choice", "a=x", "--score", "lo"],
            &["--choice", "a=x", "-v"],
            &["--choice", "a=x", "--yes", "y"],
            &["--choice", "a=x", "--no", "n"],
            &["--choice", "a=x", "--emit", "score"],
            &["--choice", "a=x", "--emit", "p", "--split", "d"],
            &["--split", "d"],
            &["--emit", "label"],
            &["--emit", "bogus"],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        let many: Vec<String> = (0..256)
            .flat_map(|i| ["--choice".into(), format!("o{i}=t")])
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert!(with(&many).unwrap_err().contains("255"));
        assert!(with(&many[..510]).is_ok());
    }

    #[test]
    fn scores() {
        let a = with(&["--score", "low", "--score", "high"]).unwrap();
        assert_eq!(a.kind, Kind::Score(vec!["low".into(), "high".into()]));
        assert_eq!(
            with(&["--score", "lo", "--emit", "score"]).unwrap().emit,
            Emit::Records
        );
        for bad in [
            &["--score", " "][..],
            &["--score", "lo", "--emit", "p"],
            &["--score", "lo", "--emit", "label"],
            &["--score", "lo", "--split", "d"],
            &["--score", "lo", "-v"],
        ] {
            assert!(with(bad).is_err(), "{bad:?}");
        }
        let eleven: Vec<&str> = (0..11).flat_map(|_| ["--score", "t"]).collect();
        assert!(with(&eleven).unwrap_err().contains("1 to 10"));
        assert!(with(&eleven[..20]).is_ok());
    }
}
