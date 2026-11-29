use super::StorageSlice;
use std::sync::Arc;

const PAGE_SHIFT: u32 = 10;
const PAGE: usize = 1 << PAGE_SHIFT;
const SEGMENT_SHIFT: u32 = 20;
const SEGMENT: usize = 1 << SEGMENT_SHIFT;
const SEGMENT_PAGES: usize = SEGMENT / PAGE;
const GROUP_SHIFT: u32 = 5;
const GROUP: usize = 1 << GROUP_SHIFT;
const WORDS: usize = SEGMENT_PAGES / 64;
const FOLD_PAGES: usize = 256;
const MAX_DEPTH: u32 = 8;

type Bits = [u64; WORDS];
type Page = Arc<[u8; PAGE]>;
type Group = Arc<Vec<Arc<Segment>>>;

fn has(bits: &Bits, page: usize) -> bool {
    bits[page >> 6] & (1 << (page & 63)) != 0
}

fn set(bits: &mut Bits, page: usize) {
    bits[page >> 6] |= 1 << (page & 63);
}

fn round_to_page(len: usize) -> usize {
    len.div_ceil(PAGE) * PAGE
}

struct Overrides {
    bits: Bits,
    pages: Vec<(u16, Page)>,
    parent: Option<Arc<Overrides>>,
    depth: u32,
    total: usize,
}

impl Overrides {
    fn new(parent: Option<Arc<Overrides>>) -> Self {
        let (bits, depth, total) = parent
            .as_ref()
            .map_or(([0; WORDS], 0, 0), |p| (p.bits, p.depth, p.total));

        Self {
            bits,
            pages: Vec::new(),
            parent,
            depth: depth + 1,
            total,
        }
    }

    fn get(&self, page: usize) -> &[u8; PAGE] {
        let mut node = self;

        loop {
            if let Some((_, bytes)) = node.pages.iter().find(|(p, _)| *p as usize == page) {
                return bytes;
            }

            node = node
                .parent
                .as_deref()
                .expect("overridden page should be in the chain");
        }
    }

    fn write_into(&self, data: &mut [u8]) {
        let mut seen = [0; WORDS];
        let mut node = Some(self);

        while let Some(n) = node {
            for (page, bytes) in &n.pages {
                if !has(&seen, *page as usize) {
                    set(&mut seen, *page as usize);
                    let start = (*page as usize) << PAGE_SHIFT;
                    data[start..start + PAGE].copy_from_slice(&bytes[..]);
                }
            }

            node = n.parent.as_deref();
        }
    }

    fn merged(&self) -> Self {
        let mut pages = Vec::with_capacity(self.total);
        let mut seen = [0; WORDS];
        let mut node = Some(self);

        while let Some(n) = node {
            for (page, bytes) in &n.pages {
                if !has(&seen, *page as usize) {
                    set(&mut seen, *page as usize);
                    pages.push((*page, bytes.clone()));
                }
            }

            node = n.parent.as_deref();
        }

        Self {
            bits: self.bits,
            total: pages.len(),
            pages,
            parent: None,
            depth: 1,
        }
    }
}

#[derive(Clone)]
struct Segment {
    data: Arc<[u8]>,
    overrides: Option<Arc<Overrides>>,
}

impl Segment {
    fn zeroed(len: usize) -> Self {
        Self {
            data: std::iter::repeat_n(0, len).collect(),
            overrides: None,
        }
    }

    fn capacity(&self) -> usize {
        self.data.len()
    }

    fn overridden(&self, page: usize) -> Option<&[u8; PAGE]> {
        self.overrides
            .as_deref()
            .filter(|o| has(&o.bits, page))
            .map(|o| o.get(page))
    }

    fn page_bytes(&self, offset: usize, len: usize) -> &[u8] {
        let in_page = offset & (PAGE - 1);

        match self.overridden(offset >> PAGE_SHIFT) {
            Some(bytes) => &bytes[in_page..in_page + len],
            None => &self.data[offset..offset + len],
        }
    }

    fn read(&self, offset: usize, len: usize) -> Option<&[u8]> {
        let Some(overrides) = self.overrides.as_deref() else {
            return Some(&self.data[offset..offset + len]);
        };

        let first = offset >> PAGE_SHIFT;
        let last = (offset + len - 1) >> PAGE_SHIFT;

        if (first..=last).all(|page| !has(&overrides.bits, page)) {
            Some(&self.data[offset..offset + len])
        } else if first == last {
            Some(self.page_bytes(offset, len))
        } else {
            None
        }
    }

    fn write(&mut self, offset: usize, bytes: &[u8]) -> usize {
        let len = bytes.len().min(self.capacity() - offset);
        let bytes = &bytes[..len];

        if self.overrides.is_some() && Arc::get_mut(&mut self.data).is_some() {
            self.fold();
        }

        if self.overrides.is_none()
            && let Some(data) = Arc::get_mut(&mut self.data)
        {
            data[offset..offset + len].copy_from_slice(bytes);
            return len;
        }

        let mut done = 0;

        while done < len {
            let at = offset + done;
            let in_page = at & (PAGE - 1);
            let n = (len - done).min(PAGE - in_page);
            self.override_page(at >> PAGE_SHIFT, in_page, &bytes[done..done + n]);
            done += n;
        }

        let overrides = self.overrides.as_deref().expect("pages were overridden");

        if FOLD_PAGES < overrides.total {
            self.fold();
        } else if MAX_DEPTH < overrides.depth {
            self.overrides = Some(Arc::new(overrides.merged()));
        }

        len
    }

    fn override_page(&mut self, page: usize, in_page: usize, bytes: &[u8]) {
        if !self
            .overrides
            .as_mut()
            .is_some_and(|o| Arc::get_mut(o).is_some())
        {
            let parent = self.overrides.take();
            self.overrides = Some(Arc::new(Overrides::new(parent)));
        }

        let overrides = Arc::get_mut(self.overrides.as_mut().expect("overrides were created"))
            .expect("the newest overrides should not be shared");

        if let Some((_, existing)) = overrides
            .pages
            .iter_mut()
            .find(|(p, _)| *p as usize == page)
        {
            Arc::make_mut(existing)[in_page..in_page + bytes.len()].copy_from_slice(bytes);
            return;
        }

        let mut new_page: Page = Arc::new([0; PAGE]);
        let target = Arc::get_mut(&mut new_page).expect("new page should not be shared");

        match overrides.parent.as_deref().filter(|p| has(&p.bits, page)) {
            Some(parent) => target.copy_from_slice(parent.get(page)),
            None => {
                let start = page << PAGE_SHIFT;
                target.copy_from_slice(&self.data[start..start + PAGE]);
            }
        }

        target[in_page..in_page + bytes.len()].copy_from_slice(bytes);
        overrides.pages.push((page as u16, new_page));

        if !has(&overrides.bits, page) {
            set(&mut overrides.bits, page);
            overrides.total += 1;
        }
    }

    fn fold(&mut self) {
        let Some(overrides) = self.overrides.take() else {
            return;
        };
        overrides.write_into(Arc::make_mut(&mut self.data));
    }

    fn grow(&mut self, capacity: usize) {
        let mut grown: Arc<[u8]> = std::iter::repeat_n(0, capacity).collect();
        let data = Arc::get_mut(&mut grown).expect("new data should be unique");
        data[..self.data.len()].copy_from_slice(&self.data);

        if let Some(overrides) = self.overrides.take() {
            overrides.write_into(data);
        }

        self.data = grown;
    }
}

/// The copy-on-write bytes of the in-memory storages, cheap to clone. A
/// clone is a read-only snapshot of the storage: it does not change with
/// the storage, see [`StorageData::snapshot()`](super::StorageData::snapshot).
#[derive(Clone, Default)]
pub struct Segments {
    groups: Arc<Vec<Group>>,
    len: u64,
}

impl Segments {
    /// The number of bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether there are no bytes.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub(crate) fn read(&self, pos: u64, len: u64) -> StorageSlice<'_> {
        assert!(pos.saturating_add(len) <= self.len, "read out of bounds");

        if len == 0 {
            return StorageSlice::Borrowed(&[]);
        }

        let at = pos as usize;
        let n = len as usize;
        let offset = at & (SEGMENT - 1);

        if offset + n <= SEGMENT
            && let Some(bytes) = self.segment(at >> SEGMENT_SHIFT).read(offset, n)
        {
            return StorageSlice::Borrowed(bytes);
        }

        let mut bytes = Vec::with_capacity(n);
        self.chunks(pos, pos + len)
            .for_each(|(_, chunk)| bytes.extend_from_slice(chunk));
        StorageSlice::Owned(bytes)
    }

    pub(crate) fn chunks(&self, pos: u64, end: u64) -> Chunks<'_> {
        Chunks {
            segments: self,
            pos: pos as usize,
            end: (end.min(self.len)) as usize,
        }
    }

    pub(crate) fn to_vec(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.len as usize);
        self.chunks(0, self.len)
            .for_each(|(_, chunk)| bytes.extend_from_slice(chunk));
        bytes
    }

    pub(crate) fn holders(&self) -> usize {
        Arc::strong_count(&self.groups)
    }

    pub(crate) fn write(&mut self, pos: u64, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }

        let end = pos + bytes.len() as u64;

        if self.len < end {
            self.grow(end);
        }

        let mut done = 0;

        while done < bytes.len() {
            let at = pos as usize + done;
            done += self
                .segment_mut(at >> SEGMENT_SHIFT)
                .write(at & (SEGMENT - 1), &bytes[done..]);
        }
    }

    pub(crate) fn resize(&mut self, new_len: u64) {
        if self.len < new_len {
            self.grow(new_len);
        } else if new_len < self.len {
            self.shrink(new_len);
        }
    }

    fn segment_count(&self) -> usize {
        self.groups
            .last()
            .map_or(0, |last| (self.groups.len() - 1) * GROUP + last.len())
    }

    fn segment(&self, index: usize) -> &Segment {
        &self.groups[index >> GROUP_SHIFT][index & (GROUP - 1)]
    }

    fn segment_mut(&mut self, index: usize) -> &mut Segment {
        let groups = Arc::make_mut(&mut self.groups);
        let group = Arc::make_mut(&mut groups[index >> GROUP_SHIFT]);
        Arc::make_mut(&mut group[index & (GROUP - 1)])
    }

    fn capacity(&self) -> usize {
        match self.segment_count() {
            0 => 0,
            count => (count - 1) * SEGMENT + self.segment(count - 1).capacity(),
        }
    }

    fn grow(&mut self, end: u64) {
        // WHY: the bytes past the length are always zero (new ones are, `shrink()` zeroes
        // those it cuts off), so growing needs no fill.
        self.reserve(end as usize);
        self.len = end;
    }

    fn reserve(&mut self, end: usize) {
        let needed = end.div_ceil(SEGMENT);
        let count = self.segment_count();

        if let Some(last) = count.checked_sub(1) {
            let last_end = if count < needed {
                SEGMENT
            } else {
                end - last * SEGMENT
            };
            let capacity = self.segment(last).capacity();

            if capacity < last_end {
                let grown = if last == 0 {
                    round_to_page(last_end.max(capacity * 2)).min(SEGMENT)
                } else {
                    SEGMENT
                };
                self.segment_mut(last).grow(grown);
            }
        }

        for index in count..needed {
            let capacity = if index == 0 {
                round_to_page(end).min(SEGMENT)
            } else {
                SEGMENT
            };
            self.push(Segment::zeroed(capacity));
        }
    }

    fn push(&mut self, segment: Segment) {
        let groups = Arc::make_mut(&mut self.groups);

        match groups.last_mut() {
            Some(group) if group.len() < GROUP => Arc::make_mut(group).push(Arc::new(segment)),
            _ => groups.push(Arc::new(vec![Arc::new(segment)])),
        }
    }

    fn shrink(&mut self, new_len: u64) {
        let needed = (new_len as usize).div_ceil(SEGMENT);
        let old_len = self.len;
        self.len = new_len;

        if needed != self.segment_count() {
            let groups = Arc::make_mut(&mut self.groups);
            groups.truncate(needed.div_ceil(GROUP));

            if let Some(last) = groups.last_mut() {
                Arc::make_mut(last).truncate(needed - (needed - 1) / GROUP * GROUP);
            }
        }

        let end = old_len.min(self.capacity() as u64);
        let mut pos = new_len;

        while pos < end {
            let at = pos as usize;
            let n = (end - pos).min(PAGE as u64) as usize;
            pos += self
                .segment_mut(at >> SEGMENT_SHIFT)
                .write(at & (SEGMENT - 1), &[0; PAGE][..n]) as u64;
        }
    }
}

impl From<&[u8]> for Segments {
    fn from(bytes: &[u8]) -> Self {
        let loaded = Self::load(bytes.len() as u64, |buffer, pos| {
            buffer.copy_from_slice(&bytes[pos as usize..pos as usize + buffer.len()]);
            Ok::<(), std::convert::Infallible>(())
        });

        match loaded {
            Ok(segments) => segments,
        }
    }
}

impl Segments {
    pub(crate) fn load<E>(
        len: u64,
        mut read: impl FnMut(&mut [u8], u64) -> Result<(), E>,
    ) -> Result<Self, E> {
        let mut segments = Self::default();
        let mut pos = 0;

        while pos < len {
            let chunk = (len - pos).min(SEGMENT as u64) as usize;
            let mut data: Arc<[u8]> = std::iter::repeat_n(0, round_to_page(chunk)).collect();
            let bytes = Arc::get_mut(&mut data).expect("new data should be unique");
            read(&mut bytes[..chunk], pos)?;
            segments.push(Segment {
                data,
                overrides: None,
            });
            pos += chunk as u64;
        }

        segments.len = len;
        Ok(segments)
    }
}

pub(crate) struct Chunks<'a> {
    segments: &'a Segments,
    pos: usize,
    end: usize,
}

impl<'a> Iterator for Chunks<'a> {
    type Item = (u64, &'a [u8]);

    fn next(&mut self) -> Option<Self::Item> {
        if self.end <= self.pos {
            return None;
        }

        let pos = self.pos;
        let segment = self.segments.segment(pos >> SEGMENT_SHIFT);
        let offset = pos & (SEGMENT - 1);
        let to_segment_end = (self.end - pos).min(SEGMENT - offset);
        let bytes = match segment.read(offset, to_segment_end) {
            Some(bytes) => bytes,
            None => {
                let to_page_end = to_segment_end.min(PAGE - (offset & (PAGE - 1)));
                segment.page_bytes(offset, to_page_end)
            }
        };

        self.pos += bytes.len();
        Some((pos as u64, bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, bound: u64) -> u64 {
            self.next() % bound.max(1)
        }
    }

    fn check(segments: &Segments, model: &[u8]) {
        assert_eq!(segments.len(), model.len() as u64);
        assert_eq!(segments.to_vec(), model);
    }

    fn pattern(len: usize) -> Vec<u8> {
        (0..len).map(|i| (i % 253) as u8).collect()
    }

    mod has {
        use super::*;

        #[test]
        fn has_should_report_only_set_pages() {
            let mut bits: Bits = [0; WORDS];

            for page in [0, 1, 63, 64, 65, SEGMENT_PAGES - 1] {
                assert!(!has(&bits, page), "page: {page}");
                set(&mut bits, page);
                assert!(has(&bits, page), "page: {page}");
            }

            assert!(!has(&bits, 2));
            assert!(!has(&bits, SEGMENT_PAGES - 2));
        }
    }

    mod set {
        use super::*;

        #[test]
        fn set_should_be_idempotent_and_touch_one_bit() {
            let mut bits: Bits = [0; WORDS];

            set(&mut bits, 70);
            set(&mut bits, 70);

            assert_eq!(bits.iter().map(|w| w.count_ones()).sum::<u32>(), 1);
            assert_eq!(bits[1], 1 << 6);
        }
    }

    mod round_to_page {
        use super::*;

        #[test]
        fn round_to_page_should_round_up_to_page_multiples() {
            for (len, expected) in [
                (0, 0),
                (1, PAGE),
                (PAGE - 1, PAGE),
                (PAGE, PAGE),
                (PAGE + 1, 2 * PAGE),
                (SEGMENT, SEGMENT),
            ] {
                assert_eq!(round_to_page(len), expected, "len: {len}");
            }
        }
    }

    mod overrides {
        use super::*;

        fn with_pages(parent: Option<Arc<Overrides>>, pages: &[(u16, u8)]) -> Overrides {
            let mut overrides = Overrides::new(parent);

            for (index, value) in pages {
                overrides.pages.push((*index, Arc::new([*value; PAGE])));

                if !has(&overrides.bits, *index as usize) {
                    set(&mut overrides.bits, *index as usize);
                    overrides.total += 1;
                }
            }

            overrides
        }

        mod new {
            use super::*;

            #[test]
            fn new_without_parent_should_be_empty_at_depth_one() {
                let overrides = Overrides::new(None);

                assert!(overrides.pages.is_empty());
                assert!(overrides.parent.is_none());
                assert_eq!(overrides.depth, 1);
                assert_eq!(overrides.total, 0);
                assert_eq!(overrides.bits, [0; WORDS]);
            }

            #[test]
            fn new_with_parent_should_inherit_bits_and_total() {
                let parent = Arc::new(with_pages(None, &[(3, 1), (9, 2)]));

                let overrides = Overrides::new(Some(parent.clone()));

                assert_eq!(overrides.depth, 2);
                assert_eq!(overrides.total, 2);
                assert_eq!(overrides.bits, parent.bits);
                assert!(overrides.pages.is_empty());
            }
        }

        mod get {
            use super::*;

            #[test]
            fn get_should_return_newest_page_in_chain() {
                let parent = Arc::new(with_pages(None, &[(3, 1), (4, 2)]));
                let child = with_pages(Some(parent), &[(3, 9)]);

                assert_eq!(child.get(3), &[9; PAGE]);
                assert_eq!(child.get(4), &[2; PAGE]);
            }

            #[test]
            #[should_panic(expected = "overridden page should be in the chain")]
            fn get_missing_page_should_panic() {
                let overrides = with_pages(None, &[(3, 1)]);

                overrides.get(4);
            }
        }

        mod write_into {
            use super::*;

            #[test]
            fn write_into_should_prefer_newest_page() {
                let parent = Arc::new(with_pages(None, &[(0, 1), (2, 2)]));
                let child = with_pages(Some(parent), &[(0, 7)]);
                let mut data = vec![0_u8; 3 * PAGE];

                child.write_into(&mut data);

                assert_eq!(&data[..PAGE], &[7; PAGE]);
                assert_eq!(&data[PAGE..2 * PAGE], &[0; PAGE]);
                assert_eq!(&data[2 * PAGE..], &[2; PAGE]);
            }
        }

        mod merged {
            use super::*;

            #[test]
            fn merged_should_flatten_chain_keeping_newest_pages() {
                let parent = Arc::new(with_pages(None, &[(0, 1), (2, 2)]));
                let child = with_pages(Some(parent), &[(0, 7)]);

                let merged = child.merged();

                assert!(merged.parent.is_none());
                assert_eq!(merged.depth, 1);
                assert_eq!(merged.total, 2);
                assert_eq!(merged.bits, child.bits);
                assert_eq!(merged.get(0), &[7; PAGE]);
                assert_eq!(merged.get(2), &[2; PAGE]);
            }
        }
    }

    mod segment {
        use super::*;

        fn segment(bytes: &[u8]) -> Segment {
            Segment {
                data: bytes.into(),
                overrides: None,
            }
        }

        fn shared(bytes: &[u8]) -> (Segment, Segment) {
            let segment = segment(bytes);
            (segment.clone(), segment)
        }

        #[test]
        fn segment_clone_should_share_data() {
            let original = segment(&[1; PAGE]);

            let clone = original.clone();

            assert!(Arc::ptr_eq(&original.data, &clone.data));
            assert!(clone.overrides.is_none());
        }

        mod zeroed {
            use super::*;

            #[test]
            fn zeroed_should_hold_zero_bytes_of_len() {
                for len in [0, 1, PAGE, SEGMENT] {
                    let segment = Segment::zeroed(len);

                    assert_eq!(segment.capacity(), len);
                    assert!(segment.data.iter().all(|b| *b == 0), "len: {len}");
                    assert!(segment.overrides.is_none());
                }
            }
        }

        mod capacity {
            use super::*;

            #[test]
            fn capacity_should_be_len_of_data() {
                assert_eq!(segment(&[0; 123]).capacity(), 123);
            }
        }

        mod overridden {
            use super::*;

            #[test]
            fn overridden_without_overrides_should_be_none() {
                assert!(segment(&[0; PAGE]).overridden(0).is_none());
            }

            #[test]
            fn overridden_should_return_only_written_pages() {
                let (_keep, mut segment) = shared(&[0; 3 * PAGE]);
                segment.write(PAGE + 1, &[5]);

                assert!(segment.overridden(0).is_none());
                assert_eq!(segment.overridden(1).unwrap()[1], 5);
                assert!(segment.overridden(2).is_none());
            }
        }

        mod page_bytes {
            use super::*;

            #[test]
            fn page_bytes_should_read_override_or_data() {
                let (_keep, mut segment) = shared(&[1; 2 * PAGE]);
                segment.write(PAGE + 2, &[9]);

                assert_eq!(segment.page_bytes(PAGE, 4), [1, 1, 9, 1]);
                assert_eq!(segment.page_bytes(0, 4), [1; 4]);
            }
        }

        mod read {
            use super::*;

            #[test]
            fn read_without_overrides_should_borrow_data() {
                let bytes = pattern(2 * PAGE);
                let segment = segment(&bytes);

                assert_eq!(segment.read(PAGE - 2, 4), Some(&bytes[PAGE - 2..PAGE + 2]));
            }

            #[test]
            fn read_untouched_pages_should_borrow_data() {
                let (_keep, mut segment) = shared(&[1; 4 * PAGE]);
                segment.write(3 * PAGE, &[2]);

                assert_eq!(segment.read(PAGE - 2, 4), Some(&[1_u8; 4][..]));
            }

            #[test]
            fn read_within_overridden_page_should_borrow_override() {
                let (_keep, mut segment) = shared(&[1; 4 * PAGE]);
                segment.write(PAGE + 1, &[2]);

                assert_eq!(segment.read(PAGE, 3), Some(&[1_u8, 2, 1][..]));
            }

            #[test]
            fn read_across_overridden_page_should_be_none() {
                let (_keep, mut segment) = shared(&[1; 4 * PAGE]);
                segment.write(PAGE + 1, &[2]);

                assert_eq!(segment.read(PAGE - 1, 3), None);
                assert_eq!(segment.read(2 * PAGE - 1, 2), None);
            }
        }

        mod write {
            use super::*;

            #[test]
            fn write_unshared_should_write_in_place() {
                let mut segment = segment(&[0; 2 * PAGE]);

                assert_eq!(segment.write(PAGE - 1, &[1, 2]), 2);

                assert!(segment.overrides.is_none());
                assert_eq!(&segment.data[PAGE - 1..PAGE + 1], [1, 2]);
            }

            #[test]
            fn write_shared_should_override_pages_leaving_data() {
                let (original, mut segment) = shared(&[0; 2 * PAGE]);

                assert_eq!(segment.write(PAGE - 1, &[1, 2]), 2);

                assert!(segment.overrides.is_some());
                assert_eq!(&segment.data[PAGE - 1..PAGE + 1], [0, 0]);
                assert!(Arc::ptr_eq(&original.data, &segment.data));
                assert_eq!(segment.overridden(0).unwrap()[PAGE - 1], 1);
                assert_eq!(segment.overridden(1).unwrap()[0], 2);
            }

            #[test]
            fn write_should_clip_to_capacity() {
                let mut segment = segment(&[0; PAGE]);

                assert_eq!(segment.write(PAGE - 2, &[1, 2, 3, 4]), 2);

                assert_eq!(&segment.data[PAGE - 2..], [1, 2]);
            }

            #[test]
            fn write_after_snapshot_dropped_should_fold_overrides() {
                let (original, mut segment) = shared(&[0; 2 * PAGE]);
                segment.write(0, &[1]);
                drop(original);

                segment.write(PAGE, &[2]);

                assert!(segment.overrides.is_none());
                assert_eq!(segment.data[0], 1);
                assert_eq!(segment.data[PAGE], 2);
            }

            #[test]
            fn write_many_overridden_pages_should_fold_into_data() {
                let (_keep, mut segment) = shared(&vec![0; (FOLD_PAGES + 2) * PAGE]);

                for page in 0..=FOLD_PAGES {
                    segment.write(page * PAGE, &[1]);
                }

                assert!(segment.overrides.is_none());
                assert_eq!(segment.data[FOLD_PAGES * PAGE], 1);
            }

            #[test]
            fn write_deep_chain_should_merge_overrides() {
                let mut segment = segment(&[0; 2 * PAGE]);
                let mut snapshots = Vec::new();

                for i in 0..=MAX_DEPTH as usize + 2 {
                    snapshots.push(segment.clone());
                    segment.write(i % 2 * PAGE, &[i as u8 + 1]);
                    let overrides = segment.overrides.as_deref().unwrap();
                    assert!(overrides.depth <= MAX_DEPTH + 1, "write: {i}");
                }

                assert_eq!(segment.overridden(0).unwrap()[0], 11);
                assert_eq!(segment.overridden(1).unwrap()[0], 10);
            }
        }

        mod override_page {
            use super::*;

            #[test]
            fn override_page_twice_should_update_same_page() {
                let (_keep, mut segment) = shared(&[0; 2 * PAGE]);

                segment.override_page(1, 0, &[1]);
                segment.override_page(1, 1, &[2]);

                let overrides = segment.overrides.as_deref().unwrap();
                assert_eq!(overrides.pages.len(), 1);
                assert_eq!(overrides.total, 1);
                assert_eq!(&segment.overridden(1).unwrap()[..3], [1, 2, 0]);
            }

            #[test]
            fn override_page_with_shared_overrides_should_copy_parent_page() {
                let (_keep, mut segment) = shared(&[0; 2 * PAGE]);
                segment.override_page(1, 0, &[1]);
                let snapshot = segment.clone();

                segment.override_page(1, 1, &[2]);

                assert_eq!(&segment.overridden(1).unwrap()[..3], [1, 2, 0]);
                assert_eq!(&snapshot.overridden(1).unwrap()[..3], [1, 0, 0]);
                assert_eq!(segment.overrides.as_deref().unwrap().total, 1);
            }
        }

        mod fold {
            use super::*;

            #[test]
            fn fold_without_overrides_should_do_nothing() {
                let mut segment = segment(&[3; PAGE]);

                segment.fold();

                assert!(segment.overrides.is_none());
                assert_eq!(&segment.data[..], [3; PAGE]);
            }

            #[test]
            fn fold_should_write_overrides_into_data() {
                let (_keep, mut segment) = shared(&[0; 2 * PAGE]);
                segment.write(PAGE + 1, &[4]);

                segment.fold();

                assert!(segment.overrides.is_none());
                assert_eq!(segment.data[PAGE + 1], 4);
            }
        }

        mod grow {
            use super::*;

            #[test]
            fn grow_should_zero_extend_and_fold_overrides() {
                let (original, mut segment) = shared(&[1; PAGE]);
                segment.write(2, &[9]);

                segment.grow(3 * PAGE);

                assert!(segment.overrides.is_none());
                assert_eq!(segment.capacity(), 3 * PAGE);
                assert_eq!(&segment.data[..4], [1, 1, 9, 1]);
                assert!(segment.data[PAGE..].iter().all(|b| *b == 0));
                assert_eq!(&original.data[..], [1; PAGE]);
            }
        }
    }

    mod segments {
        use super::*;

        #[test]
        fn segments_from_bytes_should_hold_them() {
            let bytes = pattern(SEGMENT * 2 + 100);
            let segments = Segments::from(&bytes[..]);

            check(&segments, &bytes);
            assert_eq!(
                segments.read(SEGMENT as u64 - 2, 4).to_vec(),
                bytes[SEGMENT - 2..SEGMENT + 2]
            );
        }

        #[test]
        fn segments_random_writes_and_snapshots_should_match_model() {
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15);

            for round in 0..20 {
                let mut segments = Segments::default();
                let mut model: Vec<u8> = Vec::new();
                let mut snapshots: Vec<(Segments, Vec<u8>)> = Vec::new();
                let max = if round % 2 == 0 {
                    3 * SEGMENT as u64
                } else {
                    8 * PAGE as u64
                };

                for step in 0..400 {
                    match rng.below(10) {
                        0 => {
                            let new_len = rng.below(max);
                            segments.resize(new_len);
                            model.resize(new_len as usize, 0);
                        }
                        1 => snapshots.push((segments.clone(), model.clone())),
                        2 if !snapshots.is_empty() => {
                            let i = rng.below(snapshots.len() as u64) as usize;
                            snapshots.swap_remove(i);
                        }
                        _ => {
                            let pos = rng.below(max);
                            let bound = if rng.below(4) == 0 {
                                3 * PAGE as u64
                            } else {
                                64
                            };
                            let len = rng.below(bound);
                            let value = (step % 251) as u8 + 1;
                            let bytes = vec![value; len as usize];
                            segments.write(pos, &bytes);

                            if !bytes.is_empty() {
                                let end = (pos + len) as usize;
                                if model.len() < end {
                                    model.resize(end, 0);
                                }
                                model[pos as usize..end].fill(value);
                            }
                        }
                    }

                    if !model.is_empty() {
                        let pos = rng.below(model.len() as u64);
                        let len = rng.below(model.len() as u64 - pos + 1);
                        assert_eq!(
                            segments.read(pos, len).to_vec(),
                            model[pos as usize..(pos + len) as usize]
                        );
                    }
                }

                check(&segments, &model);

                for (snapshot, expected) in &snapshots {
                    check(snapshot, expected);
                }
            }
        }

        #[test]
        fn segments_many_versions_should_merge_and_fold_overrides() {
            let mut segments = Segments::from(&[0_u8; SEGMENT][..]);
            let mut model = vec![0_u8; SEGMENT];
            let mut snapshots = Vec::new();

            for i in 0..2000_usize {
                snapshots.push(segments.clone());
                let pos = (i * 7919) % (SEGMENT - 8);
                segments.write(pos as u64, &[i as u8; 8]);
                model[pos..pos + 8].fill(i as u8);
                let overrides = segments.segment(0).overrides.as_deref();
                assert!(overrides.is_none_or(|o| o.depth <= MAX_DEPTH && o.total <= FOLD_PAGES));
            }

            check(&segments, &model);
        }

        #[test]
        fn segments_snapshot_should_not_see_later_writes_resizes_and_shrinks() {
            let bytes = pattern(SEGMENT + 3000);
            let mut segments = Segments::from(&bytes[..]);
            let snapshot = segments.clone();

            segments.write(5, &[255; 20]);
            segments.write(SEGMENT as u64 + 10, &[254; 20]);
            segments.resize(100);
            segments.resize(2 * SEGMENT as u64);

            check(&snapshot, &bytes);
        }

        #[test]
        fn segments_should_cross_group_boundary() {
            let len = (GROUP + 2) * SEGMENT + 17;
            let indexes = [0, GROUP - 1, GROUP, GROUP + 1];
            let mut segments = Segments::default();
            let mut model = vec![0_u8; len];

            for index in indexes {
                let pos = index * SEGMENT + SEGMENT - 3;
                let end = (pos + 6).min(len);
                segments.write(pos as u64, &vec![index as u8 + 1; end - pos]);
                model[pos..end].fill(index as u8 + 1);
            }

            segments.resize(len as u64);

            assert_eq!(segments.len(), len as u64);
            assert_eq!(segments.segment_count(), GROUP + 3);
            check(&segments, &model);
        }

        #[test]
        fn segments_clone_should_share_groups_until_written() {
            let mut segments = Segments::from(&[1_u8; 100][..]);

            let clone = segments.clone();

            assert_eq!(segments.holders(), 2);
            segments.write(0, &[2]);
            assert_eq!(segments.holders(), 1);
            assert_eq!(clone.read(0, 1).to_vec(), [1]);
            assert_eq!(segments.read(0, 1).to_vec(), [2]);
        }

        #[test]
        fn segments_default_should_be_empty() {
            let segments = Segments::default();

            assert_eq!(segments.len(), 0);
            assert_eq!(segments.segment_count(), 0);
            assert_eq!(segments.capacity(), 0);
            assert!(segments.to_vec().is_empty());
        }

        mod len {
            use super::*;

            #[test]
            fn len_should_follow_writes_and_resizes() {
                let mut segments = Segments::default();
                assert_eq!(segments.len(), 0);

                segments.write(10, &[1]);
                assert_eq!(segments.len(), 11);

                segments.write(0, &[1]);
                assert_eq!(segments.len(), 11);

                segments.resize(5);
                assert_eq!(segments.len(), 5);
            }
        }

        mod is_empty {
            use super::*;

            #[test]
            fn is_empty_should_be_true_only_without_bytes() {
                let mut segments = Segments::default();
                assert!(segments.is_empty());

                segments.write(0, &[1]);
                assert!(!segments.is_empty());

                segments.resize(0);
                assert!(segments.is_empty());
            }
        }

        mod read {
            use super::*;

            #[test]
            fn read_within_segment_should_borrow() {
                let mut segments = Segments::from(&[1_u8; 4096][..]);
                let snapshot = segments.clone();
                segments.write(10, &[2; 5]);

                assert!(matches!(segments.read(2048, 16), StorageSlice::Borrowed(_)));
                assert!(matches!(segments.read(10, 5), StorageSlice::Borrowed(_)));
                assert!(matches!(segments.read(1020, 8), StorageSlice::Owned(_)));
                assert_eq!(segments.read(8, 4).to_vec(), [1, 1, 2, 2]);
                assert_eq!(snapshot.read(8, 4).to_vec(), [1, 1, 1, 1]);
            }

            #[test]
            fn read_empty_should_borrow_nothing() {
                let segments = Segments::from(&[1_u8; 10][..]);

                for pos in [0, 5, 10] {
                    assert!(
                        matches!(segments.read(pos, 0), StorageSlice::Borrowed(b) if b.is_empty()),
                        "pos: {pos}"
                    );
                }
            }

            #[test]
            fn read_across_segments_should_copy() {
                let bytes = pattern(2 * SEGMENT);
                let segments = Segments::from(&bytes[..]);

                let slice = segments.read(SEGMENT as u64 - 3, 6);

                assert!(matches!(slice, StorageSlice::Owned(_)));
                assert_eq!(slice.to_vec(), bytes[SEGMENT - 3..SEGMENT + 3]);
            }

            #[test]
            fn read_last_byte_and_whole_should_succeed() {
                let bytes = pattern(SEGMENT + 1);
                let segments = Segments::from(&bytes[..]);

                assert_eq!(segments.read(SEGMENT as u64, 1).to_vec(), [bytes[SEGMENT]]);
                assert_eq!(segments.read(0, bytes.len() as u64).to_vec(), bytes);
            }

            #[test]
            #[should_panic(expected = "read out of bounds")]
            fn read_past_end_should_panic() {
                Segments::from(&[1_u8; 10][..]).read(5, 6);
            }

            #[test]
            #[should_panic(expected = "read out of bounds")]
            fn read_overflowing_len_should_panic() {
                Segments::from(&[1_u8; 10][..]).read(1, u64::MAX);
            }
        }

        mod chunks {
            use super::*;

            #[test]
            fn chunks_should_cover_range() {
                let bytes = pattern(SEGMENT + 5000);
                let mut segments = Segments::from(&bytes[..]);
                let _snapshot = segments.clone();
                segments.write(3000, &[0; 3000]);
                let mut model = bytes.clone();
                model[3000..6000].fill(0);

                let mut pos = 10;
                let mut collected = Vec::new();

                for (at, chunk) in segments.chunks(10, SEGMENT as u64 + 4000) {
                    assert_eq!(at, pos);
                    pos += chunk.len() as u64;
                    collected.extend_from_slice(chunk);
                }

                assert_eq!(collected, model[10..SEGMENT + 4000]);
            }

            #[test]
            fn chunks_past_len_should_be_clamped() {
                let segments = Segments::from(&[1_u8; 10][..]);

                let collected: Vec<_> = segments.chunks(4, 1000).collect();

                assert_eq!(collected, vec![(4, &[1_u8; 6][..])]);
            }

            #[test]
            fn chunks_empty_range_should_yield_nothing() {
                let segments = Segments::from(&[1_u8; 10][..]);

                assert_eq!(segments.chunks(5, 5).count(), 0);
                assert_eq!(segments.chunks(8, 2).count(), 0);
                assert_eq!(segments.chunks(10, 20).count(), 0);
                assert_eq!(Segments::default().chunks(0, 10).count(), 0);
            }
        }

        mod to_vec {
            use super::*;

            #[test]
            fn to_vec_should_return_all_bytes_with_overrides() {
                let mut segments = Segments::from(&[1_u8; 3 * PAGE][..]);
                let _snapshot = segments.clone();
                segments.write(PAGE as u64 - 1, &[2, 2]);

                let mut model = vec![1_u8; 3 * PAGE];
                model[PAGE - 1..PAGE + 1].fill(2);
                assert_eq!(segments.to_vec(), model);
            }
        }

        mod holders {
            use super::*;

            #[test]
            fn holders_should_count_clones() {
                let segments = Segments::from(&[1_u8; 10][..]);
                assert_eq!(segments.holders(), 1);

                let first = segments.clone();
                let second = segments.clone();
                assert_eq!(segments.holders(), 3);

                drop(first);
                drop(second);
                assert_eq!(segments.holders(), 1);
            }
        }

        mod write {
            use super::*;

            #[test]
            fn write_without_clones_should_not_override() {
                let mut segments = Segments::from(&[0_u8; 4096][..]);
                segments.write(100, &[1; 2000]);

                assert!(segments.segment(0).overrides.is_none());
            }

            #[test]
            fn write_after_snapshot_dropped_should_fold() {
                let mut segments = Segments::from(&[0_u8; 4096][..]);
                let snapshot = segments.clone();
                segments.write(0, &[1; 10]);
                assert!(segments.segment(0).overrides.is_some());
                drop(snapshot);

                segments.write(2000, &[2; 10]);

                assert!(segments.segment(0).overrides.is_none());
                assert_eq!(segments.read(0, 10).to_vec(), [1; 10]);
                assert_eq!(segments.read(2000, 10).to_vec(), [2; 10]);
            }

            #[test]
            fn write_past_end_should_zero_gap() {
                let mut segments = Segments::from(&[7_u8; 3000][..]);
                segments.resize(100);
                segments.write(2000, &[1; 10]);

                let mut model = vec![0_u8; 2010];
                model[..100].fill(7);
                model[2000..].fill(1);
                check(&segments, &model);
            }

            #[test]
            fn write_empty_should_not_change_len() {
                let mut segments = Segments::default();

                segments.write(1_000_000, &[]);

                assert_eq!(segments.len(), 0);
                assert_eq!(segments.segment_count(), 0);
            }

            #[test]
            fn write_across_segments_should_split() {
                let mut segments = Segments::default();
                let bytes = pattern(2 * SEGMENT + 10);

                segments.write(SEGMENT as u64 - 5, &bytes);

                assert_eq!(segments.len(), (3 * SEGMENT + 5) as u64);
                assert_eq!(segments.segment_count(), 4);
                assert_eq!(
                    segments
                        .read(SEGMENT as u64 - 5, bytes.len() as u64)
                        .to_vec(),
                    bytes
                );
                assert_eq!(
                    segments.read(0, SEGMENT as u64 - 5).to_vec(),
                    vec![0; SEGMENT - 5]
                );
            }

            #[test]
            fn write_at_page_and_segment_boundaries_should_roundtrip() {
                for pos in [
                    0,
                    PAGE - 1,
                    PAGE,
                    PAGE + 1,
                    SEGMENT - 1,
                    SEGMENT,
                    SEGMENT + 1,
                ] {
                    let mut segments = Segments::from(&[0_u8; 2 * SEGMENT][..]);
                    let snapshot = segments.clone();
                    let mut model = vec![0_u8; 2 * SEGMENT];

                    for len in [1, 2, PAGE, PAGE + 1] {
                        let len = len.min(2 * SEGMENT - pos);
                        segments.write(pos as u64, &vec![9; len]);
                        model[pos..pos + len].fill(9);
                    }

                    check(&segments, &model);
                    check(&snapshot, &vec![0; 2 * SEGMENT]);
                }
            }
        }

        mod resize {
            use super::*;

            #[test]
            fn resize_shrink_then_grow_should_zero() {
                let mut segments = Segments::from(&[7_u8; 3000][..]);
                segments.resize(10);
                segments.resize(3000);

                let mut model = vec![0_u8; 3000];
                model[..10].fill(7);
                check(&segments, &model);
            }

            #[test]
            fn resize_to_same_len_should_do_nothing() {
                let mut segments = Segments::from(&[7_u8; 3000][..]);

                segments.resize(3000);

                check(&segments, &[7_u8; 3000]);
            }

            #[test]
            fn resize_to_zero_should_release_all_segments() {
                let mut segments = Segments::from(&pattern(2 * SEGMENT)[..]);

                segments.resize(0);

                assert!(segments.is_empty());
                assert_eq!(segments.segment_count(), 0);
                segments.resize(10);
                check(&segments, &[0; 10]);
            }

            #[test]
            fn resize_shrink_at_segment_and_group_boundaries_should_keep_prefix() {
                let len = (GROUP + 1) * SEGMENT + 1;
                let bytes = pattern(len);

                for new_len in [
                    len - 1,
                    GROUP * SEGMENT + 1,
                    GROUP * SEGMENT,
                    GROUP * SEGMENT - 1,
                    SEGMENT + 1,
                    SEGMENT,
                    SEGMENT - 1,
                    1,
                ] {
                    let mut segments = Segments::from(&bytes[..]);

                    segments.resize(new_len as u64);

                    check(&segments, &bytes[..new_len]);
                    segments.resize(len as u64);
                    let mut model = bytes.clone();
                    model[new_len..].fill(0);
                    check(&segments, &model);
                }
            }

            #[test]
            fn resize_grow_loaded_partial_segment_should_fill_whole_segment() {
                let bytes = pattern(SEGMENT + SEGMENT / 2);
                let mut segments = Segments::from(&bytes[..]);

                segments.resize(2 * SEGMENT as u64 + 7);

                let mut model = bytes.clone();
                model.resize(2 * SEGMENT + 7, 0);
                check(&segments, &model);
            }

            #[test]
            fn resize_grow_first_segment_should_double_capacity() {
                let mut segments = Segments::from(&[1_u8; PAGE][..]);

                segments.resize(PAGE as u64 + 1);

                assert_eq!(segments.capacity(), 2 * PAGE);
                let mut model = vec![1_u8; PAGE + 1];
                model[PAGE] = 0;
                check(&segments, &model);
            }

            #[test]
            fn resize_shrink_with_snapshot_should_leave_snapshot_intact() {
                let bytes = pattern(SEGMENT + 3000);
                let mut segments = Segments::from(&bytes[..]);
                let snapshot = segments.clone();

                segments.resize(10);
                segments.resize(SEGMENT as u64 + 3000);

                check(&snapshot, &bytes);
                let mut model = vec![0_u8; bytes.len()];
                model[..10].copy_from_slice(&bytes[..10]);
                check(&segments, &model);
            }
        }

        mod segment {
            use super::*;

            #[test]
            fn segment_should_address_by_group_and_index() {
                let mut segments = Segments::default();
                segments.resize((GROUP as u64 + 2) * SEGMENT as u64);

                for index in [0, GROUP - 1, GROUP, GROUP + 1] {
                    assert_eq!(
                        segments.segment(index).capacity(),
                        SEGMENT,
                        "index: {index}"
                    );
                }
            }
        }

        mod load {
            use super::*;

            fn load(
                len: u64,
                fail_at: Option<u64>,
            ) -> (Result<Segments, &'static str>, Vec<(u64, usize)>) {
                let bytes = pattern(len as usize);
                let mut calls = Vec::new();

                let result = Segments::load(len, |buffer, pos| {
                    calls.push((pos, buffer.len()));

                    if fail_at == Some(pos) {
                        return Err("failed");
                    }

                    buffer.copy_from_slice(&bytes[pos as usize..pos as usize + buffer.len()]);
                    Ok(())
                });

                (result, calls)
            }

            #[test]
            fn load_should_read_in_segments() {
                let len = 2 * SEGMENT as u64 + 5;

                let (segments, calls) = load(len, None);

                assert_eq!(
                    calls,
                    vec![
                        (0, SEGMENT),
                        (SEGMENT as u64, SEGMENT),
                        (2 * SEGMENT as u64, 5)
                    ]
                );
                check(&segments.unwrap(), &pattern(len as usize));
            }

            #[test]
            fn load_empty_should_not_read() {
                let (segments, calls) = load(0, None);

                assert!(calls.is_empty());
                assert!(segments.unwrap().is_empty());
            }

            #[test]
            fn load_failure_should_return_error() {
                let (result, calls) = load(10, Some(0));

                assert_eq!(result.err(), Some("failed"));
                assert_eq!(calls, vec![(0, 10)]);
            }

            #[test]
            fn load_failure_in_later_segment_should_return_error() {
                let (result, calls) = load(SEGMENT as u64 + 1, Some(SEGMENT as u64));

                assert_eq!(result.err(), Some("failed"));
                assert_eq!(calls, vec![(0, SEGMENT), (SEGMENT as u64, 1)]);
            }
        }

        mod from {
            use super::*;

            #[test]
            fn from_empty_should_be_empty() {
                assert!(Segments::from(&[][..]).is_empty());
            }

            #[test]
            fn from_should_copy_bytes_at_segment_boundaries() {
                for len in [
                    1,
                    PAGE - 1,
                    PAGE,
                    PAGE + 1,
                    SEGMENT - 1,
                    SEGMENT,
                    SEGMENT + 1,
                ] {
                    let bytes = pattern(len);

                    check(&Segments::from(&bytes[..]), &bytes);
                }
            }
        }
    }

    mod chunks {
        use super::*;

        mod iterator {
            use super::*;

            #[test]
            fn next_should_split_at_segment_and_override_page_boundaries() {
                let bytes = pattern(2 * SEGMENT);
                let mut segments = Segments::from(&bytes[..]);
                let _snapshot = segments.clone();
                segments.write(PAGE as u64 + 1, &[0]);
                let mut chunks = segments.chunks(PAGE as u64 - 1, SEGMENT as u64 + 1);

                let first = chunks.next().unwrap();
                let second = chunks.next().unwrap();

                assert_eq!(first, (PAGE as u64 - 1, &bytes[PAGE - 1..PAGE]));
                assert_eq!(second.0, PAGE as u64);
                assert_eq!(second.1.len(), PAGE);
                assert_eq!(second.1[1], 0);
            }
        }
    }
}
