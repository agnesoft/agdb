use crate::DbError;
use std::collections::HashMap;
use std::hash::BuildHasherDefault;
use std::hash::Hasher;
use std::sync::RwLock;
use std::sync::RwLockWriteGuard;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::AtomicU64;
use std::sync::atomic::AtomicUsize;
use std::sync::atomic::Ordering;

pub(crate) const CACHE_PAGE_SIZE: u64 = 4096;

const FIBONACCI: u64 = 0x9e37_79b9_7f4a_7c15;

const SHARDS: usize = 16;

const MIN_SHARD_PAGES: u64 = 64;

#[derive(Default)]
struct PageHasher(u64);

impl Hasher for PageHasher {
    fn finish(&self) -> u64 {
        // WHY: the map takes the low bits, zero for pages stepping by a power of two.
        self.0 ^ (self.0 >> 32)
    }

    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.0 = (self.0.rotate_left(8) ^ u64::from(byte)).wrapping_mul(FIBONACCI);
        }
    }

    fn write_u64(&mut self, page: u64) {
        self.0 = page.wrapping_mul(FIBONACCI);
    }
}

/// The pages of one shard, evicted by the clock (second chance) algorithm:
/// a hit only sets the reference bit of its page, so that it can be read
/// by many readers at once.
pub(crate) struct PageCache {
    buffer: Vec<u8>,
    pages: Vec<u64>,
    referenced: Vec<AtomicBool>,
    map: HashMap<u64, u32, BuildHasherDefault<PageHasher>>,
    free: Vec<u32>,
    hand: u32,
}

impl PageCache {
    pub(crate) fn new(capacity: u64) -> Option<Self> {
        let slots = (capacity / CACHE_PAGE_SIZE).min(u64::from(u32::MAX)) as u32;

        if slots == 0 {
            return None;
        }

        Some(Self {
            buffer: vec![0; slots as usize * CACHE_PAGE_SIZE as usize],
            pages: vec![u64::MAX; slots as usize],
            referenced: (0..slots).map(|_| AtomicBool::new(false)).collect(),
            map: HashMap::with_capacity_and_hasher(slots as usize, BuildHasherDefault::default()),
            free: (0..slots).rev().collect(),
            hand: 0,
        })
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.free = (0..self.pages.len() as u32).rev().collect();
    }

    pub(crate) fn get(&self, page: u64) -> Option<&[u8]> {
        let slot = *self.map.get(&page)?;
        let referenced = &self.referenced[slot as usize];

        // WHY: a store only if needed, so that readers of a hot page do not keep
        // writing its cache line.
        if !referenced.load(Ordering::Relaxed) {
            referenced.store(true, Ordering::Relaxed);
        }

        Some(self.bytes(slot))
    }

    pub(crate) fn insert(&mut self, page: u64, bytes: &[u8]) {
        let slot = match self.map.get(&page) {
            Some(&slot) => slot,
            None => {
                let slot = self.free.pop().unwrap_or_else(|| self.evict());
                self.pages[slot as usize] = page;
                self.referenced[slot as usize].store(false, Ordering::Relaxed);
                self.map.insert(page, slot);
                slot
            }
        };

        let start = slot as usize * CACHE_PAGE_SIZE as usize;
        let buffer = &mut self.buffer[start..start + CACHE_PAGE_SIZE as usize];
        buffer[..bytes.len()].copy_from_slice(bytes);
        buffer[bytes.len()..].fill(0);
    }

    pub(crate) fn invalidate(&mut self, pos: u64, end: u64) {
        if end <= pos || self.map.is_empty() {
            return;
        }

        let first = pos / CACHE_PAGE_SIZE;
        let last = (end - 1) / CACHE_PAGE_SIZE;

        if last - first < self.map.len() as u64 {
            for page in first..=last {
                self.remove(page);
            }
        } else {
            let pages: Vec<u64> = self
                .map
                .keys()
                .copied()
                .filter(|page| (first..=last).contains(page))
                .collect();

            for page in pages {
                self.remove(page);
            }
        }
    }

    fn bytes(&self, slot: u32) -> &[u8] {
        let start = slot as usize * CACHE_PAGE_SIZE as usize;
        &self.buffer[start..start + CACHE_PAGE_SIZE as usize]
    }

    fn evict(&mut self) -> u32 {
        loop {
            let slot = self.hand;
            self.hand = (self.hand + 1) % self.pages.len() as u32;

            if !self.referenced[slot as usize].swap(false, Ordering::Relaxed) {
                self.map.remove(&self.pages[slot as usize]);
                return slot;
            }
        }
    }

    fn remove(&mut self, page: u64) {
        if let Some(slot) = self.map.remove(&page) {
            self.free.push(slot);
        }
    }
}

/// The page cache shared by the writer and the readers of a file, in
/// shards each behind its own lock.
pub(crate) struct PageCaches {
    shards: Box<[RwLock<Option<PageCache>>]>,
    // WHY: 0 without a cache. Read after `seq` (and stored before it) so that a reader
    // seeing the current `seq` also uses the current shards.
    active: AtomicUsize,
    // WHY: odd while the writer writes the file and changes with every write, so a reader
    // does not cache a page that a write overlapped.
    seq: AtomicU64,
}

impl PageCaches {
    pub(crate) fn new() -> Self {
        Self {
            shards: (0..SHARDS).map(|_| RwLock::new(None)).collect(),
            active: AtomicUsize::new(0),
            seq: AtomicU64::new(0),
        }
    }

    pub(crate) fn is_active(&self) -> bool {
        self.active.load(Ordering::Relaxed) != 0
    }

    /// Replaces the cache with one of `capacity` bytes, none if `None` or
    /// below a page. Only the writer sets it.
    pub(crate) fn set(&self, capacity: Option<u64>) {
        let slots = capacity.map_or(0, |capacity| capacity / CACHE_PAGE_SIZE);
        let active = (slots / MIN_SHARD_PAGES).clamp(1, SHARDS as u64) as usize;
        let active = if slots == 0 { 0 } else { active };
        self.seq.fetch_add(1, Ordering::AcqRel);

        for (shard, cache) in self.shards.iter().enumerate() {
            let pages = if shard < active {
                slots / active as u64 + u64::from((shard as u64) < slots % active as u64)
            } else {
                0
            };
            *write(cache) = PageCache::new(pages * CACHE_PAGE_SIZE);
        }

        self.active.store(active, Ordering::Release);
        self.seq.fetch_add(1, Ordering::AcqRel);
    }

    /// Runs the write `f` of the file bytes `pos..end`, removing the pages
    /// it overlaps from the cache.
    pub(crate) fn write<T>(&self, pos: u64, end: u64, f: impl FnOnce() -> T) -> T {
        // WHY: only the writer sets the cache, so it cannot appear meanwhile.
        let active = self.active.load(Ordering::Relaxed);

        if active == 0 {
            return f();
        }

        self.seq.fetch_add(1, Ordering::AcqRel);
        let result = f();

        if pos < end {
            let (first, last) = (pos / CACHE_PAGE_SIZE, (end - 1) / CACHE_PAGE_SIZE);

            if last - first < SHARDS as u64 {
                for page in first..=last {
                    for cache in write(&self.shards[shard(page, active)]).iter_mut() {
                        cache.remove(page);
                    }
                }
            } else {
                for cache in &self.shards[..active] {
                    for cache in write(cache).iter_mut() {
                        cache.invalidate(pos, end);
                    }
                }
            }
        }

        self.seq.fetch_add(1, Ordering::AcqRel);
        result
    }

    /// Reads the file bytes at `pos` into `buffer` page by page from the
    /// cache, reading the missing pages by `read_file` and caching them.
    pub(crate) fn read(
        &self,
        pos: u64,
        buffer: &mut [u8],
        read_file: impl Fn(u64, &mut [u8]) -> Result<(), DbError>,
    ) -> Result<(), DbError> {
        let seq = self.seq.load(Ordering::Acquire);
        let active = self.active.load(Ordering::Acquire);

        if active == 0 {
            return read_file(pos, buffer);
        }

        let end = pos + buffer.len() as u64;
        let mut page_buffer = Vec::new();

        for page in pos / CACHE_PAGE_SIZE..=(end - 1) / CACHE_PAGE_SIZE {
            let page_pos = page * CACHE_PAGE_SIZE;
            let from = pos.max(page_pos);
            let to = end.min(page_pos + CACHE_PAGE_SIZE);
            let target = &mut buffer[(from - pos) as usize..(to - pos) as usize];
            let in_page = (from - page_pos) as usize..(to - page_pos) as usize;
            let cache = &self.shards[shard(page, active)];

            let poisoned = match cache.read() {
                Ok(guard) => {
                    if let Some(bytes) = guard.as_ref().and_then(|cache| cache.get(page)) {
                        target.copy_from_slice(&bytes[in_page]);
                        continue;
                    }
                    false
                }
                Err(_) => true,
            };

            if poisoned {
                drop(write(cache));
            }

            page_buffer.resize(CACHE_PAGE_SIZE as usize, 0);
            read_file(page_pos, &mut page_buffer)?;
            target.copy_from_slice(&page_buffer[in_page]);

            if seq.is_multiple_of(2) {
                let mut cache = write(cache);

                // WHY: checked under the shard lock that the writer takes to remove the
                // pages it wrote, so a page read before that write is never cached after it.
                if self.seq.load(Ordering::Acquire) == seq
                    && let Some(cache) = cache.as_mut()
                {
                    cache.insert(page, &page_buffer);
                }
            }
        }

        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn poison(&self) {
        let _ = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _guards: Vec<_> =
                        self.active_shards().map(|s| s.write().unwrap()).collect();
                    panic!("poison");
                })
                .join()
        });
    }

    #[cfg(test)]
    pub(crate) fn is_poisoned(&self) -> bool {
        self.active_shards().any(RwLock::is_poisoned)
    }

    #[cfg(test)]
    fn active_shards(&self) -> impl Iterator<Item = &RwLock<Option<PageCache>>> {
        self.shards[..self.active.load(Ordering::Acquire)].iter()
    }
}

fn shard(page: u64, active: usize) -> usize {
    ((page.wrapping_mul(FIBONACCI) >> 32) % active as u64) as usize
}

fn write(cache: &RwLock<Option<PageCache>>) -> RwLockWriteGuard<'_, Option<PageCache>> {
    cache.write().unwrap_or_else(|poisoned| {
        cache.clear_poison();
        let mut cache = poisoned.into_inner();

        if let Some(cache) = cache.as_mut() {
            cache.clear();
        }

        cache
    })
}

impl Default for PageCaches {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE: usize = CACHE_PAGE_SIZE as usize;

    fn page(byte: u8) -> Vec<u8> {
        vec![byte; PAGE]
    }

    fn cached(cache: &PageCache, page: u64) -> Option<u8> {
        cache.get(page).map(|bytes| bytes[0])
    }

    mod page_hasher {
        use super::*;

        mod hasher {
            use super::*;

            mod finish {
                use super::*;

                #[test]
                fn finish_should_spread_bytes_and_pages() {
                    let mut bytes = PageHasher::default();
                    let mut other = PageHasher::default();
                    let mut page = PageHasher::default();

                    bytes.write(&[1, 2]);
                    other.write(&[2, 1]);
                    page.write_u64(1);

                    assert_ne!(bytes.finish(), other.finish());
                    assert_eq!(page.finish(), FIBONACCI ^ (FIBONACCI >> 32));
                }

                #[test]
                fn finish_should_spread_pages_stepping_by_power_of_two_over_low_bits() {
                    let buckets = (0..256_u64)
                        .map(|page| {
                            let mut hasher = PageHasher::default();
                            hasher.write_u64(page << 20);
                            hasher.finish() & 0xff
                        })
                        .collect::<std::collections::HashSet<_>>();

                    assert!(128 < buckets.len(), "{}", buckets.len());
                }
            }
        }
    }

    mod page_cache {
        use super::*;

        #[test]
        fn page_cache_should_evict_unreferenced_page_when_full() {
            let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE).unwrap();
            cache.insert(0, &page(1));
            cache.insert(1, &page(2));
            cache.get(0);

            cache.insert(2, &page(3));

            assert_eq!(cached(&cache, 0), Some(1));
            assert_eq!(cached(&cache, 1), None);
            assert_eq!(cached(&cache, 2), Some(3));
        }

        #[test]
        fn page_cache_full_of_referenced_pages_should_evict_after_second_chance() {
            let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE).unwrap();
            cache.insert(0, &page(1));
            cache.insert(1, &page(2));
            cache.get(0);
            cache.get(1);

            cache.insert(2, &page(3));

            assert_eq!(cached(&cache, 0), None);
            assert_eq!(cached(&cache, 1), Some(2));
            assert_eq!(cached(&cache, 2), Some(3));
        }

        #[test]
        fn page_cache_should_reuse_invalidated_slots_before_evicting() {
            let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE).unwrap();
            cache.insert(0, &page(1));
            cache.insert(1, &page(2));
            cache.invalidate(0, 1);

            cache.insert(2, &page(3));

            assert_eq!(cached(&cache, 1), Some(2));
            assert_eq!(cached(&cache, 2), Some(3));
        }

        mod new {
            use super::*;

            #[test]
            fn new_should_round_capacity_down_to_pages() {
                let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE + 100).unwrap();

                for p in 0..3 {
                    cache.insert(p, &page(p as u8 + 1));
                }

                assert_eq!(cache.buffer.len() as u64, 2 * CACHE_PAGE_SIZE);
                assert_eq!(cached(&cache, 0), None);
            }

            #[test]
            fn new_below_page_should_return_none() {
                assert!(PageCache::new(CACHE_PAGE_SIZE - 1).is_none());
            }
        }

        mod clear {
            use super::*;

            #[test]
            fn clear_should_remove_all_pages_keeping_capacity() {
                let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE).unwrap();
                cache.insert(0, &page(1));
                cache.insert(1, &page(2));

                cache.clear();
                cache.insert(2, &page(3));
                cache.insert(3, &page(4));

                assert_eq!(cached(&cache, 0), None);
                assert_eq!(cached(&cache, 1), None);
                assert_eq!(cached(&cache, 2), Some(3));
                assert_eq!(cached(&cache, 3), Some(4));
            }
        }

        mod get {
            use super::*;

            #[test]
            fn get_should_return_bytes_of_page() {
                let mut cache = PageCache::new(CACHE_PAGE_SIZE).unwrap();
                cache.insert(7, &page(42));

                assert_eq!(cache.get(7), Some(&page(42)[..]));
            }

            #[test]
            fn get_missing_should_return_none() {
                let cache = PageCache::new(CACHE_PAGE_SIZE).unwrap();

                assert_eq!(cache.get(7), None);
            }
        }

        mod insert {
            use super::*;

            #[test]
            fn insert_cached_should_replace_bytes() {
                let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE).unwrap();
                cache.insert(0, &page(1));
                cache.insert(1, &page(2));

                cache.insert(0, &page(3));

                assert_eq!(cached(&cache, 0), Some(3));
                assert_eq!(cached(&cache, 1), Some(2));
            }

            #[test]
            fn insert_partial_should_zero_rest_of_page() {
                let mut cache = PageCache::new(CACHE_PAGE_SIZE).unwrap();
                cache.insert(0, &page(1));
                cache.invalidate(0, 1);

                cache.insert(0, &[2, 3]);

                let bytes = cache.get(0).unwrap();
                assert_eq!(&bytes[..3], [2, 3, 0]);
                assert!(bytes.iter().skip(2).all(|&byte| byte == 0));
            }
        }

        mod invalidate {
            use super::*;

            #[test]
            fn invalidate_should_remove_pages_overlapping_range() {
                let mut cache = PageCache::new(4 * CACHE_PAGE_SIZE).unwrap();

                for p in 0..4 {
                    cache.insert(p, &page(p as u8 + 1));
                }

                cache.invalidate(CACHE_PAGE_SIZE + 1, 2 * CACHE_PAGE_SIZE + 1);

                assert_eq!(cached(&cache, 0), Some(1));
                assert_eq!(cached(&cache, 1), None);
                assert_eq!(cached(&cache, 2), None);
                assert_eq!(cached(&cache, 3), Some(4));
            }

            #[test]
            fn invalidate_range_larger_than_cache_should_scan_cached_pages() {
                let mut cache = PageCache::new(2 * CACHE_PAGE_SIZE).unwrap();
                cache.insert(1, &page(1));
                cache.insert(1000, &page(2));

                cache.invalidate(CACHE_PAGE_SIZE * 500, u64::MAX);

                assert_eq!(cached(&cache, 1), Some(1));
                assert_eq!(cached(&cache, 1000), None);
            }

            #[test]
            fn invalidate_empty_range_should_do_nothing() {
                let mut cache = PageCache::new(CACHE_PAGE_SIZE).unwrap();
                cache.insert(0, &page(1));

                cache.invalidate(10, 10);

                assert_eq!(cached(&cache, 0), Some(1));
            }
        }
    }

    mod page_caches {
        use super::*;

        fn source(
            byte: Option<u8>,
            write_during: Option<&PageCaches>,
        ) -> impl Fn(u64, &mut [u8]) -> Result<(), DbError> + '_ {
            move |_, buffer: &mut [u8]| {
                if let Some(caches) = write_during {
                    write(caches, 0, 1, false);
                }

                match byte {
                    Some(byte) => {
                        buffer.fill(byte);
                        Ok(())
                    }
                    None => Err(DbError::storage(
                        crate::DbErrorType::OutOfBounds,
                        "read failed".to_string(),
                    )),
                }
            }
        }

        fn read(caches: &PageCaches, pos: u64, len: usize, byte: u8) -> Result<Vec<u8>, DbError> {
            let mut buffer = vec![0; len];
            caches
                .read(pos, &mut buffer, source(Some(byte), None))
                .map(|()| buffer)
        }

        fn read_cached(caches: &PageCaches, pos: u64, len: usize) -> Result<Vec<u8>, DbError> {
            let mut buffer = vec![0; len];
            caches
                .read(pos, &mut buffer, source(None, None))
                .map(|()| buffer)
        }

        fn write(caches: &PageCaches, pos: u64, end: u64, read_during: bool) {
            caches.write(pos, end, || {
                if read_during {
                    read(caches, 0, 1, 7).unwrap();
                }
            });
        }

        mod default {
            use super::*;

            #[test]
            fn default_should_be_inactive_like_new() {
                let caches = PageCaches::default();

                assert!(!caches.is_active());
                assert_eq!(caches.shards.len(), SHARDS);
                assert_eq!(caches.seq.load(Ordering::Acquire), 0);
            }
        }

        mod set {
            use super::*;

            #[test]
            fn set_should_split_pages_over_shards() {
                let caches = PageCaches::new();

                caches.set(Some(
                    (SHARDS as u64 * MIN_SHARD_PAGES + 1) * CACHE_PAGE_SIZE,
                ));

                let pages: Vec<usize> = caches
                    .shards
                    .iter()
                    .map(|cache| cache.read().unwrap().as_ref().map_or(0, |c| c.pages.len()))
                    .collect();
                assert_eq!(caches.active.load(Ordering::Relaxed), SHARDS);
                assert_eq!(pages[0], MIN_SHARD_PAGES as usize + 1);
                assert!(pages[1..].iter().all(|&p| p == MIN_SHARD_PAGES as usize));
            }

            #[test]
            fn set_small_should_use_one_shard() {
                let caches = PageCaches::new();

                caches.set(Some(2 * CACHE_PAGE_SIZE));

                assert_eq!(caches.active.load(Ordering::Relaxed), 1);
                assert!(caches.shards[1].read().unwrap().is_none());
            }

            #[test]
            fn set_none_should_stop_caching() {
                let caches = PageCaches::new();
                caches.set(Some(2 * CACHE_PAGE_SIZE));
                read(&caches, 0, 1, 1).unwrap();

                caches.set(None);

                assert!(!caches.is_active());
                assert!(read_cached(&caches, 0, 1).is_err());
            }

            #[test]
            fn set_should_recover_poisoned_inactive_shards() {
                let caches = PageCaches::new();
                let _ = std::thread::scope(|scope| {
                    scope
                        .spawn(|| {
                            let _guards: Vec<_> =
                                caches.shards.iter().map(|s| s.write().unwrap()).collect();
                            panic!("poison");
                        })
                        .join()
                });
                assert!(caches.shards.iter().all(RwLock::is_poisoned));

                caches.set(Some(2 * CACHE_PAGE_SIZE));

                assert!(caches.shards.iter().all(|s| !s.is_poisoned()));
                assert!(caches.is_active());
            }

            #[test]
            fn set_below_page_should_not_cache() {
                let caches = PageCaches::new();

                caches.set(Some(CACHE_PAGE_SIZE - 1));

                assert!(!caches.is_active());
            }
        }

        mod read {
            use super::*;

            #[test]
            fn read_should_cache_pages_of_bytes() {
                let caches = PageCaches::new();
                caches.set(Some(4 * CACHE_PAGE_SIZE));

                assert_eq!(read(&caches, PAGE as u64 - 1, 2, 7).unwrap(), vec![7, 7]);

                assert_eq!(
                    read_cached(&caches, 0, PAGE + 1).unwrap(),
                    vec![7; PAGE + 1]
                );
            }

            #[test]
            fn read_without_cache_should_read_file() {
                let caches = PageCaches::new();

                assert_eq!(read(&caches, 0, 2, 7).unwrap(), vec![7, 7]);
                assert!(read_cached(&caches, 0, 1).is_err());
            }

            #[test]
            fn read_failure_should_fail_without_caching() {
                let caches = PageCaches::new();
                caches.set(Some(CACHE_PAGE_SIZE));

                assert!(read_cached(&caches, 0, 1).is_err());
                assert!(read_cached(&caches, 0, 1).is_err());
            }

            #[test]
            fn read_during_write_should_not_cache_page() {
                let caches = PageCaches::new();
                caches.set(Some(CACHE_PAGE_SIZE));

                write(&caches, PAGE as u64, PAGE as u64 + 1, true);

                assert!(read_cached(&caches, 0, 1).is_err());
            }

            #[test]
            fn read_with_write_during_file_read_should_not_cache_page() {
                let caches = PageCaches::new();
                caches.set(Some(CACHE_PAGE_SIZE));
                let mut buffer = [0; 1];

                caches
                    .read(0, &mut buffer, source(Some(7), Some(&caches)))
                    .unwrap();

                assert_eq!(buffer, [7]);
                assert!(read_cached(&caches, 0, 1).is_err());
            }

            #[test]
            fn read_range_over_cached_and_missing_pages_should_read_only_missing() {
                let caches = PageCaches::new();
                caches.set(Some(4 * CACHE_PAGE_SIZE));
                read(&caches, 0, 1, 1).unwrap();
                read(&caches, 2 * PAGE as u64, 1, 3).unwrap();

                assert!(read_cached(&caches, 0, 3 * PAGE).is_err());

                assert_eq!(
                    read(&caches, 0, 3 * PAGE, 9).unwrap()[PAGE..PAGE + 2],
                    [9, 9]
                );
                assert_eq!(read_cached(&caches, 0, 1).unwrap(), vec![1]);
                assert_eq!(read_cached(&caches, PAGE as u64, 1).unwrap(), vec![9]);
                assert_eq!(read_cached(&caches, 2 * PAGE as u64, 1).unwrap(), vec![3]);
            }

            #[test]
            fn read_poisoned_should_clear_cache() {
                let caches = PageCaches::new();
                caches.set(Some(CACHE_PAGE_SIZE));
                read(&caches, 0, 1, 7).unwrap();

                caches.poison();

                assert!(read_cached(&caches, 0, 1).is_err());
                read(&caches, 0, 1, 8).unwrap();
                assert!(!caches.is_poisoned());
                assert_eq!(read_cached(&caches, 0, 1).unwrap(), vec![8]);
            }
        }

        mod write {
            use super::*;

            #[test]
            fn write_should_remove_written_pages() {
                let caches = PageCaches::new();
                caches.set(Some(4 * CACHE_PAGE_SIZE));
                read(&caches, 0, 3 * PAGE, 7).unwrap();

                write(&caches, PAGE as u64, PAGE as u64 + 1, false);

                assert!(read_cached(&caches, 0, 1).is_ok());
                assert!(read_cached(&caches, PAGE as u64, 1).is_err());
                assert!(read_cached(&caches, 2 * PAGE as u64, 1).is_ok());
            }

            #[test]
            fn write_of_many_pages_should_scan_shards() {
                let caches = PageCaches::new();
                caches.set(Some(SHARDS as u64 * MIN_SHARD_PAGES * CACHE_PAGE_SIZE));
                read(&caches, 0, 1, 7).unwrap();
                read(&caches, 1000 * PAGE as u64, 1, 7).unwrap();

                write(&caches, 500 * PAGE as u64, u64::MAX, false);

                assert!(read_cached(&caches, 0, 1).is_ok());
                assert!(read_cached(&caches, 1000 * PAGE as u64, 1).is_err());
            }

            #[test]
            fn write_without_cache_should_only_run_closure() {
                let caches = PageCaches::new();
                let seq = caches.seq.load(Ordering::Acquire);

                write(&caches, 0, 1, true);

                assert_eq!(caches.seq.load(Ordering::Acquire), seq);
                assert!(!caches.is_active());
            }

            #[test]
            fn write_should_make_seq_even_and_different() {
                let caches = PageCaches::new();
                caches.set(Some(CACHE_PAGE_SIZE));
                let seq = caches.seq.load(Ordering::Acquire);

                write(&caches, 0, 1, false);

                let after = caches.seq.load(Ordering::Acquire);
                assert_eq!(after % 2, 0);
                assert_ne!(after, seq);
            }

            #[test]
            fn write_empty_should_remove_nothing() {
                let caches = PageCaches::new();
                caches.set(Some(CACHE_PAGE_SIZE));
                read(&caches, 0, 1, 7).unwrap();

                write(&caches, 10, 10, false);

                assert!(read_cached(&caches, 0, 1).is_ok());
            }
        }
    }
}
