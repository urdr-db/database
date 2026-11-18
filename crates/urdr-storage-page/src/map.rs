//! The page map: two bits per page recording whether it is free, allocated
//! but unwritten, or written.
//!
//! Pages are split into groups of [`GROUP_PAGES`]. Each group has one map
//! page, at the group's first page (page 1 for group 0, after the file
//! header). A map page's payload starts with a 16-byte group header (the
//! group's high-water mark: one past the highest page of the group ever
//! handed out, relative to the group's first page; page 0 counts, map pages
//! do not) followed by the bits.

use urdr_storage_api::{Lsn, PAGE_PAYLOAD_SIZE, PageBuf, PageId, PageType};

/// Bytes of the map payload before the bits.
const GROUP_HEADER: usize = 16;

/// Pages tracked by one map page: four per byte.
pub const GROUP_PAGES: u64 = ((PAGE_PAYLOAD_SIZE - GROUP_HEADER) * 4) as u64;

/// What the map records for one page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageState {
    /// Never allocated, or freed.
    Free = 0,
    /// Allocated but not written since.
    Allocated = 1,
    /// Allocated and written.
    Written = 2,
    /// Owned by the store: the file header or a map page.
    Reserved = 3,
}

impl PageState {
    fn from_bits(b: u8) -> Self {
        match b & 3 {
            0 => Self::Free,
            1 => Self::Allocated,
            2 => Self::Written,
            _ => Self::Reserved,
        }
    }
}

/// The map page of group `g`.
pub fn map_page(group: u64) -> PageId {
    if group == 0 {
        PageId(1)
    } else {
        PageId(group * GROUP_PAGES)
    }
}

/// The group page `id` belongs to.
pub fn group_of(id: PageId) -> u64 {
    id.0 / GROUP_PAGES
}

/// Whether `id` is the file header or a map page.
pub fn is_reserved(id: PageId) -> bool {
    id.0 == 0 || map_page(group_of(id)) == id
}

/// One group's map, held in memory.
#[derive(Debug, Clone)]
pub struct Group {
    bits: Vec<u8>,
    /// One past the highest page of the group handed out, relative to the
    /// group's first page.
    pub high_water: u64,
    /// Changed since it was last written.
    pub dirty: bool,
    /// No free page lies below this index (in memory only).
    pub hint: u64,
    /// LSN of the last logged allocate or free applied to this group. It is
    /// stored as the map page's LSN, so recovery replays only later records.
    pub lsn: Lsn,
}

impl Group {
    /// An empty group: only its reserved pages are in use.
    pub fn new(group: u64) -> Self {
        let mut g = Self {
            bits: vec![0; PAGE_PAYLOAD_SIZE - GROUP_HEADER],
            high_water: 0,
            dirty: true,
            hint: 0,
            lsn: Lsn::ZERO,
        };
        let first = group * GROUP_PAGES;
        g.set(map_page(group).0 - first, PageState::Reserved);
        if group == 0 {
            // Page 0 counts towards the page count; map pages do not, as
            // they are never handed out.
            g.set(0, PageState::Reserved);
            g.high_water = 1;
        }
        g
    }

    /// The state of the page at `index` within the group.
    pub fn get(&self, index: u64) -> PageState {
        let byte = self.bits[(index / 4) as usize];
        PageState::from_bits(byte >> ((index % 4) * 2))
    }

    /// Sets the state of the page at `index` within the group.
    pub fn set(&mut self, index: u64, state: PageState) {
        let byte = &mut self.bits[(index / 4) as usize];
        let shift = (index % 4) * 2;
        *byte = (*byte & !(3 << shift)) | ((state as u8) << shift);
        self.dirty = true;
    }

    /// The lowest free page at or after `from`, below `limit`.
    pub fn find_free(&self, from: u64, limit: u64) -> Option<u64> {
        let mut i = from;
        while i < limit {
            if self.get(i) == PageState::Free {
                return Some(i);
            }
            i += 1;
        }
        None
    }

    /// Encodes the group into a map page (not sealed).
    pub fn encode(&self, page: &mut PageBuf) {
        page.set_page_type(PageType::FreeList);
        page.set_lsn(self.lsn);
        let p = page.payload_mut();
        p[..8].copy_from_slice(&self.high_water.to_le_bytes());
        p[8..GROUP_HEADER].fill(0);
        p[GROUP_HEADER..].copy_from_slice(&self.bits);
    }

    /// Decodes a verified map page.
    pub fn decode(page: &PageBuf) -> Option<Self> {
        let p = page.payload();
        let mut hw = [0u8; 8];
        hw.copy_from_slice(&p[..8]);
        let high_water = u64::from_le_bytes(hw);
        if high_water > GROUP_PAGES || p[8..GROUP_HEADER].iter().any(|&b| b != 0) {
            return None;
        }
        Some(Self {
            bits: p[GROUP_HEADER..].to_vec(),
            high_water,
            dirty: false,
            hint: 0,
            lsn: page.raw_lsn(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout() {
        assert_eq!(GROUP_PAGES, 32_576);
        assert_eq!(map_page(0), PageId(1));
        assert_eq!(map_page(3), PageId(3 * GROUP_PAGES));
        assert!(is_reserved(PageId(0)));
        assert!(is_reserved(PageId(1)));
        assert!(!is_reserved(PageId(2)));
        assert!(is_reserved(PageId(GROUP_PAGES)));
        assert!(!is_reserved(PageId(GROUP_PAGES + 1)));
    }

    #[test]
    fn states_round_trip_through_a_page() {
        let mut g = Group::new(0);
        assert_eq!(g.get(0), PageState::Reserved);
        assert_eq!(g.get(1), PageState::Reserved);
        assert_eq!(g.high_water, 1);
        g.set(2, PageState::Allocated);
        g.set(3, PageState::Written);
        g.set(GROUP_PAGES - 1, PageState::Written);
        g.high_water = GROUP_PAGES;
        let mut page = PageBuf::zeroed();
        g.encode(&mut page);
        let d = Group::decode(&page).unwrap_or_else(|| Group::new(9));
        for i in [0, 1, 2, 3, 4, GROUP_PAGES - 1] {
            assert_eq!(d.get(i), g.get(i), "page {i}");
        }
        assert_eq!(d.high_water, GROUP_PAGES);
        assert_eq!(d.find_free(0, GROUP_PAGES), Some(4));
    }

    #[test]
    fn later_groups_reserve_only_their_map_page() {
        let g = Group::new(2);
        assert_eq!(g.get(0), PageState::Reserved);
        assert_eq!(g.get(1), PageState::Free);
        assert_eq!(g.high_water, 0);
    }
}
