use std::{
    fs::{self, File},
    io::{self, Seek},
    path::Path,
};

use walkdir::WalkDir;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

// Keep archive names relative and portable. Never dereference a link to data
// outside the selection, or silently omit an unreadable entry.
fn visit(
    root: &Path,
    mut add: impl FnMut(&Path, &str, &fs::Metadata) -> io::Result<()>,
) -> io::Result<u64> {
    if !fs::symlink_metadata(root)?.is_dir() || root.file_name().is_none() {
        return Err(io::Error::other("请选择普通文件夹"));
    }
    let mut total = 0_u64;
    for entry in WalkDir::new(root)
        .follow_root_links(false)
        .sort_by_file_name()
    {
        let entry = entry?;
        let meta = fs::symlink_metadata(entry.path())?;
        if !meta.is_dir() && !meta.is_file() {
            return Err(io::Error::other("文件夹含有链接或特殊文件，请移除后重试"));
        }
        let relative = entry
            .path()
            .strip_prefix(root.parent().unwrap())
            .map_err(io::Error::other)?;
        let mut parts = Vec::new();
        for part in relative.components() {
            let name = part
                .as_os_str()
                .to_str()
                .ok_or_else(|| io::Error::other("文件名编码无效"))?;
            if name.contains(['\\', ':']) || name == ".." || name == "." {
                return Err(io::Error::other("文件夹中包含不兼容的文件名"));
            }
            parts.push(name);
        }
        if meta.is_file() {
            total = total
                .checked_add(meta.len())
                .ok_or_else(|| io::Error::other("文件夹过大"))?;
        }
        add(entry.path(), &parts.join("/"), &meta)?;
    }
    Ok(total)
}

pub(crate) fn size(root: &Path) -> io::Result<u64> {
    visit(root, |_, _, _| Ok(()))
}

pub(crate) fn archive(root: &Path) -> io::Result<(File, u64)> {
    let mut zip = ZipWriter::new(tempfile::tempfile()?);
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    visit(root, |path, name, meta| {
        if meta.is_dir() {
            zip.add_directory(name, options)?;
        } else {
            let mut input = File::open(path)?;
            zip.start_file(name, options.large_file(meta.len() >= u32::MAX as u64))?;
            if io::copy(&mut input, &mut zip)? != meta.len() {
                return Err(io::Error::other("打包期间文件大小发生变化，请重试"));
            }
        }
        Ok(())
    })?;
    let mut file = zip.finish()?;
    let len = file.metadata()?.len();
    file.rewind()?;
    Ok((file, len))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn archive_preserves_relative_names_bytes_and_empty_directories() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("资料");
        fs::create_dir_all(root.join("sub/empty")).unwrap();
        fs::write(root.join("sub/report 1.txt"), b"payload").unwrap();
        assert_eq!(size(&root).unwrap(), 7);
        let (file, len) = archive(&root).unwrap();
        assert_eq!(file.metadata().unwrap().len(), len);
        let mut zip = zip::ZipArchive::new(file).unwrap();
        assert!(zip.by_name("资料/sub/empty/").unwrap().is_dir());
        let mut bytes = Vec::new();
        zip.by_name("资料/sub/report 1.txt")
            .unwrap()
            .read_to_end(&mut bytes)
            .unwrap();
        assert_eq!(bytes, b"payload");
    }

    #[cfg(unix)]
    #[test]
    fn refuses_links_outside_selection() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("selected");
        fs::create_dir(&root).unwrap();
        std::os::unix::fs::symlink(dir.path(), root.join("link")).unwrap();
        assert!(size(&root).is_err());
        assert!(archive(&root).is_err());
    }
}
