//! The local-disk backend's writes and directory operations; reads are `hopgraph_core::io`.

use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::Path;

use hopgraph_core::{Error, Result};

use super::Kind;

/// Appends go through a buffer this large.
const BUFFER: usize = 1 << 20;

#[derive(Debug)]
pub(super) struct Writer {
    file: BufWriter<File>,
}

impl Writer {
    pub(super) fn create(path: &Path) -> Result<Writer> {
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| Error::io("create", path, &e))?;
        Ok(Writer {
            file: BufWriter::with_capacity(BUFFER, file),
        })
    }

    pub(super) fn append(&mut self, bytes: &[u8], path: &Path) -> Result<()> {
        self.file
            .write_all(bytes)
            .map_err(|e| Error::io("write", path, &e))
    }

    /// Seeks back, overwrites, and returns to the end: positioned writes would move the
    /// handle's position on Windows anyway.
    pub(super) fn patch(&mut self, offset: u64, bytes: &[u8], end: u64, path: &Path) -> Result<()> {
        let result = (|| {
            self.file.seek(SeekFrom::Start(offset))?;
            self.file.write_all(bytes)?;
            self.file.seek(SeekFrom::Start(end))?;
            Ok(())
        })();
        result.map_err(|e: std::io::Error| Error::io("write", path, &e))
    }

    pub(super) fn finish(self, path: &Path) -> Result<()> {
        let file = self
            .file
            .into_inner()
            .map_err(|e| Error::io("write", path, e.error()))?;
        file.sync_data().map_err(|e| Error::io("sync", path, &e))
    }
}

pub(super) fn kind(path: &Path) -> Result<Option<Kind>> {
    match std::fs::metadata(path) {
        Ok(m) if m.is_dir() => Ok(Some(Kind::Dir)),
        Ok(m) => Ok(Some(Kind::File { len: m.len() })),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io("inspect", path, &e)),
    }
}

pub(super) fn list(dir: &Path) -> Result<Vec<String>> {
    let entries = std::fs::read_dir(dir).map_err(|e| Error::io("list", dir, &e))?;
    let mut names = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| Error::io("list", dir, &e))?;
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort_unstable();
    Ok(names)
}

/// `rename(2)`; on Windows the standard library renames with POSIX semantics, so a file that
/// is open elsewhere (with delete sharing, as every VFS read handle is) can be replaced.
pub(super) fn rename(from: &Path, to: &Path) -> Result<()> {
    std::fs::rename(from, to).map_err(|e| Error::io("rename", from, &e))
}

#[cfg(unix)]
pub(super) fn sync_dir(dir: &Path) -> Result<()> {
    File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| Error::io("sync", dir, &e))
}

/// Windows can't flush a directory without backup privileges; NTFS journals the rename
/// itself. Check only that the directory exists.
#[cfg(windows)]
pub(super) fn sync_dir(dir: &Path) -> Result<()> {
    std::fs::metadata(dir)
        .map(|_| ())
        .map_err(|e| Error::io("sync", dir, &e))
}
