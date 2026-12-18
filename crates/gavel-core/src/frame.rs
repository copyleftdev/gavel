//! Splits input into records under explicit limits, as grep does with lines or `-z`.

use core::num::{NonZeroU64, NonZeroUsize};
use std::io::{BufRead, BufReader, Read};

/// Why reading records stopped before the end of the input. Every one ends the run with exit 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The input holds more records than `--max-records` allows.
    TooManyRecords {
        /// The limit.
        limit: u64,
    },
    /// A record is longer than `--max-bytes`.
    TooLong {
        /// The record's position, from 0.
        index: u64,
        /// The limit.
        limit: usize,
    },
    /// The input could not be read.
    Read,
}

/// A reader that can say whether a record may be available without blocking.
pub trait Ready {
    /// True when bytes are already buffered.
    fn ready(&self) -> bool;
}

impl<T: Read> Ready for BufReader<T> {
    fn ready(&self) -> bool {
        !self.buffer().is_empty()
    }
}

impl Ready for &[u8] {
    fn ready(&self) -> bool {
        !self.is_empty()
    }
}

/// Records separated by one byte: `\n` for lines, `\0` for `-z`.
#[derive(Debug)]
pub struct Framer<R> {
    reader: R,
    separator: u8,
    max_records: u64,
    max_bytes: usize,
    seen: u64,
    done: bool,
}

impl<R: BufRead + Ready> Framer<R> {
    /// A framer over `reader`.
    #[must_use]
    pub const fn new(
        reader: R,
        separator: u8,
        max_records: NonZeroU64,
        max_bytes: NonZeroUsize,
    ) -> Self {
        Self {
            reader,
            separator,
            max_records: max_records.get(),
            max_bytes: max_bytes.get(),
            seen: 0,
            done: false,
        }
    }

    /// True when another record can probably be read without waiting for input.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.reader.ready()
    }

    /// The next record without its separator, or `None` at the end of the input. A last record
    /// with no separator still counts, as in grep.
    ///
    /// # Errors
    /// [`FrameError`]; after one, the framer yields nothing more.
    pub fn next_record(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if self.done {
            return Ok(None);
        }
        let read = self.read_one();
        match &read {
            Ok(None) | Err(_) => self.done = true,
            Ok(Some(_)) => {
                if self.seen == self.max_records {
                    self.done = true;
                    return Err(FrameError::TooManyRecords {
                        limit: self.max_records,
                    });
                }
                self.seen = self.seen.saturating_add(1);
            }
        }
        read
    }

    /// Reads one record. Each pass consumes at least one byte or returns, and the record is
    /// refused once it passes `max_bytes`, so the loop is bounded by `max_bytes + 2` passes.
    fn read_one(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        let mut record = Vec::new();
        let mut any = false;
        let passes = self.max_bytes.saturating_add(2);
        for _ in 0..passes {
            let buf = self.reader.fill_buf().map_err(|_| FrameError::Read)?;
            if buf.is_empty() {
                return Ok(any.then_some(record));
            }
            any = true;
            let (take, used, ended) = match buf.iter().position(|&b| b == self.separator) {
                Some(at) => (at, at.saturating_add(1), true),
                None => (buf.len(), buf.len(), false),
            };
            record.extend_from_slice(buf.get(..take).unwrap_or_default());
            self.reader.consume(used);
            if record.len() > self.max_bytes {
                return Err(FrameError::TooLong {
                    index: self.seen,
                    limit: self.max_bytes,
                });
            }
            if ended {
                return Ok(Some(record));
            }
        }
        Err(FrameError::TooLong {
            index: self.seen,
            limit: self.max_bytes,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(
        input: &[u8],
        sep: u8,
        records: u64,
        bytes: usize,
    ) -> (Vec<Vec<u8>>, Option<FrameError>) {
        let mut f = Framer::new(
            input,
            sep,
            NonZeroU64::new(records).unwrap(),
            NonZeroUsize::new(bytes).unwrap(),
        );
        let mut out = Vec::new();
        for _ in 0..1000 {
            match f.next_record() {
                Ok(Some(r)) => out.push(r),
                Ok(None) => return (out, None),
                Err(e) => return (out, Some(e)),
            }
        }
        unreachable!()
    }

    #[test]
    fn lines_like_grep() {
        let (r, e) = all(b"a\n\nbc\nd", b'\n', 10, 10);
        assert_eq!(
            r,
            vec![b"a".to_vec(), vec![], b"bc".to_vec(), b"d".to_vec()]
        );
        assert_eq!(e, None);
        assert_eq!(all(b"", b'\n', 10, 10), (vec![], None));
        assert_eq!(all(b"x\n", b'\n', 10, 10), (vec![b"x".to_vec()], None));
    }

    #[test]
    fn nul_records() {
        let (r, _) = all(b"a b\0c\nd\0", b'\0', 10, 10);
        assert_eq!(r, vec![b"a b".to_vec(), b"c\nd".to_vec()]);
    }

    #[test]
    fn limits_end_the_input() {
        let (r, e) = all(b"a\nb\nc\n", b'\n', 2, 10);
        assert_eq!(r.len(), 2);
        assert_eq!(e, Some(FrameError::TooManyRecords { limit: 2 }));
        assert_eq!(all(b"a\nb\n", b'\n', 2, 10).1, None);
        let (r, e) = all(b"ab\nabcd\n", b'\n', 10, 3);
        assert_eq!(r, vec![b"ab".to_vec()]);
        assert_eq!(e, Some(FrameError::TooLong { index: 1, limit: 3 }));
        assert_eq!(all(b"abc\n", b'\n', 10, 3).1, None);
        assert_eq!(
            all(b"abcd", b'\n', 10, 3).1,
            Some(FrameError::TooLong { index: 0, limit: 3 })
        );
    }

    #[test]
    fn ready_means_buffered() {
        let empty: &[u8] = b"";
        assert!(!empty.ready());
        assert!((&b"x"[..]).ready());
        let reader = std::io::BufReader::with_capacity(64, &b"a\nb\n"[..]);
        let mut f = Framer::new(
            reader,
            b'\n',
            NonZeroU64::new(10).unwrap(),
            NonZeroUsize::new(10).unwrap(),
        );
        assert!(!f.ready()); // nothing read yet
        assert_eq!(f.next_record().unwrap(), Some(b"a".to_vec()));
        assert!(f.ready()); // "b\n" is buffered
        assert_eq!(f.next_record().unwrap(), Some(b"b".to_vec()));
        assert!(!f.ready());
    }
}
