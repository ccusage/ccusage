use std::io::{self, BufRead, Read};

use ccusage_effects::{
    Step,
    bounded::{self, Prefix},
};

struct Body<R>(R);

impl<R: Read> bounded::Source for Body<R> {
    type Error = io::Error;

    fn read_prefix(step: Step<'_, Self, Prefix<'_>>) -> io::Result<()> {
        let (body, Prefix { cap, bytes }) = step.into_parts();
        body.0.by_ref().take(cap).read_to_end(bytes)?;
        Ok(())
    }
}

struct Line<R>(R);

impl<R: BufRead> bounded::Source for Line<R> {
    type Error = io::Error;

    fn read_prefix(step: Step<'_, Self, Prefix<'_>>) -> io::Result<()> {
        let (line, Prefix { cap, bytes }) = step.into_parts();
        line.0.by_ref().take(cap).read_until(b'\n', bytes)?;
        Ok(())
    }
}

/// Returns `None` when the body exceeds the limit or the extra probe byte cannot be reserved.
pub fn read_bounded_bytes(reader: impl Read, limit: u64) -> io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    Ok(bounded::read(&mut Body(reader), limit, &mut bytes)?.then_some(bytes))
}

pub fn read_bounded_string(reader: impl Read, limit: u64) -> io::Result<Option<String>> {
    let Some(bytes) = read_bounded_bytes(reader, limit)? else {
        return Ok(None);
    };
    String::from_utf8(bytes)
        .map(Some)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
}

pub enum Frame {
    End,
    Complete,
    TooLarge,
}

/// The byte limit includes the newline. Stop reading on overflow because the rest of that line is still pending.
pub fn read_bounded_line(
    reader: impl BufRead,
    limit: u64,
    bytes: &mut Vec<u8>,
) -> io::Result<Frame> {
    if !bounded::read(&mut Line(reader), limit, bytes)? {
        Ok(Frame::TooLarge)
    } else if bytes.is_empty() {
        Ok(Frame::End)
    } else {
        Ok(Frame::Complete)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, BufReader, Cursor, Read};

    use super::{Frame, read_bounded_bytes, read_bounded_line, read_bounded_string};

    #[test]
    fn binary_bodies_keep_non_utf8_bytes_and_reject_overflow() {
        let body = [0xff, 0x00];
        assert_eq!(
            read_bounded_bytes(&body[..], 2).unwrap(),
            Some(body.to_vec())
        );
        assert!(read_bounded_bytes(&body[..], 1).unwrap().is_none());
    }

    #[test]
    fn exact_limits_empty_bodies_and_invalid_utf8_are_distinct() {
        assert_eq!(
            read_bounded_string(&b""[..], 0).unwrap().as_deref(),
            Some("")
        );
        assert_eq!(
            read_bounded_string("é".as_bytes(), 2).unwrap().as_deref(),
            Some("é")
        );
        assert_eq!(read_bounded_string("é".as_bytes(), 1).unwrap(), None);
        assert_eq!(
            read_bounded_string(&[0xff][..], 1).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut input = Cursor::new(b"abcde");
        assert_eq!(read_bounded_string(&mut input, u64::MAX).unwrap(), None);
        assert_eq!(input.position(), 0);
        assert_eq!(read_bounded_string(&mut input, 2).unwrap(), None);
        assert_eq!(input.position(), 3);
    }

    #[test]
    fn each_frame_reuses_the_buffer_without_consuming_the_next_message() {
        let mut input = BufReader::with_capacity(1, &b"ab\nc\nd"[..]);
        let mut line = vec![123];
        for expected in [b"ab\n".as_slice(), b"c\n", b"d"] {
            assert!(matches!(
                read_bounded_line(&mut input, 3, &mut line).unwrap(),
                Frame::Complete
            ));
            assert_eq!(line, expected);
        }
        assert!(matches!(
            read_bounded_line(input, 3, &mut line).unwrap(),
            Frame::End
        ));
        assert!(line.is_empty());
    }

    #[test]
    fn overlong_or_interrupted_lines_never_publish_partial_input() {
        let mut input = Cursor::new(b"abcde\n");
        let mut line = vec![1, 2];
        assert!(matches!(
            read_bounded_line(&mut input, 3, &mut line).unwrap(),
            Frame::TooLarge
        ));
        assert_eq!(input.position(), 4);
        assert!(line.is_empty());

        struct Broken;
        impl Read for Broken {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        let input = BufReader::new(b"part".chain(Broken));
        assert!(
            matches!(read_bounded_line(input, 6, &mut line), Err(e) if e.kind() == io::ErrorKind::BrokenPipe)
        );
        assert!(line.is_empty());
    }
}
