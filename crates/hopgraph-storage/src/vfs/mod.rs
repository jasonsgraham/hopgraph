//! The VFS (architecture §1.3, §10): every layer above it reads and writes files through it,
//! whether they live on local disk or in memory.
//!
//! Reads follow [decision 0008](../../../../decisions/0008-io-mode.md). Random access maps the
//! file with [`Advice::Random`] and asks for each frontier or batch with [`Map::will_need`]
//! before reading it. Sequential passes go through [`ReadFile::scan`], which maps a range that
//! fits in free memory and reads a larger one with positioned reads and read-ahead, through the
//! same page cache. A file opened for reading has no write methods, and the OS refuses writes
//! through it.
//!
//! Writes are for files written once: create, append, patch bytes already written, sync, and
//! publish with an atomic rename. Nothing writes a file that is open for reading.

mod local;
mod memory;

use std::ops::{Deref, Range};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hopgraph_core::io::{self, Blocks, ReadOnlyFile};
use hopgraph_core::{Error, ErrorCode, Result};

pub use hopgraph_core::io::Advice;

use memory::{FileNode, MemoryFs};

/// Where files live. Cloning a `Vfs` shares its backend: clones of an in-memory VFS see the
/// same files.
#[derive(Clone, Debug)]
pub struct Vfs {
    backend: Backend,
}

#[derive(Clone, Debug)]
enum Backend {
    Local,
    Memory(Arc<MemoryFs>),
}

/// What is at a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A file of this many bytes.
    File {
        /// Its length.
        len: u64,
    },
    /// A directory.
    Dir,
}

/// How [`ReadFile::scan`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScanPath {
    /// Decision 0008's rule: positioned reads when the range is larger than
    /// [`io::free_memory`] at the start of the scan, else the map.
    Auto,
    /// Through a map with [`Advice::Sequential`].
    Map,
    /// Positioned reads with read-ahead of the next chunk.
    Read,
}

impl Vfs {
    /// Files on local disk.
    pub fn local() -> Vfs {
        Vfs {
            backend: Backend::Local,
        }
    }

    /// A new, empty in-memory filesystem with a root directory, `/`. Relative paths resolve
    /// against the root. Its files are gone when the last clone is dropped.
    pub fn memory() -> Vfs {
        Vfs {
            backend: Backend::Memory(Arc::new(MemoryFs::default())),
        }
    }

    /// Opens a file for reading.
    pub fn open_read(&self, path: &Path) -> Result<ReadFile> {
        let source = match &self.backend {
            Backend::Local => {
                Source::Local(ReadOnlyFile::open(path).map_err(|e| Error::io("open", path, &e))?)
            }
            Backend::Memory(fs) => Source::Memory(fs.read(path)?),
        };
        Ok(ReadFile {
            source,
            path: path.to_owned(),
        })
    }

    /// Creates a file for writing; fails if the path exists or its directory doesn't.
    pub fn create(&self, path: &Path) -> Result<WriteFile> {
        let sink = match &self.backend {
            Backend::Local => Sink::Local(local::Writer::create(path)?),
            Backend::Memory(fs) => Sink::Memory {
                file: fs.create(path)?,
                bytes: Vec::new(),
            },
        };
        Ok(WriteFile {
            sink,
            path: path.to_owned(),
            position: 0,
        })
    }

    /// What is at `path`, or `None` if nothing is.
    pub fn kind(&self, path: &Path) -> Result<Option<Kind>> {
        match &self.backend {
            Backend::Local => local::kind(path),
            Backend::Memory(fs) => Ok(fs.kind(path)),
        }
    }

    /// Creates a directory and any missing parents.
    pub fn create_dir_all(&self, path: &Path) -> Result<()> {
        match &self.backend {
            Backend::Local => {
                std::fs::create_dir_all(path).map_err(|e| Error::io("create", path, &e))
            }
            Backend::Memory(fs) => fs.create_dir_all(path),
        }
    }

    /// The names in a directory, sorted.
    pub fn list(&self, dir: &Path) -> Result<Vec<String>> {
        match &self.backend {
            Backend::Local => local::list(dir),
            Backend::Memory(fs) => fs.list(dir),
        }
    }

    /// Moves a file or directory atomically. A file replaces a file at `to`; a directory needs
    /// `to` to be absent. Follow with [`Vfs::sync_dir`] on both parents to make it durable.
    pub fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        match &self.backend {
            Backend::Local => local::rename(from, to),
            Backend::Memory(fs) => fs.rename(from, to),
        }
    }

    /// Removes a file. Maps of it stay readable until dropped.
    pub fn remove_file(&self, path: &Path) -> Result<()> {
        match &self.backend {
            Backend::Local => std::fs::remove_file(path).map_err(|e| Error::io("remove", path, &e)),
            Backend::Memory(fs) => fs.remove_file(path),
        }
    }

    /// Removes a directory and everything in it.
    pub fn remove_dir_all(&self, path: &Path) -> Result<()> {
        match &self.backend {
            Backend::Local => {
                std::fs::remove_dir_all(path).map_err(|e| Error::io("remove", path, &e))
            }
            Backend::Memory(fs) => fs.remove_dir_all(path),
        }
    }

    /// Makes the directory's entries (created, renamed, removed) durable. On Windows, which
    /// can't flush a directory, NTFS's journal covers them; in memory there is nothing to do.
    pub fn sync_dir(&self, dir: &Path) -> Result<()> {
        match &self.backend {
            Backend::Local => local::sync_dir(dir),
            Backend::Memory(fs) => fs.kind(dir).map(|_| ()).ok_or_else(|| missing(dir)),
        }
    }
}

/// A file open for reading.
#[derive(Debug)]
pub struct ReadFile {
    source: Source,
    path: PathBuf,
}

#[derive(Debug)]
enum Source {
    Local(ReadOnlyFile),
    Memory(Arc<[u8]>),
}

impl ReadFile {
    /// The path it was opened with.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its length.
    pub fn len(&self) -> u64 {
        match &self.source {
            Source::Local(file) => file.len(),
            Source::Memory(bytes) => bytes.len() as u64,
        }
    }

    /// Whether it is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Reads up to `buffer.len()` bytes at `offset`; fewer only at the end of the file.
    pub fn read_at(&self, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        match &self.source {
            Source::Local(file) => file
                .read_at(offset, buffer)
                .map_err(|e| Error::io("read", &self.path, &e)),
            Source::Memory(bytes) => {
                let start = offset.min(bytes.len() as u64) as usize;
                let n = buffer.len().min(bytes.len() - start);
                buffer[..n].copy_from_slice(&bytes[start..start + n]);
                Ok(n)
            }
        }
    }

    /// Fills `buffer` from `offset`; the end of the file before that is an `io_error`.
    pub fn read_exact_at(&self, offset: u64, buffer: &mut [u8]) -> Result<()> {
        let n = self.read_at(offset, buffer)?;
        if n < buffer.len() {
            return Err(Error::new(
                ErrorCode::IoError,
                format!(
                    "{} ends at byte {}, before the {} bytes asked for at {offset}.",
                    self.path.display(),
                    offset + n as u64,
                    buffer.len()
                ),
            )
            .with_detail("path", self.path.display().to_string()));
        }
        Ok(())
    }

    /// Maps the whole file read-only with an access hint.
    pub fn map(&self, advice: Advice) -> Result<Map> {
        match &self.source {
            Source::Local(file) => file
                .map(advice)
                .map(Map::Local)
                .map_err(|e| Error::io("map", &self.path, &e)),
            Source::Memory(bytes) => Ok(Map::Memory(Arc::clone(bytes))),
        }
    }

    /// Reads `range` in order, handing `f` each chunk of `chunk` bytes (the last may be
    /// shorter) with its file offset. Chunks start at `range.start + k × chunk`; the range is
    /// clamped to the file. An error from `f` stops the scan and is returned.
    ///
    /// # Panics
    ///
    /// If `chunk` is 0.
    pub fn scan(
        &self,
        range: Range<u64>,
        chunk: usize,
        path: ScanPath,
        mut f: impl FnMut(u64, &[u8]) -> Result<()>,
    ) -> Result<()> {
        assert!(chunk > 0, "a chunk has at least one byte");
        let len = self.len();
        let range = range.start.min(len)..range.end.min(len);
        let file = match &self.source {
            Source::Memory(bytes) => return scan_slice(bytes, range, chunk, f),
            Source::Local(file) => file,
        };
        let path = match path {
            ScanPath::Auto if range.end - range.start > io::free_memory() => ScanPath::Read,
            ScanPath::Auto => ScanPath::Map,
            other => other,
        };
        if path == ScanPath::Map {
            return scan_slice(&self.map(Advice::Sequential)?, range, chunk, f);
        }
        let ahead = |start: u64| {
            let end = (start + chunk as u64).min(range.end);
            file.read_ahead(start..end)
                .map_err(|e| Error::io("read ahead in", &self.path, &e))
        };
        let mut buffer = vec![0u8; chunk.min((range.end - range.start) as usize)];
        let mut offset = range.start;
        if offset < range.end {
            ahead(offset)?;
        }
        while offset < range.end {
            let n = chunk.min((range.end - offset) as usize);
            let next = offset + n as u64;
            if next < range.end {
                ahead(next)?;
            }
            self.read_exact_at(offset, &mut buffer[..n])?;
            f(offset, &buffer[..n])?;
            offset = next;
        }
        Ok(())
    }
}

fn scan_slice(
    bytes: &[u8],
    range: Range<u64>,
    chunk: usize,
    mut f: impl FnMut(u64, &[u8]) -> Result<()>,
) -> Result<()> {
    let mut offset = range.start;
    for piece in bytes[range.start as usize..range.end as usize].chunks(chunk) {
        f(offset, piece)?;
        offset += piece.len() as u64;
    }
    Ok(())
}

/// A read-only map of a whole file. Dereferences to its bytes.
#[derive(Debug)]
pub enum Map {
    /// A map of a local file.
    Local(io::Map),
    /// An in-memory file's bytes.
    Memory(Arc<[u8]>),
}

impl Map {
    /// The file's bytes.
    pub fn bytes(&self) -> &[u8] {
        match self {
            Map::Local(map) => map.bytes(),
            Map::Memory(bytes) => bytes,
        }
    }

    /// Asks the OS to page in byte ranges ahead of use: a k-hop frontier's neighbor lists or a
    /// batch of feature rows. Ranges are clamped to the file. Nothing to do in memory.
    pub fn will_need(&self, ranges: &[Range<u64>]) -> Result<()> {
        match self {
            Map::Local(map) => map.will_need(ranges).map_err(|e| {
                Error::new(
                    ErrorCode::IoError,
                    format!("Couldn't ask the OS to read ahead in a map: {e}."),
                )
            }),
            Map::Memory(_) => Ok(()),
        }
    }

    /// `range` of the file (clamped to it) as whole blocks of `block` bytes in place and the
    /// last partial block copied into a zero-padded block, so SIMD kernels that read whole
    /// blocks never read past the end of the map.
    pub fn blocks(&self, range: Range<u64>, block: usize) -> Blocks<'_> {
        let bytes = self.bytes();
        let len = bytes.len() as u64;
        Blocks::split(
            &bytes[range.start.min(len) as usize..range.end.min(len) as usize],
            block,
        )
    }
}

impl Deref for Map {
    type Target = [u8];

    fn deref(&self) -> &[u8] {
        self.bytes()
    }
}

/// A file being written: appended to, with bytes already written patchable, until
/// [`WriteFile::finish`] syncs it. The contents of a file dropped without `finish` are
/// unspecified; write under a temporary name and [`Vfs::rename`] it into place.
#[derive(Debug)]
pub struct WriteFile {
    sink: Sink,
    path: PathBuf,
    position: u64,
}

#[derive(Debug)]
enum Sink {
    Local(local::Writer),
    Memory { file: Arc<FileNode>, bytes: Vec<u8> },
}

impl WriteFile {
    /// The path it was created at.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Bytes written so far: where the next append goes.
    pub fn position(&self) -> u64 {
        self.position
    }

    /// Appends `bytes`.
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        match &mut self.sink {
            Sink::Local(writer) => writer.append(bytes, &self.path)?,
            Sink::Memory { bytes: buffer, .. } => buffer.extend_from_slice(bytes),
        }
        self.position += bytes.len() as u64;
        Ok(())
    }

    /// Appends zeros up to the next multiple of `align` bytes, such as the 64-byte alignment
    /// of every data section in a bundle file.
    ///
    /// # Panics
    ///
    /// If `align` is 0.
    pub fn pad_to(&mut self, align: u64) -> Result<()> {
        assert!(align > 0, "alignment is at least 1");
        let pad = (align - self.position % align) % align;
        const ZEROS: [u8; 4096] = [0; 4096];
        let mut left = pad;
        while left > 0 {
            let n = left.min(ZEROS.len() as u64) as usize;
            self.write_all(&ZEROS[..n])?;
            left -= n as u64;
        }
        Ok(())
    }

    /// Overwrites bytes already written, such as a header whose checksum is known only at
    /// the end. The next append still goes to [`WriteFile::position`].
    ///
    /// # Panics
    ///
    /// If the bytes would extend past [`WriteFile::position`].
    pub fn write_at(&mut self, offset: u64, bytes: &[u8]) -> Result<()> {
        assert!(
            offset + bytes.len() as u64 <= self.position,
            "write_at patches bytes already written"
        );
        match &mut self.sink {
            Sink::Local(writer) => writer.patch(offset, bytes, self.position, &self.path),
            Sink::Memory { bytes: buffer, .. } => {
                buffer[offset as usize..][..bytes.len()].copy_from_slice(bytes);
                Ok(())
            }
        }
    }

    /// Writes out everything and makes the file's contents durable (`F_FULLFSYNC` on macOS,
    /// `fdatasync` on Linux, `FlushFileBuffers` on Windows). The file's name is durable once
    /// its directory is synced.
    pub fn finish(self) -> Result<()> {
        match self.sink {
            Sink::Local(writer) => writer.finish(&self.path),
            Sink::Memory { file, bytes } => {
                file.publish(bytes);
                Ok(())
            }
        }
    }
}

fn missing(path: &Path) -> Error {
    Error::io(
        "find",
        path,
        &std::io::Error::from(std::io::ErrorKind::NotFound),
    )
}

#[cfg(test)]
mod tests;
