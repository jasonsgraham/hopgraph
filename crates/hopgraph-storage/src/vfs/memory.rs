//! The in-memory backend: a tree of directories and write-once files behind one lock.
//!
//! A file's bytes are an `Arc<[u8]>` that readers share; [`WriteFile::finish`](super::WriteFile)
//! replaces it as a whole, so a reader keeps the snapshot it opened. Writers hold the file node
//! itself, so a rename or removal during a write behaves as on local disk.

use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use hopgraph_core::{Error, Result};

use super::Kind;

#[derive(Debug, Default)]
pub(super) struct MemoryFs {
    /// Normalized relative paths; the root is the empty path and always a directory.
    tree: Mutex<BTreeMap<PathBuf, Node>>,
}

#[derive(Clone, Debug)]
enum Node {
    Dir,
    File(Arc<FileNode>),
}

#[derive(Debug, Default)]
pub(super) struct FileNode {
    bytes: Mutex<Arc<[u8]>>,
}

fn fail(action: &str, path: &Path, kind: ErrorKind) -> Error {
    Error::io(action, path, &std::io::Error::from(kind))
}

/// The path relative to the root, with `.` dropped and `..` applied.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => {
                out.pop();
            }
            Component::RootDir | Component::Prefix(_) | Component::CurDir => {}
        }
    }
    out
}

impl MemoryFs {
    fn lock(&self) -> MutexGuard<'_, BTreeMap<PathBuf, Node>> {
        self.tree.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn get(tree: &BTreeMap<PathBuf, Node>, key: &Path) -> Option<Node> {
        if key.as_os_str().is_empty() {
            return Some(Node::Dir);
        }
        tree.get(key).cloned()
    }

    fn parent_is_dir(tree: &BTreeMap<PathBuf, Node>, key: &Path) -> bool {
        matches!(
            key.parent().and_then(|p| Self::get(tree, p)),
            Some(Node::Dir)
        )
    }

    pub(super) fn read(&self, path: &Path) -> Result<Arc<[u8]>> {
        match Self::get(&self.lock(), &normalize(path)) {
            Some(Node::File(file)) => Ok(Arc::clone(
                &file.bytes.lock().unwrap_or_else(|e| e.into_inner()),
            )),
            Some(Node::Dir) => Err(fail("open", path, ErrorKind::IsADirectory)),
            None => Err(fail("open", path, ErrorKind::NotFound)),
        }
    }

    pub(super) fn create(&self, path: &Path) -> Result<Arc<FileNode>> {
        let key = normalize(path);
        let mut tree = self.lock();
        if key.as_os_str().is_empty() || Self::get(&tree, &key).is_some() {
            return Err(fail("create", path, ErrorKind::AlreadyExists));
        }
        if !Self::parent_is_dir(&tree, &key) {
            return Err(fail("create", path, ErrorKind::NotFound));
        }
        let file = Arc::new(FileNode {
            bytes: Mutex::new(Arc::from(&[][..])),
        });
        tree.insert(key, Node::File(Arc::clone(&file)));
        Ok(file)
    }

    pub(super) fn kind(&self, path: &Path) -> Option<Kind> {
        match Self::get(&self.lock(), &normalize(path))? {
            Node::Dir => Some(Kind::Dir),
            Node::File(file) => Some(Kind::File {
                len: file.bytes.lock().unwrap_or_else(|e| e.into_inner()).len() as u64,
            }),
        }
    }

    pub(super) fn create_dir_all(&self, path: &Path) -> Result<()> {
        let key = normalize(path);
        let mut tree = self.lock();
        let mut at = PathBuf::new();
        for name in key.iter() {
            at.push(name);
            match tree.get(&at) {
                Some(Node::Dir) => {}
                Some(Node::File(_)) => return Err(fail("create", path, ErrorKind::NotADirectory)),
                None => {
                    tree.insert(at.clone(), Node::Dir);
                }
            }
        }
        Ok(())
    }

    pub(super) fn list(&self, dir: &Path) -> Result<Vec<String>> {
        let key = normalize(dir);
        let tree = self.lock();
        match Self::get(&tree, &key) {
            Some(Node::Dir) => {}
            Some(Node::File(_)) => return Err(fail("list", dir, ErrorKind::NotADirectory)),
            None => return Err(fail("list", dir, ErrorKind::NotFound)),
        }
        // Keys sort by component, so a directory's entries and their descendants follow it.
        Ok(tree
            .range(key.clone()..)
            .filter(|(k, _)| k.as_path() != key)
            .take_while(|(k, _)| k.starts_with(&key))
            .filter(|(k, _)| k.parent() == Some(key.as_path()))
            .filter_map(|(k, _)| Some(k.file_name()?.to_string_lossy().into_owned()))
            .collect())
    }

    pub(super) fn rename(&self, from: &Path, to: &Path) -> Result<()> {
        let (source, target) = (normalize(from), normalize(to));
        let mut tree = self.lock();
        let node = match Self::get(&tree, &source) {
            None => return Err(fail("rename", from, ErrorKind::NotFound)),
            Some(_) if source.as_os_str().is_empty() => {
                return Err(fail("rename", from, ErrorKind::InvalidInput));
            }
            Some(node) => node,
        };
        if source == target {
            return Ok(());
        }
        if !Self::parent_is_dir(&tree, &target) {
            return Err(fail("rename", to, ErrorKind::NotFound));
        }
        match (&node, Self::get(&tree, &target)) {
            (_, None) | (Node::File(_), Some(Node::File(_))) => {}
            (Node::File(_), Some(Node::Dir)) => {
                return Err(fail("rename", to, ErrorKind::IsADirectory));
            }
            (Node::Dir, Some(_)) => return Err(fail("rename", to, ErrorKind::AlreadyExists)),
        }
        if matches!(node, Node::Dir) && target.starts_with(&source) {
            return Err(fail("rename", to, ErrorKind::InvalidInput));
        }
        let moved: Vec<PathBuf> = tree
            .range(source.clone()..)
            .take_while(|(k, _)| k.starts_with(&source))
            .map(|(k, _)| k.clone())
            .collect();
        for key in moved {
            let node = tree.remove(&key).expect("listed above");
            let rest = key.strip_prefix(&source).expect("listed by prefix");
            tree.insert(target.join(rest), node);
        }
        Ok(())
    }

    pub(super) fn remove_file(&self, path: &Path) -> Result<()> {
        let key = normalize(path);
        let mut tree = self.lock();
        match Self::get(&tree, &key) {
            Some(Node::File(_)) => {
                tree.remove(&key);
                Ok(())
            }
            Some(Node::Dir) => Err(fail("remove", path, ErrorKind::IsADirectory)),
            None => Err(fail("remove", path, ErrorKind::NotFound)),
        }
    }

    pub(super) fn remove_dir_all(&self, path: &Path) -> Result<()> {
        let key = normalize(path);
        let mut tree = self.lock();
        match Self::get(&tree, &key) {
            Some(Node::Dir) if key.as_os_str().is_empty() => {
                Err(fail("remove", path, ErrorKind::InvalidInput))
            }
            Some(Node::Dir) => {
                tree.retain(|k, _| !k.starts_with(&key));
                Ok(())
            }
            Some(Node::File(_)) => Err(fail("remove", path, ErrorKind::NotADirectory)),
            None => Err(fail("remove", path, ErrorKind::NotFound)),
        }
    }
}

impl FileNode {
    /// Replaces the file's bytes; readers that opened it earlier keep their snapshot.
    pub(super) fn publish(&self, bytes: Vec<u8>) {
        *self.bytes.lock().unwrap_or_else(|e| e.into_inner()) = Arc::from(bytes);
    }
}
