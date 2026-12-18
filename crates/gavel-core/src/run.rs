//! The engine: reads records in windows, answers each from the cache or one Jev call, and
//! writes the answers in input order. Pure apart from the [`Oracle`] and the writers it is given.

use core::num::NonZeroUsize;
use std::collections::HashMap;
use std::io::{self, Write};

use crate::cache::Cache;
use crate::decide::{Reason, Verdict, keeps, read_reply};
use crate::frame::FrameError;
use crate::request::{Question, sha256_hex};
use crate::secret;

/// One record: what is printed, and what is judged (or why it cannot be).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// The bytes written out when the record is kept (a line, or a path with `--file`).
    pub display: Vec<u8>,
    /// The text sent to Jev.
    pub payload: Result<String, Reason>,
}

/// Where records come from.
pub trait Source {
    /// The next record, `None` at the end.
    ///
    /// # Errors
    /// [`FrameError`], which ends the run.
    fn next_item(&mut self) -> Result<Option<Item>, FrameError>;
    /// True when another record can probably be read without waiting.
    fn ready(&self) -> bool;
}

/// Jev, or a stand-in. One reply per request, in the same order; `Err` holds a fault kind.
pub trait Oracle {
    /// Sends every request once. Never resends.
    fn ask(&mut self, requests: &[Vec<u8>]) -> Vec<Result<Vec<u8>, String>>;
}

/// What is written for each answered record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Emit {
    /// The default for the kind: noul writes the selected records, as grep prints lines;
    /// choice writes `label<TAB>record`; score writes `score<TAB>record`.
    Records,
    /// Noul: `p<TAB>record`, for `sort -rn`. Choice: `p<TAB>label<TAB>record`, where `p` is the
    /// chosen option's probability. Score: as [`Emit::Records`].
    Probability,
}

/// `--split DIR`: where each chosen record goes, by option name.
pub trait Split {
    /// Appends `record` (with its separator) to the output for `label`.
    ///
    /// # Errors
    /// A write error, which ends the run.
    fn write(&mut self, label: &str, record: &[u8]) -> io::Result<()>;
}

/// How a run behaves.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The question and pinned model.
    pub question: Question,
    /// What is written.
    pub emit: Emit,
    /// `-v`: select the records Jev would drop.
    pub invert: bool,
    /// Written after each record.
    pub separator: u8,
    /// Most records per window, which is also the most calls in flight.
    pub window: NonZeroUsize,
    /// Never call the oracle; a record with no cached answer is refused.
    pub replay: bool,
    /// Largest reply accepted.
    pub max_reply_bytes: usize,
    /// Most windows: `--max-records + 1` bounds the loop, since each window takes a record.
    pub max_windows: u64,
}

/// Where the run writes.
#[allow(missing_debug_implementations)]
pub struct Sinks<'a> {
    /// Selected records (stdout).
    pub out: &'a mut dyn Write,
    /// `reason<TAB>record` for each refused record.
    pub rejects: &'a mut dyn Write,
    /// One TSV line per record, if asked for.
    pub receipts: Option<&'a mut dyn Write>,
    /// New cache lines, appended after each window.
    pub cache_out: Option<&'a mut dyn Write>,
    /// Choice only: chosen records go here, by option name, and nothing goes to `out`.
    pub split: Option<&'a mut dyn Split>,
}

/// What happened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Records selected: kept (dropped under `-v`), or any answered choice or score.
    pub selected: u64,
    /// Records answered.
    pub answered: u64,
    /// Records refused.
    pub rejected: u64,
    /// Calls made.
    pub calls: u64,
    /// Why reading stopped early, if it did.
    pub stopped: Option<FrameError>,
}

impl Tally {
    /// grep's convention: 2 for any error, else 0 when something was selected, else 1.
    #[must_use]
    pub fn exit_code(&self) -> u8 {
        if self.stopped.is_some() || self.rejected > 0 {
            2
        } else {
            u8::from(self.selected == 0)
        }
    }
}

/// A record on its way through a window.
enum Slot {
    Refused(Reason),
    Ask { request: Vec<u8>, key: String },
}

/// Runs to the end of the input, a limit, or a write error, counting into `tally` as it goes.
///
/// # Errors
/// A write error. `tally` holds everything up to it, so the caller can still give grep's exit
/// code when the reader of stdout went away (`| head`): no further call is made after that.
pub fn run(
    source: &mut dyn Source,
    oracle: &mut dyn Oracle,
    cache: &mut Cache,
    settings: &Settings,
    sinks: &mut Sinks<'_>,
    tally: &mut Tally,
) -> io::Result<()> {
    for _ in 0..settings.max_windows {
        let (items, end) = fill(source, settings.window, tally);
        if items.is_empty() {
            break;
        }
        window(&items, oracle, cache, settings, sinks, tally)?;
        if end {
            break;
        }
    }
    sinks.out.flush()
}

/// Up to `window` records, and whether the input is finished. After the first record, reading
/// stops when nothing more is buffered, so a slow stream (`tail -f`) is not held back.
fn fill(source: &mut dyn Source, window: NonZeroUsize, tally: &mut Tally) -> (Vec<Item>, bool) {
    let mut items = Vec::new();
    for _ in 0..window.get() {
        if !items.is_empty() && !source.ready() {
            return (items, false);
        }
        match source.next_item() {
            Ok(Some(item)) => items.push(item),
            Ok(None) => return (items, true),
            Err(e) => {
                tally.stopped = Some(e);
                return (items, true);
            }
        }
    }
    (items, false)
}

fn prepare(item: &Item, question: &Question) -> Slot {
    match &item.payload {
        Err(reason) => Slot::Refused(reason.clone()),
        Ok(text) if secret::likely(text) => Slot::Refused(Reason::Secret),
        Ok(text) => {
            let request = question.request(text);
            let key = sha256_hex(&request);
            Slot::Ask { request, key }
        }
    }
}

/// The requests to send: one per distinct key with no cached answer.
fn misses(slots: &[Slot], cache: &Cache) -> (Vec<Vec<u8>>, HashMap<String, usize>) {
    let mut requests = Vec::new();
    let mut index = HashMap::new();
    for slot in slots {
        if let Slot::Ask { request, key } = slot
            && cache.get(key).is_none()
            && !index.contains_key(key)
        {
            let _none = index.insert(key.clone(), requests.len());
            requests.push(request.clone());
        }
    }
    (requests, index)
}

fn window(
    items: &[Item],
    oracle: &mut dyn Oracle,
    cache: &mut Cache,
    settings: &Settings,
    sinks: &mut Sinks<'_>,
    tally: &mut Tally,
) -> io::Result<()> {
    let slots: Vec<Slot> = items
        .iter()
        .map(|i| prepare(i, &settings.question))
        .collect();
    let (requests, index) = misses(&slots, cache);
    let replies = if settings.replay || requests.is_empty() {
        Vec::new()
    } else {
        tally.calls = tally
            .calls
            .saturating_add(u64::try_from(requests.len()).unwrap_or(u64::MAX));
        oracle.ask(&requests)
    };
    for (item, slot) in items.iter().zip(slots) {
        let verdict = match slot {
            Slot::Refused(reason) => Err(reason),
            Slot::Ask { request, key } => {
                answer(&request, &key, &index, &replies, cache, settings, sinks)?
            }
        };
        write(item, verdict, settings, sinks, tally)?;
    }
    if let Some(cache_out) = sinks.cache_out.as_mut() {
        cache_out.flush()?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn answer(
    request: &[u8],
    key: &str,
    index: &HashMap<String, usize>,
    replies: &[Result<Vec<u8>, String>],
    cache: &mut Cache,
    settings: &Settings,
    sinks: &mut Sinks<'_>,
) -> io::Result<Result<(Verdict, String), Reason>> {
    let model = &settings.question.model;
    if let Some(cached) = cache.get(key) {
        return Ok(read_reply(request, cached, model, settings.max_reply_bytes)
            .map(|p| (p, key.to_owned())));
    }
    if settings.replay {
        return Ok(Err(Reason::ReplayMiss));
    }
    let reply = index.get(key).and_then(|&i| replies.get(i));
    let bytes = match reply {
        Some(Ok(bytes)) => bytes,
        Some(Err(kind)) => return Ok(Err(Reason::Fault(kind.clone()))),
        None => return Ok(Err(Reason::Fault("missing".into()))),
    };
    let verdict = match read_reply(request, bytes, model, settings.max_reply_bytes) {
        Ok(v) => v,
        Err(reason) => return Ok(Err(reason)),
    };
    if let Some(line) = cache.put(key, bytes)
        && let Some(cache_out) = sinks.cache_out.as_mut()
    {
        cache_out.write_all(line.as_bytes())?;
    }
    Ok(Ok((verdict, key.to_owned())))
}

fn write(
    item: &Item,
    verdict: Result<(Verdict, String), Reason>,
    settings: &Settings,
    sinks: &mut Sinks<'_>,
    tally: &mut Tally,
) -> io::Result<()> {
    let sep = [settings.separator];
    let judged = item
        .payload
        .as_ref()
        .map_or(item.display.as_slice(), |t| t.as_bytes());
    let record_hash = sha256_hex(judged);
    let model = &settings.question.model;
    match verdict {
        Ok((verdict, key)) => {
            tally.answered = tally.answered.saturating_add(1);
            let (selected, value, decision) = emit(item, &verdict, settings, sinks, &sep)?;
            if selected {
                tally.selected = tally.selected.saturating_add(1);
            }
            receipt(
                sinks,
                &format!("{record_hash}\t{value}\t{decision}\t{model}\t{key}\n"),
            )
        }
        Err(reason) => {
            tally.rejected = tally.rejected.saturating_add(1);
            let name = reason.name();
            write_record(
                sinks.rejects,
                format!("{name}\t").as_bytes(),
                &item.display,
                &sep,
            )?;
            receipt(
                sinks,
                &format!("{record_hash}\t-\treject:{name}\t{model}\t-\n"),
            )
        }
    }
}

/// Writes one answered record. Returns whether it was selected, and the value and decision for
/// its receipt.
fn emit(
    item: &Item,
    verdict: &Verdict,
    settings: &Settings,
    sinks: &mut Sinks<'_>,
    sep: &[u8],
) -> io::Result<(bool, String, String)> {
    let display = &item.display;
    match verdict {
        Verdict::Noul(p) => {
            let keep = keeps(*p);
            let selected = keep != settings.invert;
            match settings.emit {
                Emit::Records if selected => write_record(sinks.out, b"", display, sep)?,
                Emit::Records => {}
                Emit::Probability => {
                    write_record(sinks.out, format!("{p}\t").as_bytes(), display, sep)?;
                }
            }
            let decision = if keep { "keep" } else { "drop" };
            Ok((selected, p.to_string(), decision.into()))
        }
        Verdict::Choice { label, p } => {
            match (sinks.split.as_mut(), settings.emit) {
                (Some(split), _) => {
                    let mut record = display.clone();
                    record.extend_from_slice(sep);
                    split.write(label, &record)?;
                }
                (None, Emit::Records) => {
                    write_record(sinks.out, format!("{label}\t").as_bytes(), display, sep)?;
                }
                (None, Emit::Probability) => {
                    let prefix = format!("{p}\t{label}\t");
                    write_record(sinks.out, prefix.as_bytes(), display, sep)?;
                }
            }
            Ok((true, p.to_string(), format!("choice:{label}")))
        }
        Verdict::Score(score) => {
            write_record(sinks.out, format!("{score}\t").as_bytes(), display, sep)?;
            Ok((true, score.to_string(), "score".into()))
        }
    }
}

fn write_record(out: &mut dyn Write, prefix: &[u8], record: &[u8], sep: &[u8]) -> io::Result<()> {
    out.write_all(prefix)?;
    out.write_all(record)?;
    out.write_all(sep)
}

fn receipt(sinks: &mut Sinks<'_>, line: &str) -> io::Result<()> {
    match sinks.receipts.as_mut() {
        Some(r) => r.write_all(line.as_bytes()),
        None => Ok(()),
    }
}
