use crate::{Addr, FixedLen, allocator::Bitmap, block::Block, constants, directory::TreeNode};

const N_TREE: usize = 100;
const N_FILE: usize = N_TREE * TreeNode::LEN;
const N_DATA: usize = constants::NODE_DATA_BLOCKS_LEN * N_FILE;
const N_FREE: usize = N_DATA.div_ceil(Bitmap::SLOTS);

#[derive(Debug, Clone, Copy)]
pub struct DeviceLayout {
    begin: Addr,
    end: Addr,
    blocks_per_entry: Addr,
}

impl DeviceLayout {
    pub const META: Self = Self::new(0, 1);
    pub const TREE_BITMAP: Self = next(Self::META, 1, 1);
    pub const FILE_BITMAP: Self = next(Self::TREE_BITMAP, 1, 1);
    pub const DATA_BITMAP: Self = next(Self::FILE_BITMAP, N_FREE, 1);
    pub const TREE: Self = next(Self::DATA_BITMAP, N_TREE, TreeNode::BLOCKS_LEN);
    pub const FILE: Self = next(Self::TREE, N_FILE, 1);
    pub const NODE: Self = next(Self::FILE, N_FILE, 1);
    pub const DATA: Self = next(Self::NODE, N_DATA, 1);

    pub const fn new(begin: Addr, capacity: Addr) -> Self {
        Self::new_with_size(begin, capacity, 1)
    }

    pub const fn begin(self) -> Addr {
        self.begin
    }

    pub const fn end(self) -> Addr {
        self.end
    }

    pub const fn new_with_size(begin: Addr, capacity: Addr, blocks_per_entry: Addr) -> Self {
        debug_assert!(blocks_per_entry > 0, "Entry size must be greater than zero");

        let end = begin + capacity * blocks_per_entry;
        Self { begin, end, blocks_per_entry }
    }

    pub const fn sector_count(&self) -> Addr {
        self.end - self.begin
    }

    pub const fn entries_count(&self) -> Addr {
        self.sector_count() / self.blocks_per_entry
    }

    pub const fn nth(&self, logical: Addr) -> Addr {
        assert!(self.begin + logical * self.blocks_per_entry < self.end, "Address out of range");

        self.begin + (logical * self.blocks_per_entry)
    }

    pub fn iter(&self) -> impl Iterator<Item = (Addr, Addr)> {
        (0..self.entries_count()).map(|addr| (addr, self.nth(addr)))
    }

    pub fn circular_iter(&self, offset: Addr) -> impl Iterator<Item = (Addr, Addr)> {
        self.iter()
            .map(move |(addr, _)| (addr + offset) % self.entries_count())
            .map(|addr| (addr, self.nth(addr)))
    }

    pub const fn iter_sectors(&self) -> core::ops::Range<Addr> {
        self.begin..self.end
    }

    pub const fn size_in_bytes(&self) -> usize {
        self.sector_count() as usize * Block::LEN
    }
}

const fn next(prev: DeviceLayout, capacity: usize, entry_size: usize) -> DeviceLayout {
    DeviceLayout::new_with_size(prev.end, capacity as Addr, entry_size as Addr)
}

// A file's DirEntry holds a metadata slot: the same logical address selects both the
// FILE record and its NODE counterpart, so both regions must have equal capacity.
const _: () = assert!(DeviceLayout::FILE.entries_count() == DeviceLayout::NODE.entries_count());

#[cfg(feature = "std")]
pub fn print() {
    use std::println;
    println!("Disk layout:");
    println!("  Meta: {:?} ({} bytes)", DeviceLayout::META, DeviceLayout::META.size_in_bytes());
    println!(
        "  TreeBitmap: {:?} ({} bytes)",
        DeviceLayout::TREE_BITMAP,
        DeviceLayout::TREE_BITMAP.size_in_bytes()
    );
    println!(
        "  FileBitmap: {:?} ({} bytes)",
        DeviceLayout::FILE_BITMAP,
        DeviceLayout::FILE_BITMAP.size_in_bytes()
    );
    println!(
        "  DataBitmap: {:?} ({} bytes)",
        DeviceLayout::DATA_BITMAP,
        DeviceLayout::DATA_BITMAP.size_in_bytes()
    );
    println!("  Tree: {:?} ({} bytes)", DeviceLayout::TREE, DeviceLayout::TREE.size_in_bytes());
    println!("  File: {:?} ({} bytes)", DeviceLayout::FILE, DeviceLayout::FILE.size_in_bytes());
    println!("  Node: {:?} ({} bytes)", DeviceLayout::NODE, DeviceLayout::NODE.size_in_bytes());
    println!("  Data: {:?} ({} bytes)", DeviceLayout::DATA, DeviceLayout::DATA.size_in_bytes());
    println!();
}

#[cfg(test)]
mod tests {

    use super::*;

    fn assert_continuous_layout_range(a: DeviceLayout, b: DeviceLayout) {
        assert!(a.end == b.begin, "range {a:?} does not end where {b:?} begins");
    }

    #[test]
    fn layout_ranges_are_continuous() {
        assert_continuous_layout_range(DeviceLayout::META, DeviceLayout::TREE_BITMAP);
        assert_continuous_layout_range(DeviceLayout::TREE_BITMAP, DeviceLayout::FILE_BITMAP);
        assert_continuous_layout_range(DeviceLayout::FILE_BITMAP, DeviceLayout::DATA_BITMAP);
        assert_continuous_layout_range(DeviceLayout::DATA_BITMAP, DeviceLayout::TREE);
        assert_continuous_layout_range(DeviceLayout::TREE, DeviceLayout::FILE);
        assert_continuous_layout_range(DeviceLayout::FILE, DeviceLayout::NODE);
        assert_continuous_layout_range(DeviceLayout::NODE, DeviceLayout::DATA);
    }

    #[test]
    fn new_with_size() {
        let sut = DeviceLayout::new_with_size(2, 12, 4);
        assert_eq!(sut.begin, 2);
        assert_eq!(sut.end, 50);
        assert_eq!(sut.sector_count(), 48);
        assert_eq!(sut.entries_count(), 12);
    }

    #[test]
    fn iter() {
        let sut = DeviceLayout::new(5, 10);
        let mut iter = sut.iter();
        assert_eq!(Some((0, 5)), iter.next());
        assert_eq!(Some((1, 6)), iter.next());
        assert_eq!(Some((2, 7)), iter.next());
        assert_eq!(Some((3, 8)), iter.next());
    }

    #[test]
    fn circular_iter() {
        let sut = DeviceLayout::new(5, 10);
        let mut iter = sut.circular_iter(8);
        assert_eq!(Some((8, 13)), iter.next());
        assert_eq!(Some((9, 14)), iter.next());
        assert_eq!(Some((0, 5)), iter.next());
        assert_eq!(Some((1, 6)), iter.next());
    }

    #[test]
    fn iter_sectors() {
        let sut = DeviceLayout::new(5, 10);
        let iter = sut.iter_sectors();
        assert_eq!(5, iter.start);
        assert_eq!(15, iter.end);
    }

    #[test]
    fn nth() {
        let sut = DeviceLayout::new(0, 10);
        assert_eq!(sut.nth(5), 5);
    }

    #[test]
    #[should_panic(expected = "Address out of range")]
    fn nth_out_of_bounds() {
        DeviceLayout::new(0, 10).nth(10);
    }

    #[test]
    fn test_size_in_bytes() {
        let sut = DeviceLayout::new(0, 10);
        assert_eq!(sut.size_in_bytes(), 10 * Block::LEN);

        let sut = DeviceLayout::new_with_size(0, 10, 2);
        assert_eq!(sut.size_in_bytes(), 10 * Block::LEN * 2);
    }

    mod with_size {
        use super::*;

        #[test]
        fn nth() {
            let sut = DeviceLayout::new_with_size(1, 10, 2);
            assert_eq!(sut.nth(0), 1);
            assert_eq!(sut.nth(1), 3);
            assert_eq!(sut.nth(2), 5);
            assert_eq!(sut.nth(3), 7);
        }

        #[test]
        fn iter() {
            let sut = DeviceLayout::new_with_size(1, 13, 4);
            let mut iter = sut.iter();
            assert_eq!(Some((0, 1)), iter.next());
            assert_eq!(Some((1, 5)), iter.next());
            assert_eq!(Some((2, 9)), iter.next());
            assert_eq!(Some((3, 13)), iter.next());
        }

        #[test]
        fn circular_iter() {
            let sut = DeviceLayout::new_with_size(1, 13, 4);
            let mut iter = sut.circular_iter(2);
            assert_eq!(Some((2, 9)), iter.next());
            assert_eq!(Some((3, 13)), iter.next());
            assert_eq!(Some((4, 17)), iter.next());
            assert_eq!(Some((5, 21)), iter.next());
        }
    }
}
