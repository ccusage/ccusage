use std::io::{self, Cursor, Read};

use super::LineReader;

struct Chunks {
    chunks: std::collections::VecDeque<io::Result<Vec<u8>>>,
}

impl Read for Chunks {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(chunk) = self.chunks.pop_front() else {
            return Ok(0);
        };
        let chunk = chunk?;
        let count = chunk.len().min(buffer.len());
        buffer[..count].copy_from_slice(&chunk[..count]);
        if count < chunk.len() {
            self.chunks.push_front(Ok(chunk[count..].to_vec()));
        }
        Ok(count)
    }
}

fn chunks(chunks: impl IntoIterator<Item = io::Result<Vec<u8>>>) -> Chunks {
    Chunks {
        chunks: chunks.into_iter().collect(),
    }
}

fn read_lines(content: &[u8], capacity: usize) -> Vec<Vec<u8>> {
    let mut reader = LineReader::with_buffer(vec![0; capacity], Cursor::new(content));
    let mut lines = Vec::new();
    while let Some(line) = reader.next_line().unwrap() {
        lines.push(line.to_vec());
    }
    lines
}

#[test]
fn line_reader_splits_lines_across_buffer_boundaries() {
    let content = b"one\n\ntwo lines longer than the buffer\nthree";
    for capacity in [1, 2, 3, 7, 64] {
        let lines = read_lines(content, capacity);
        assert_eq!(
            lines,
            [
                b"one\n".as_slice(),
                b"\n",
                b"two lines longer than the buffer\n",
                b"three"
            ],
        );
        assert_eq!(lines.concat(), content);
    }
    assert!(read_lines(b"", 4).is_empty());
    assert_eq!(read_lines(b"one\n", 4), [b"one\n".to_vec()]);
}

struct Failing;

impl Read for Failing {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("read failed"))
    }
}

#[test]
fn line_reader_keeps_the_partial_line_before_a_read_error() {
    let mut reader =
        LineReader::with_buffer(vec![0; 4], Cursor::new(b"complete\npartial").chain(Failing));
    assert_eq!(reader.next_line().unwrap(), Some(b"complete\n".as_slice()));
    assert!(reader.next_line().is_err());
    assert_eq!(reader.rest(), b"partial");
}

#[test]
fn line_reader_handles_short_reads_and_interrupted_reads_without_losing_bytes() {
    let reader = chunks([
        Err(io::ErrorKind::Interrupted.into()),
        Ok(b"a".to_vec()),
        Ok(b"bc\n".to_vec()),
        Ok(b"tail".to_vec()),
    ]);
    let mut reader = LineReader::with_buffer(vec![0; 2], reader);
    assert_eq!(reader.next_line().unwrap(), Some(b"abc\n".as_slice()));
    assert_eq!(reader.next_line().unwrap(), Some(b"tail".as_slice()));
    assert_eq!(reader.next_line().unwrap(), None);
}

#[test]
fn line_reader_preserves_complete_lines_before_a_later_failure() {
    let reader = chunks([
        Ok(b"first\nsecond".to_vec()),
        Err(io::Error::other("injected failure")),
    ]);
    let mut reader = LineReader::with_buffer(vec![0; 32], reader);
    assert_eq!(reader.next_line().unwrap(), Some(b"first\n".as_slice()));
    assert!(reader.next_line().is_err());
    assert_eq!(reader.rest(), b"second");
}

#[test]
fn a_reader_cannot_report_more_bytes_than_the_buffer_holds() {
    struct Invalid;
    impl Read for Invalid {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            Ok(buf.len() + 1)
        }
    }
    let mut reader = LineReader::with_buffer(vec![0; 8], Cursor::new(b"ok\npart").chain(Invalid));
    assert_eq!(reader.next_line().unwrap(), Some(b"ok\n".as_slice()));
    assert_eq!(
        reader.next_line().unwrap_err().kind(),
        io::ErrorKind::InvalidData
    );
    assert_eq!(reader.rest(), b"part");
}

#[test]
fn a_failed_fill_can_resume_across_compaction() {
    let reader = chunks([
        Ok(b"x\npar".to_vec()),
        Err(io::Error::other("temporary failure")),
        Ok(b"t\nnext".to_vec()),
    ]);
    let mut reader = LineReader::with_buffer(vec![0; 5], reader);
    assert_eq!(reader.next_line().unwrap(), Some(b"x\n".as_slice()));
    assert!(reader.next_line().is_err());
    assert_eq!(reader.rest(), b"par");
    assert_eq!(reader.next_line().unwrap(), Some(b"part\n".as_slice()));
    assert_eq!(reader.next_line().unwrap(), Some(b"next".as_slice()));
    assert_eq!(reader.next_line().unwrap(), None);
    assert_eq!(reader.next_line().unwrap(), None);
}
