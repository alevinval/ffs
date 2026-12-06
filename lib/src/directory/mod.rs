pub use direntry::DirEntry;
pub use tree_node::TreeNode;

use crate::{
    Addr, BlockDevice, Error,
    allocator::Allocator,
    directory::{
        direntry::DirEntryKind,
        visitor::{CounterVisitor, Visitor},
    },
    paths, storage,
};

mod direntry;
pub mod printer;
mod tree_node;
mod visitor;

pub fn format<D>(device: &mut D, allocator: &mut Allocator) -> Result<(), Error>
where
    D: BlockDevice,
{
    storage::store(device, 0, &TreeNode::new())?;
    allocator.allocate(device)?;
    Ok(())
}

pub fn insert_file<D>(
    device: &mut D,
    tree_allocator: &mut Allocator,
    file_allocator: &mut Allocator,
    file_path: &str,
) -> Result<DirEntry, Error>
where
    D: BlockDevice,
{
    insert_file_at(device, tree_allocator, file_allocator, file_path, 0)
}

pub fn remove_file<D>(
    device: &mut D,
    file_allocator: &mut Allocator,
    file_path: &str,
) -> Result<(), Error>
where
    D: BlockDevice,
{
    find_and_then(device, file_path, 0, |device, addr, parent, pos| {
        let entry = parent.get(pos).clone();
        *parent.get_mut(pos) = DirEntry::empty();
        storage::store(device, addr, parent)?;
        if !entry.is_dir() {
            file_allocator.release(device, entry.addr())?;
        }
        Ok(())
    })
}

pub fn get_file<D>(device: &mut D, file_path: &str) -> Result<DirEntry, Error>
where
    D: BlockDevice,
{
    find_and_then(device, file_path, 0, |_device, _addr, parent, pos| Ok(parent.get(pos).clone()))
}

pub fn prune<D>(device: &mut D, allocator: &mut Allocator, addr: Addr) -> Result<bool, Error>
where
    D: BlockDevice,
{
    let mut current: TreeNode = storage::load(device, addr)?;
    let mut dirty = false;
    for entry in current.iter_entries_mut().filter(|entry| entry.is_dir()) {
        if let Ok(pruned) = prune(device, allocator, entry.addr())
            && pruned
        {
            *entry = DirEntry::empty();
            dirty = true;
        }
    }
    if addr != 0 && current.iter_entries().count() == 0 {
        allocator.release(device, addr)?;
        return Ok(true);
    }
    if dirty {
        storage::store(device, addr, &current)?;
    }
    Ok(false)
}

pub fn count_files<D>(device: &mut D) -> Result<usize, Error>
where
    D: BlockDevice,
{
    let mut counter = CounterVisitor::new(DirEntryKind::File);
    counter.walk_from_root(device, 0)?;
    Ok(counter.result())
}

pub fn count_dirs<D>(device: &mut D) -> Result<usize, Error>
where
    D: BlockDevice,
{
    let mut counter = CounterVisitor::new(DirEntryKind::Dir);
    counter.walk_from_root(device, 0)?;
    Ok(counter.result())
}

fn insert_file_at<D>(
    device: &mut D,
    tree_allocator: &mut Allocator,
    file_allocator: &mut Allocator,
    file_path: &str,
    addr: Addr,
) -> Result<DirEntry, Error>
where
    D: BlockDevice,
{
    let mut current: TreeNode = storage::load(device, addr)?;
    if paths::dirname(file_path).is_empty() {
        if current.find(file_path).is_some() {
            return Err(Error::FileAlreadyExists);
        }

        // Files occupy a DirEntry slot but no tree block; the entry points at a metadata slot.
        current.find_unset().ok_or(Error::StorageFull)?;
        let slot = file_allocator.allocate(device)?;
        let entry = current.insert(file_path, slot, DirEntryKind::File)?;
        storage::store(device, addr, &current)?;
        return Ok(entry);
    }

    let next_path = paths::tail(file_path);
    let first_component = paths::first_component(file_path);
    if let Some(entry) = current.find(first_component) {
        if !entry.is_dir() {
            return Err(Error::FileNotFound);
        }
        return insert_file_at(device, tree_allocator, file_allocator, next_path, entry.addr());
    }

    // If we reach here, it means we need to create a new directory entry for the first component.
    // First check if the current node can fit another child directory.
    current.find_unset().ok_or(Error::StorageFull)?;
    let next_addr = tree_allocator.allocate(device)?;
    current.insert(first_component, next_addr, DirEntryKind::Dir)?;

    let entry = if paths::dirname(paths::tail(file_path)).is_empty() {
        TreeNode::new_leaf()
    } else {
        TreeNode::new()
    };
    storage::store(device, next_addr, &entry)?;
    storage::store(device, addr, &current)?;
    insert_file_at(device, tree_allocator, file_allocator, next_path, next_addr)
}

fn find_and_then<F, R, D>(
    device: &mut D,
    file_path: &str,
    addr: Addr,
    mut cb: F,
) -> Result<R, Error>
where
    D: BlockDevice,
    F: FnMut(&mut D, Addr, &mut TreeNode, usize) -> Result<R, Error>,
{
    let mut node: TreeNode = storage::load(device, addr)?;
    let first_component = paths::first_component(file_path);
    if let Some(pos) = node.find_index(first_component) {
        let next_path = paths::tail(file_path);
        if next_path == file_path {
            return cb(device, addr, &mut node, pos);
        }
        return find_and_then(device, next_path, node.get(pos).addr(), cb);
    }
    Err(Error::FileNotFound)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{device_layout::DeviceLayout, testutils::MemoryDevice};
    use std::println;

    const TREE_LAYOUT: DeviceLayout = DeviceLayout::new_with_size(0, 10, TreeNode::LEN as u32);
    const FILE_BITMAP_LAYOUT: DeviceLayout = DeviceLayout::new_with_size(TREE_LAYOUT.end(), 10, 1);

    pub(super) fn setup_tree() -> (MemoryDevice, Allocator, Allocator) {
        let mut device = MemoryDevice::new(
            512,
            TREE_LAYOUT.size_in_bytes() + FILE_BITMAP_LAYOUT.size_in_bytes(),
        );
        let mut tree_allocator = Allocator::for_data(TREE_LAYOUT, TREE_LAYOUT);
        let file_allocator = Allocator::for_data(FILE_BITMAP_LAYOUT, FILE_BITMAP_LAYOUT);
        format(&mut device, &mut tree_allocator).expect("failed to format device");
        (device, tree_allocator, file_allocator)
    }

    fn find_entry_addr<D: BlockDevice>(
        device: &mut D,
        file_path: &str,
        addr: Addr,
    ) -> Result<Addr, Error> {
        find_and_then(device, file_path, addr, |_device, _addr, parent, pos| {
            Ok(parent.get(pos).addr())
        })
    }

    #[test]
    fn test_find_addr_for_path_root() {
        let (mut device, _, _) = setup_tree();
        assert_eq!(Ok(0), find_entry_addr(&mut device, "", 0));
    }

    #[test]
    fn test_find_addr_for_path_missing() {
        let (mut device, _, _) = setup_tree();
        assert_eq!(
            Err(Error::FileNotFound),
            find_entry_addr(&mut device, "missing/path/file.txt", 0)
        );
    }

    #[test]
    fn test_find_addr_for_path_found() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        insert_file(&mut device, &mut tree_allocator, &mut file_allocator, "some/path/file.txt")
            .expect("cannot insert file");
        assert_eq!(Ok(0), find_entry_addr(&mut device, "", 0));
        assert_eq!(Ok(1), find_entry_addr(&mut device, "some", 0));
        assert_eq!(Ok(2), find_entry_addr(&mut device, "some/path", 0));
        // Files point at metadata slots, allocated independently of tree addresses.
        assert_eq!(Ok(0), find_entry_addr(&mut device, "some/path/file.txt", 0));
    }

    #[test]
    fn test_remove_file_releases_slot() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        insert_file(&mut device, &mut tree_allocator, &mut file_allocator, "dir/file.txt")
            .expect("cannot insert file");
        remove_file(&mut device, &mut file_allocator, "dir/file.txt").expect("cannot remove file");

        // The released slot is handed out again by the next insertion.
        insert_file(&mut device, &mut tree_allocator, &mut file_allocator, "dir/other.txt")
            .expect("cannot insert file");
        assert_eq!(Ok(0), find_entry_addr(&mut device, "dir/other.txt", 0));
    }

    #[test]
    fn multiple_tree_ops() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        println!("tree before insertion:");
        printer::print(&mut device, "", 0).unwrap();
        assert_eq!(0, count_dirs(&mut device).unwrap());

        let _ = insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir/second/third/file.txt",
        )
        .unwrap();
        println!("tree after insertion:");
        printer::print(&mut device, "", 0).unwrap();
        assert_eq!(3, count_dirs(&mut device).unwrap());

        let _ = get_file(&mut device, "dir/second/third/file.txt").unwrap();
        remove_file(&mut device, &mut file_allocator, "/dir/second/third/file.txt").unwrap();
        println!("tree after removal:");
        printer::print(&mut device, "", 0).unwrap();

        assert_eq!(
            Error::FileNotFound,
            get_file(&mut device, "/dir/second/third/file.txt").unwrap_err()
        );

        assert_eq!(Ok(false), prune(&mut device, &mut tree_allocator, 0));
        println!("tree after prune:");
        printer::print(&mut device, "", 0).unwrap();
        assert_eq!(0, count_dirs(&mut device).unwrap());
    }
}
