//! Database audit log stored as one JSON-lines file per UTC day (`YYYY-MM-DD.log`)
//! so that appending never rewrites the log and trimming only removes whole files.

use crate::server_error::ServerError;
use crate::server_error::ServerResult;
use crate::utilities::civil_from_unix_days;
use crate::utilities::finish_swap_entries;
use crate::utilities::is_not_found;
use crate::utilities::move_entry;
use crate::utilities::remove_any;
use crate::utilities::rename_durable;
use crate::utilities::swap_entries;
use crate::utilities::sync_parents;
use agdb_api::QueryAudit;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::ReadFile;
use agplatform::WriteFile;
use serde::Deserializer as _;
use serde::de::SeqAccess;
use serde::de::Visitor;
use std::collections::HashSet;
use std::io::BufReader;
use std::io::BufWriter;
use std::io::Read;
use std::io::Seek;
use std::io::SeekFrom;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;

const DAY_SECS: u64 = 86_400;
const DAY_FILE_LEN: usize = "YYYY-MM-DD.log".len();
const MIGRATION_DIR: &str = ".migrating";
const LEGACY_FILE: &str = "legacy.log";
const CORRUPT_FILE: &str = "legacy.corrupt";

struct DayWriter<'a, F: Fs> {
    fs: &'a F,
    dir: &'a Path,
    day: u64,
    file: Option<BufWriter<F::WriteHandle>>,
}

impl<'a, F: Fs> DayWriter<'a, F> {
    fn new(fs: &'a F, dir: &'a Path) -> Self {
        Self {
            fs,
            dir,
            day: 0,
            file: None,
        }
    }

    fn write(&mut self, entry: &QueryAudit) -> ServerResult {
        let day = entry.timestamp / DAY_SECS;

        if self.file.is_none() || self.day != day {
            self.finish()?;
            self.file = Some(BufWriter::new(open_append(
                self.fs,
                &self.dir.join(day_file_name(day)),
            )?));
            self.day = day;
        }

        self.file
            .as_mut()
            .map(|file| -> ServerResult {
                serde_json::to_writer(&mut *file, entry)?;
                file.write_all(b"\n")?;
                Ok(())
            })
            .transpose()?;

        Ok(())
    }

    fn finish(&mut self) -> ServerResult {
        if let Some(mut file) = self.file.take() {
            file.flush()?;
        }

        Ok(())
    }
}

struct LegacyEntries<'a, 'b, F: Fs> {
    writer: &'a mut DayWriter<'b, F>,
    error: &'a mut Option<ServerError>,
}

impl<'de, F: Fs> Visitor<'de> for LegacyEntries<'_, '_, F> {
    type Value = ();

    fn expecting(&self, formatter: &mut std::fmt::Formatter) -> std::fmt::Result {
        formatter.write_str("an array of audit entries")
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        while let Some(entry) = seq.next_element::<QueryAudit>()? {
            if let Err(e) = self.writer.write(&entry) {
                let description = e.description.clone();
                *self.error = Some(e);
                return Err(serde::de::Error::custom(description));
            }
        }

        Ok(())
    }
}

pub(crate) fn append(fs: &impl Fs, dir: &Path, entries: &[QueryAudit]) -> ServerResult {
    let mut writer = DayWriter::new(fs, dir);

    for entry in entries {
        writer.write(entry)?;
    }

    writer.finish()
}

pub(crate) fn read(fs: &impl Fs, dir: &Path) -> ServerResult<Vec<QueryAudit>> {
    let mut audit = vec![];

    for (_, path) in day_files(fs, dir)? {
        let data = match fs.read(&path) {
            Ok(data) => data,
            Err(e) if is_not_found(&e) => continue,
            Err(e) => return Err(e.into()),
        };

        for line in lines(&data) {
            match serde_json::from_slice(line) {
                Ok(entry) => audit.push(entry),
                Err(e) => crate::warn!("Skipping invalid audit entry in {}: {e}", path.display()),
            }
        }
    }

    Ok(audit)
}

/// The first UTC day (days since the Unix epoch) kept when keeping
/// today and the `keep_days` days before it at `now` (Unix seconds).
pub(crate) fn first_kept_day(now: u64, keep_days: u64) -> u64 {
    (now / DAY_SECS).saturating_sub(keep_days)
}

/// Removes the day files of the days before `first_day` (days since the Unix epoch).
pub(crate) fn trim(fs: &impl Fs, dir: &Path, first_day: u64) -> ServerResult {
    let cutoff = day_file_name(first_day);

    for (name, path) in day_files(fs, dir)? {
        if name < cutoff {
            fs.remove_file(&path)?;
        }
    }

    Ok(())
}

/// Makes `dst` hold the same day files as `src`, copying only the days that
/// changed since the last sync. Other files in `dst` are kept.
pub(crate) fn sync(fs: &impl Fs, src: &Path, dst: &Path) -> ServerResult {
    let files = day_files(fs, src)?;
    let names = files
        .iter()
        .map(|(name, _)| name.as_str())
        .collect::<HashSet<_>>();

    let stale = day_files(fs, dst)?
        .into_iter()
        .filter(|(name, _)| !names.contains(name.as_str()))
        .collect::<Vec<_>>();

    if !files.is_empty() {
        fs.create_dir_all(dst)?;
    }

    // WHY: the stale days go last so that a failed copy leaves the target with more, not fewer, days.
    for (name, path) in &files {
        let source = fs.metadata(path)?;
        let target = dst.join(name);

        if !is_current(fs, &target, source.len, source.modified) {
            fs.copy(path, &target)?;
            fs.set_modified(&target, source.modified)?;
        }
    }

    for (_, path) in &stale {
        fs.remove_file(path)?;
    }

    if files.is_empty() && fs.exists(dst)? && read_entries(fs, dst)?.is_empty() {
        fs.remove_dir(dst)?;
    }

    Ok(())
}

/// Swaps the audit directories `a` and `b` through `temp`, see
/// [`swap_entries`].
pub(crate) fn swap(fs: &impl Fs, a: &Path, b: &Path, temp: &Path) -> ServerResult {
    swap_entries(fs, a, b, temp)
}

/// Completes a [`swap`] that stopped midway and left `temp` behind.
pub(crate) fn finish_swap(fs: &impl Fs, a: &Path, b: &Path, temp: &Path) -> ServerResult {
    finish_swap_entries(fs, a, b, temp)
}

pub(crate) fn rename(fs: &impl Fs, src: &Path, dst: &Path) -> ServerResult {
    remove(fs, dst)?;
    if fs.exists(src)? {
        move_entry(fs, src, dst)?;
    }

    Ok(())
}

/// Removes the audit file of the previous format, leaving a directory of the
/// same name (the audit of a database named `{db}.log`) in place.
pub(crate) fn remove_legacy(fs: &impl Fs, path: &Path) -> ServerResult {
    if is_file(fs, path) {
        fs.remove_file(path)?;
    }

    Ok(())
}

pub(crate) fn remove(fs: &impl Fs, path: &Path) -> ServerResult {
    remove_any(fs, path)
}

/// Converts the audit of the previous format (a single JSON array file) to day
/// files in `dir`, merged in time order with the days already there. The days
/// are staged in `dir` first and the legacy file is moved into the staging
/// directory once they are complete, so an interrupted conversion is either
/// redone or finished on the next call. A legacy file that cannot be fully read
/// is kept as `legacy.corrupt` in `dir` after converting the entries before the
/// error. A write error keeps the legacy file in place.
pub(crate) fn migrate(fs: &impl Fs, legacy: &Path, dir: &Path) -> ServerResult {
    let staging = dir.join(MIGRATION_DIR);
    let mut converted = [LEGACY_FILE, CORRUPT_FILE]
        .map(|name| staging.join(name))
        .into_iter()
        .find(|path| is_file(fs, path));

    // WHY: a crash may keep the old name of the moved legacy file, converting it again would duplicate its entries.
    if converted.is_some() && is_file(fs, legacy) {
        fs.remove_file(legacy)?;
    }

    if converted.is_none() {
        if is_dir(fs, &staging) {
            remove(fs, &staging)?;
        }

        if !is_file(fs, legacy) {
            return Ok(());
        }

        let name = if stage_legacy(fs, legacy, dir, &staging)? {
            LEGACY_FILE
        } else {
            CORRUPT_FILE
        };
        let target = staging.join(name);
        rename_durable(fs, legacy, &target)?;
        converted = Some(target);
    }

    for (name, path) in day_files(fs, &staging)? {
        fs.rename(&path, dir.join(name))?;
    }

    // WHY: the staging directory is removed next, the moved days must be durable by then or a crash loses them.
    fs.sync_dir(dir)?;
    fs.sync_dir(&staging)?;

    if let Some(corrupt) = converted.filter(|path| path.ends_with(CORRUPT_FILE)) {
        let mut target = dir.join(CORRUPT_FILE);
        let mut n = 0;

        while fs.exists(&target)? {
            n += 1;
            target = dir.join(format!("legacy.{n}.corrupt"));
        }

        rename_durable(fs, &corrupt, &target)?;
    }

    remove(fs, &staging)
}

/// Writes the day files of `legacy` merged with those in `dir` to `staging`.
/// Returns `false` if only the entries before an unreadable one were staged.
fn stage_legacy(fs: &impl Fs, legacy: &Path, dir: &Path, staging: &Path) -> ServerResult<bool> {
    fs.create_dir_all(staging)?;

    let mut writer = DayWriter::new(fs, staging);
    let mut error = None;
    let result = serde_json::Deserializer::from_reader(BufReader::new(fs.open_read(legacy)?))
        .deserialize_seq(LegacyEntries {
            writer: &mut writer,
            error: &mut error,
        });

    if let Some(e) = error {
        return Err(e);
    }

    writer.finish()?;

    let staged_files = day_files(fs, staging)?;

    for (name, path) in &staged_files {
        let existing = match fs.read(dir.join(name)) {
            Ok(data) => data,
            Err(e) if is_not_found(&e) => continue,
            Err(e) => return Err(e.into()),
        };
        let staged = fs.read(path)?;
        fs.write(path, merge(&staged, &existing))?;
    }

    // WHY: the legacy file is moved out of the way next, so the staged days must be durable by then or a crash loses the entries.
    for (_, path) in &staged_files {
        fs.open_write_options(path, OpenWriteOptions::new())?
            .sync_all()?;
    }

    fs.sync_dir(staging)?;
    sync_parents(fs, &[staging])?;

    if let Err(e) = result {
        crate::warn!(
            "Audit '{}' is not fully readable, converted the entries before the error and kept the file as '{CORRUPT_FILE}': {e}",
            legacy.display()
        );
        return Ok(false);
    }

    Ok(true)
}

/// Merges the lines of two day files ordered by their timestamps, `first`
/// before `second` on equal ones. A line without a readable timestamp stays
/// after the line before it.
fn merge(first: &[u8], second: &[u8]) -> Vec<u8> {
    #[derive(serde::Deserialize)]
    struct Timestamp {
        timestamp: u64,
    }

    let mut entries = vec![];

    for data in [first, second] {
        let mut timestamp = 0;

        for line in lines(data) {
            if let Ok(t) = serde_json::from_slice::<Timestamp>(line) {
                timestamp = t.timestamp;
            }

            entries.push((timestamp, line));
        }
    }

    entries.sort_by_key(|(timestamp, _)| *timestamp);
    let mut merged = Vec::with_capacity(first.len() + second.len() + 1);

    for (_, line) in entries {
        merged.extend_from_slice(line);
        merged.push(b'\n');
    }

    merged
}

fn open_append<F: Fs>(fs: &F, path: &Path) -> ServerResult<F::WriteHandle> {
    let open = || fs.open_write_options(path, OpenWriteOptions::new().create().append());

    let mut file = match open() {
        Err(e) if is_not_found(&e) => {
            path.parent()
                .map(|parent| fs.create_dir_all(parent))
                .transpose()?;

            open()?
        }
        file => file?,
    };

    if file.metadata()?.len > 0 {
        let mut last = [0_u8];
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;

        if last[0] != b'\n' {
            file.write_all(b"\n")?;
        }
    }

    Ok(file)
}

fn is_current(fs: &impl Fs, target: &Path, len: u64, modified: SystemTime) -> bool {
    fs.metadata(target)
        .is_ok_and(|t| t.len == len && t.modified == modified)
}

fn is_file(fs: &impl Fs, path: &Path) -> bool {
    fs.metadata(path).is_ok_and(|m| m.file_type.is_file())
}

fn is_dir(fs: &impl Fs, path: &Path) -> bool {
    fs.metadata(path).is_ok_and(|m| m.file_type.is_dir())
}

fn day_file_name(day: u64) -> String {
    let (year, month, day) = civil_from_unix_days(day);
    format!("{year:04}-{month:02}-{day:02}.log")
}

fn is_day_file(name: &str) -> bool {
    name.len() == DAY_FILE_LEN
        && name.ends_with(".log")
        && name.bytes().take(10).enumerate().all(|(i, b)| {
            if i == 4 || i == 7 {
                b == b'-'
            } else {
                b.is_ascii_digit()
            }
        })
}

fn day_files(fs: &impl Fs, dir: &Path) -> ServerResult<Vec<(String, PathBuf)>> {
    let mut files = read_entries(fs, dir)?
        .into_iter()
        .filter_map(|path| {
            path.file_name()
                .map(|name| name.to_string_lossy().to_string())
                .filter(|name| is_day_file(name))
                .map(|name| (name, path))
        })
        .collect::<Vec<_>>();
    files.sort();
    Ok(files)
}

fn read_entries(fs: &impl Fs, dir: &Path) -> ServerResult<Vec<PathBuf>> {
    let entries = match fs.read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if is_not_found(&e) => return Ok(vec![]),
        Err(e) => return Err(e.into()),
    };

    let mut paths = vec![];

    for entry in entries {
        paths.push(entry?.path().to_path_buf());
    }

    Ok(paths)
}

fn lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|b| *b == b'\n').filter(|line| !line.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::utilities::swap_marker;
    use agdb::QueryBuilder;
    use agplatform::Platform;
    use agplatform::TestFs;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind as Kind;

    const DAY_2020_01_01: u64 = 1_577_836_800;
    const DAY_2020_01_02: u64 = DAY_2020_01_01 + DAY_SECS;
    const DAY_2020_01_03: u64 = DAY_2020_01_02 + DAY_SECS;
    const DB: &str = "/data/db";

    fn entry(timestamp: u64) -> QueryAudit {
        QueryAudit {
            timestamp,
            username: "user".to_string(),
            query: QueryBuilder::insert().nodes().count(1).query().into(),
        }
    }

    fn timestamps(fs: &TestFs, dir: &str) -> Vec<u64> {
        read(fs, Path::new(dir))
            .unwrap()
            .iter()
            .map(|e| e.timestamp)
            .collect()
    }

    fn names(fs: &TestFs, dir: &str) -> Vec<String> {
        let mut names = read_entries(fs, Path::new(dir))
            .unwrap()
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().to_string())
            .collect::<Vec<_>>();
        names.sort();
        names
    }

    fn put(fs: &TestFs, dir: &str, entries: &[u64]) {
        let entries = entries.iter().map(|t| entry(*t)).collect::<Vec<_>>();
        append(fs, Path::new(dir), &entries).unwrap();
    }

    fn write(fs: &TestFs, path: impl AsRef<Path>, data: impl AsRef<[u8]>) {
        fs.create_dir_all(path.as_ref().parent().unwrap()).unwrap();

        fs.write(path, data).unwrap();
    }

    fn legacy_json(entries: &[u64]) -> Vec<u8> {
        let entries = entries.iter().map(|t| entry(*t)).collect::<Vec<_>>();
        serde_json::to_vec(&entries).unwrap()
    }

    fn platform() -> TestPlatform {
        test_platform()
    }

    const ALL_OPS: [FsOp; 20] = [
        FsOp::Open,
        FsOp::Read,
        FsOp::Write,
        FsOp::Flush,
        FsOp::Seek,
        FsOp::SetLen,
        FsOp::SyncAll,
        FsOp::Lock,
        FsOp::Metadata,
        FsOp::ReadDir,
        FsOp::ReadDirEntry,
        FsOp::CreateDir,
        FsOp::Remove,
        FsOp::Rename,
        FsOp::SyncDir,
        FsOp::SetTimes,
        FsOp::SyncData,
        FsOp::CreateLink,
        FsOp::SetPermissions,
        FsOp::ReadLink,
    ];

    /// Runs `$body` on a platform made by `$setup` with every file system
    /// operation failing from its n-th call on, asserts that it passes
    /// without faults and returns the number of runs that failed.
    macro_rules! sweep {
        ($setup:expr, |$p:ident| $body:expr) => {{
            let $p = $setup;
            assert!($body.is_ok());

            let mut failed = 0;
            for op in ALL_OPS {
                for before in 0..40 {
                    let $p = $setup;
                    $p.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(Kind::Other)]),
                    );
                    if $body.is_err() {
                        failed += 1;
                    }
                }
            }
            failed
        }};
    }

    fn platform_with_days() -> TestPlatform {
        let p = platform();
        put(&p.fs, "/src", &[DAY_2020_01_01, DAY_2020_01_02]);
        put(&p.fs, "/dst", &[DAY_2020_01_02 + 1, DAY_2020_01_03]);
        write(&p.fs, "/dst/2020-01-09.log", "");
        p
    }

    fn platform_with_legacy() -> TestPlatform {
        let p = platform();
        write(
            &p.fs,
            "/audit/db.log",
            legacy_json(&[DAY_2020_01_01, DAY_2020_01_02]),
        );
        put(&p.fs, "/audit/db", &[DAY_2020_01_01 + 1, DAY_2020_01_03]);
        p
    }

    fn platform_with_corrupt_legacy() -> TestPlatform {
        let p = platform();
        let mut data = legacy_json(&[DAY_2020_01_01]);
        data.truncate(data.len() - 2);
        data.extend_from_slice(b",garbage]");
        write(&p.fs, "/audit/db.log", data);
        write(&p.fs, "/audit/db/legacy.corrupt", "x");
        put(&p.fs, "/audit/db", &[DAY_2020_01_01 + 1]);
        p
    }

    fn platform_with_empty_dst() -> TestPlatform {
        let p = platform();
        p.fs.create_dir_all("/src").unwrap();
        p.fs.create_dir_all("/dst").unwrap();
        p
    }

    mod append {
        use super::*;

        #[test]
        fn append_should_write_one_file_per_day() {
            let p = platform();

            put(&p.fs, DB, &[DAY_2020_01_01, DAY_2020_01_02 - 1]);
            put(&p.fs, DB, &[DAY_2020_01_02]);

            assert_eq!(names(&p.fs, DB), ["2020-01-01.log", "2020-01-02.log"]);
            assert_eq!(
                timestamps(&p.fs, DB),
                [DAY_2020_01_01, DAY_2020_01_02 - 1, DAY_2020_01_02]
            );
        }

        #[test]
        fn append_should_write_json_lines() {
            let p = platform();

            put(&p.fs, DB, &[DAY_2020_01_01, DAY_2020_01_01 + 1]);

            let data = p.fs.read(format!("{DB}/2020-01-01.log")).unwrap();
            assert!(data.ends_with(b"\n"));
            assert_eq!(lines(&data).count(), 2);
        }

        #[test]
        fn append_nothing_should_create_nothing() {
            let p = platform();

            put(&p.fs, DB, &[]);

            assert!(!p.fs.exists(DB).unwrap());
        }

        #[test]
        fn append_after_a_partial_line_should_start_a_new_line() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            let file = format!("{DB}/2020-01-01.log");
            let mut data = p.fs.read(&file).unwrap();
            data.extend_from_slice(b"{\"timest");
            write(&p.fs, &file, data);

            put(&p.fs, DB, &[DAY_2020_01_01 + 1]);

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01, DAY_2020_01_01 + 1]);
        }

        #[test]
        fn append_to_an_empty_day_file_should_not_add_a_newline() {
            let p = platform();
            write(&p.fs, format!("{DB}/2020-01-01.log"), "");

            put(&p.fs, DB, &[DAY_2020_01_01]);

            let data = p.fs.read(format!("{DB}/2020-01-01.log")).unwrap();
            assert!(data.starts_with(b"{"));
        }

        #[test]
        fn append_open_failure_should_fail() {
            let p = platform();
            p.fs.set_io_error(FsOp::Open, DB, Kind::PermissionDenied);

            let error = append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01)]).unwrap_err();

            assert!(error.description.contains("2020-01-01.log"));
        }

        #[test]
        fn append_create_dir_failure_should_fail() {
            let p = platform();
            p.fs.set_io_error(FsOp::CreateDir, DB, Kind::PermissionDenied);

            let error = append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01)]).unwrap_err();

            assert!(error.description.contains("/data/db"));
        }

        #[test]
        fn append_seek_failure_should_fail() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Seek, DB, Kind::Other);

            append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01)]).unwrap_err();
        }

        #[test]
        fn append_disk_full_should_fail_and_keep_the_earlier_entries() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Write, DB, Kind::StorageFull);

            let error = append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01 + 1)]).unwrap_err();

            assert!(!error.description.is_empty());
            p.fs.clear_faults();
            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01]);
        }

        #[test]
        fn append_after_a_short_write_should_recover_on_the_next_append() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.set_capacity(Some(
                p.fs.read(format!("{DB}/2020-01-01.log")).unwrap().len() as u64 + 10,
            ));
            append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01 + 1)]).unwrap_err();
            p.fs.set_capacity(None);

            put(&p.fs, DB, &[DAY_2020_01_01 + 2]);

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01, DAY_2020_01_01 + 2]);
        }

        #[test]
        fn append_crash_after_sync_should_keep_the_entries() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.sync();

            p.fs.crash();

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01]);
        }

        #[test]
        fn append_should_not_sync_anything() {
            // GIVEN: syncs that fail
            let p = platform();
            for op in [FsOp::SyncAll, FsOp::SyncData, FsOp::SyncDir] {
                p.fs.set_io_error(op, "", Kind::Other);
            }

            // WHEN: entries are appended to a new and an existing day
            append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01)]).unwrap();
            append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01 + 1)]).unwrap();

            // THEN: nothing synced, so the entries are not durable
            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01, DAY_2020_01_01 + 1]);
            p.fs.crash();
            assert!(timestamps(&p.fs, DB).is_empty());
        }

        #[test]
        fn append_on_the_real_fs_should_roundtrip() {
            let dir = agplatform::TestDir::temp();
            let real = agplatform::platform();
            let path = dir.path().join("db");

            append(real.fs(), &path, &[entry(DAY_2020_01_01)]).unwrap();
            append(real.fs(), &path, &[entry(DAY_2020_01_02)]).unwrap();

            let found = read(real.fs(), &path).unwrap();
            assert_eq!(
                found.iter().map(|e| e.timestamp).collect::<Vec<_>>(),
                [DAY_2020_01_01, DAY_2020_01_02]
            );
        }

        #[test]
        fn append_failing_fs_should_fail_at_every_call() {
            let failed = sweep!(
                {
                    let p = platform();
                    write(&p.fs, format!("{DB}/2020-01-01.log"), "{\"half");
                    p
                },
                |p| append(
                    &p.fs,
                    Path::new(DB),
                    &[entry(DAY_2020_01_01), entry(DAY_2020_01_02)]
                )
            );

            assert!(failed > 0);
        }

        #[test]
        fn append_second_open_failure_after_creating_the_dir_should_fail() {
            let p = platform();
            p.fs.set_io_errors(FsOp::Open, DB, [Some(Kind::NotFound), Some(Kind::Other)]);

            append(&p.fs, Path::new(DB), &[entry(DAY_2020_01_01)]).unwrap_err();
        }

        #[test]
        fn append_oversized_entry_write_failure_should_fail() {
            let p = platform();
            p.fs.set_io_error(FsOp::Write, DB, Kind::Other);
            let mut big = entry(DAY_2020_01_01);
            big.username = "u".repeat(3 * 8192);

            append(&p.fs, Path::new(DB), &[big]).unwrap_err();
        }

        #[test]
        fn append_entry_filling_the_buffer_write_failure_should_fail() {
            let p = platform();
            p.fs.set_io_error(FsOp::Write, DB, Kind::Other);
            let mut exact = entry(DAY_2020_01_01);
            let base = serde_json::to_vec(&exact).unwrap().len();
            exact.username = "u".repeat(8192 - base + exact.username.len());
            assert_eq!(serde_json::to_vec(&exact).unwrap().len(), 8192);

            append(&p.fs, Path::new(DB), &[exact]).unwrap_err();
        }
    }

    mod read {
        use super::*;

        #[test]
        fn read_missing_dir_should_be_empty() {
            let p = platform();

            assert!(read(&p.fs, Path::new(DB)).unwrap().is_empty());
        }

        #[test]
        fn read_should_ignore_other_files() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            write(&p.fs, format!("{DB}/notes.log"), "[]");
            write(&p.fs, format!("{DB}/2020-01-02.tmp"), "{}");

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01]);
        }

        #[test]
        fn read_should_return_the_days_in_order() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_03]);
            put(&p.fs, DB, &[DAY_2020_01_01]);

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01, DAY_2020_01_03]);
        }

        #[test]
        fn read_should_skip_invalid_lines_and_keep_the_rest() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            let file = format!("{DB}/2020-01-01.log");
            let mut data = p.fs.read(&file).unwrap();
            data.extend_from_slice(b"{bad\n");
            write(&p.fs, &file, data);
            put(&p.fs, DB, &[DAY_2020_01_01 + 1]);

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_01, DAY_2020_01_01 + 1]);
        }

        #[test]
        fn read_file_removed_meanwhile_should_be_skipped() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            put(&p.fs, DB, &[DAY_2020_01_02]);
            p.fs.set_io_error(FsOp::Open, format!("{DB}/2020-01-01.log"), Kind::NotFound);

            assert_eq!(timestamps(&p.fs, DB), [DAY_2020_01_02]);
        }

        #[test]
        fn read_unreadable_file_should_fail() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Open, DB, Kind::PermissionDenied);

            let error = read(&p.fs, Path::new(DB)).unwrap_err();

            assert!(error.description.contains("2020-01-01.log"));
        }

        #[test]
        fn read_unreadable_dir_should_fail() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::ReadDir, DB, Kind::PermissionDenied);

            read(&p.fs, Path::new(DB)).unwrap_err();
        }

        #[test]
        fn read_after_a_crash_should_return_only_the_synced_entries() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            p.fs.sync();
            put(&p.fs, DB, &[DAY_2020_01_02]);

            p.fs.crash();

            let found = timestamps(&p.fs, DB);
            assert!(found.starts_with(&[DAY_2020_01_01]));
        }

        #[test]
        fn read_failing_fs_should_fail_at_every_call() {
            assert!(sweep!(platform_with_days(), |p| read(&p.fs, Path::new("/dst"))) > 0);
        }
    }

    mod first_kept_day {
        use super::*;

        #[test]
        fn first_kept_day_should_count_back_from_today() {
            let now = DAY_2020_01_03 + 10;

            assert_eq!(first_kept_day(now, 0), DAY_2020_01_03 / DAY_SECS);
            assert_eq!(first_kept_day(now, 1), DAY_2020_01_02 / DAY_SECS);
            assert_eq!(
                first_kept_day(DAY_2020_01_03 - 1, 1),
                DAY_2020_01_01 / DAY_SECS
            );
        }

        #[test]
        fn first_kept_day_beyond_the_epoch_should_saturate_at_zero() {
            assert_eq!(first_kept_day(DAY_2020_01_03, u64::MAX), 0);
        }
    }

    mod trim {
        use super::*;

        #[test]
        fn trim_should_remove_the_days_before_the_first_day() {
            let p = platform();
            put(
                &p.fs,
                DB,
                &[
                    DAY_2020_01_01,
                    DAY_2020_01_02,
                    DAY_2020_01_02 + 10,
                    DAY_2020_01_03,
                ],
            );
            let file = format!("{DB}/2020-01-02.log");
            let modified = p.fs.metadata(&file).unwrap().modified;

            trim(&p.fs, Path::new(DB), DAY_2020_01_02 / DAY_SECS).unwrap();

            assert_eq!(names(&p.fs, DB), ["2020-01-02.log", "2020-01-03.log"]);
            assert_eq!(
                timestamps(&p.fs, DB),
                [DAY_2020_01_02, DAY_2020_01_02 + 10, DAY_2020_01_03]
            );
            assert_eq!(p.fs.metadata(&file).unwrap().modified, modified);
        }

        #[test]
        fn trim_should_keep_other_files() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01]);
            write(&p.fs, format!("{DB}/notes.log"), "");

            trim(&p.fs, Path::new(DB), DAY_2020_01_03 / DAY_SECS).unwrap();

            assert_eq!(names(&p.fs, DB), ["notes.log"]);
        }

        #[test]
        fn trim_missing_dir_should_succeed() {
            let p = platform();

            trim(&p.fs, Path::new(DB), DAY_2020_01_02 / DAY_SECS).unwrap();
        }

        #[test]
        fn trim_remove_failure_should_fail_and_keep_the_later_days() {
            let p = platform();
            put(&p.fs, DB, &[DAY_2020_01_01, DAY_2020_01_02, DAY_2020_01_03]);
            p.fs.set_io_error(FsOp::Remove, DB, Kind::PermissionDenied);

            trim(&p.fs, Path::new(DB), DAY_2020_01_03 / DAY_SECS).unwrap_err();

            p.fs.clear_faults();
            assert_eq!(
                names(&p.fs, DB),
                ["2020-01-01.log", "2020-01-02.log", "2020-01-03.log"]
            );
        }

        #[test]
        fn trim_failing_fs_should_fail_at_every_call() {
            assert!(
                sweep!(platform_with_days(), |p| trim(
                    &p.fs,
                    Path::new("/dst"),
                    DAY_2020_01_03 / DAY_SECS
                )) > 0
            );
        }
    }

    mod sync {
        use super::*;

        #[test]
        fn sync_should_copy_changed_days_and_remove_others() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01, DAY_2020_01_02]);
            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();
            put(&p.fs, "/src", &[DAY_2020_01_02 + 1]);
            trim(&p.fs, Path::new("/src"), DAY_2020_01_02 / DAY_SECS).unwrap();
            write(&p.fs, "/dst/2020-01-03.log", "");

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert_eq!(names(&p.fs, "/dst"), ["2020-01-02.log"]);
            assert_eq!(
                timestamps(&p.fs, "/dst"),
                [DAY_2020_01_02, DAY_2020_01_02 + 1]
            );
        }

        #[test]
        fn sync_should_copy_the_modification_time() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert_eq!(
                p.fs.metadata("/dst/2020-01-01.log").unwrap().modified,
                p.fs.metadata("/src/2020-01-01.log").unwrap().modified
            );
        }

        #[test]
        fn sync_unchanged_days_should_not_be_copied_again() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();
            p.fs.set_io_error(FsOp::Open, "", Kind::PermissionDenied);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();
        }

        #[test]
        fn sync_empty_source_should_remove_the_target() {
            let p = platform();
            put(&p.fs, "/dst", &[DAY_2020_01_01]);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert!(!p.fs.exists("/dst").unwrap());
        }

        #[test]
        fn sync_empty_source_should_keep_a_target_with_other_files() {
            let p = platform();
            put(&p.fs, "/dst", &[DAY_2020_01_01]);
            write(&p.fs, "/dst/notes", "x");

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert_eq!(names(&p.fs, "/dst"), ["notes"]);
        }

        #[test]
        fn sync_empty_source_and_missing_target_should_succeed() {
            let p = platform();

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert!(!p.fs.exists("/dst").unwrap());
        }

        #[test]
        fn sync_should_copy_a_rewritten_day_of_the_same_size() {
            let p = platform();
            p.clock.advance(std::time::Duration::from_secs(1));
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();
            p.fs.remove_file("/src/2020-01-01.log").unwrap();
            put(&p.fs, "/src", &[DAY_2020_01_01 + 1]);
            p.fs.set_modified("/src/2020-01-01.log", SystemTime::UNIX_EPOCH)
                .unwrap();

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert_eq!(timestamps(&p.fs, "/dst"), [DAY_2020_01_01 + 1]);
        }

        #[test]
        fn sync_should_replace_target_days_and_keep_other_files() {
            let p = platform();
            p.clock.advance(std::time::Duration::from_secs(1));
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            put(&p.fs, "/dst", &[DAY_2020_01_01 + 1, DAY_2020_01_02]);
            p.fs.set_modified("/dst/2020-01-01.log", SystemTime::UNIX_EPOCH)
                .unwrap();
            write(&p.fs, format!("/dst/{CORRUPT_FILE}"), "[");

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert_eq!(names(&p.fs, "/dst"), ["2020-01-01.log", CORRUPT_FILE]);
            assert_eq!(timestamps(&p.fs, "/dst"), [DAY_2020_01_01]);
        }

        #[test]
        fn sync_copy_failure_should_fail_and_keep_the_target_days() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_02]);
            put(&p.fs, "/dst", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Open, "/src", Kind::PermissionDenied);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();

            p.fs.clear_faults();
            assert_eq!(timestamps(&p.fs, "/dst"), [DAY_2020_01_01]);
        }

        #[test]
        fn sync_disk_full_should_fail() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            p.fs.set_capacity(Some(p.fs.read("/src/2020-01-01.log").unwrap().len() as u64));

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();
        }

        #[test]
        fn sync_set_modified_failure_should_fail() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::SetTimes, "", Kind::PermissionDenied);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();
        }

        #[test]
        fn sync_remove_of_a_stale_day_failure_should_fail() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_02]);
            put(&p.fs, "/dst", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Remove, "/dst", Kind::PermissionDenied);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();
        }

        #[test]
        fn sync_remove_of_the_empty_target_failure_should_fail() {
            let p = platform();
            p.fs.create_dir_all("/dst").unwrap();
            p.fs.set_io_error(FsOp::Remove, "/dst", Kind::PermissionDenied);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();
        }

        #[test]
        fn sync_create_dir_failure_should_fail() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::CreateDir, "/dst", Kind::PermissionDenied);

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();
        }

        #[test]
        fn sync_unreadable_source_file_metadata_should_fail() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            p.fs.set_io_error(
                FsOp::Metadata,
                "/src/2020-01-01.log",
                Kind::PermissionDenied,
            );

            sync(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();
        }

        #[test]
        fn sync_failing_fs_should_fail_at_every_call() {
            assert!(
                sweep!(platform_with_days(), |p| sync(
                    &p.fs,
                    Path::new("/src"),
                    Path::new("/dst")
                )) > 0
            );
        }

        #[test]
        fn sync_empty_source_failing_fs_should_fail_at_every_call() {
            assert!(
                sweep!(platform_with_empty_dst(), |p| sync(
                    &p.fs,
                    Path::new("/src"),
                    Path::new("/dst")
                )) > 0
            );
        }
    }

    mod swap {
        use super::*;

        #[test]
        fn swap_should_exchange_the_dirs() {
            let p = platform();
            put(&p.fs, "/a", &[DAY_2020_01_01]);
            put(&p.fs, "/b", &[DAY_2020_01_02]);

            swap(
                &p.fs,
                Path::new("/a"),
                Path::new("/b"),
                Path::new("/swap/a"),
            )
            .unwrap();

            assert_eq!(timestamps(&p.fs, "/a"), [DAY_2020_01_02]);
            assert_eq!(timestamps(&p.fs, "/b"), [DAY_2020_01_01]);
            assert!(!p.fs.exists("/swap/a").unwrap());
        }

        #[test]
        fn swap_with_one_side_missing_should_move_the_other() {
            let p = platform();
            put(&p.fs, "/a", &[DAY_2020_01_01]);

            swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            assert!(!p.fs.exists("/a").unwrap());
            assert_eq!(timestamps(&p.fs, "/b"), [DAY_2020_01_01]);
        }

        #[test]
        fn swap_with_both_sides_missing_should_succeed() {
            let p = platform();

            swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            assert!(!p.fs.exists("/temp").unwrap());
        }

        #[test]
        fn swap_with_an_unmarked_leftover_should_remove_it_and_swap() {
            // GIVEN: a copy of a dir left by an interrupted swap that had not written its marker
            let p = platform();
            put(&p.fs, "/temp", &[DAY_2020_01_01]);
            put(&p.fs, "/a", &[DAY_2020_01_02]);
            put(&p.fs, "/b", &[DAY_2020_01_03]);

            // WHEN
            swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            // THEN: the leftover is gone and the dirs are exchanged
            assert!(!p.fs.exists("/temp").unwrap());
            assert_eq!(timestamps(&p.fs, "/a"), [DAY_2020_01_03]);
            assert_eq!(timestamps(&p.fs, "/b"), [DAY_2020_01_02]);
        }

        #[test]
        fn swap_crash_at_any_call_should_keep_both_dirs() {
            // GIVEN: a call that fails
            for op in [FsOp::Rename, FsOp::SyncDir, FsOp::CreateDir, FsOp::Metadata] {
                for before in 0..20 {
                    let p = platform();
                    put(&p.fs, "/a", &[DAY_2020_01_01]);
                    put(&p.fs, "/b", &[DAY_2020_01_02]);
                    p.fs.sync();
                    p.fs.set_entries_durable(false);
                    p.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(Kind::Interrupted)]),
                    );

                    // WHEN: the system crashes there
                    let result = swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/s/a"));
                    p.fs.crash();
                    p.fs.clear_faults();
                    finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/s/a"))
                        .unwrap();

                    // THEN: no day is lost
                    let mut found = timestamps(&p.fs, "/a");
                    found.extend(timestamps(&p.fs, "/b"));
                    found.sort();
                    assert_eq!(found, [DAY_2020_01_01, DAY_2020_01_02], "{op:?} {before}");
                    assert!(!p.fs.exists("/s/a").unwrap(), "{op:?} {before}");

                    if result.is_ok() {
                        break;
                    }
                }
            }
        }

        #[test]
        fn swap_interrupted_after_each_move_should_be_finished_by_finish_swap() {
            for completed in 0..3 {
                let p = platform();
                put(&p.fs, "/a", &[DAY_2020_01_01]);
                put(&p.fs, "/b", &[DAY_2020_01_02]);
                p.fs.set_io_errors(
                    FsOp::Rename,
                    "",
                    (0..completed)
                        .map(|_| None)
                        .chain([Some(Kind::Interrupted)]),
                );

                swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/s/a")).unwrap_err();
                p.fs.clear_faults();
                finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/s/a")).unwrap();
                swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/s/a")).unwrap();

                let a = timestamps(&p.fs, "/a");
                let b = timestamps(&p.fs, "/b");
                assert_eq!(a.len() + b.len(), 2, "completed {completed}");
                assert!(!p.fs.exists("/s/a").unwrap());
            }
        }

        #[test]
        fn swap_exists_failure_should_fail() {
            let p = platform();
            p.fs.set_io_error(FsOp::Metadata, "/temp", Kind::PermissionDenied);

            swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap_err();
        }
    }

    mod finish_swap {
        use super::*;

        #[test]
        fn finish_swap_without_a_leftover_should_do_nothing() {
            let p = platform();
            put(&p.fs, "/a", &[DAY_2020_01_01]);

            finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            assert_eq!(timestamps(&p.fs, "/a"), [DAY_2020_01_01]);
        }

        #[test]
        fn finish_swap_without_the_marker_should_put_the_first_dir_back() {
            let p = platform();
            put(&p.fs, "/temp", &[DAY_2020_01_01]);
            put(&p.fs, "/b", &[DAY_2020_01_02]);

            finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            assert_eq!(timestamps(&p.fs, "/a"), [DAY_2020_01_01]);
            assert_eq!(timestamps(&p.fs, "/b"), [DAY_2020_01_02]);
            assert!(!p.fs.exists("/temp").unwrap());
        }

        #[test]
        fn finish_swap_with_the_marker_should_complete_the_swap() {
            let p = platform();
            put(&p.fs, "/temp", &[DAY_2020_01_01]);
            put(&p.fs, "/b", &[DAY_2020_01_02]);
            p.fs.write(swap_marker(Path::new("/temp")), "").unwrap();

            finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            assert_eq!(timestamps(&p.fs, "/a"), [DAY_2020_01_02]);
            assert_eq!(timestamps(&p.fs, "/b"), [DAY_2020_01_01]);
            assert!(!p.fs.exists("/temp").unwrap());
        }

        #[test]
        fn finish_swap_after_the_second_move_should_complete_the_swap() {
            let p = platform();
            put(&p.fs, "/temp", &[DAY_2020_01_01]);
            put(&p.fs, "/a", &[DAY_2020_01_02]);

            finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap();

            assert_eq!(timestamps(&p.fs, "/a"), [DAY_2020_01_02]);
            assert_eq!(timestamps(&p.fs, "/b"), [DAY_2020_01_01]);
        }

        #[test]
        fn finish_swap_failure_should_fail() {
            let p = platform();
            put(&p.fs, "/temp", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Rename, "", Kind::PermissionDenied);

            finish_swap(&p.fs, Path::new("/a"), Path::new("/b"), Path::new("/temp")).unwrap_err();

            assert_eq!(timestamps(&p.fs, "/temp"), [DAY_2020_01_01]);
        }
    }

    mod rename {
        use super::*;

        #[test]
        fn rename_should_replace_the_target() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            put(&p.fs, "/other/dst", &[DAY_2020_01_02]);

            rename(&p.fs, Path::new("/src"), Path::new("/other/dst")).unwrap();

            assert!(!p.fs.exists("/src").unwrap());
            assert_eq!(timestamps(&p.fs, "/other/dst"), [DAY_2020_01_01]);
        }

        #[test]
        fn rename_should_create_the_parent_of_the_target() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);

            rename(&p.fs, Path::new("/src"), Path::new("/new/parent/dst")).unwrap();

            assert_eq!(timestamps(&p.fs, "/new/parent/dst"), [DAY_2020_01_01]);
        }

        #[test]
        fn rename_missing_source_should_remove_the_target() {
            let p = platform();
            put(&p.fs, "/dst", &[DAY_2020_01_02]);

            rename(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap();

            assert!(!p.fs.exists("/dst").unwrap());
        }

        #[test]
        fn rename_failure_should_fail_and_keep_the_source() {
            let p = platform();
            put(&p.fs, "/src", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Rename, "/src", Kind::PermissionDenied);

            rename(&p.fs, Path::new("/src"), Path::new("/dst")).unwrap_err();

            assert_eq!(timestamps(&p.fs, "/src"), [DAY_2020_01_01]);
        }
    }

    mod remove_legacy {
        use super::*;

        #[test]
        fn remove_legacy_should_remove_a_file_and_keep_a_dir() {
            let p = platform();
            write(&p.fs, "/db.log", "[]");
            put(&p.fs, "/db.log.log", &[DAY_2020_01_01]);

            remove_legacy(&p.fs, Path::new("/db.log")).unwrap();
            remove_legacy(&p.fs, Path::new("/db.log.log")).unwrap();
            remove_legacy(&p.fs, Path::new("/missing")).unwrap();

            assert!(!p.fs.exists("/db.log").unwrap());
            assert_eq!(timestamps(&p.fs, "/db.log.log"), [DAY_2020_01_01]);
        }

        #[test]
        fn remove_legacy_failure_should_fail() {
            let p = platform();
            write(&p.fs, "/db.log", "[]");
            p.fs.set_io_error(FsOp::Remove, "/db.log", Kind::PermissionDenied);

            remove_legacy(&p.fs, Path::new("/db.log")).unwrap_err();
        }

        #[test]
        fn remove_legacy_failing_fs_should_fail() {
            let p = platform();
            write(&p.fs, "/db.log", "[]");
            p.fs.set_io_error(FsOp::Remove, "/db.log", Kind::Other);

            remove_legacy(&p.fs, Path::new("/db.log")).unwrap_err();
        }
    }

    mod remove {
        use super::*;

        #[test]
        fn remove_should_remove_a_file_a_dir_and_ignore_a_missing_path() {
            let p = platform();
            write(&p.fs, "/file", "");
            put(&p.fs, "/dir", &[DAY_2020_01_01]);

            remove(&p.fs, Path::new("/file")).unwrap();
            remove(&p.fs, Path::new("/dir")).unwrap();
            remove(&p.fs, Path::new("/missing")).unwrap();

            assert!(!p.fs.exists("/file").unwrap());
            assert!(!p.fs.exists("/dir").unwrap());
        }

        #[test]
        fn remove_failure_should_fail() {
            let p = platform();
            put(&p.fs, "/dir", &[DAY_2020_01_01]);
            p.fs.set_io_error(FsOp::Remove, "/dir", Kind::PermissionDenied);

            remove(&p.fs, Path::new("/dir")).unwrap_err();

            assert_eq!(timestamps(&p.fs, "/dir"), [DAY_2020_01_01]);
        }

        #[test]
        fn remove_metadata_failure_should_fail() {
            let p = platform();
            write(&p.fs, "/file", "");
            p.fs.set_io_error(FsOp::Metadata, "/file", Kind::PermissionDenied);

            remove(&p.fs, Path::new("/file")).unwrap_err();
        }
    }

    mod migrate {
        use super::*;

        #[test]
        fn migrate_unremovable_legacy_after_a_crash_should_fail() {
            let p = platform();
            write(&p.fs, "/audit/db.log", "[]");
            write(
                &p.fs,
                format!("/audit/db/{MIGRATION_DIR}/{LEGACY_FILE}"),
                "[]",
            );
            p.fs.set_io_error(FsOp::Remove, "/audit/db.log", Kind::Other);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();
        }

        #[test]
        fn migrate_should_convert_the_legacy_array_to_day_files() {
            let p = platform();
            let entries = [
                entry(DAY_2020_01_01),
                entry(DAY_2020_01_02),
                entry(DAY_2020_01_02 + 1),
            ];
            write(
                &p.fs,
                "/audit/db.log",
                serde_json::to_vec(&entries).unwrap(),
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert!(!p.fs.exists("/audit/db.log").unwrap());
            assert_eq!(
                names(&p.fs, "/audit/db"),
                ["2020-01-01.log", "2020-01-02.log"]
            );
            assert_eq!(read(&p.fs, Path::new("/audit/db")).unwrap(), entries);
            assert_eq!(names(&p.fs, "/audit"), ["db"]);
        }

        #[test]
        fn migrate_truncated_legacy_should_keep_the_readable_entries() {
            let p = platform();
            let mut data = legacy_json(&[DAY_2020_01_01]);
            data.pop();
            data.extend_from_slice(b",{\"timestamp\":");
            write(&p.fs, "/audit/db.log", &data);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert!(!p.fs.exists("/audit/db.log").unwrap());
            assert_eq!(timestamps(&p.fs, "/audit/db"), [DAY_2020_01_01]);
            assert_eq!(names(&p.fs, "/audit/db"), ["2020-01-01.log", CORRUPT_FILE]);
            assert_eq!(
                p.fs.read(format!("/audit/db/{CORRUPT_FILE}")).unwrap(),
                data
            );
        }

        #[test]
        fn migrate_should_keep_an_earlier_corrupt_file() {
            let p = platform();
            write(&p.fs, "/audit/db.log", "[");
            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();
            write(&p.fs, "/audit/db.log", "[{");

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert_eq!(
                names(&p.fs, "/audit/db"),
                ["legacy.1.corrupt", CORRUPT_FILE]
            );
        }

        #[test]
        fn migrate_into_an_existing_dir_should_merge_in_time_order() {
            let p = platform();
            put(&p.fs, "/audit/db", &[DAY_2020_01_02 + 5]);
            write(
                &p.fs,
                "/audit/db.log",
                legacy_json(&[DAY_2020_01_01, DAY_2020_01_02 + 1]),
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert_eq!(
                timestamps(&p.fs, "/audit/db"),
                [DAY_2020_01_01, DAY_2020_01_02 + 1, DAY_2020_01_02 + 5]
            );
            assert_eq!(names(&p.fs, "/audit"), ["db"]);
            assert_eq!(
                names(&p.fs, "/audit/db"),
                ["2020-01-01.log", "2020-01-02.log"]
            );
        }

        #[test]
        fn migrate_should_finish_a_committed_conversion() {
            let p = platform();
            let staging = format!("/audit/db/{MIGRATION_DIR}");
            put(&p.fs, "/audit/db", &[DAY_2020_01_01]);
            put(&p.fs, &staging, &[DAY_2020_01_02]);
            write(&p.fs, format!("{staging}/{LEGACY_FILE}"), "[]");

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert_eq!(
                timestamps(&p.fs, "/audit/db"),
                [DAY_2020_01_01, DAY_2020_01_02]
            );
            assert_eq!(
                names(&p.fs, "/audit/db"),
                ["2020-01-01.log", "2020-01-02.log"]
            );
        }

        #[test]
        fn migrate_should_redo_an_uncommitted_conversion() {
            let p = platform();
            put(
                &p.fs,
                &format!("/audit/db/{MIGRATION_DIR}"),
                &[DAY_2020_01_01],
            );
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01 + 1]));

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert_eq!(timestamps(&p.fs, "/audit/db"), [DAY_2020_01_01 + 1]);
            assert_eq!(names(&p.fs, "/audit/db"), ["2020-01-01.log"]);
        }

        #[test]
        fn migrate_should_remove_a_stale_staging_without_a_legacy_file() {
            let p = platform();
            put(
                &p.fs,
                &format!("/audit/db/{MIGRATION_DIR}"),
                &[DAY_2020_01_01],
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert!(names(&p.fs, "/audit/db").is_empty());
        }

        #[test]
        fn migrate_should_skip_a_dir_named_like_the_legacy_file() {
            let p = platform();
            put(&p.fs, "/audit/db.log", &[DAY_2020_01_01]);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert_eq!(timestamps(&p.fs, "/audit/db.log"), [DAY_2020_01_01]);
            assert_eq!(names(&p.fs, "/audit"), ["db.log"]);
        }

        #[test]
        fn migrate_without_a_legacy_file_should_do_nothing() {
            let p = platform();

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

            assert!(!p.fs.exists("/audit/db").unwrap());
        }

        #[test]
        fn migrate_into_an_unwritable_dir_should_keep_the_legacy_file() {
            let p = platform();
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01]));
            write(&p.fs, "/audit/file", "");

            migrate(
                &p.fs,
                Path::new("/audit/db.log"),
                Path::new("/audit/file/db"),
            )
            .unwrap_err();

            assert!(p.fs.exists("/audit/db.log").unwrap());
        }

        #[test]
        fn migrate_disk_full_should_keep_the_legacy_file_and_succeed_later() {
            let p = platform();
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01]));
            p.fs.set_io_error(FsOp::Write, "/audit/db", Kind::StorageFull);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();

            assert!(p.fs.exists("/audit/db.log").unwrap());
            p.fs.clear_faults();
            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();
            assert_eq!(timestamps(&p.fs, "/audit/db"), [DAY_2020_01_01]);
            assert!(!p.fs.exists("/audit/db.log").unwrap());
        }

        #[test]
        fn migrate_crash_after_each_step_should_lose_no_entry_after_a_restart() {
            for completed in 0..5 {
                let p = platform();
                put(&p.fs, "/audit/db", &[DAY_2020_01_02 + 5]);
                write(
                    &p.fs,
                    "/audit/db.log",
                    legacy_json(&[DAY_2020_01_01, DAY_2020_01_02 + 1]),
                );
                p.fs.sync();
                p.fs.set_io_errors(
                    FsOp::Rename,
                    "",
                    (0..completed)
                        .map(|_| None)
                        .chain([Some(Kind::Interrupted)]),
                );

                let _ = migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db"));
                p.fs.crash();
                p.fs.clear_faults();
                migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

                assert_eq!(
                    timestamps(&p.fs, "/audit/db"),
                    [DAY_2020_01_01, DAY_2020_01_02 + 1, DAY_2020_01_02 + 5],
                    "completed {completed}"
                );
            }
        }

        #[test]
        fn migrate_crash_at_any_call_should_lose_no_entry_after_a_restart() {
            for op in [
                FsOp::Rename,
                FsOp::SyncDir,
                FsOp::SyncAll,
                FsOp::Open,
                FsOp::Write,
                FsOp::Remove,
                FsOp::CreateDir,
            ] {
                for before in 0..40 {
                    // GIVEN: a legacy file and an existing day, then a call that fails
                    let p = platform();
                    put(&p.fs, "/audit/db", &[DAY_2020_01_02 + 5]);
                    write(
                        &p.fs,
                        "/audit/db.log",
                        legacy_json(&[DAY_2020_01_01, DAY_2020_01_02 + 1]),
                    );
                    p.fs.sync();
                    p.fs.set_entries_durable(false);
                    p.fs.set_io_errors(
                        op,
                        "",
                        (0..before).map(|_| None).chain([Some(Kind::Other)]),
                    );

                    // WHEN: the conversion fails there, the system crashes and restarts
                    let result = migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db"));
                    p.fs.crash();
                    p.fs.clear_faults();
                    migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap();

                    // THEN: no entry was lost
                    assert_eq!(
                        timestamps(&p.fs, "/audit/db"),
                        [DAY_2020_01_01, DAY_2020_01_02 + 1, DAY_2020_01_02 + 5],
                        "{op:?} {before}"
                    );
                    assert!(!p.fs.exists("/audit/db.log").unwrap(), "{op:?} {before}");

                    if result.is_ok() {
                        break;
                    }
                }
            }
        }

        #[test]
        fn migrate_unreadable_legacy_file_should_fail_and_keep_it() {
            let p = platform();
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01]));
            p.fs.set_io_error(FsOp::Open, "/audit/db.log", Kind::PermissionDenied);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();

            p.fs.clear_faults();
            assert!(p.fs.exists("/audit/db.log").unwrap());
        }

        #[test]
        fn migrate_unreadable_existing_day_should_fail_and_keep_the_legacy_file() {
            let p = platform();
            put(&p.fs, "/audit/db", &[DAY_2020_01_01]);
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01 + 1]));
            p.fs.set_io_error(
                FsOp::Open,
                "/audit/db/2020-01-01.log",
                Kind::PermissionDenied,
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();

            assert!(p.fs.exists("/audit/db.log").unwrap());
        }

        #[test]
        fn migrate_unreadable_staged_day_should_fail_and_keep_the_legacy_file() {
            let p = platform();
            put(&p.fs, "/audit/db", &[DAY_2020_01_01]);
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01 + 1]));
            p.fs.set_io_errors(
                FsOp::Open,
                format!("/audit/db/{MIGRATION_DIR}/2020-01-01.log"),
                [None, Some(Kind::PermissionDenied)],
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();

            assert!(p.fs.exists("/audit/db.log").unwrap());
        }

        #[test]
        fn migrate_unwritable_merge_should_fail_and_keep_the_legacy_file() {
            let p = platform();
            put(&p.fs, "/audit/db", &[DAY_2020_01_01]);
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01 + 1]));
            p.fs.set_io_errors(
                FsOp::Open,
                format!("/audit/db/{MIGRATION_DIR}/2020-01-01.log"),
                [None, None, Some(Kind::PermissionDenied)],
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();

            assert!(p.fs.exists("/audit/db.log").unwrap());
        }

        #[test]
        fn migrate_staged_day_listing_failure_should_fail() {
            let p = platform();
            write(&p.fs, "/audit/db.log", legacy_json(&[DAY_2020_01_01]));
            p.fs.set_io_errors(
                FsOp::ReadDir,
                format!("/audit/db/{MIGRATION_DIR}"),
                [None, Some(Kind::PermissionDenied)],
            );

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();
        }

        #[test]
        fn migrate_unreadable_staging_should_fail() {
            let p = platform();
            put(
                &p.fs,
                &format!("/audit/db/{MIGRATION_DIR}"),
                &[DAY_2020_01_01],
            );
            p.fs.set_io_error(FsOp::Remove, "/audit/db", Kind::PermissionDenied);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();
        }

        #[test]
        fn migrate_renaming_a_corrupt_file_failure_should_fail() {
            let p = platform();
            write(&p.fs, "/audit/db.log", "[");
            p.fs.set_io_errors(FsOp::Rename, "", [None, Some(Kind::PermissionDenied)]);

            migrate(&p.fs, Path::new("/audit/db.log"), Path::new("/audit/db")).unwrap_err();
        }

        #[test]
        fn migrate_failing_fs_should_fail_at_every_call() {
            assert!(
                sweep!(platform_with_legacy(), |p| migrate(
                    &p.fs,
                    Path::new("/audit/db.log"),
                    Path::new("/audit/db")
                )) > 0
            );
        }

        #[test]
        fn migrate_corrupt_failing_fs_should_fail_at_every_call() {
            assert!(
                sweep!(platform_with_corrupt_legacy(), |p| migrate(
                    &p.fs,
                    Path::new("/audit/db.log"),
                    Path::new("/audit/db")
                )) > 0
            );
        }
    }

    mod legacy_entries {
        use super::*;

        mod visitor {
            use super::*;

            mod expecting {
                use super::*;

                #[test]
                fn expecting_should_name_an_array_of_audit_entries() {
                    let p = platform();
                    let mut writer = DayWriter::new(&p.fs, Path::new(DB));
                    let mut error = None;

                    let result =
                        serde_json::Deserializer::from_str("{}").deserialize_seq(LegacyEntries {
                            writer: &mut writer,
                            error: &mut error,
                        });

                    assert!(
                        result
                            .unwrap_err()
                            .to_string()
                            .contains("an array of audit entries")
                    );
                }
            }

            mod visit_seq {
                use super::*;

                #[test]
                fn visit_seq_should_report_a_write_error() {
                    let p = platform();
                    p.fs.create_dir_all(format!("{DB}/2020-01-01.log")).unwrap();
                    let data = legacy_json(&[DAY_2020_01_01]);
                    let mut writer = DayWriter::new(&p.fs, Path::new(DB));
                    let mut error = None;

                    let result = serde_json::Deserializer::from_slice(&data).deserialize_seq(
                        LegacyEntries {
                            writer: &mut writer,
                            error: &mut error,
                        },
                    );

                    assert!(result.is_err());
                    assert!(error.is_some());
                }
            }
        }
    }

    mod merge {
        use super::*;

        #[test]
        fn merge_should_order_by_timestamp() {
            let line = |t: u64| serde_json::to_string(&entry(t)).unwrap();
            let first = format!("{}\n{}\n", line(1), line(3));
            let second = format!("{}\n{{bad\n{}\n", line(2), line(3));

            let merged = String::from_utf8(merge(first.as_bytes(), second.as_bytes())).unwrap();

            assert_eq!(
                merged,
                format!(
                    "{}\n{}\n{{bad\n{}\n{}\n",
                    line(1),
                    line(2),
                    line(3),
                    line(3)
                )
            );
        }
    }

    mod day_file_name {
        use super::*;

        #[test]
        fn day_file_name_should_format_the_utc_date() {
            assert_eq!(day_file_name(0), "1970-01-01.log");
            assert_eq!(day_file_name(DAY_2020_01_01 / DAY_SECS), "2020-01-01.log");
        }
    }

    mod is_day_file {
        use super::*;

        #[test]
        fn is_day_file_should_accept_only_day_file_names() {
            assert!(is_day_file("2020-01-01.log"));
            assert!(!is_day_file("2020-01-01.tmp"));
            assert!(!is_day_file("2020_01-01.log"));
            assert!(!is_day_file("2020-0a-01.log"));
            assert!(!is_day_file("db.log"));
        }
    }

    mod day_writer {
        use super::*;

        mod finish {
            use super::*;

            #[test]
            fn finish_without_a_write_should_do_nothing() {
                let p = platform();
                let mut writer = DayWriter::new(&p.fs, Path::new(DB));

                writer.finish().unwrap();

                assert!(!p.fs.exists(DB).unwrap());
            }

            #[test]
            fn finish_flush_failure_should_fail() {
                let p = platform();
                let mut writer = DayWriter::new(&p.fs, Path::new(DB));
                writer.write(&entry(DAY_2020_01_01)).unwrap();
                p.fs.set_io_error(FsOp::Write, DB, Kind::StorageFull);

                writer.finish().unwrap_err();
            }
        }
    }
}
