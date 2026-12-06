use core::fmt;

use crate::{
    BlockDevice, Error,
    allocator::{Allocator, DataAllocator},
    block_cache::BlockCache,
    constants,
    device_layout::DeviceLayout,
    directory::{self, printer},
    file::File,
    file_handle::FileHandle,
    meta::Meta,
    node::Node,
    paths, storage,
};

#[derive(Debug)]
pub struct Controller<D> {
    device: BlockCache<D>,
    data_allocator: Allocator,
    tree_allocator: Allocator,
    file_allocator: Allocator,
}

impl<D> Controller<D>
where
    D: BlockDevice,
{
    pub fn mount(mut device: D) -> Result<Self, Error> {
        let meta: Meta = storage::load(&mut device, 0)?;
        let device = BlockCache::mount(device);
        if meta != Meta::new() {
            return Err(Error::UnsupportedDevice);
        }
        let data_allocator = Allocator::for_data(DeviceLayout::DATA, DeviceLayout::DATA_BITMAP);
        let tree_allocator = Allocator::for_data(DeviceLayout::TREE, DeviceLayout::TREE_BITMAP);
        let file_allocator = Allocator::for_data(DeviceLayout::FILE, DeviceLayout::FILE_BITMAP);
        Ok(Self { device, data_allocator, tree_allocator, file_allocator })
    }

    pub fn unmount(self) -> D {
        self.device.unmount()
    }

    pub fn format(device: &mut D) -> Result<(), Error> {
        storage::store(device, 0, &Meta::new())?;
        directory::format(
            device,
            &mut Allocator::for_data(DeviceLayout::TREE, DeviceLayout::TREE_BITMAP),
        )?;
        Ok(())
    }

    pub fn create(&mut self, file_path: &str, data: &[u8]) -> Result<(), Error>
    where
        D: BlockDevice,
    {
        paths::validate(file_path)?;

        let file_size = data.len();
        if file_size > constants::MAX_FILE_SIZE {
            return Err(Error::FileTooLarge);
        }

        let entry = directory::insert_file(
            &mut self.device,
            &mut self.tree_allocator,
            &mut self.file_allocator,
            file_path,
        )?;
        let file = File::new(*entry.name(), entry.addr());
        let node = self.data_allocator.allocate_node_data(&mut self.device, file_size)?;
        storage::store_data(&mut self.device, node.data_addrs(), data)?;
        storage::store(&mut self.device, file.node_addr(), &node)?;
        storage::store(&mut self.device, file.node_addr(), &file)?;
        Ok(())
    }

    pub fn delete(&mut self, file_path: &str) -> Result<(), Error> {
        paths::validate(file_path)?;

        let entry = directory::get_file(&mut self.device, file_path)?;
        let node: Node = storage::load(&mut self.device, entry.addr())?;
        storage::erase::<_, Node>(&mut self.device, entry.addr())?;
        storage::erase::<_, File>(&mut self.device, entry.addr())?;
        directory::remove_file(&mut self.device, &mut self.file_allocator, file_path)?;
        directory::prune(&mut self.device, &mut self.tree_allocator, 0)?;

        // Release data blocks only after metadata is fully erased.
        self.data_allocator.release_node_data(&mut self.device, &node)?;
        Ok(())
    }

    pub fn open(&mut self, file_path: &str) -> Result<FileHandle<'_>, Error> {
        paths::validate(file_path)?;

        let direntry = directory::get_file(&mut self.device, file_path)?;
        let node: Node = storage::load(&mut self.device, direntry.addr())?;
        Ok(FileHandle::new(&mut self.device, node))
    }

    pub fn count_files(&mut self) -> Result<usize, Error> {
        directory::count_files(&mut self.device)
    }

    pub fn count_dirs(&mut self) -> Result<usize, Error> {
        directory::count_dirs(&mut self.device)
    }

    pub fn count_free_data_blocks(&mut self) -> Result<usize, Error> {
        self.data_allocator.count_free_addresses(&mut self.device)
    }

    pub fn print_tree<W>(&mut self, base_path: &str, depth: usize, out: &mut W) -> Result<(), Error>
    where
        W: fmt::Write,
    {
        paths::validate(base_path)?;
        printer::print_to(&mut self.device, base_path, depth, out)
    }

    #[cfg(feature = "std")]
    pub fn print_tree_std(&mut self, base_path: &str, depth: usize) -> Result<(), Error> {
        paths::validate(base_path)?;
        printer::print(&mut self.device, base_path, depth)
    }

    #[cfg(feature = "std")]
    pub fn print_disk_layout(&self) {
        use crate::device_layout;
        device_layout::print();
    }
}
