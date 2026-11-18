//! The base protocol's framing: `Content-Length: N\r\n` headers, a blank
//! line, then N bytes of JSON.

use std::io::{self, BufRead, Read, Write};

/// Bodies larger than this are a protocol error (the server is restarted).
pub const MAX_MESSAGE: usize = 64 << 20;

/// Header lines longer than this are a protocol error.
const MAX_HEADER_LINE: usize = 4096;

/// Reads one message body. `Ok(None)` at a clean end of input (between
/// messages); an error for a malformed header, a body over `max`, or an
/// end of input inside a message.
pub fn read_message(r: &mut impl BufRead, max: usize) -> io::Result<Option<Vec<u8>>> {
    let mut length: Option<usize> = None;
    let mut line = Vec::new();
    let mut first = true;
    loop {
        line.clear();
        let n = (&mut *r)
            .take(MAX_HEADER_LINE as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            return if first {
                Ok(None)
            } else {
                Err(invalid("end of input in a header"))
            };
        }
        first = false;
        if line.len() > MAX_HEADER_LINE {
            return Err(invalid("header line too long"));
        }
        let text = std::str::from_utf8(&line).map_err(|_| invalid("header not UTF-8"))?;
        let text = text.trim_end_matches(['\r', '\n']);
        if text.is_empty() {
            break;
        }
        let (name, value) = text
            .split_once(':')
            .ok_or_else(|| invalid("header without a colon"))?;
        if name.trim().eq_ignore_ascii_case("content-length") {
            let n: usize = value
                .trim()
                .parse()
                .map_err(|_| invalid("bad Content-Length"))?;
            length = Some(n);
        }
    }
    let length = length.ok_or_else(|| invalid("no Content-Length"))?;
    if length > max {
        return Err(invalid("message too large"));
    }
    let mut body = vec![0; length];
    r.read_exact(&mut body)?;
    Ok(Some(body))
}

/// Writes one message with its header, and flushes.
pub fn write_message(w: &mut impl Write, body: &[u8]) -> io::Result<()> {
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(body)?;
    w.flush()
}

fn invalid(what: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, what.to_owned())
}

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Cursor, Read};

    use super::*;

    #[test]
    fn round_trip_and_clean_end() {
        let mut buf = Vec::new();
        write_message(&mut buf, b"{\"a\":1}").unwrap();
        write_message(&mut buf, "{\"é\":2}".as_bytes()).unwrap();
        let mut r = Cursor::new(buf);
        assert_eq!(
            read_message(&mut r, MAX_MESSAGE).unwrap().unwrap(),
            b"{\"a\":1}"
        );
        assert_eq!(
            read_message(&mut r, MAX_MESSAGE).unwrap().unwrap(),
            "{\"é\":2}".as_bytes()
        );
        assert_eq!(read_message(&mut r, MAX_MESSAGE).unwrap(), None);
    }

    /// A reader that returns one byte per read, as a pipe can.
    struct Trickle(Cursor<Vec<u8>>);
    impl Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let n = buf.len().min(1);
            self.0.read(&mut buf[..n])
        }
    }

    #[test]
    fn partial_reads_and_other_headers() {
        let raw = b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\ncontent-length: 2\r\n\r\n{}".to_vec();
        let mut r = BufReader::with_capacity(1, Trickle(Cursor::new(raw)));
        assert_eq!(read_message(&mut r, MAX_MESSAGE).unwrap().unwrap(), b"{}");
    }

    #[test]
    fn malformed_and_oversized_are_errors() {
        for raw in [
            &b"Content-Length: x\r\n\r\n"[..],
            b"Nonsense\r\n\r\n",
            b"\r\n",
            b"Content-Length: 10\r\n\r\n{}",
            b"Content-Length: 2\r\n",
        ] {
            assert!(
                read_message(&mut Cursor::new(raw), MAX_MESSAGE).is_err(),
                "{raw:?}"
            );
        }
        let raw = b"Content-Length: 100\r\n\r\n";
        let e = read_message(&mut Cursor::new(&raw[..]), 99).unwrap_err();
        assert_eq!(e.to_string(), "message too large");
        let long = format!("X-{}: 1\r\n", "a".repeat(5000));
        assert!(read_message(&mut Cursor::new(long.as_bytes()), MAX_MESSAGE).is_err());
    }
}
