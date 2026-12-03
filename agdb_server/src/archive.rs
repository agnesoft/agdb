//! The file format of the snapshots: a magic, then little endian u64 numbers, length prefixed
//! bytes and length prefixed file contents streamed in chunks, so a file of any size is never
//! held in memory. A truncated or foreign file fails to read as a storage error.

use crate::server_error::ServerResult;
use crate::server_error::storage_error;
use std::io::Read;
use std::io::Write;

const MAGIC: &[u8; 8] = b"agdbsnp1";
const CHUNK: usize = 1 << 20;
// WHY: a corrupt length must fail instead of allocating it, the in-memory fields are records and names.
const MAX_BYTES: u64 = 1 << 30;

pub(crate) struct Writer<W: Write> {
    out: W,
}

pub(crate) struct Reader<R: Read> {
    input: R,
}

impl<W: Write> Writer<W> {
    pub(crate) fn new(mut out: W) -> ServerResult<Self> {
        out.write_all(MAGIC)?;
        Ok(Self { out })
    }

    pub(crate) fn u64(&mut self, value: u64) -> ServerResult {
        self.out.write_all(&value.to_le_bytes())?;
        Ok(())
    }

    pub(crate) fn bytes(&mut self, bytes: &[u8]) -> ServerResult {
        self.u64(bytes.len() as u64)?;
        self.out.write_all(bytes)?;
        Ok(())
    }

    pub(crate) fn stream(&mut self, input: &mut impl Read, len: u64) -> ServerResult {
        self.u64(len)?;
        let copied = std::io::copy(&mut input.take(len), &mut self.out)?;

        if copied != len {
            return Err(storage_error(&format!(
                "file shrank while copied: {copied} of {len} bytes"
            )));
        }

        Ok(())
    }

    pub(crate) fn finish(mut self) -> ServerResult<W> {
        self.out.flush()?;
        Ok(self.out)
    }
}

impl<R: Read> Reader<R> {
    pub(crate) fn new(mut input: R) -> ServerResult<Self> {
        let mut magic = [0; 8];
        input
            .read_exact(&mut magic)
            .map_err(|_| storage_error("snapshot too short"))?;

        if &magic != MAGIC {
            return Err(storage_error("not a snapshot"));
        }

        Ok(Self { input })
    }

    pub(crate) fn u64(&mut self) -> ServerResult<u64> {
        let mut bytes = [0; 8];
        self.input
            .read_exact(&mut bytes)
            .map_err(|_| storage_error("snapshot truncated"))?;
        Ok(u64::from_le_bytes(bytes))
    }

    pub(crate) fn bytes(&mut self) -> ServerResult<Vec<u8>> {
        let len = self.u64()?;

        if len > MAX_BYTES {
            return Err(storage_error(&format!("snapshot field too long: {len}")));
        }

        let mut bytes = vec![0; len as usize];
        self.input
            .read_exact(&mut bytes)
            .map_err(|_| storage_error("snapshot truncated"))?;
        Ok(bytes)
    }

    pub(crate) fn stream(&mut self, out: &mut impl Write) -> ServerResult {
        let mut len = self.u64()?;
        let mut buffer = vec![0; CHUNK.min(len as usize)];

        while len != 0 {
            let chunk = &mut buffer[..CHUNK.min(len as usize)];
            self.input
                .read_exact(chunk)
                .map_err(|_| storage_error("snapshot truncated"))?;
            out.write_all(chunk)?;
            len -= chunk.len() as u64;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(write: impl FnOnce(&mut Writer<Vec<u8>>) -> ServerResult) -> Vec<u8> {
        let mut writer = Writer::new(vec![]).unwrap();
        write(&mut writer).unwrap();
        writer.finish().unwrap()
    }

    mod writer {
        use super::*;

        #[test]
        fn writer_fields_should_be_read_back_in_order() {
            // GIVEN
            let data = written(|w| {
                w.u64(7)?;
                w.bytes(b"name")?;
                w.stream(&mut &b"content"[..], 7)
            });

            // WHEN
            let mut reader = Reader::new(&data[..]).unwrap();
            let mut content = vec![];
            let fields = (
                reader.u64().unwrap(),
                reader.bytes().unwrap(),
                reader.stream(&mut content),
            );

            // THEN
            assert_eq!(fields.0, 7);
            assert_eq!(fields.1, b"name");
            assert!(fields.2.is_ok());
            assert_eq!(content, b"content");
        }

        #[test]
        fn writer_stream_of_a_shrunk_file_should_fail() {
            // GIVEN
            let mut writer = Writer::new(vec![]).unwrap();

            // WHEN
            let error = writer.stream(&mut &b"abc"[..], 5).unwrap_err();

            // THEN
            assert_eq!(
                error.description,
                "storage error: file shrank while copied: 3 of 5 bytes"
            );
        }
    }

    mod reader {
        use super::*;

        #[test]
        fn reader_of_a_foreign_or_short_file_should_fail() {
            // GIVEN
            let foreign = b"something else".to_vec();

            // WHEN
            let errors = [
                Reader::new(&foreign[..]).err().unwrap().description,
                Reader::new(&b"ag"[..]).err().unwrap().description,
            ];

            // THEN
            assert_eq!(
                errors,
                [
                    "storage error: not a snapshot",
                    "storage error: snapshot too short"
                ]
            );
        }

        #[test]
        fn reader_of_a_truncated_file_should_fail_at_every_field() {
            // GIVEN
            let field = [MAGIC.to_vec(), 4_u64.to_le_bytes().to_vec(), b"na".to_vec()].concat();

            // WHEN
            let errors = [
                Reader::new(&field[..12]).unwrap().u64().unwrap_err(),
                Reader::new(&field[..]).unwrap().bytes().unwrap_err(),
                Reader::new(&field[..])
                    .unwrap()
                    .stream(&mut vec![])
                    .unwrap_err(),
            ];

            // THEN
            assert!(
                errors
                    .iter()
                    .all(|e| e.description == "storage error: snapshot truncated")
            );
        }

        #[test]
        fn reader_of_a_too_long_field_should_fail() {
            // GIVEN
            let data = written(|w| w.u64(MAX_BYTES + 1));

            // WHEN
            let error = Reader::new(&data[..]).unwrap().bytes().unwrap_err();

            // THEN
            assert_eq!(
                error.description,
                format!("storage error: snapshot field too long: {}", MAX_BYTES + 1)
            );
        }
    }
}
