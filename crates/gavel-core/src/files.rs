//! Record sources: records read as they are, or (`--file`) records that name files whose first
//! bytes are judged.

use std::io::{BufRead, Read};
use std::path::Path;

use crate::decide::Reason;
use crate::frame::{FrameError, Framer, Ready};
use crate::run::{Item, Source};

/// Text from bytes, or [`Reason::NotUtf8`].
///
/// # Errors
/// [`Reason::NotUtf8`].
pub fn text(bytes: Vec<u8>) -> Result<String, Reason> {
    String::from_utf8(bytes).map_err(|_| Reason::NotUtf8)
}

/// The first `max_bytes` of a file as text. A multi-byte character cut by the limit is dropped;
/// any other invalid byte refuses the file.
///
/// # Errors
/// [`Reason::Unreadable`] or [`Reason::NotUtf8`].
pub fn head(path: &Path, max_bytes: usize) -> Result<String, Reason> {
    let file = std::fs::File::open(path).map_err(|_| Reason::Unreadable)?;
    let mut bytes = Vec::new();
    let limit = u64::try_from(max_bytes).map_err(|_| Reason::Unreadable)?;
    let _n = file
        .take(limit)
        .read_to_end(&mut bytes)
        .map_err(|_| Reason::Unreadable)?;
    match core::str::from_utf8(&bytes) {
        Ok(_) => text(bytes),
        Err(e) if e.error_len().is_none() => {
            bytes.truncate(e.valid_up_to());
            text(bytes)
        }
        Err(_) => Err(Reason::NotUtf8),
    }
}

/// Records judged as they are.
#[derive(Debug)]
pub struct Records<R>(pub Framer<R>);

impl<R: BufRead + Ready> Source for Records<R> {
    fn next_item(&mut self) -> Result<Option<Item>, FrameError> {
        Ok(self.0.next_record()?.map(|record| Item {
            payload: text(record.clone()),
            display: record,
        }))
    }

    fn ready(&self) -> bool {
        self.0.ready()
    }
}

/// `--file`: each record is a path; the file's first `max_bytes` are judged, the path is printed.
#[derive(Debug)]
pub struct Files<R> {
    /// The paths.
    pub paths: Framer<R>,
    /// Bytes read from each file.
    pub max_bytes: usize,
}

impl<R: BufRead + Ready> Source for Files<R> {
    fn next_item(&mut self) -> Result<Option<Item>, FrameError> {
        Ok(self.paths.next_record()?.map(|path| {
            let payload = match text(path.clone()) {
                Ok(p) => head(Path::new(&p), self.max_bytes),
                Err(reason) => Err(reason),
            };
            Item {
                display: path,
                payload,
            }
        }))
    }

    fn ready(&self) -> bool {
        self.paths.ready()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_trims_a_cut_character_only() {
        let dir = std::env::temp_dir().join(format!("gavel-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.txt");
        std::fs::write(&p, "abé").unwrap(); // é is 2 bytes
        assert_eq!(head(&p, 3).unwrap(), "ab");
        assert_eq!(head(&p, 4).unwrap(), "abé");
        assert_eq!(head(&p, 100).unwrap(), "abé");
        std::fs::write(&p, [b'a', 0xff, b'b']).unwrap();
        assert_eq!(head(&p, 100), Err(Reason::NotUtf8));
        assert_eq!(head(&dir.join("missing"), 10), Err(Reason::Unreadable));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn framer(input: &[u8]) -> Framer<std::io::BufReader<&[u8]>> {
        Framer::new(
            std::io::BufReader::with_capacity(4096, input),
            b'\n',
            core::num::NonZeroU64::new(10).unwrap(),
            core::num::NonZeroUsize::new(4096).unwrap(),
        )
    }

    #[test]
    fn records_pass_ready_through() {
        let mut r = Records(framer(b"a\nb\n"));
        assert!(!r.ready());
        let first = r.next_item().unwrap().unwrap();
        assert_eq!(
            (first.display, first.payload),
            (b"a".to_vec(), Ok("a".into()))
        );
        assert!(r.ready());
        let _b = r.next_item().unwrap().unwrap();
        assert!(!r.ready());
        assert!(r.next_item().unwrap().is_none());
    }

    #[test]
    fn files_judge_contents_and_print_paths() {
        let dir = std::env::temp_dir().join(format!("gavel-paths-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));
        std::fs::write(&a, "hello world").unwrap();
        std::fs::write(&b, "second").unwrap();
        let list = format!("{}\n{}\n", a.display(), b.display());
        let mut f = Files {
            paths: framer(list.as_bytes()),
            max_bytes: 5,
        };
        assert!(!f.ready());
        let first = f.next_item().unwrap().unwrap();
        assert_eq!(first.display, a.display().to_string().into_bytes());
        assert_eq!(first.payload, Ok("hello".into()));
        assert!(f.ready());
        let second = f.next_item().unwrap().unwrap();
        assert_eq!(second.payload, Ok("secon".into()));
        assert!(!f.ready());
        assert!(f.next_item().unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
