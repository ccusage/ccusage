use std::io::{self, Read};

use memchr::memchr;

mod cursor;
use cursor::{Cursor, Step};

pub struct LineReader<R> {
    reader: R,
    buffer: Vec<u8>,
    cursor: Cursor,
    eof: bool,
}

impl<R: Read> LineReader<R> {
    pub fn with_buffer(mut buffer: Vec<u8>, reader: R) -> Self {
        if buffer.is_empty() {
            buffer.push(0);
        }
        Self {
            reader,
            buffer,
            cursor: Cursor::default(),
            eof: false,
        }
    }

    pub fn into_buffer(self) -> Vec<u8> {
        self.buffer
    }

    /// Includes the trailing newline unless the final line is unterminated.
    /// After a read error, [`Self::rest`] holds the bytes after the last returned line.
    pub fn next_line(&mut self) -> io::Result<Option<&[u8]>> {
        loop {
            let newline = memchr(b'\n', &self.buffer[self.cursor.scanned..self.cursor.end]);
            match self.cursor.scan(newline, self.eof) {
                Step::Line(start, end) => return Ok(Some(&self.buffer[start..end])),
                Step::Done => return Ok(None),
                Step::Fill => self.fill()?,
            }
        }
    }

    /// Bytes received after the last line [`Self::next_line`] returned.
    pub fn rest(&self) -> &[u8] {
        &self.buffer[self.cursor.start..self.cursor.end]
    }

    fn fill(&mut self) -> io::Result<()> {
        if self.cursor.start > 0 {
            self.buffer
                .copy_within(self.cursor.start..self.cursor.end, 0);
            self.cursor.compact();
        }
        if self.cursor.end == self.buffer.len() {
            let size = self.buffer.len();
            let next = size.checked_mul(2).ok_or(io::ErrorKind::OutOfMemory)?;
            self.buffer
                .try_reserve_exact(size)
                .map_err(|_| io::ErrorKind::OutOfMemory)?;
            self.buffer.resize(next, 0);
        }
        loop {
            match self.reader.read(&mut self.buffer[self.cursor.end..]) {
                Ok(0) => {
                    self.eof = true;
                    return Ok(());
                }
                Ok(read) => {
                    if !self.cursor.append(read, self.buffer.len()) {
                        return Err(io::ErrorKind::InvalidData.into());
                    }
                    return Ok(());
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
    }
}

#[cfg(test)]
mod tests;
