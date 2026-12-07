//! Snapshots in transfer: the staging areas that hold them as files.
//!
//! A snapshot, of the whole state machine or of one resource, is one file the state machine writes
//! and installs itself, so it never has to fit in memory. The leader creates a staged file under an
//! id, the machine writes the snapshot into it and the follower fetches it as one stream of frames
//! that `serve` reads from the staging, each a length and a packed `Chunk` of the file. Every chunk
//! carries a checksum, so a corrupted chunk is refused before it is stored. The follower splits the
//! stream back into chunks with `Frames`, stores them in its own staging under the same id and
//! hands the complete file to the machine, which may move it away. A transfer resumes from the size
//! the receiver has stored: a chunk at another offset is refused and a chunk at offset 0 starts
//! over. The leader picks ids unique across leaders, so the chunks of different snapshots never
//! mix.
//!
//! `FsStaging` keeps the snapshots in the files `<id>.snapshot` of a directory through the
//! agplatform file system. The transfers do not survive a restart, so it removes those files when it
//! is opened, and only those, so a misconfigured directory loses nothing else. It does not sync the
//! chunks: the machine makes an installed snapshot durable.

use crate::cluster::message::Chunk;
use crate::cluster::message::pack;
use crate::cluster::message::unpack;
use agplatform::FileType;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::Platform;
use agplatform::ReadFile;
use agplatform::WriteFile;
use crc::CRC_32_ISCSI;
use crc::Crc;
use futures::Stream;
use std::path::PathBuf;
use std::sync::Arc;

const FRAME_HEADER: usize = 8;
const CRC32: Crc<u32, crc::Table<16>> = Crc::<u32, crc::Table<16>>::new(&CRC_32_ISCSI);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotError(pub String);

impl From<agplatform::Error> for SnapshotError {
    fn from(error: agplatform::Error) -> Self {
        Self(error.to_string())
    }
}

pub fn checksum(data: &[u8]) -> u64 {
    u64::from(CRC32.checksum(data))
}

pub fn frame(chunk: &Chunk) -> Vec<u8> {
    let body = pack(chunk);
    let mut frame = Vec::with_capacity(FRAME_HEADER + body.len());
    frame.extend((body.len() as u64).to_le_bytes());
    frame.extend(body);
    frame
}

/// The chunks of a stream of frames arriving in pieces, each frame at most `max` bytes.
pub struct Frames {
    buffer: Vec<u8>,
    max: u64,
}

impl Frames {
    pub fn new(max: u64) -> Self {
        Self {
            buffer: vec![],
            max,
        }
    }

    pub fn push(&mut self, data: &[u8]) {
        self.buffer.extend_from_slice(data);
    }

    pub fn next(&mut self) -> Result<Option<Chunk>, SnapshotError> {
        let Some(header) = self.buffer.first_chunk::<FRAME_HEADER>() else {
            return Ok(None);
        };
        let len = u64::from_le_bytes(*header);

        if len > self.max {
            return Err(SnapshotError(format!(
                "frame of {len} bytes exceeds {}",
                self.max
            )));
        }

        let end = FRAME_HEADER + len as usize;

        if self.buffer.len() < end {
            return Ok(None);
        }

        let chunk =
            unpack(&self.buffer[FRAME_HEADER..end], self.max).map_err(|e| SnapshotError(e.0))?;
        self.buffer.drain(..end);
        Ok(Some(chunk))
    }
}

/// The frames of the staged `id` from `offset` to its end, `len` bytes of it each, read on blocking
/// threads one at a time as the stream is polled. A failed read ends the stream with its error.
pub async fn serve<S: Staging + ?Sized>(
    staging: Arc<S>,
    id: u64,
    offset: u64,
    len: u64,
) -> Result<impl Stream<Item = Result<Vec<u8>, SnapshotError>> + Send + 'static, SnapshotError> {
    let sized = staging.clone();
    let size = blocking(move || sized.size(id)).await?;

    if offset > size {
        return Err(SnapshotError(format!(
            "offset {offset} is past the {size} bytes of snapshot {id}"
        )));
    }

    Ok(futures::stream::unfold(offset, move |offset| {
        let staging = staging.clone();

        async move {
            if offset >= size {
                return None;
            }

            let read = blocking(move || {
                let data = staging.read(id, offset, len)?;
                let next = offset + data.len() as u64;
                let chunk = Chunk {
                    offset,
                    crc: checksum(&data),
                    data,
                };
                Ok((!chunk.data.is_empty()).then(|| (frame(&chunk), next)))
            })
            .await;

            match read {
                Ok(Some((frame, next))) => Some((Ok(frame), next)),
                Ok(None) => Some((Err(SnapshotError(format!("snapshot {id} shrank"))), size)),
                Err(error) => Some((Err(error), size)),
            }
        }
    }))
}

async fn blocking<V: Send + 'static>(
    read: impl FnOnce() -> Result<V, SnapshotError> + Send + 'static,
) -> Result<V, SnapshotError> {
    tokio::task::spawn_blocking(read)
        .await
        .unwrap_or_else(|e| Err(SnapshotError(e.to_string())))
}

pub trait Staging: Send + Sync + 'static {
    fn create(&self, id: u64) -> Result<PathBuf, SnapshotError>;

    fn size(&self, id: u64) -> Result<u64, SnapshotError>;

    fn read(&self, id: u64, offset: u64, len: u64) -> Result<Vec<u8>, SnapshotError>;

    fn receive(&self, id: u64, offset: u64, data: &[u8]) -> Result<bool, SnapshotError>;

    fn open(&self, id: u64) -> Result<PathBuf, SnapshotError>;

    fn remove(&self, id: u64) -> Result<(), SnapshotError>;
}

fn missing(id: u64) -> SnapshotError {
    SnapshotError(format!("snapshot {id} not found"))
}

pub struct FsStaging<P: Platform> {
    platform: P,
    dir: PathBuf,
}

impl<P: Platform> FsStaging<P> {
    pub fn new(platform: P, dir: impl Into<PathBuf>) -> Result<Self, SnapshotError> {
        let dir = dir.into();
        let fs = platform.fs();
        fs.create_dir_all(&dir)?;

        for entry in fs.read_dir(&dir)?.flatten() {
            if entry.file_type() == FileType::File
                && entry.path().extension().is_some_and(|e| e == "snapshot")
            {
                fs.remove_file(entry.path())?;
            }
        }

        Ok(Self { platform, dir })
    }

    fn path(&self, id: u64) -> PathBuf {
        self.dir.join(format!("{id}.snapshot"))
    }

    fn stored(&self, id: u64) -> Result<Option<u64>, SnapshotError> {
        let path = self.path(id);

        if !self.platform.fs().exists(&path)? {
            return Ok(None);
        }

        Ok(Some(self.platform.fs().metadata(&path)?.len))
    }
}

impl<P: Platform + 'static> Staging for FsStaging<P> {
    fn create(&self, id: u64) -> Result<PathBuf, SnapshotError> {
        self.remove(id)?;
        Ok(self.path(id))
    }

    fn size(&self, id: u64) -> Result<u64, SnapshotError> {
        self.stored(id)?.ok_or_else(|| missing(id))
    }

    fn read(&self, id: u64, offset: u64, len: u64) -> Result<Vec<u8>, SnapshotError> {
        let size = self.size(id)?;
        let len = len.min(size.saturating_sub(offset));
        let mut buf = vec![0; len as usize];

        if len > 0 {
            let file = self.platform.fs().open_read(self.path(id))?;
            file.read_exact_at(&mut buf, offset)?;
        }

        Ok(buf)
    }

    fn receive(&self, id: u64, offset: u64, data: &[u8]) -> Result<bool, SnapshotError> {
        let fs = self.platform.fs();

        if offset == 0 {
            fs.write(self.path(id), data)?;
            return Ok(true);
        }

        if self.stored(id)? != Some(offset) {
            return Ok(false);
        }

        let file = fs.open_write_options(self.path(id), OpenWriteOptions::new())?;
        file.write_all_at(data, offset)?;
        Ok(true)
    }

    fn open(&self, id: u64) -> Result<PathBuf, SnapshotError> {
        self.size(id)?;
        Ok(self.path(id))
    }

    fn remove(&self, id: u64) -> Result<(), SnapshotError> {
        if self.stored(id)?.is_some() {
            self.platform.fs().remove_file(self.path(id))?;
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use std::sync::Arc;

    const FAIL: Option<std::io::ErrorKind> = Some(std::io::ErrorKind::Other);

    fn fs_staging() -> (Arc<TestPlatform>, FsStaging<Arc<TestPlatform>>) {
        let platform = Arc::new(TestPlatform::default());
        let staging = FsStaging::new(platform.clone(), "/staging").unwrap();
        (platform, staging)
    }

    fn staged(id: u64, data: &[u8]) -> (Arc<TestPlatform>, FsStaging<Arc<TestPlatform>>) {
        let (platform, staging) = fs_staging();
        let path = staging.create(id).unwrap();
        platform.fs().write(path, data).unwrap();
        (platform, staging)
    }

    fn failing<const N: usize>(
        op: FsOp,
        results: [Option<std::io::ErrorKind>; N],
    ) -> FsStaging<Arc<TestPlatform>> {
        let (platform, staging) = staged(1, b"abcdef");
        platform.fs().set_io_errors(op, "", results);
        staging
    }

    mod blocking {
        use super::*;

        #[tokio::test]
        async fn blocking_after_a_worker_panic_should_report_a_snapshot_error() {
            let error = blocking::<()>(|| panic!("snapshot worker panicked"))
                .await
                .unwrap_err();
            assert!(error.0.contains("snapshot worker panicked"), "{error:?}");
        }
    }

    mod checksum {
        use super::*;

        #[test]
        fn checksum_of_a_flipped_bit_should_differ() {
            // GIVEN
            let data = b"state of the machine".to_vec();
            let mut flipped = data.clone();
            flipped[3] ^= 1;

            // WHEN
            let checksums = (checksum(&data), checksum(&flipped));

            // THEN
            assert_ne!(checksums.0, checksums.1);
            assert_eq!(checksums.0, checksum(&data));
        }
    }

    mod fs_staging {
        use super::*;

        mod new {
            use super::*;

            #[test]
            fn new_should_remove_the_snapshots_left_over() {
                // GIVEN
                let (platform, _) = staged(1, b"abc");

                // WHEN
                let staging = FsStaging::new(platform.clone(), "/staging").unwrap();

                // THEN
                assert!(staging.size(1).is_err());
                assert!(platform.fs().exists("/staging").unwrap());
            }

            #[test]
            fn new_should_keep_everything_else_in_the_directory() {
                // GIVEN
                let (platform, _) = staged(1, b"abc");
                let fs = platform.fs();
                fs.write("/staging/data.db", b"db").unwrap();
                fs.create_dir_all("/staging/dir.snapshot").unwrap();

                // WHEN
                FsStaging::new(platform.clone(), "/staging").unwrap();

                // THEN
                assert!(!fs.exists("/staging/1.snapshot").unwrap());
                assert_eq!(fs.read("/staging/data.db").unwrap(), b"db");
                assert!(fs.exists("/staging/dir.snapshot").unwrap());
            }

            #[test]
            fn new_of_a_failing_directory_should_fail() {
                // GIVEN
                let cases = [FsOp::ReadDir, FsOp::Remove, FsOp::CreateDir].map(|op| {
                    let (platform, _) = staged(1, b"abc");
                    platform.fs().set_io_errors(op, "", [FAIL]);
                    platform
                });

                // WHEN
                let results: Vec<_> = cases
                    .into_iter()
                    .map(|platform| FsStaging::new(platform, "/staging").err())
                    .collect();

                // THEN
                assert!(results.iter().all(Option::is_some), "{results:?}");
            }
        }

        mod staging {
            use super::*;

            mod create {
                use super::*;

                #[test]
                fn create_should_give_an_empty_file_to_write_the_snapshot_to() {
                    // GIVEN
                    let (platform, staging) = staged(1, b"abcdef");

                    // WHEN
                    let path = staging.create(1).unwrap();

                    // THEN
                    assert!(staging.size(1).is_err());
                    platform.fs().write(&path, b"xy").unwrap();
                    assert_eq!(staging.size(1).unwrap(), 2);
                    assert_eq!(staging.open(1).unwrap(), path);
                }

                #[test]
                fn create_of_a_failing_file_system_should_fail() {
                    // GIVEN
                    let staging = failing(FsOp::Remove, [FAIL]);

                    // WHEN
                    let result = staging.create(1);

                    // THEN
                    assert!(result.is_err());
                }
            }

            mod size {
                use super::*;

                #[test]
                fn size_of_a_missing_snapshot_should_fail() {
                    // GIVEN
                    let (_, staging) = fs_staging();

                    // WHEN
                    let result = staging.size(1);

                    // THEN
                    assert_eq!(
                        result,
                        Err(SnapshotError("snapshot 1 not found".to_string()))
                    );
                }
            }

            mod read {
                use super::*;

                #[test]
                fn read_should_return_the_chunk_within_the_snapshot() {
                    // GIVEN
                    let (_, staging) = staged(1, b"abcdef");

                    // WHEN
                    let chunks = [(2, 3), (4, 10), (9, 3)].map(|(o, l)| staging.read(1, o, l));

                    // THEN
                    assert_eq!(chunks[0].as_deref(), Ok(&b"cde"[..]));
                    assert_eq!(chunks[1].as_deref(), Ok(&b"ef"[..]));
                    assert_eq!(chunks[2].as_deref(), Ok(&b""[..]));
                    assert!(staging.read(2, 0, 3).is_err());
                }

                #[test]
                fn read_of_a_failing_file_system_should_fail() {
                    // GIVEN
                    let cases = [
                        failing(FsOp::Metadata, [FAIL]),
                        failing(FsOp::Metadata, [None, FAIL]),
                        failing(FsOp::Open, [FAIL]),
                        failing(FsOp::Read, [FAIL]),
                    ];

                    // WHEN
                    let results: Vec<_> = cases.iter().map(|s| s.read(1, 0, 3)).collect();

                    // THEN
                    assert!(results.iter().all(Result::is_err), "{results:?}");
                }
            }

            mod receive {
                use super::*;

                #[test]
                fn receive_should_store_the_chunks_in_order() {
                    // GIVEN
                    let (platform, staging) = fs_staging();

                    // WHEN
                    let stored = [
                        staging.receive(2, 0, b"ab"),
                        staging.receive(2, 3, b"x"),
                        staging.receive(2, 2, b"cd"),
                        staging.receive(3, 2, b"cd"),
                    ];

                    // THEN
                    assert_eq!(stored, [Ok(true), Ok(false), Ok(true), Ok(false)]);
                    let path = staging.open(2).unwrap();
                    assert_eq!(platform.fs().read(path).unwrap(), b"abcd");
                }

                #[test]
                fn receive_at_offset_zero_should_start_over() {
                    // GIVEN
                    let (platform, staging) = staged(2, b"abcd");

                    // WHEN
                    let stored = staging.receive(2, 0, b"z");

                    // THEN
                    assert_eq!(stored, Ok(true));
                    assert_eq!(platform.fs().read(staging.open(2).unwrap()).unwrap(), b"z");
                }

                #[test]
                fn receive_of_a_failing_file_system_should_fail() {
                    // GIVEN
                    let restart = failing(FsOp::Write, [FAIL]);
                    let resumes = [
                        failing(FsOp::Metadata, [FAIL]),
                        failing(FsOp::Open, [FAIL]),
                        failing(FsOp::Write, [FAIL]),
                    ];

                    // WHEN
                    let restarted = restart.receive(1, 0, b"ab");
                    let resumed: Vec<_> = resumes.iter().map(|s| s.receive(1, 6, b"gh")).collect();

                    // THEN
                    assert!(restarted.is_err());
                    assert!(resumed.iter().all(Result::is_err), "{resumed:?}");
                }
            }

            mod open {
                use super::*;

                #[test]
                fn open_of_a_missing_snapshot_should_fail() {
                    // GIVEN
                    let (_, staging) = fs_staging();

                    // WHEN
                    let result = staging.open(1);

                    // THEN
                    assert!(result.is_err());
                }
            }

            mod remove {
                use super::*;

                #[test]
                fn remove_should_remove_the_snapshot_once() {
                    // GIVEN
                    let (_, staging) = staged(1, b"abc");

                    // WHEN
                    let removed = [staging.remove(1), staging.remove(1)];

                    // THEN
                    assert_eq!(removed, [Ok(()), Ok(())]);
                    assert!(staging.size(1).is_err());
                }

                #[test]
                fn remove_of_a_failing_file_system_should_fail() {
                    // GIVEN
                    let cases = [
                        failing(FsOp::Metadata, [FAIL]),
                        failing(FsOp::Remove, [FAIL]),
                    ];

                    // WHEN
                    let results: Vec<_> = cases.iter().map(|s| s.remove(1)).collect();

                    // THEN
                    assert!(results.iter().all(Result::is_err), "{results:?}");
                }
            }
        }
    }

    mod frames {
        use super::*;

        fn chunk(offset: u64, data: &[u8]) -> Chunk {
            Chunk {
                offset,
                data: data.to_vec(),
                crc: checksum(data),
            }
        }

        #[test]
        fn frames_of_a_frame_arriving_in_pieces_should_decode_it_once_complete() {
            // GIVEN
            let bytes = frame(&chunk(3, b"abc"));
            let mut frames = Frames::new(1024);
            let mut decoded = vec![];

            // WHEN
            for byte in &bytes {
                frames.push(std::slice::from_ref(byte));
                decoded.push(frames.next().unwrap());
            }

            // THEN
            let (last, pending) = decoded.split_last().unwrap();
            assert!(pending.iter().all(Option::is_none));
            assert_eq!(last, &Some(chunk(3, b"abc")));
        }

        #[test]
        fn frames_of_frames_arriving_together_should_decode_them_in_order() {
            // GIVEN
            let mut frames = Frames::new(1024);
            frames.push(&[frame(&chunk(0, b"ab")), frame(&chunk(2, b"cd"))].concat());

            // WHEN
            let decoded = [frames.next(), frames.next(), frames.next()];

            // THEN
            assert_eq!(
                decoded,
                [
                    Ok(Some(chunk(0, b"ab"))),
                    Ok(Some(chunk(2, b"cd"))),
                    Ok(None)
                ]
            );
        }

        #[test]
        fn frames_of_a_frame_past_the_bound_should_fail() {
            // GIVEN
            let bytes = frame(&chunk(0, &[1; 100]));
            let mut frames = Frames::new(50);

            // WHEN
            frames.push(&bytes[..FRAME_HEADER]);

            // THEN
            assert!(frames.next().is_err());
        }

        #[test]
        fn frames_of_a_corrupt_frame_should_fail() {
            // GIVEN
            let mut frames = Frames::new(1024);
            frames.push(&4_u64.to_le_bytes());
            frames.push(&[0xff; 4]);

            // WHEN
            let decoded = frames.next();

            // THEN
            assert!(decoded.is_err());
        }
    }

    mod serve {
        use super::*;
        use futures::StreamExt;

        async fn chunks(
            staging: FsStaging<Arc<TestPlatform>>,
            offset: u64,
        ) -> Result<Vec<Result<Chunk, SnapshotError>>, SnapshotError> {
            let frames = serve(Arc::new(staging), 1, offset, 2).await?;
            let frames: Vec<_> = frames.collect().await;
            Ok(frames
                .into_iter()
                .map(|frame| {
                    let mut frames = Frames::new(1024);
                    frames.push(&frame?);
                    Ok(frames.next().unwrap().unwrap())
                })
                .collect())
        }

        fn chunk(offset: u64, data: &[u8]) -> Result<Chunk, SnapshotError> {
            Ok(Chunk {
                offset,
                data: data.to_vec(),
                crc: checksum(data),
            })
        }

        #[tokio::test]
        async fn serve_should_stream_the_chunks_from_the_offset_to_the_end() {
            // GIVEN
            let (_, staging) = staged(1, b"abcdef");

            // WHEN
            let chunks = chunks(staging, 1).await.unwrap();

            // THEN
            assert_eq!(
                chunks,
                vec![chunk(1, b"bc"), chunk(3, b"de"), chunk(5, b"f")]
            );
        }

        #[tokio::test]
        async fn serve_from_the_end_should_stream_nothing() {
            // GIVEN
            let (_, staging) = staged(1, b"abcdef");

            // WHEN
            let chunks = chunks(staging, 6).await.unwrap();

            // THEN
            assert!(chunks.is_empty());
        }

        #[tokio::test]
        async fn serve_past_the_end_should_fail() {
            // GIVEN
            let (_, staging) = staged(1, b"abcdef");

            // WHEN
            let chunks = chunks(staging, 7).await;

            // THEN
            assert_eq!(
                chunks,
                Err(SnapshotError(
                    "offset 7 is past the 6 bytes of snapshot 1".to_string()
                ))
            );
        }

        #[tokio::test]
        async fn serve_of_a_missing_snapshot_should_fail() {
            // GIVEN
            let (_, staging) = fs_staging();

            // WHEN
            let chunks = chunks(staging, 0).await;

            // THEN
            assert!(chunks.is_err());
        }

        #[tokio::test]
        async fn serve_of_a_failed_read_should_end_with_its_error() {
            // GIVEN
            let staging = failing(FsOp::Read, [None, FAIL]);

            // WHEN
            let chunks = chunks(staging, 0).await.unwrap();

            // THEN
            assert_eq!(chunks.len(), 2);
            assert_eq!(chunks[0], chunk(0, b"ab"));
            assert!(chunks[1].is_err());
        }

        #[tokio::test]
        async fn serve_of_a_shrunk_snapshot_should_end_with_an_error() {
            // GIVEN
            let (platform, staging) = staged(1, b"abcdef");
            let staging = Arc::new(staging);
            let frames = serve(staging.clone(), 1, 0, 2).await.unwrap();
            platform.fs().write(staging.path(1), b"ab").unwrap();

            // WHEN
            let frames: Vec<_> = frames.collect().await;

            // THEN
            assert_eq!(frames.len(), 2);
            assert_eq!(
                frames[1],
                Err(SnapshotError("snapshot 1 shrank".to_string()))
            );
        }
    }
}
