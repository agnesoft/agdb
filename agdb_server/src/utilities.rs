use crate::server_error::ServerResult;
use agdb::DbImpl;
use agdb::QueryType;
use agdb::StorageData;
use agdb_api::DbUserRole;
use agdb_api::Queries;
use agplatform::Clock;
use agplatform::Fs;
use agplatform::OpenWriteOptions;
use agplatform::WriteFile;
use std::cell::RefCell;
use std::io::Write;
use std::path::Path;
use std::path::PathBuf;
use std::time::SystemTime;
use std::time::UNIX_EPOCH;

thread_local! {
    static TIMESTAMP_CACHE: RefCell<(u64, String)> = const { RefCell::new((u64::MAX, String::new())) };
}

pub(crate) fn get_size(fs: &impl Fs, path: &Path) -> ServerResult<u64> {
    let metadata = fs.symlink_metadata(path)?;

    if !metadata.file_type.is_dir() {
        return Ok(metadata.len);
    }

    let mut size_in_bytes = 0;

    for entry in fs.read_dir(path)? {
        size_in_bytes += get_size(fs, entry?.path())?;
    }

    Ok(size_in_bytes)
}

pub(crate) fn remove_file_if_exists(fs: &impl Fs, file: &Path) -> ServerResult {
    if fs.exists(file)? {
        fs.remove_file(file)?;
    }

    Ok(())
}

/// Writes `data` to `path` and flushes it to the disk before returning.
pub(crate) fn write_synced(fs: &impl Fs, path: &Path, data: &[u8]) -> ServerResult {
    let mut file = fs.open_write_options(
        path,
        OpenWriteOptions::new().create().truncate().write_only(),
    )?;
    file.write_all(data)?;
    file.sync_all()?;

    Ok(())
}

/// Makes the entries of the directories holding `paths` durable. The paths
/// are synced in the given order, a directory once.
pub(crate) fn sync_parents(fs: &impl Fs, paths: &[&Path]) -> ServerResult {
    let mut synced: Vec<&Path> = Vec::new();

    for path in paths {
        let dir = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or(Path::new("."));

        if !synced.contains(&dir) {
            fs.sync_dir(dir)?;
            synced.push(dir);
        }
    }

    Ok(())
}

/// Renames `source` to `target` and makes both names durable. The directory
/// of the new name is synced first, so a crash in between leaves the file
/// under both names rather than none.
pub(crate) fn rename_durable(fs: &impl Fs, source: &Path, target: &Path) -> ServerResult {
    fs.rename(source, target)?;
    sync_parents(fs, &[target, source])
}

/// Replaces `target` with a copy of `source` staged at `temp`. The copy is
/// durable before it takes the name, so a crash leaves the old or the new
/// file, never a partial one.
pub(crate) fn copy_durable(
    fs: &impl Fs,
    source: &Path,
    target: &Path,
    temp: &Path,
) -> ServerResult {
    fs.copy(source, temp)?;
    fs.open_write_options(temp, OpenWriteOptions::new().write_only())?
        .sync_all()?;
    rename_durable(fs, temp, target)
}

/// Removes `file` if it exists and makes its absence durable.
pub(crate) fn remove_file_durable(fs: &impl Fs, file: &Path) -> ServerResult {
    remove_file_if_exists(fs, file)?;

    let dir = file
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or(Path::new("."));

    if fs.exists(dir)? {
        fs.sync_dir(dir)?;
    }

    Ok(())
}

/// Removes the file, directory or symlink at `path`, a missing path is fine.
pub(crate) fn remove_any(fs: &impl Fs, path: &Path) -> ServerResult {
    match fs.symlink_metadata(path) {
        Ok(metadata) if metadata.file_type.is_dir() => fs.remove_dir_all(path)?,
        Ok(_) => fs.remove_file(path)?,
        Err(e) if is_not_found(&e) => {}
        Err(e) => return Err(e.into()),
    }

    Ok(())
}

pub(crate) fn is_own_file_name(name: &str, reserved: &[&str]) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\', ':', '\0'])
        && !reserved.iter().any(|r| r.eq_ignore_ascii_case(name))
}

pub(crate) fn is_not_found(error: &agplatform::Error) -> bool {
    error
        .source_as::<std::io::Error>()
        .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound)
}

/// The marker of a swap through `temp`, see [`swap_entries`].
pub(crate) fn swap_marker(temp: &Path) -> PathBuf {
    let mut marker = temp.as_os_str().to_owned();
    marker.push(".swapping");
    PathBuf::from(marker)
}

/// Exchanges the files or directories `x` and `y` through `temp`, so that
/// [`finish_swap_entries`] completes or undoes it after a crash or failure at
/// any point, whatever the filesystem made durable of the renames. If only one
/// of them exists it is moved to the other name.
///
/// Both exist: `x` is renamed to `temp`, then the marker (see
/// [`swap_marker`]) is written, it tells the swap is to be completed, not
/// undone. Then `y` is renamed to `x` and `temp` to `y`, the marker goes last.
/// The directory of a new name is made durable before that of the old one, so
/// a name is never lost, but an entry may be seen under both names, which the
/// marker tells apart: without it `temp` and `x` are the same entry, with it
/// `x` and `y` are.
pub(crate) fn swap_entries(fs: &impl Fs, x: &Path, y: &Path, temp: &Path) -> ServerResult {
    finish_swap_entries(fs, x, y, temp)?;

    match (fs.exists(x)?, fs.exists(y)?) {
        (false, false) => Ok(()),
        (true, false) => move_entry(fs, x, y),
        (false, true) => move_entry(fs, y, x),
        (true, true) => {
            let marker = swap_marker(temp);
            move_entry(fs, x, temp)?;
            write_synced(fs, &marker, b"")?;
            sync_parents(fs, &[&marker])?;

            finish_swap_entries(fs, x, y, temp)
        }
    }
}

/// Completes a [`swap_entries`] that stopped midway and left `temp` or its
/// marker behind. Without the marker the swap is undone, with it completed.
pub(crate) fn finish_swap_entries(fs: &impl Fs, x: &Path, y: &Path, temp: &Path) -> ServerResult {
    let marker = swap_marker(temp);

    if fs.exists(&marker)? {
        if fs.exists(temp)? {
            match (fs.exists(x)?, fs.exists(y)?) {
                (false, false) => move_entry(fs, temp, x)?,
                (false, true) => {
                    move_entry(fs, y, x)?;
                    move_entry(fs, temp, y)?;
                }
                (true, true) => {
                    remove_any(fs, y)?;
                    move_entry(fs, temp, y)?;
                }
                (true, false) => move_entry(fs, temp, y)?,
            }
        }

        fs.remove_file(&marker)?;
        sync_parents(fs, &[&marker])?;
    } else if fs.exists(temp)? {
        match (fs.exists(x)?, fs.exists(y)?) {
            (false, _) => move_entry(fs, temp, x)?,
            (true, false) => move_entry(fs, temp, y)?,
            (true, true) => {
                remove_any(fs, temp)?;
                sync_parents(fs, &[temp])?;
            }
        }
    }

    Ok(())
}

/// Renames `source` to `target` like [`rename_durable`], creating the
/// parent directory of `target` first.
pub(crate) fn move_entry(fs: &impl Fs, source: &Path, target: &Path) -> ServerResult {
    target
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .map(|parent| -> ServerResult {
            fs.create_dir_all(parent)?;
            sync_parents(fs, &[parent])
        })
        .transpose()?;

    rename_durable(fs, source, target)
}

#[cfg(target_os = "linux")]
pub(crate) fn process_memory(fs: &impl Fs) -> u64 {
    if let Ok(status_content) = fs.read_to_string("/proc/self/status")
        && let Some((_, vmrss)) = status_content.split_once("VmRSS:")
        && let Some(vmrss_value) = vmrss.split_whitespace().next()
    {
        return vmrss_value.trim().parse::<u64>().unwrap_or_default() * 1024;
    }

    0
}

/// Logs the conversion of the database `name` to the current version
/// done when it was opened.
pub(crate) fn log_migration<S: StorageData>(name: &str, db: &DbImpl<S>) {
    if let Some(migration) = db.migration() {
        crate::info!(
            "Database '{name}' converted from version {} to {}",
            migration.from,
            migration.to
        );

        for fixed in &migration.fixed {
            crate::warn!("Database '{name}' conversion fixed: {fixed}");
        }
    }
}

pub(crate) fn required_role(queries: &Queries) -> DbUserRole {
    for q in &queries.0 {
        match q {
            QueryType::InsertAlias(_)
            | QueryType::InsertEdges(_)
            | QueryType::InsertIndex(_)
            | QueryType::InsertNodes(_)
            | QueryType::InsertValues(_)
            | QueryType::Remove(_)
            | QueryType::RemoveAliases(_)
            | QueryType::RemoveIndex(_)
            | QueryType::RemoveValues(_) => {
                return DbUserRole::Write;
            }
            _ => {}
        }
    }

    DbUserRole::Read
}

pub(crate) fn unquote(value: &str) -> &str {
    value.trim_start_matches('"').trim_end_matches('"')
}

pub(crate) fn unix_secs(clock: &impl Clock) -> ServerResult<u64> {
    Ok(clock.now().duration_since(UNIX_EPOCH)?.as_secs())
}

/// The seconds since the Unix epoch, 0 for a clock before it.
pub(crate) fn now_secs(clock: &impl Clock) -> u64 {
    clock
        .now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub(crate) fn write_timestamp(out: &mut String, now: SystemTime) {
    let secs = now.duration_since(UNIX_EPOCH).unwrap_or_default().as_secs();

    TIMESTAMP_CACHE.with(|cache| {
        let mut cache = cache.borrow_mut();
        if cache.0 != secs {
            cache.0 = secs;
            cache.1 = format_unix_timestamp(secs);
        }

        out.push_str(&cache.1);
    })
}

fn format_unix_timestamp(secs: u64) -> String {
    let (year, month, day, hour, min, sec) = secs_to_datetime(secs);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

fn secs_to_datetime(secs: u64) -> (u64, u64, u64, u64, u64, u64) {
    let sec = secs % 60;
    let min = (secs / 60) % 60;
    let hour = (secs / 3600) % 24;
    let days = secs / 86_400;
    let (year, month, day) = civil_from_unix_days(days);

    (year, month, day, hour, min, sec)
}

// Convert days since Unix epoch (1970-01-01) to a civil date in constant time.
// Based on Howard Hinnant's civil calendar conversion algorithm.
pub(crate) fn civil_from_unix_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let mut year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]

    if month <= 2 {
        year += 1;
    }

    (year, month, day)
}

/// Polls `done` every millisecond until it holds, failing the test at the caller after 10 s.
#[cfg(test)]
#[track_caller]
pub(crate) fn until(mut done: impl AsyncFnMut() -> bool) -> impl Future<Output = ()> {
    let caller = std::panic::Location::caller();

    async move {
        let mut polls = 0;

        while !done().await {
            assert!(polls < 10_000, "timed out waiting at {caller}");
            polls += 1;
            tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        }
    }
}

#[cfg(test)]
pub(crate) async fn without_blocking_workers<T>(operation: impl Future<Output = T>) -> T {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let stopped = runtime.handle().clone();
    runtime.shutdown_background();
    let mut operation = std::pin::pin!(operation);

    std::future::poll_fn(|cx| {
        let _entered = stopped.enter();
        operation.as_mut().poll(cx)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use agplatform::Platform;
    use agplatform::test_platform::TestPlatform;
    use agplatform::test_platform::test_fs::FsOp;
    use agplatform::test_platform::test_platform;
    use std::io::ErrorKind;

    fn write(fs: &agplatform::TestFs, path: &str, data: &str) {
        fs.create_dir_all(Path::new(path).parent().unwrap())
            .unwrap();

        fs.write(path, data).unwrap();
    }

    mod get_size {
        use super::*;

        #[test]
        fn get_size_file_should_return_its_length() {
            let platform = test_platform();
            write(&platform.fs, "/data/a", "12345");

            let size = get_size(platform.fs(), Path::new("/data/a")).unwrap();

            assert_eq!(size, 5);
        }

        #[test]
        fn get_size_dir_should_sum_nested_files() {
            let platform = test_platform();
            platform.fs.create_dir_all("/data/a/b").unwrap();
            write(&platform.fs, "/data/x", "123");
            write(&platform.fs, "/data/a/y", "12");
            write(&platform.fs, "/data/a/b/z", "1");

            let size = get_size(platform.fs(), Path::new("/data")).unwrap();

            assert_eq!(size, 6);
        }

        #[test]
        fn get_size_failing_entry_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/data/x", "123");
            platform
                .fs
                .set_io_error(FsOp::ReadDirEntry, "/data/x", ErrorKind::Other);

            get_size(platform.fs(), Path::new("/data")).unwrap_err();
        }

        #[test]
        fn get_size_failing_nested_entry_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/data/x", "123");
            platform
                .fs
                .set_io_error(FsOp::Metadata, "/data/x", ErrorKind::Other);

            get_size(platform.fs(), Path::new("/data")).unwrap_err();
        }

        #[test]
        fn get_size_empty_dir_should_be_zero() {
            let platform = test_platform();
            platform.fs.create_dir_all("/data").unwrap();

            let size = get_size(platform.fs(), Path::new("/data")).unwrap();

            assert_eq!(size, 0);
        }

        #[test]
        fn get_size_missing_path_should_fail() {
            let platform = test_platform();

            let error = get_size(platform.fs(), Path::new("/missing")).unwrap_err();

            assert_eq!(
                error.status,
                axum::http::StatusCode::from(crate::error_code::ErrorCode::StorageError)
            );
            let path = platform.fs.normalize_path("/missing").unwrap();
            assert!(error.description.contains(path.to_str().unwrap()));
        }

        #[test]
        fn get_size_unreadable_dir_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/data/a", "1");
            platform
                .fs
                .set_io_error(FsOp::ReadDir, "/data", ErrorKind::PermissionDenied);

            let error = get_size(platform.fs(), Path::new("/data")).unwrap_err();

            let path = platform.fs.normalize_path("/data").unwrap();
            assert!(error.description.contains(path.to_str().unwrap()));
        }

        #[test]
        fn get_size_entry_removed_while_walking_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/data/a", "1");
            platform
                .fs
                .set_io_error(FsOp::Metadata, "/data/a", ErrorKind::NotFound);

            let error = get_size(platform.fs(), Path::new("/data")).unwrap_err();

            let path = platform.fs.normalize_path("/data/a").unwrap();
            assert!(error.description.contains(path.to_str().unwrap()));
        }
    }

    mod remove_file_if_exists {
        use super::*;

        #[test]
        fn remove_file_if_exists_should_remove_the_file() {
            let platform = test_platform();
            write(&platform.fs, "/data/a", "1");

            remove_file_if_exists(platform.fs(), Path::new("/data/a")).unwrap();

            assert!(!platform.fs.exists("/data/a").unwrap());
        }

        #[test]
        fn remove_file_if_exists_missing_file_should_succeed() {
            let platform = test_platform();

            remove_file_if_exists(platform.fs(), Path::new("/data/a")).unwrap();
        }

        #[test]
        fn remove_file_if_exists_should_report_remove_failure() {
            let platform = test_platform();
            write(&platform.fs, "/data/a", "1");
            platform
                .fs
                .set_io_error(FsOp::Remove, "/data/a", ErrorKind::PermissionDenied);

            let error = remove_file_if_exists(platform.fs(), Path::new("/data/a")).unwrap_err();

            let path = platform.fs.normalize_path("/data/a").unwrap();
            assert!(error.description.contains(path.to_str().unwrap()));
            assert!(platform.fs.exists("/data/a").unwrap());
        }

        #[test]
        fn remove_file_if_exists_should_report_exists_failure() {
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::Metadata, "/data", ErrorKind::PermissionDenied);

            let error = remove_file_if_exists(platform.fs(), Path::new("/data/a")).unwrap_err();

            let path = platform.fs.normalize_path("/data/a").unwrap();
            assert!(error.description.contains(path.to_str().unwrap()));
        }
    }

    /// A platform whose directory entries need `sync_dir` to survive a crash
    /// with the files and directories `fs` was prepared with durable.
    fn strict(platform: TestPlatform) -> TestPlatform {
        platform.fs.sync();
        platform.fs.set_entries_durable(false);
        platform
    }

    fn fault(platform: &TestPlatform, op: FsOp, before: usize) {
        platform.fs.set_io_errors(
            op,
            "",
            (0..before).map(|_| None).chain([Some(ErrorKind::Other)]),
        );
    }

    mod write_synced {
        use super::*;

        #[test]
        fn write_synced_should_write_and_survive_a_crash() {
            // GIVEN: a file in a directory
            let platform = strict(test_platform());
            platform.fs.create_dir("/data").unwrap();
            platform.fs.sync();

            // WHEN: it is written and the system crashes
            write_synced(platform.fs(), Path::new("/data/a"), b"content").unwrap();
            platform.fs.sync_dir("/data").unwrap();
            platform.fs.crash();

            // THEN: the content was synced
            assert_eq!(platform.fs.read_to_string("/data/a").unwrap(), "content");
        }

        #[test]
        fn write_synced_should_truncate_the_file() {
            let platform = test_platform();
            write(&platform.fs, "/a", "long content");

            write_synced(platform.fs(), Path::new("/a"), b"new").unwrap();

            assert_eq!(platform.fs.read_to_string("/a").unwrap(), "new");
        }

        #[test]
        fn write_synced_failures_should_fail() {
            for op in [FsOp::Open, FsOp::Write, FsOp::SyncAll] {
                let platform = test_platform();
                platform.fs.set_io_error(op, "/a", ErrorKind::Other);

                let result = write_synced(platform.fs(), Path::new("/a"), b"x");

                assert!(result.is_err(), "{op:?}");
            }
        }
    }

    mod sync_parents {
        use super::*;

        #[test]
        fn sync_parents_should_sync_each_directory_once_in_order() {
            // GIVEN: paths of two directories, one repeated
            let platform = test_platform();
            platform.fs.create_dir_all("/a/b").unwrap();
            platform.fs.create_dir("/c").unwrap();
            platform
                .fs
                .set_io_errors(FsOp::SyncDir, "/a/b", [None, Some(ErrorKind::Other)]);

            // WHEN
            let result = sync_parents(
                platform.fs(),
                &[Path::new("/a/b/x"), Path::new("/c/y"), Path::new("/a/b/z")],
            );

            // THEN: the directory /a/b is synced only once
            result.unwrap();
        }

        #[test]
        fn sync_parents_relative_path_should_sync_the_current_dir() {
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::SyncDir, "/", ErrorKind::Other);

            let result = sync_parents(platform.fs(), &[Path::new("file")]);

            assert!(result.is_err());
        }

        #[test]
        fn sync_parents_failure_should_fail() {
            let platform = test_platform();
            platform.fs.create_dir("/a").unwrap();
            platform
                .fs
                .set_io_error(FsOp::SyncDir, "/a", ErrorKind::Other);

            let error = sync_parents(platform.fs(), &[Path::new("/a/b")]).unwrap_err();

            let path = platform.fs.normalize_path("/a").unwrap();
            assert!(error.description.contains(path.to_str().unwrap()));
        }

        #[test]
        fn sync_parents_missing_dir_should_fail() {
            let platform = test_platform();

            sync_parents(platform.fs(), &[Path::new("/missing/b")]).unwrap_err();
        }
    }

    mod copy_durable {
        use super::*;

        #[test]
        fn copy_durable_should_replace_the_target_with_the_whole_copy_after_a_crash() {
            // GIVEN: a synced source and target
            let platform = strict(test_platform());
            platform.fs.create_dir_all("/tmp").unwrap();
            platform.fs.write("/source", "new").unwrap();
            platform.fs.write("/target", "old").unwrap();
            platform.fs.sync();

            // WHEN
            copy_durable(
                platform.fs(),
                Path::new("/source"),
                Path::new("/target"),
                Path::new("/tmp/copy"),
            )
            .unwrap();
            platform.fs.crash();

            // THEN
            assert_eq!(platform.fs.read_to_string("/target").unwrap(), "new");
            assert!(!platform.fs.exists("/tmp/copy").unwrap());
        }

        #[test]
        fn copy_durable_failing_sync_should_keep_the_target() {
            // GIVEN
            let platform = strict(test_platform());
            platform.fs.write("/source", "new").unwrap();
            platform.fs.write("/target", "old").unwrap();
            platform.fs.sync();
            platform
                .fs
                .set_io_error(FsOp::SyncAll, "/copy", ErrorKind::Other);

            // WHEN
            let result = copy_durable(
                platform.fs(),
                Path::new("/source"),
                Path::new("/target"),
                Path::new("/copy"),
            );

            // THEN
            result.unwrap_err();
            assert_eq!(platform.fs.read_to_string("/target").unwrap(), "old");
        }
    }

    mod remove_file_durable {
        use super::*;

        #[test]
        fn remove_file_durable_should_survive_a_crash() {
            // GIVEN
            let platform = strict(test_platform());
            platform.fs.create_dir_all("/a").unwrap();
            platform.fs.write("/a/f", "content").unwrap();
            platform.fs.sync();

            // WHEN
            remove_file_durable(platform.fs(), Path::new("/a/f")).unwrap();
            platform.fs.crash();

            // THEN
            assert!(!platform.fs.exists("/a/f").unwrap());
        }

        #[test]
        fn remove_file_durable_should_make_an_earlier_unsynced_removal_durable() {
            // GIVEN: a removal that was not synced
            let platform = strict(test_platform());
            platform.fs.create_dir_all("/a").unwrap();
            platform.fs.write("/a/f", "content").unwrap();
            platform.fs.sync();
            platform.fs.remove_file("/a/f").unwrap();

            // WHEN
            remove_file_durable(platform.fs(), Path::new("/a/f")).unwrap();
            platform.fs.crash();

            // THEN
            assert!(!platform.fs.exists("/a/f").unwrap());
        }

        #[test]
        fn remove_file_durable_in_a_missing_dir_should_be_fine() {
            // GIVEN
            let platform = strict(test_platform());

            // WHEN
            let result = remove_file_durable(platform.fs(), Path::new("/a/f"));

            // THEN
            assert!(result.is_ok());
        }
    }

    mod rename_durable {
        use super::*;

        #[test]
        fn rename_durable_should_survive_a_crash() {
            // GIVEN: a synced file
            let platform = strict(test_platform());
            platform.fs.create_dir_all("/a").unwrap();
            platform.fs.create_dir_all("/b").unwrap();
            platform.fs.write("/a/f", "content").unwrap();
            platform.fs.sync();

            // WHEN: it is renamed to another directory and the system crashes
            rename_durable(platform.fs(), Path::new("/a/f"), Path::new("/b/f")).unwrap();
            platform.fs.crash();

            // THEN: it is only under the new name
            assert!(!platform.fs.exists("/a/f").unwrap());
            assert_eq!(platform.fs.read_to_string("/b/f").unwrap(), "content");
        }

        #[test]
        fn rename_durable_should_not_lose_the_file_when_syncing_the_source_fails() {
            // GIVEN: a synced file
            let platform = strict(test_platform());
            platform.fs.create_dir_all("/a").unwrap();
            platform.fs.create_dir_all("/b").unwrap();
            platform.fs.write("/a/f", "content").unwrap();
            platform.fs.sync();
            platform
                .fs
                .set_io_error(FsOp::SyncDir, "/a", ErrorKind::Other);

            // WHEN: the old name cannot be made durable and the system crashes
            rename_durable(platform.fs(), Path::new("/a/f"), Path::new("/b/f")).unwrap_err();
            platform.fs.crash();

            // THEN: it has both names
            assert_eq!(platform.fs.read_to_string("/a/f").unwrap(), "content");
            assert_eq!(platform.fs.read_to_string("/b/f").unwrap(), "content");
        }

        #[test]
        fn rename_durable_rename_failure_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/a", "1");
            platform.fs.set_io_error(FsOp::Rename, "", ErrorKind::Other);

            rename_durable(platform.fs(), Path::new("/a"), Path::new("/b")).unwrap_err();

            assert!(platform.fs.exists("/a").unwrap());
        }

        #[test]
        fn rename_durable_sync_failure_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/a", "1");
            platform
                .fs
                .set_io_error(FsOp::SyncDir, "/", ErrorKind::Other);

            rename_durable(platform.fs(), Path::new("/a"), Path::new("/b")).unwrap_err();
        }
    }

    mod remove_any {
        use super::*;

        #[test]
        fn remove_any_should_remove_a_file_a_dir_and_ignore_a_missing_path() {
            let platform = test_platform();
            write(&platform.fs, "/file", "1");
            write(&platform.fs, "/dir/file", "1");

            remove_any(platform.fs(), Path::new("/file")).unwrap();
            remove_any(platform.fs(), Path::new("/dir")).unwrap();
            remove_any(platform.fs(), Path::new("/missing")).unwrap();

            assert!(!platform.fs.exists("/file").unwrap());
            assert!(!platform.fs.exists("/dir").unwrap());
        }

        #[test]
        fn remove_any_failures_should_fail() {
            let platform = test_platform();
            write(&platform.fs, "/file", "1");
            write(&platform.fs, "/dir/file", "1");
            platform
                .fs
                .set_io_error(FsOp::Remove, "/file", ErrorKind::Other);
            platform
                .fs
                .set_io_error(FsOp::Remove, "/dir", ErrorKind::Other);
            platform
                .fs
                .set_io_error(FsOp::Metadata, "/denied", ErrorKind::PermissionDenied);

            remove_any(platform.fs(), Path::new("/file")).unwrap_err();
            remove_any(platform.fs(), Path::new("/dir")).unwrap_err();
            remove_any(platform.fs(), Path::new("/denied")).unwrap_err();
        }
    }

    mod is_not_found {
        use super::*;

        #[test]
        fn is_not_found_should_match_only_a_missing_path() {
            let platform = test_platform();
            platform
                .fs
                .set_io_error(FsOp::Open, "/denied", ErrorKind::PermissionDenied);

            let missing = platform.fs.read("/missing").unwrap_err();
            let denied = platform.fs.read("/denied").unwrap_err();

            assert!(is_not_found(&missing));
            assert!(!is_not_found(&denied));
            assert!(!is_not_found(&agplatform::Error::fs("other")));
        }
    }

    mod swap_marker {
        use super::*;

        #[test]
        fn swap_marker_should_append_a_suffix_to_the_temp_name() {
            assert_eq!(
                swap_marker(Path::new("/swap/db.bak")),
                Path::new("/swap/db.bak.swapping")
            );
        }
    }

    /// The entries `x` and `y` holding `x` and `y`, files or directories with
    /// a file `f`, and `temp` next to a directory `swap` that exists.
    fn pair(dirs: bool) -> TestPlatform {
        let platform = test_platform();
        platform.fs.create_dir("/swap").unwrap();

        for name in ["x", "y"] {
            if dirs {
                write(&platform.fs, &format!("/{name}/f"), name);
            } else {
                write(&platform.fs, &format!("/{name}"), name);
            }
        }

        strict(platform)
    }

    fn held(platform: &TestPlatform, dirs: bool) -> (String, String) {
        let read = |name: &str| {
            let path = if dirs {
                format!("/{name}/f")
            } else {
                format!("/{name}")
            };

            platform.fs.read_to_string(path).unwrap()
        };

        (read("x"), read("y"))
    }

    const X: &str = "/x";
    const Y: &str = "/y";
    const TEMP: &str = "/swap/temp";
    const CALLS: [FsOp; 8] = [
        FsOp::Rename,
        FsOp::SyncDir,
        FsOp::CreateDir,
        FsOp::Open,
        FsOp::Write,
        FsOp::SyncAll,
        FsOp::Remove,
        FsOp::Metadata,
    ];

    mod swap_entries {
        use super::*;

        #[test]
        fn swap_entries_relative_paths_should_move_a_single_entry() {
            // GIVEN
            let platform = test_platform();
            platform.fs.write("x", "x").unwrap();

            // WHEN
            let result = swap_entries(
                platform.fs(),
                Path::new("x"),
                Path::new("y"),
                Path::new("temp"),
            );

            // THEN
            assert!(result.is_ok(), "{result:?}");
            assert_eq!(platform.fs.read_to_string("y").unwrap(), "x");
        }

        #[test]
        fn swap_entries_should_exchange_files_and_dirs() {
            for dirs in [false, true] {
                let platform = pair(dirs);

                swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP)).unwrap();

                assert_eq!(held(&platform, dirs), ("y".to_string(), "x".to_string()));
                assert!(!platform.fs.exists(TEMP).unwrap());
                assert!(!platform.fs.exists(swap_marker(Path::new(TEMP))).unwrap());
            }
        }

        #[test]
        fn swap_entries_should_survive_a_crash_after_it() {
            for dirs in [false, true] {
                let platform = pair(dirs);
                swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP)).unwrap();

                platform.fs.crash();

                assert_eq!(held(&platform, dirs), ("y".to_string(), "x".to_string()));
            }
        }

        #[test]
        fn swap_entries_leftover_with_marker_and_only_temp_should_restore_it_as_the_first() {
            // GIVEN: a swap that stopped with both names gone
            let platform = test_platform();
            write(&platform.fs, TEMP, "x");
            write(&platform.fs, "/swap/temp.swapping", "");

            // WHEN
            finish_swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP))
                .unwrap();

            // THEN
            assert_eq!(platform.fs.read_to_string(X).unwrap(), "x");
            assert!(!platform.fs.exists(TEMP).unwrap());
            assert!(!platform.fs.exists(swap_marker(Path::new(TEMP))).unwrap());
        }

        #[test]
        fn swap_entries_leftover_without_marker_and_only_the_first_should_restore_temp_as_the_second()
         {
            let platform = test_platform();
            write(&platform.fs, X, "x");
            write(&platform.fs, TEMP, "y");

            finish_swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP))
                .unwrap();

            assert_eq!(platform.fs.read_to_string(Y).unwrap(), "y");
            assert!(!platform.fs.exists(TEMP).unwrap());
        }

        #[test]
        fn swap_entries_leftover_with_marker_and_only_temp_failing_move_should_fail() {
            let platform = test_platform();
            write(&platform.fs, TEMP, "x");
            write(&platform.fs, "/swap/temp.swapping", "");
            platform.fs.set_io_error(FsOp::Rename, "", ErrorKind::Other);

            finish_swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP))
                .unwrap_err();
        }

        #[test]
        fn swap_entries_leftover_without_marker_and_only_the_first_failing_move_should_fail() {
            let platform = test_platform();
            write(&platform.fs, X, "x");
            write(&platform.fs, TEMP, "y");
            platform.fs.set_io_error(FsOp::Rename, "", ErrorKind::Other);

            finish_swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP))
                .unwrap_err();
        }

        #[test]
        fn swap_entries_with_the_second_missing_should_move_the_first() {
            let platform = test_platform();
            write(&platform.fs, "/x", "x");

            swap_entries(
                platform.fs(),
                Path::new(X),
                Path::new("/new/y"),
                Path::new(TEMP),
            )
            .unwrap();

            assert!(!platform.fs.exists("/x").unwrap());
            assert_eq!(platform.fs.read_to_string("/new/y").unwrap(), "x");
        }

        #[test]
        fn swap_entries_with_the_first_missing_should_move_the_second() {
            let platform = test_platform();
            write(&platform.fs, "/y", "y");

            swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP)).unwrap();

            assert!(!platform.fs.exists("/y").unwrap());
            assert_eq!(platform.fs.read_to_string("/x").unwrap(), "y");
        }

        #[test]
        fn swap_entries_with_both_sides_missing_should_do_nothing() {
            let platform = test_platform();

            swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP)).unwrap();

            assert!(!platform.fs.exists("/swap").unwrap());
        }

        #[test]
        fn swap_entries_should_finish_a_leftover_first() {
            // GIVEN: a swap that stopped after its first step
            let platform = pair(false);
            platform.fs.rename(X, TEMP).unwrap();
            platform.fs.write(swap_marker(Path::new(TEMP)), "").unwrap();

            // WHEN
            swap_entries(platform.fs(), Path::new(X), Path::new(Y), Path::new(TEMP)).unwrap();

            // THEN: it was completed, then the entries swapped again
            assert_eq!(held(&platform, false), ("x".to_string(), "y".to_string()));
        }

        #[test]
        fn swap_entries_should_be_recoverable_after_a_failure_or_crash_at_every_call() {
            for dirs in [false, true] {
                for op in CALLS {
                    for before in 0..40 {
                        // GIVEN: a call that fails
                        let platform = pair(dirs);
                        fault(&platform, op, before);

                        // WHEN: the swap fails there and the system crashes
                        let result = swap_entries(
                            platform.fs(),
                            Path::new(X),
                            Path::new(Y),
                            Path::new(TEMP),
                        );
                        platform.fs.crash();
                        platform.fs.clear_faults();

                        // THEN: the next start completes or undoes the swap
                        let name = format!("{dirs} {op:?} {before}");
                        finish_swap_entries(
                            platform.fs(),
                            Path::new(X),
                            Path::new(Y),
                            Path::new(TEMP),
                        )
                        .unwrap();
                        let (x, y) = held(&platform, dirs);
                        assert!(
                            (x.as_str(), y.as_str()) == ("x", "y")
                                || (x.as_str(), y.as_str()) == ("y", "x"),
                            "{name}: {x} {y}"
                        );
                        assert!(!platform.fs.exists(TEMP).unwrap(), "{name}");
                        assert!(
                            !platform.fs.exists(swap_marker(Path::new(TEMP))).unwrap(),
                            "{name}"
                        );

                        if result.is_ok() {
                            assert_eq!((x.as_str(), y.as_str()), ("y", "x"), "{name}");
                            break;
                        }
                    }
                }
            }
        }

        #[test]
        fn swap_entries_recovery_interrupted_at_every_call_should_be_recoverable() {
            for dirs in [false, true] {
                for first in [FsOp::Rename, FsOp::SyncDir, FsOp::SyncAll] {
                    for before in 0..12 {
                        let mut swapped = false;

                        for op in CALLS {
                            for again in 0..12 {
                                // GIVEN: a swap interrupted by a crash, its recovery too
                                let platform = pair(dirs);
                                fault(&platform, first, before);
                                swapped = swap_entries(
                                    platform.fs(),
                                    Path::new(X),
                                    Path::new(Y),
                                    Path::new(TEMP),
                                )
                                .is_ok();
                                platform.fs.crash();
                                platform.fs.clear_faults();
                                fault(&platform, op, again);
                                let recovered = finish_swap_entries(
                                    platform.fs(),
                                    Path::new(X),
                                    Path::new(Y),
                                    Path::new(TEMP),
                                );
                                platform.fs.crash();
                                platform.fs.clear_faults();

                                // WHEN: the recovery runs once more
                                finish_swap_entries(
                                    platform.fs(),
                                    Path::new(X),
                                    Path::new(Y),
                                    Path::new(TEMP),
                                )
                                .unwrap();

                                // THEN: nothing was lost
                                let name = format!("{dirs} {first:?} {before} {op:?} {again}");
                                let (x, y) = held(&platform, dirs);
                                assert!(
                                    (x.as_str(), y.as_str()) == ("x", "y")
                                        || (x.as_str(), y.as_str()) == ("y", "x"),
                                    "{name}: {x} {y}"
                                );
                                assert!(!platform.fs.exists(TEMP).unwrap(), "{name}");

                                if recovered.is_ok() {
                                    break;
                                }
                            }
                        }

                        if swapped {
                            break;
                        }
                    }
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    mod process_memory {
        use super::*;

        #[test]
        fn process_memory_should_return_the_resident_set_in_bytes() {
            let platform = test_platform();
            write(
                &platform.fs,
                "/proc/self/status",
                "Name:\tx\nVmRSS:\t   2048 kB\nThreads:\t1\n",
            );

            assert_eq!(process_memory(platform.fs()), 2048 * 1024);
        }

        #[test]
        fn process_memory_missing_status_should_be_zero() {
            let platform = test_platform();

            assert_eq!(process_memory(platform.fs()), 0);
        }

        #[test]
        fn process_memory_without_vmrss_should_be_zero() {
            let platform = test_platform();
            write(&platform.fs, "/proc/self/status", "Name:\tx\n");

            assert_eq!(process_memory(platform.fs()), 0);
        }

        #[test]
        fn process_memory_invalid_value_should_be_zero() {
            let platform = test_platform();
            write(&platform.fs, "/proc/self/status", "VmRSS:\tmany kB\n");

            assert_eq!(process_memory(platform.fs()), 0);
        }

        #[test]
        fn process_memory_empty_value_should_be_zero() {
            let platform = test_platform();
            write(&platform.fs, "/proc/self/status", "VmRSS:");

            assert_eq!(process_memory(platform.fs()), 0);
        }
    }

    mod log_migration {
        use super::*;

        #[test]
        fn log_migration_should_report_the_conversion_only_once() {
            // GIVEN
            let platform = std::sync::Arc::new(test_platform());
            let name = "/v1.agdb";
            platform
                .fs
                .write(name, include_bytes!("../../agdb/tests/test_db_v1.agdb"))
                .unwrap();
            let open = || {
                agdb::DbImpl::with_data(
                    agdb::FileStorageMemoryMappedImpl::with_platform(platform.clone(), name)
                        .unwrap(),
                )
                .unwrap()
            };
            let db = open();

            // WHEN
            log_migration(name, &db);

            // THEN
            assert_eq!(db.migration().map(|m| m.fixed.len()), Some(3));
            drop(db);
            let db = open();
            log_migration(name, &db);
            assert_eq!(db.migration(), None);
        }
    }

    mod unix_secs {
        use super::*;

        use agplatform::TestClock;

        #[test]
        fn unix_secs_should_return_the_seconds_since_the_epoch() {
            let clock = TestClock::new();
            clock.advance(std::time::Duration::from_millis(7_900));

            assert_eq!(unix_secs(&clock).unwrap(), 7);
        }

        #[test]
        fn unix_secs_at_epoch_should_be_zero() {
            assert_eq!(unix_secs(&TestClock::new()).unwrap(), 0);
        }

        #[test]
        fn unix_secs_clock_before_the_epoch_should_fail() {
            let clock = TestClock::new();
            clock.set_now(UNIX_EPOCH - std::time::Duration::from_secs(1));

            unix_secs(&clock).unwrap_err();
        }

        #[test]
        fn unix_secs_of_os_clock_should_be_after_2020() {
            assert!(unix_secs(&agplatform::ClockImpl).unwrap() > 1_600_000_000);
        }
    }

    mod now_secs {
        use super::*;
        use agplatform::TestClock;

        #[test]
        fn now_secs_should_return_the_seconds_since_the_epoch() {
            let clock = TestClock::new();
            clock.advance(std::time::Duration::from_millis(7_900));

            assert_eq!(now_secs(&clock), 7);
        }

        #[test]
        fn now_secs_clock_before_the_epoch_should_be_zero() {
            let clock = TestClock::new();
            clock.set_now(UNIX_EPOCH - std::time::Duration::from_secs(1));

            assert_eq!(now_secs(&clock), 0);
        }
    }

    mod unquote {
        use super::*;

        #[test]
        fn unquote_should_strip_the_quotes_around_the_value() {
            assert_eq!(unquote("\"token\""), "token");
            assert_eq!(unquote("token"), "token");
        }
    }

    mod required_role {
        use super::*;
        use agdb::QueryBuilder;

        fn role(query: impl Into<QueryType>) -> DbUserRole {
            required_role(&Queries(vec![query.into()]))
        }

        #[test]
        fn required_role_of_modifying_queries_should_be_write() {
            let queries: Vec<QueryType> = vec![
                QueryBuilder::insert().aliases("a").ids(1).query().into(),
                QueryBuilder::insert().edges().from(1).to(2).query().into(),
                QueryBuilder::insert().index("k").query().into(),
                QueryBuilder::insert().nodes().count(1).query().into(),
                QueryBuilder::insert()
                    .values_uniform([("k", 1).into()])
                    .ids(1)
                    .query()
                    .into(),
                QueryBuilder::remove().ids(1).query().into(),
                QueryBuilder::remove().aliases("a").query().into(),
                QueryBuilder::remove().index("k").query().into(),
                QueryBuilder::remove().values("k").ids(1).query().into(),
            ];

            for query in queries {
                assert_eq!(role(query), DbUserRole::Write);
            }
        }

        #[test]
        fn required_role_of_reading_queries_should_be_read() {
            assert_eq!(
                role(QueryBuilder::select().node_count().query()),
                DbUserRole::Read
            );
        }

        #[test]
        fn required_role_of_mixed_queries_should_be_write() {
            let queries = Queries(vec![
                QueryBuilder::select().node_count().query().into(),
                QueryBuilder::insert().nodes().count(1).query().into(),
            ]);

            assert_eq!(required_role(&queries), DbUserRole::Write);
        }

        #[test]
        fn required_role_of_no_queries_should_be_read() {
            assert_eq!(required_role(&Queries(vec![])), DbUserRole::Read);
        }
    }

    mod write_timestamp {
        use super::*;

        #[test]
        fn write_timestamp_should_be_utc_iso_8601() {
            let mut ts = String::new();

            write_timestamp(
                &mut ts,
                UNIX_EPOCH + std::time::Duration::from_secs(86_400 + 3_661),
            );

            assert_eq!(ts, "1970-01-02T01:01:01Z");
        }

        #[test]
        fn write_timestamp_before_the_epoch_should_be_epoch() {
            let mut ts = String::new();

            write_timestamp(&mut ts, UNIX_EPOCH - std::time::Duration::from_secs(1));

            assert_eq!(ts, "1970-01-01T00:00:00Z");
        }
    }

    mod secs_to_datetime {
        use super::*;

        #[test]
        fn secs_to_datetime_epoch_should_be_1970() {
            assert_eq!(secs_to_datetime(0), (1970, 1, 1, 0, 0, 0));
        }

        #[test]
        fn secs_to_datetime_known_date_should_be_converted() {
            assert_eq!(secs_to_datetime(1704067200), (2024, 1, 1, 0, 0, 0));
        }

        #[test]
        fn secs_to_datetime_leap_day_should_be_converted() {
            assert_eq!(secs_to_datetime(1709164800), (2024, 2, 29, 0, 0, 0));
        }
    }

    mod format_unix_timestamp {
        use super::*;

        #[test]
        fn format_unix_timestamp_should_format_a_known_date() {
            assert_eq!(format_unix_timestamp(1704067200), "2024-01-01T00:00:00Z");
        }
    }
}
