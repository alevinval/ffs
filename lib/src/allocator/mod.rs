use crate::{
    Addr, Block, BlockDevice, Deserializable, Error, Serializable, constants,
    device_layout::DeviceLayout, node::Node,
};
pub use bitmap::Bitmap;

mod bitmap;

#[derive(Debug)]
pub struct Allocator {
    layout: DeviceLayout,
    /// Exclusive upper bound of allocatable addresses; the layout's bitmaps may cover more.
    upper_bound: Addr,
    last_accessed: Addr,
}

impl Allocator {
    /// Creates an allocator for `data`'s entries, whose free status is tracked by
    /// `bitmap_layout`'s bitmaps.
    pub const fn for_data(data: DeviceLayout, bitmap_layout: DeviceLayout) -> Self {
        Self { layout: bitmap_layout, upper_bound: data.entries_count(), last_accessed: 0 }
    }

    /// Convenience constructor for the case where addresses are allocated directly from
    /// `layout` itself.
    pub const fn from_layout(layout: DeviceLayout) -> Self {
        Self::for_data(layout, layout)
    }

    /// Counts the number of free addresses, counts each bitmap of the layout.
    pub fn count_free_addresses<D: BlockDevice>(&self, device: &mut D) -> Result<usize, Error> {
        let mut total = 0;
        let mut block = Block::new();
        for (idx, sector) in self.layout.iter() {
            device.read(sector, &mut block)?;
            let bitmap = Bitmap::deserialize(&mut block.reader())?;
            total += bitmap.count_free_below(self.limit_for(idx));
        }
        Ok(total)
    }

    /// Attempts to allocate `n` blocks and stores the allocated indices in the provided `buffer`.
    ///
    /// # Arguments
    /// - `n`: The number of blocks to allocate.
    /// - `out`: A mutable slice used to store the resulting allocated indices. Must be at least `n` in length.
    ///
    /// # Returns
    /// - `Ok(())` if exactly `n` blocks were successfully allocated and stored in `buffer[0..n]`.
    /// - `Err(Error::BufferTooSmall)` if the buffer is too small to hold `n` indices.
    /// - `Err(Error::StorageFull)` if fewer than `n` blocks could be allocated. In this case,
    ///   allocated blocks will be automatically released.
    ///
    pub fn allocate_n<D: BlockDevice>(
        &mut self,
        device: &mut D,
        addrs: &mut [Addr],
        n: usize,
    ) -> Result<(), Error> {
        if addrs.len() < n {
            return Err(Error::BufferTooSmall { expected: n, found: addrs.len() });
        }

        let mut current = 0;
        while current < n {
            if let Ok(addr) = self.allocate(device) {
                addrs[current] = addr;
                current += 1;
            } else {
                for addr in addrs.iter().take(current) {
                    self.release(device, *addr)?;
                }
                return Err(Error::StorageFull);
            }
        }
        Ok(())
    }

    /// Attempts to allocate a single block from the storage pool.
    ///
    /// # Returns
    /// - `Ok(Addr)` if a block was successfully allocated.
    /// - `Err(Error::StorageFull)` if no free blocks are available.
    ///
    /// # Notes
    /// - Uses a circular scan starting from `self.last_accessed` for improved allocation locality.
    /// - Updates `self.last_accessed` to the most recent allocation position to avoid always starting from 0.
    pub fn allocate<D: BlockDevice>(&mut self, device: &mut D) -> Result<Addr, Error> {
        let mut block = Block::new();

        for (addr, sector) in self.layout.circular_iter(self.last_accessed) {
            let limit = self.limit_for(addr);
            if limit == 0 {
                // The bitmap lies entirely beyond the upper bound.
                continue;
            }
            device.read(sector, &mut block)?;
            let mut bitmap = Bitmap::deserialize(&mut block.reader())?;

            if let Some(bitmap_addr) = bitmap.take_below(limit) {
                bitmap.serialize(&mut block.writer())?;
                device.write(sector, &block)?;
                self.last_accessed = addr;
                return Ok(to_addr(addr, bitmap_addr));
            }
        }
        Err(Error::StorageFull)
    }

    /// Releases an allocated block back into the pool.
    ///
    /// # Arguments
    /// - `addr`: The address of the block to release.
    ///
    /// # Notes
    /// - Safe to call multiple times on the same address, though redundant calls may have no effect.
    /// - May adjust `self.last_accessed` to improve future allocation locality.
    pub fn release<D: BlockDevice>(&mut self, device: &mut D, addr: Addr) -> Result<(), Error> {
        if addr >= self.upper_bound {
            return Err(Error::AddressOutOfRange { addr, bound: self.upper_bound });
        }
        let bitmap_addr = to_bitmap_addr(addr);
        let bitmap_sector = self.layout.nth(bitmap_addr);
        let bitmap_offset = to_bitmap_offset(addr);

        let mut block = Block::new();
        device.read(bitmap_sector, &mut block)?;

        let mut bitmap = Bitmap::deserialize(&mut block.reader())?;
        bitmap.release(bitmap_offset);
        bitmap.serialize(&mut block.writer())?;

        device.write(bitmap_sector, &block)?;
        if bitmap_addr < self.last_accessed {
            self.last_accessed = bitmap_addr;
        }
        Ok(())
    }

    /// The address limit for the bitmap at `bitmap_idx`. Only the last bitmap can be
    /// partially covered by the upper bound.
    const fn limit_for(&self, bitmap_idx: Addr) -> Addr {
        self.upper_bound.saturating_sub(bitmap_idx * Bitmap::SLOTS as Addr)
    }
}

/// Provides utility functions so the [`Allocator`] can work with [`Node`] and file data.
pub trait DataAllocator {
    fn allocate_node_data<D: BlockDevice>(
        &mut self,
        device: &mut D,
        file_size: usize,
    ) -> Result<Node, Error>;

    fn release_node_data<D: BlockDevice>(
        &mut self,
        device: &mut D,
        node: &Node,
    ) -> Result<(), Error>;
}

impl DataAllocator for Allocator {
    /// Attempts to allocate enough blocks to fit `file_size` bytes and returns a [`Node`] instance
    /// with all the allocated addresses.
    fn allocate_node_data<D: BlockDevice>(
        &mut self,
        device: &mut D,
        file_size: usize,
    ) -> Result<Node, Error> {
        let mut block_addrs = [0; constants::NODE_DATA_BLOCKS_LEN];
        self.allocate_n(device, &mut block_addrs, file_size.div_ceil(Block::LEN))?;
        Ok(Node::new(file_size as u16, block_addrs))
    }

    /// Attempts to allocate enough blocks to fit `file_size` bytes and returns a [`Node`] instance
    /// with all the allocated addresses.
    fn release_node_data<D: BlockDevice>(
        &mut self,
        device: &mut D,
        node: &Node,
    ) -> Result<(), Error> {
        for addr in node.data_addrs() {
            self.release(device, *addr)?;
        }
        Ok(())
    }
}

const fn to_bitmap_offset(addr: Addr) -> Addr {
    addr % Bitmap::SLOTS as Addr
}

const fn to_bitmap_addr(addr: Addr) -> Addr {
    addr / Bitmap::SLOTS as Addr
}

const fn to_addr(bitmap_addr: Addr, allocated_addr: Addr) -> Addr {
    bitmap_addr * Bitmap::SLOTS as Addr + allocated_addr
}

#[cfg(test)]
mod tests {
    use crate::testutils::MemoryDevice;

    use super::*;

    const TEST_LAYOUT: DeviceLayout = DeviceLayout::new(0, 2);
    /// The full address space tracked by [`TEST_LAYOUT`]'s bitmaps.
    const TEST_UPPER_BOUND: Addr = TEST_LAYOUT.entries_count() * Bitmap::SLOTS as Addr;

    fn get_sut() -> (MemoryDevice, Allocator) {
        let device = MemoryDevice::fit(TEST_LAYOUT.sector_count());
        let sut = Allocator::for_data(DeviceLayout::new(0, TEST_UPPER_BOUND), TEST_LAYOUT);
        (device, sut)
    }

    fn take_nth_blocks<D: BlockDevice>(
        sut: &mut Allocator,
        device: &mut D,
        n: usize,
    ) -> Result<Addr, Error> {
        let mut last = Ok(0);
        for _ in 0..n {
            last = sut.allocate(device);
        }
        last
    }

    #[test]
    fn allocate() {
        let (mut device, mut sut) = get_sut();

        assert_eq!(Ok(8192), sut.count_free_addresses(&mut device));
        assert_eq!(Ok(0), sut.allocate(&mut device));
        assert_eq!(Ok(8191), sut.count_free_addresses(&mut device));

        assert_eq!(Ok(8191), take_nth_blocks(&mut sut, &mut device, 8191));
        assert_eq!(Ok(0), sut.count_free_addresses(&mut device));
    }

    #[test]
    fn release() {
        let (mut device, mut sut) = get_sut();

        assert_eq!(Ok(8191), take_nth_blocks(&mut sut, &mut device, 8192));
        assert_eq!(Ok(0), sut.count_free_addresses(&mut device));

        assert_eq!(Ok(()), sut.release(&mut device, 4000));
        assert_eq!(Ok(()), sut.release(&mut device, 5000));
        assert_eq!(Ok(()), sut.release(&mut device, 6000));
        assert_eq!(Ok(3), sut.count_free_addresses(&mut device));

        assert_eq!(Ok(4000), sut.allocate(&mut device));
        assert_eq!(Ok(5000), sut.allocate(&mut device));
        assert_eq!(Ok(6000), sut.allocate(&mut device));
    }

    #[test]
    fn allocate_n() {
        let (mut device, mut sut) = get_sut();

        assert_eq!(Ok(8191), take_nth_blocks(&mut sut, &mut device, 8192));
        assert_eq!(Ok(0), sut.count_free_addresses(&mut device));

        let mut addrs = [0; 10];
        assert_eq!(Err(Error::StorageFull), sut.allocate_n(&mut device, &mut addrs, 8));

        // Release sparse addresses
        assert_eq!(Ok(()), sut.release(&mut device, 100));
        assert_eq!(Ok(()), sut.release(&mut device, 200));
        assert_eq!(Ok(()), sut.release(&mut device, 300));
        assert_eq!(Ok(()), sut.release(&mut device, 1000));
        assert_eq!(Ok(()), sut.release(&mut device, 2000));
        assert_eq!(Ok(()), sut.release(&mut device, 3000));
        assert_eq!(Ok(()), sut.release(&mut device, 7500));
        assert_eq!(Ok(()), sut.release(&mut device, 1300));

        assert_eq!(Ok(()), sut.allocate_n(&mut device, &mut addrs, 8));
        assert_eq!([100, 200, 300, 1000, 1300, 2000, 3000, 7500], addrs[0..8]);

        // Now reproduce a rollback
        addrs[0..8].iter().for_each(|n| sut.release(&mut device, *n).unwrap());

        assert_eq!(Ok(8), sut.count_free_addresses(&mut device));
        assert_eq!(Err(Error::StorageFull), sut.allocate_n(&mut device, &mut addrs, 10));
        assert_eq!(Ok(8), sut.count_free_addresses(&mut device));
    }

    #[test]
    fn allocate_respects_upper_bound() {
        let mut device = MemoryDevice::fit(TEST_LAYOUT.sector_count());
        // The layout covers 2 * SLOTS addresses, but the allocator must never hand out
        // addresses beyond the upper bound.
        let mut sut = Allocator::for_data(DeviceLayout::new(0, 5), TEST_LAYOUT);

        assert_eq!(Ok(5), sut.count_free_addresses(&mut device));
        for expected in 0..5 {
            assert_eq!(Ok(expected), sut.allocate(&mut device));
        }
        assert_eq!(Err(Error::StorageFull), sut.allocate(&mut device));
        assert_eq!(Ok(0), sut.count_free_addresses(&mut device));
    }

    #[test]
    fn release_out_of_bound() {
        let (mut device, mut sut) = get_sut();

        assert_eq!(
            Err(Error::AddressOutOfRange { addr: TEST_UPPER_BOUND, bound: TEST_UPPER_BOUND }),
            sut.release(&mut device, TEST_UPPER_BOUND)
        );
    }

    #[test]
    fn allocate_node_data() {
        let (mut device, mut sut) = get_sut();

        let node = sut.allocate_node_data(&mut device, 1).unwrap();
        assert_eq!([0, 0, 0, 0, 0, 0, 0, 0, 0, 0], node.data_addrs());

        let node = sut.allocate_node_data(&mut device, 128).unwrap();
        assert_eq!([1, 0, 0, 0, 0, 0, 0, 0, 0, 0], node.data_addrs());

        let node = sut.allocate_node_data(&mut device, 512).unwrap();
        assert_eq!([2, 0, 0, 0, 0, 0, 0, 0, 0, 0], node.data_addrs());

        let node = sut.allocate_node_data(&mut device, 1500).unwrap();
        assert_eq!([3, 4, 5, 0, 0, 0, 0, 0, 0, 0], node.data_addrs());
    }
}
