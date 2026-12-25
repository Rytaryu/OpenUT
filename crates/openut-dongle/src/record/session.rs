//! Snapshot and streaming readers for raw, gzip, and segmented recordings.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};

use flate2::read::GzDecoder;

use super::{EndReason, Record, RecordReader};

pub type Input = Box<dyn BufRead + Send>;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Segment {
    pub number: u64,
    pub path: PathBuf,
    pub compressed: bool,
}

/// Select only this session's segment names and prefer completed gzip copies.
pub fn segments(session: &str, entries: impl IntoIterator<Item = PathBuf>) -> Vec<Segment> {
    let prefix = format!("{session}-");
    let mut selected = BTreeMap::<u64, Segment>::new();
    for path in entries {
        let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        let (stem, compressed) = if let Some(stem) = name.strip_suffix(".jsonl.gz") {
            (stem, true)
        } else if let Some(stem) = name.strip_suffix(".jsonl") {
            (stem, false)
        } else {
            continue;
        };
        let Some(digits) = stem.strip_prefix(&prefix) else {
            continue;
        };
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        let Ok(number) = digits.parse() else {
            continue;
        };
        let candidate = Segment {
            number,
            path,
            compressed,
        };
        match selected.entry(number) {
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(candidate);
            }
            std::collections::btree_map::Entry::Occupied(mut entry) => {
                let old = entry.get();
                if (!old.compressed && compressed)
                    || old.compressed == compressed && candidate.path < old.path
                {
                    entry.insert(candidate);
                }
            }
        }
    }
    selected.into_values().collect()
}

pub fn list_segments(directory: &Path) -> io::Result<Vec<Segment>> {
    let session = directory
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut paths = Vec::new();
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            paths.push(entry.path());
        }
    }
    Ok(segments(session, paths))
}

/// Open a recording file, or the gzip that has replaced it. The flag tells
/// whether the replacement was opened.
///
/// Cleanup publishes the complete gzip before it deletes the raw file, so a raw
/// name listed earlier may no longer open. That is `NotFound` once the name is
/// gone, but `PermissionDenied` while Windows has the deletion pending.
pub fn open_or_replacement(path: &Path) -> io::Result<(File, bool)> {
    open_or_replacement_with(path, |path| File::open(path))
}

fn open_or_replacement_with<T>(
    path: &Path,
    mut open: impl FnMut(&Path) -> io::Result<T>,
) -> io::Result<(T, bool)> {
    let error = match open(path) {
        Ok(file) => return Ok((file, false)),
        Err(error) => error,
    };
    let deleted = matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    );
    let raw = path
        .file_name()
        .is_some_and(|name| name.as_encoded_bytes().ends_with(b".jsonl"));
    if !deleted || !raw {
        return Err(error);
    }
    let mut replacement = path.as_os_str().to_owned();
    replacement.push(".gz");
    match open(Path::new(&replacement)) {
        Ok(file) => Ok((file, true)),
        // Without a replacement, the raw file itself could not be opened.
        Err(missing) if missing.kind() == io::ErrorKind::NotFound => Err(error),
        Err(error) => Err(error),
    }
}

/// Freeze the file length before buffering, and sniff gzip without using its name.
/// A compressed replacement may appear between listing and opening a raw file.
pub fn open_snapshot(path: &Path) -> io::Result<Input> {
    let (file, _) = open_or_replacement(path)?;
    let length = file.metadata()?.len();
    decode_snapshot(file.take(length))
}

/// Prefix sniffing also works with readers that return a single byte per read.
pub fn decode_snapshot(mut input: impl Read + Send + 'static) -> io::Result<Input> {
    let mut prefix = [0_u8; 2];
    let mut length = 0;
    while length < prefix.len() {
        match input.read(&mut prefix[length..]) {
            Ok(0) => break,
            Ok(n) => length += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    let gzip = length == 2 && prefix == [0x1f, 0x8b];
    let input = Cursor::new(prefix[..length].to_vec()).chain(input);
    if gzip {
        Ok(Box::new(BufReader::new(GzDecoder::new(input))))
    } else {
        Ok(Box::new(BufReader::new(input)))
    }
}

/// Standalone files retain RecordReader's existing final-line handling.
pub fn open_recording(path: &Path) -> io::Result<Input> {
    if path.is_dir() {
        Ok(Box::new(join_segments(list_segments(path)?, |segment| {
            open_snapshot(&segment.path)
        })))
    } else {
        open_snapshot(path)
    }
}

pub struct SessionReader<F> {
    segments: std::iter::Peekable<std::vec::IntoIter<Segment>>,
    open: F,
    input: Option<Input>,
    header: Option<serde_json::Value>,
    buffer: Vec<u8>,
    position: usize,
    finished: bool,
}

/// Join a selected subset lazily; filesystem listing and opening remain injectable.
pub fn join_segments<F>(mut selected: Vec<Segment>, open: F) -> SessionReader<F>
where
    F: FnMut(&Segment) -> io::Result<Input>,
{
    selected.sort_by_key(|segment| segment.number);
    SessionReader {
        segments: selected.into_iter().peekable(),
        open,
        input: None,
        header: None,
        buffer: Vec::new(),
        position: 0,
        finished: false,
    }
}

impl<F: FnMut(&Segment) -> io::Result<Input>> SessionReader<F> {
    fn next_buffer(&mut self) -> io::Result<()> {
        self.buffer.clear();
        self.position = 0;
        while !self.finished {
            if self.input.is_none() {
                let Some(segment) = self.segments.next() else {
                    self.finished = true;
                    break;
                };
                let mut input = (self.open)(&segment)?;
                if input.read_until(b'\n', &mut self.buffer)? == 0 || !self.buffer.ends_with(b"\n")
                {
                    return Err(invalid_header());
                }
                RecordReader::new(Cursor::new(&self.buffer)).map_err(|_| invalid_header())?;
                let header: serde_json::Value =
                    serde_json::from_slice(&self.buffer).map_err(|_| invalid_header())?;
                self.input = Some(input);
                if let Some(first) = &self.header {
                    if first != &header {
                        return Err(invalid_header());
                    }
                    self.buffer.clear();
                } else {
                    self.header = Some(header);
                    return Ok(());
                }
            }
            let input = self.input.as_mut().expect("the segment was opened above");
            if input.read_until(b'\n', &mut self.buffer)? == 0 || !self.buffer.ends_with(b"\n") {
                self.buffer.clear();
                self.input = None;
                continue;
            }
            if let Ok(Record::Footer { reason, .. }) = serde_json::from_slice(&self.buffer) {
                self.input = None;
                if self.segments.peek().is_none() {
                    self.finished = true;
                    if reason != EndReason::Duration {
                        return Ok(());
                    }
                }
                self.buffer.clear();
                continue;
            }
            return Ok(());
        }
        Ok(())
    }
}

fn invalid_header() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "recording segment headers do not match",
    )
}

impl<F: FnMut(&Segment) -> io::Result<Input>> BufRead for SessionReader<F> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.position == self.buffer.len()
            && let Err(error) = self.next_buffer()
        {
            self.finished = true;
            self.input = None;
            self.buffer.clear();
            return Err(error);
        }
        Ok(&self.buffer[self.position..])
    }

    fn consume(&mut self, amount: usize) {
        self.position += amount.min(self.buffer.len() - self.position);
    }
}

impl<F: FnMut(&Segment) -> io::Result<Input>> Read for SessionReader<F> {
    fn read(&mut self, output: &mut [u8]) -> io::Result<usize> {
        if output.is_empty() {
            return Ok(0);
        }
        let available = self.fill_buf()?;
        let amount = available.len().min(output.len());
        output[..amount].copy_from_slice(&available[..amount]);
        self.consume(amount);
        Ok(amount)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use io::ErrorKind::{InvalidData, NotFound, PermissionDenied};

    #[test]
    fn the_replacement_opens_only_for_a_raw_file_whose_name_is_going_away() {
        for (name, raw, replacement, expected) in [
            ("s-001.jsonl", None, None, Ok(false)),
            ("s-001.jsonl", Some(NotFound), None, Ok(true)),
            ("s-001.jsonl", Some(PermissionDenied), None, Ok(true)),
            ("s-001.jsonl", Some(InvalidData), None, Err(InvalidData)),
            ("s-001.jsonl", Some(NotFound), Some(NotFound), Err(NotFound)),
            (
                "s-001.jsonl",
                Some(PermissionDenied),
                Some(NotFound),
                Err(PermissionDenied),
            ),
            (
                "s-001.jsonl",
                Some(NotFound),
                Some(PermissionDenied),
                Err(PermissionDenied),
            ),
            ("s-001.jsonl.gz", Some(NotFound), None, Err(NotFound)),
            (
                "record.bin",
                Some(PermissionDenied),
                None,
                Err(PermissionDenied),
            ),
        ] {
            let path = Path::new("s").join(name);
            let result = open_or_replacement_with(&path, |opened| {
                let failure = if opened == path {
                    raw
                } else {
                    assert_eq!(opened, Path::new("s").join("s-001.jsonl.gz"));
                    replacement
                };
                failure.map_or(Ok(()), |kind| Err(kind.into()))
            });
            assert_eq!(
                result
                    .map(|((), replaced)| replaced)
                    .map_err(|error| error.kind()),
                expected,
                "{name}: {raw:?}, {replacement:?}"
            );
        }
    }
}
