//! Reading a log line by line, the one way every reader does it.
//!
//! The client writes whatever bytes a player typed or a server sent, and
//! not all of them are UTF-8. `BufRead::lines()` fails on the first such
//! line, and a reader that took that failure for the end of the file stopped
//! there and stored the half it had read as the whole log. Here a bad byte
//! becomes U+FFFD and the line is read like any other, which is what the
//! live follower has always done, so a log reads the same whichever path
//! reads it. A real I/O failure is still an error, never an early end.

use std::io::BufRead;

/// The longest line kept whole: 64 KiB. The client writes nothing near it
/// (a long chat line is a few hundred bytes).
///
/// What is past it is skipped without being held: a crash can leave a run
/// of NUL bytes megabytes long with no newline in it, and a reader that
/// buffered "the line" would allocate all of it. The line is still handed
/// on, cut at the limit (and at a character boundary once decoded), so
/// counts and positions stay right and nothing after it is lost.
pub const MAX_LINE: usize = 64 * 1024;

/// Read one line into `buf`, without its CR/LF, keeping at most `max`
/// bytes of it and skipping the rest. `Ok(false)` at end of input.
fn read_line_within(
    reader: &mut impl BufRead,
    buf: &mut Vec<u8>,
    max: usize,
) -> std::io::Result<bool> {
    buf.clear();
    let mut any = false;
    loop {
        let chunk = match reader.fill_buf() {
            Ok(c) => c,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if chunk.is_empty() {
            break;
        }
        any = true;
        let (take, used, done) = match chunk.iter().position(|&b| b == b'\n') {
            Some(i) => (i, i + 1, true),
            None => (chunk.len(), chunk.len(), false),
        };
        let room = max.saturating_sub(buf.len());
        buf.extend_from_slice(&chunk[..take.min(room)]);
        reader.consume(used);
        if done {
            break;
        }
    }
    if buf.last() == Some(&b'\r') {
        buf.pop();
    }
    Ok(any)
}

/// Hand each line of `reader` to `f`, without its CR/LF, decoding invalid
/// UTF-8 lossily and cutting any line at [`MAX_LINE`]. Returns the number
/// of lines.
pub fn each_line(reader: impl BufRead, f: impl FnMut(&str)) -> std::io::Result<u64> {
    each_line_within(reader, MAX_LINE, f)
}

/// [`each_line`] with the line limit set by the caller.
pub fn each_line_within(
    mut reader: impl BufRead,
    max: usize,
    mut f: impl FnMut(&str),
) -> std::io::Result<u64> {
    let mut buf = Vec::new();
    let mut n = 0u64;
    while read_line_within(&mut reader, &mut buf, max)? {
        f(&String::from_utf8_lossy(&buf));
        n += 1;
    }
    Ok(n)
}

/// The lines of `reader` as an iterator, decoded as [`each_line`] does: no
/// CR/LF, invalid UTF-8 replaced, cut at [`MAX_LINE`], and a real read
/// failure an `Err` rather than an early end. For loops that `continue`
/// and `?`.
pub fn lossy_lines<R: BufRead>(reader: R) -> LossyLines<R> {
    LossyLines {
        reader,
        buf: Vec::new(),
    }
}

/// See [`lossy_lines`].
pub struct LossyLines<R> {
    reader: R,
    buf: Vec<u8>,
}

impl<R: BufRead> Iterator for LossyLines<R> {
    type Item = std::io::Result<String>;

    fn next(&mut self) -> Option<Self::Item> {
        match read_line_within(&mut self.reader, &mut self.buf, MAX_LINE) {
            Ok(false) => None,
            Ok(true) => Some(Ok(String::from_utf8_lossy(&self.buf).into_owned())),
            Err(e) => Some(Err(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_iterator_reads_what_each_line_reads() {
        let text: &[u8] = b"one\r\nbad: \xff\ntwo\nlast";
        let got: Vec<String> = lossy_lines(text).map(Result::unwrap).collect();
        assert_eq!(got, ["one", "bad: \u{fffd}", "two", "last"]);
    }

    #[test]
    fn a_bad_byte_does_not_end_the_log() {
        let text: &[u8] = b"one\r\nbad: \xff\ntwo\nlast";
        let mut got = Vec::new();
        let n = each_line(text, |l| got.push(l.to_string())).unwrap();
        assert_eq!(n, 4);
        assert_eq!(got, ["one", "bad: \u{fffd}", "two", "last"]);
    }

    #[test]
    fn a_read_error_is_an_error_not_an_end() {
        struct Broken;
        impl std::io::Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::other("disk gone"))
            }
        }
        let r = each_line(std::io::BufReader::new(Broken), |_| {});
        assert!(r.is_err());
    }

    #[test]
    fn a_line_past_the_limit_is_cut_and_the_rest_still_read() {
        // A tiny reader buffer, so the long line spans many fills.
        let text: Vec<u8> = [&b"short\r\n"[..], &[0u8; 5000][..], b"\nafter\n"].concat();
        let r = std::io::BufReader::with_capacity(7, &text[..]);
        let mut got = Vec::new();
        let n = each_line_within(r, 16, |l| got.push(l.to_string())).unwrap();
        assert_eq!(n, 3);
        assert_eq!(got[0], "short");
        assert_eq!(got[1].len(), 16);
        assert_eq!(got[2], "after");
        // No newline at the end, and a CR inside the limit still dropped.
        let got: Vec<_> = lossy_lines(&b"a\r\nb"[..]).map(Result::unwrap).collect();
        assert_eq!(got, ["a", "b"]);
    }
}
