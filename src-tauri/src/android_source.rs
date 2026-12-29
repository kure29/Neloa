use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

pub(crate) struct Asset {
    file: File,
    offset: u64,
    length: Option<u64>,
}

#[cfg(all(not(flutter), target_os = "android"))]
mod bridge {
    use super::Asset;
    use std::{fs::File, os::fd::FromRawFd};
    use tauri::{plugin::PluginHandle, AppHandle, Manager, Wry};

    struct ContentSource(PluginHandle<Wry>);

    pub(crate) fn init() -> tauri::plugin::TauriPlugin<Wry> {
        tauri::plugin::Builder::new("content-source")
            .setup(|app, api| {
                let handle =
                    api.register_android_plugin("com.kure29.neloa", "ContentSourcePlugin")?;
                app.manage(ContentSource(handle));
                Ok(())
            })
            .build()
    }

    #[derive(serde::Deserialize)]
    struct Descriptor {
        fd: i32,
        offset: i64,
        length: i64,
    }

    pub(crate) fn open(app: &AppHandle, uri: &str) -> Result<Asset, String> {
        let source = app.state::<ContentSource>();
        let descriptor: Descriptor = source
            .inner()
            .0
            .run_mobile_plugin("openContent", serde_json::json!({ "uri": uri }))
            .map_err(|error| format!("无法读取 Android 选中的文件：{error}"))?;
        if descriptor.fd < 0 {
            return Err("Android 文件描述符无效".into());
        }
        // SAFETY: openContent transfers sole ownership via detachFd in this process.
        let file = unsafe { File::from_raw_fd(descriptor.fd) };
        let offset = u64::try_from(descriptor.offset).map_err(|_| "Android 文件偏移无效")?;
        let length = match descriptor.length {
            -1 => None,
            size => Some(u64::try_from(size).map_err(|_| "Android 文件长度无效")?),
        };
        Ok(Asset {
            file,
            offset,
            length,
        })
    }
}

#[cfg(all(not(flutter), target_os = "android"))]
pub(crate) use bridge::{init, open};

impl Asset {
    #[cfg(all(flutter, target_os = "android"))]
    pub(crate) fn whole(file: File) -> Self {
        Self {
            file,
            offset: 0,
            length: None,
        }
    }

    #[cfg(any(not(flutter), test))]
    pub(crate) fn size(&self) -> u64 {
        self.length.unwrap_or_else(|| {
            self.file
                .metadata()
                .map_or(0, |m| m.len().saturating_sub(self.offset))
        })
    }

    pub(crate) fn prepare(mut self, cache: &Path) -> io::Result<(File, u64)> {
        // A pipe can report zero bytes even when data is available. Only stream
        // a complete regular file that can rewind for legacy pre-hashing.
        if let Ok(metadata) = self.file.metadata() {
            let size = metadata.len();
            if metadata.is_file()
                && self.offset == 0
                && size > 0
                && self.length.is_none_or(|length| length == size)
                && self.file.rewind().is_ok()
            {
                return Ok((self.file, size));
            }
        }

        // Never read past the selected asset. An anonymous temporary file is
        // removed on close, including on copy errors and cancelled transfers.
        if self.offset != 0 {
            self.file.seek(SeekFrom::Start(self.offset))?;
        }
        std::fs::create_dir_all(cache)?;
        let mut staged = tempfile::tempfile_in(cache)?;
        let mut reader = self.file.take(self.length.unwrap_or(u64::MAX));
        let size = io::copy(&mut reader, &mut staged)?;
        if self.length.is_some_and(|length| length != size) {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "Android 文件长度已变化",
            ));
        }
        staged.rewind()?;
        Ok((staged, size))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn asset(bytes: &[u8], offset: u64, length: Option<u64>) -> Asset {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file.rewind().unwrap();
        Asset {
            file,
            offset,
            length,
        }
    }

    #[test]
    fn large_regular_file_needs_no_cache() {
        let directory = tempfile::tempdir().unwrap();
        let blocked = directory.path().join("file");
        std::fs::write(&blocked, b"").unwrap();
        let cache = blocked.join("unused");
        let item = asset(b"first", 0, None);
        let size = 5_u64 << 30;
        item.file.set_len(size).unwrap();
        assert_eq!(item.size(), size);
        let (mut file, len) = item.prepare(&cache).unwrap();
        assert_eq!(len, size);
        assert!(!cache.exists());
        let mut start = [0; 5];
        file.read_exact(&mut start).unwrap();
        assert_eq!(&start, b"first");
    }

    #[test]
    fn empty_asset_remains_empty() {
        let dir = tempfile::tempdir().unwrap();
        let (mut staged, size) = asset(b"private", 0, Some(0)).prepare(dir.path()).unwrap();
        assert_eq!(size, 0);
        assert_eq!(staged.read(&mut [0]).unwrap(), 0);
    }

    #[test]
    fn bounded_assets_exclude_surrounding_bytes() {
        let dir = tempfile::tempdir().unwrap();
        for (offset, expected) in [(0, b"abc"), (3, b"def")] {
            let item = asset(b"abcdefghi", offset, Some(3));
            assert_eq!(item.size(), 3);
            let (mut staged, size) = item.prepare(dir.path()).unwrap();
            let mut bytes = Vec::new();
            staged.read_to_end(&mut bytes).unwrap();
            assert_eq!(size, 3);
            assert_eq!(bytes, expected);
        }
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn truncated_asset_fails_without_leaving_a_copy() {
        let dir = tempfile::tempdir().unwrap();
        let error = asset(b"short", 2, Some(4)).prepare(dir.path()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[cfg(unix)]
    #[test]
    fn unknown_length_stream_is_staged_and_rewindable() {
        use std::os::fd::OwnedFd;
        let dir = tempfile::tempdir().unwrap();
        let (input, mut output) = io::pipe().unwrap();
        output.write_all(b"from provider").unwrap();
        drop(output);
        let item = Asset {
            file: File::from(OwnedFd::from(input)),
            offset: 0,
            length: None,
        };
        let (mut file, size) = item.prepare(dir.path()).unwrap();
        assert_eq!(size, 13);
        for _ in 0..2 {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).unwrap();
            assert_eq!(bytes, b"from provider");
            file.rewind().unwrap();
        }
    }
}
