//! `jif`: pipes that judge. A grep-like filter that asks Jev one question per record: yes/no,
//! one of several options, or a score.

mod args;
mod live;

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{self, BufReader, BufWriter, ErrorKind, Write};
use std::process::ExitCode;

use gavel_core::cache::Cache;
use gavel_core::files::{Files, Records};
use gavel_core::frame::{FrameError, Framer};
use gavel_core::request::{Kind, Question};
use gavel_core::run::{Oracle, Settings, Sinks, Source, Split, Tally, run};

use args::{Args, MAX_REPLY_BYTES, USAGE};

/// Largest cache file read: 1 GiB, a memory budget [B].
const MAX_CACHE_FILE_BYTES: u64 = 1 << 30;

fn fail(message: &str) -> ExitCode {
    let _ignored = writeln!(io::stderr(), "jif: {message}");
    ExitCode::from(2)
}

fn load_cache(args: &Args) -> Result<Cache, String> {
    let Some(path) = &args.cache else {
        return Ok(Cache::default());
    };
    match std::fs::metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(Cache::default()),
        Err(_) => return Err("cannot read --cache".into()),
        Ok(m) if m.len() > MAX_CACHE_FILE_BYTES => return Err("--cache file is over 1 GiB".into()),
        Ok(_) => {}
    }
    let text = std::fs::read_to_string(path).map_err(|_| "cannot read --cache")?;
    Cache::load(&text).map_err(|e| format!("bad --cache: {e:?}"))
}

fn create(path: &std::path::Path, append: bool) -> Result<Box<dyn Write>, String> {
    let file = if append {
        OpenOptions::new().create(true).append(true).open(path)
    } else {
        File::create(path)
    };
    let file = file.map_err(|_| format!("cannot write {}", path.display()))?;
    Ok(Box::new(BufWriter::new(file)))
}

/// `--split DIR`: one new file per option, created before any call so a clash costs nothing.
struct DirSplit(HashMap<String, BufWriter<File>>);

impl DirSplit {
    fn open(dir: &std::path::Path, kind: &Kind) -> Result<Self, String> {
        let Kind::Choice(options) = kind else {
            return Err("--split needs --choice".into());
        };
        let mut files = HashMap::new();
        for (name, _) in options {
            let path = dir.join(name);
            let file = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
            let _none = files.insert(name.clone(), BufWriter::new(file));
        }
        Ok(Self(files))
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.values_mut().try_for_each(Write::flush)
    }
}

impl Split for DirSplit {
    fn write(&mut self, label: &str, record: &[u8]) -> io::Result<()> {
        match self.0.get_mut(label) {
            Some(f) => f.write_all(record),
            None => Err(io::Error::other("label without a file")),
        }
    }
}

fn settings(args: &Args) -> Settings {
    Settings {
        question: Question {
            model: args.model.clone(),
            instructions: args.question.clone(),
            kind: args.kind.clone(),
        },
        emit: args.emit,
        invert: args.invert,
        separator: if args.nul { 0 } else { b'\n' },
        window: args.jobs,
        replay: args.replay,
        max_reply_bytes: MAX_REPLY_BYTES,
        max_windows: args.max_records.get().saturating_add(1),
    }
}

fn source(args: &Args) -> Box<dyn Source> {
    let separator = if args.nul { 0 } else { b'\n' };
    let stdin = BufReader::new(io::stdin());
    if args.file {
        // A path is bounded by PATH_MAX (4096 on Linux) [P], not by --max-bytes.
        let path_max = core::num::NonZeroUsize::MIN.saturating_add(4095);
        let paths = Framer::new(stdin, separator, args.max_records, path_max);
        Box::new(Files {
            paths,
            max_bytes: args.max_bytes.get(),
        })
    } else {
        Box::new(Records(Framer::new(
            stdin,
            separator,
            args.max_records,
            args.max_bytes,
        )))
    }
}

fn stopped(e: FrameError) -> String {
    match e {
        FrameError::TooManyRecords { limit } => format!("more than --max-records {limit} records"),
        FrameError::TooLong { index, limit } => {
            format!("record {index} (from 0) is longer than --max-bytes {limit}")
        }
        FrameError::Read => "cannot read stdin".into(),
    }
}

fn main() -> ExitCode {
    let args = match args::parse(std::env::args().skip(1).collect()) {
        Ok(a) => a,
        Err(m) => return fail(&format!("{m}\n{USAGE}")),
    };
    match go(&args) {
        Ok(code) | Err(code) => code,
    }
}

/// Jev, or nothing at all under `--replay`.
fn oracle(args: &Args) -> Result<Box<dyn Oracle>, String> {
    if args.replay {
        return Ok(Box::new(live::Offline));
    }
    let key = args.key_file.as_deref();
    let live = live::Live::new(key, &args.ca_bundle, args.timeout_ms, MAX_REPLY_BYTES)?;
    Ok(Box::new(live))
}

fn go(args: &Args) -> Result<ExitCode, ExitCode> {
    let mut cache = load_cache(args).map_err(|m| fail(&m))?;
    let mut oracle = oracle(args).map_err(|m| fail(&m))?;
    let mut rejects: Box<dyn Write> = match &args.rejects {
        Some(p) => create(p, false).map_err(|m| fail(&m))?,
        None => Box::new(io::stderr()),
    };
    let mut receipts = args
        .receipt
        .as_deref()
        .map(|p| create(p, false))
        .transpose()
        .map_err(|m| fail(&m))?;
    let mut cache_out = args
        .cache
        .as_deref()
        .filter(|_| !args.replay)
        .map(|p| create(p, true))
        .transpose()
        .map_err(|m| fail(&m))?;
    let mut split = args
        .split
        .as_deref()
        .map(|dir| DirSplit::open(dir, &args.kind))
        .transpose()
        .map_err(|m| fail(&m))?;
    let stdout = io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut sinks = Sinks {
        out: &mut out,
        rejects: &mut *rejects,
        receipts: receipts.as_deref_mut().map(|w| -> &mut dyn Write { w }),
        cache_out: cache_out.as_deref_mut().map(|w| -> &mut dyn Write { w }),
        split: split.as_mut().map(|s| -> &mut dyn Split { s }),
    };
    let mut tally = Tally::default();
    let result = run(
        &mut *source(args),
        &mut *oracle,
        &mut cache,
        &settings(args),
        &mut sinks,
        &mut tally,
    );
    let flushed = [
        sinks.rejects.flush(),
        sinks.receipts.map_or(Ok(()), Write::flush),
        sinks.cache_out.map_or(Ok(()), Write::flush),
        split.as_mut().map_or(Ok(()), DirSplit::flush),
    ];
    match result {
        Err(e) if e.kind() == ErrorKind::BrokenPipe => {}
        Err(_) => return Err(fail("cannot write output")),
        Ok(()) => {}
    }
    if flushed.iter().any(Result::is_err) {
        return Err(fail(
            "cannot write --rejects, --receipt, --cache or --split",
        ));
    }
    if let Some(e) = tally.stopped {
        let _ignored = writeln!(io::stderr(), "jif: {}", stopped(e));
    }
    Ok(ExitCode::from(tally.exit_code()))
}
