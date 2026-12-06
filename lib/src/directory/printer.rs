use core::fmt;

use crate::{Addr, BlockDevice, Error, TreeNode, directory::find_and_then, storage};

pub fn print_to<D, W>(
    device: &mut D,
    base_path: &str,
    depth: usize,
    out: &mut W,
) -> Result<(), Error>
where
    D: BlockDevice,
    W: fmt::Write,
{
    find_and_then(device, base_path, 0, |device, _addr, node, pos| {
        let entry = node.get(pos);
        if !entry.is_dir() {
            return Err(Error::DirectoryNotFound);
        }
        print_in_order(device, entry.addr(), depth, 0, out)?;
        Ok(())
    })
}

#[cfg(feature = "std")]
pub fn print<D>(device: &mut D, base_path: &str, depth: usize) -> Result<(), Error>
where
    D: BlockDevice,
{
    use std::{println, string::String};

    let mut txt = String::new();
    print_to(device, base_path, depth, &mut txt)?;
    println!("{txt}");
    Ok(())
}

fn print_in_order<D, W>(
    device: &mut D,
    addr: Addr,
    max_depth: usize,
    depth: usize,
    out: &mut W,
) -> Result<(), Error>
where
    D: BlockDevice,
    W: fmt::Write,
{
    if max_depth > 0 && depth >= max_depth {
        return Ok(());
    } else if depth == 0 {
        if addr == 0 {
            out.write_str("$/\n")?;
        } else {
            out.write_str("../\n")?;
        }
    }
    let node: TreeNode = storage::load(device, addr)?;
    for entry in node.iter_entries().filter(|entry| entry.is_dir()) {
        out.write_fmt(format_args!("{}{}/\n", "  ".repeat(depth + 1), entry.name().as_str()))?;
        print_in_order(device, entry.addr(), max_depth, depth + 1, out)?;
    }
    for entry in node.iter_entries().filter(|e| !e.is_dir()) {
        out.write_fmt(format_args!("{}{}\n", "  ".repeat(depth + 1), entry.name().as_str()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::string::String;

    use crate::directory::{self, tests::setup_tree};

    use super::*;

    fn assert_empty_print<D: BlockDevice>(device: &mut D) {
        let mut out = String::new();
        assert_eq!(Ok(()), print_to(device, "", 0, &mut out));
        assert_eq!("$/\n", &out);
    }

    #[test]
    fn test_print_tree() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        assert_empty_print(&mut device);

        directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir2/old.txt",
        )
        .expect("should insert file");
        directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir2/dir3/file.txt",
        )
        .expect("shoud insert file");
        let mut actual = String::new();
        assert_eq!(Ok(()), print_to(&mut device, "", 0, &mut actual));
        let expected = "$/
  dir1/
    dir2/
      dir3/
        file.txt
      old.txt
";
        assert_eq!(expected, &actual);
    }

    #[test]
    fn test_print_tree_relative() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        assert_empty_print(&mut device);

        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir2/dir3/file.txt",
        );
        let mut actual = String::new();
        assert_eq!(Ok(()), print_to(&mut device, "dir1/dir2", 0, &mut actual));
        let expected = "../
  dir3/
    file.txt
";
        assert_eq!(expected, &actual);
    }

    #[test]
    fn test_print_tree_relative_and_max_depth() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        assert_empty_print(&mut device);

        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir2/dir3/file.txt",
        );
        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir3/file.txt",
        );
        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir3/dir4/dir5/file.txt",
        );
        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/file.txt",
        );
        let mut actual = String::new();
        assert_eq!(Ok(()), print_to(&mut device, "dir1", 2, &mut actual));
        let expected = "../
  dir2/
    dir3/
  dir3/
    dir4/
    file.txt
  file.txt
";
        assert_eq!(expected, &actual);
    }

    #[test]
    fn test_print_file_fails() {
        let (mut device, mut tree_allocator, mut file_allocator) = setup_tree();
        assert_empty_print(&mut device);

        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir2/dir3/file.txt",
        );
        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir3/file.txt",
        );
        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/dir3/dir4/dir5/file.txt",
        );
        let _ = directory::insert_file(
            &mut device,
            &mut tree_allocator,
            &mut file_allocator,
            "dir1/file.txt",
        );

        let mut out = String::new();
        let result = print_to(&mut device, "dir1/file.txt", 0, &mut out);
        assert_eq!(Err(Error::DirectoryNotFound), result);
    }
}
