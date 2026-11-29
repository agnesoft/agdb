#![cfg(test)]

use crate::DbError;
use crate::DbErrorType;
use crate::MemoryStorage;
use crate::StorageData;
use crate::storage::DEFAULT_OVERLAY_LIMIT;
use crate::storage::StorageSlice;
use std::cell::Cell;

thread_local! {
    static READS_LEFT: Cell<u64> = const { Cell::new(u64::MAX) };
    static OVERLAY_LIMIT: Cell<u64> = const { Cell::new(DEFAULT_OVERLAY_LIMIT) };
}

/// WHY: reads of the storage are the only way a query can hit an I/O error
/// in memory so the Nth read of the thread is made to fail.
pub(crate) struct FaultyStorage {
    memory: MemoryStorage,
}

/// Makes the storage reads of this thread fail after `reads` successful ones.
pub(crate) fn fail_reads_after(reads: u64) {
    READS_LEFT.with(|left| left.set(reads));
}

pub(crate) fn set_overlay_limit(limit: u64) {
    OVERLAY_LIMIT.with(|cell| cell.set(limit));
}

impl StorageData for FaultyStorage {
    fn backup(&self, name: &str) -> Result<(), DbError> {
        self.memory.backup(name)
    }

    fn copy(&self, name: &str) -> Result<Self, DbError> {
        self.memory.copy(name).map(|memory| Self { memory })
    }

    fn len(&self) -> u64 {
        self.memory.len()
    }

    fn name(&self) -> &str {
        self.memory.name()
    }

    fn new(name: &str) -> Result<Self, DbError> {
        MemoryStorage::new(name).map(|memory| Self { memory })
    }

    fn read(&'_ self, pos: u64, value_len: u64) -> Result<StorageSlice<'_>, DbError> {
        let fail = READS_LEFT.with(|left| {
            let count = left.get();
            left.set(count.saturating_sub(1));
            count == 0
        });

        if fail {
            return Err(DbError::storage(
                DbErrorType::NotAllowed,
                "injected read failure",
            ));
        }

        self.memory.read(pos, value_len)
    }

    fn overlay_limit(&self) -> u64 {
        OVERLAY_LIMIT.with(Cell::get)
    }

    fn rename(&mut self, new_name: &str) -> Result<(), DbError> {
        self.memory.rename(new_name)
    }

    fn resize(&mut self, new_len: u64) -> Result<(), DbError> {
        self.memory.resize(new_len)
    }

    fn write(&mut self, pos: u64, bytes: &[u8]) -> Result<(), DbError> {
        self.memory.write(pos, bytes)
    }
}
