//! Storage abstraction for source, cache, and watermark disks, with in-memory and confined local implementations.

use std::collections::BTreeMap;
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::sync::RwLock;
use std::time::SystemTime;

use crate::error::GlideError;
use crate::path::sanitize_relative_path;

/// Metadata returned for a cached or stored image file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileMetadata {
    /// File length in bytes.
    pub size: u64,
    /// Optional last-modified timestamp.
    pub last_modified: Option<SystemTime>,
}

/// Synchronous storage backend used by framework-free [`crate::Server`] instances.
///
/// Implementations must treat all paths as relative to their configured root and reject traversal.
pub trait Storage: Send + Sync {
    /// Returns `true` if a file exists at `path`.
    fn exists(&self, path: &str) -> Result<bool, GlideError>;

    /// Reads the file at `path`, refusing inputs larger than `max_bytes`.
    fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, GlideError>;

    /// Writes `bytes` to `path`, creating parent directories as needed.
    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), GlideError>;

    /// Recursively deletes the directory at `path` (used by `Server::delete_cache`).
    fn delete_dir(&self, path: &str) -> Result<(), GlideError>;

    /// Returns file metadata (size and optional last-modified timestamp).
    fn metadata(&self, path: &str) -> Result<FileMetadata, GlideError> {
        let data = self.read_bounded(path, usize::MAX)?;
        Ok(FileMetadata {
            size: data.len() as u64,
            last_modified: None,
        })
    }
}

/// Placeholder storage representing an unconfigured watermarks disk.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoStorage;

impl Storage for NoStorage {
    fn exists(&self, _path: &str) -> Result<bool, GlideError> {
        Ok(false)
    }

    fn read_bounded(&self, path: &str, _max_bytes: usize) -> Result<Vec<u8>, GlideError> {
        Err(GlideError::FileNotFound(path.to_owned()))
    }

    fn write(&self, _path: &str, _bytes: &[u8]) -> Result<(), GlideError> {
        Err(GlideError::Filesystem("storage is not configured".to_owned()))
    }

    fn delete_dir(&self, _path: &str) -> Result<(), GlideError> {
        Err(GlideError::Filesystem("storage is not configured".to_owned()))
    }
}

/// Thread-safe in-memory [`Storage`] backend for tests and framework-free usage.
#[derive(Debug, Default)]
pub struct MemoryStorage {
    files: RwLock<BTreeMap<String, (Vec<u8>, SystemTime)>>,
}

impl MemoryStorage {
    /// Creates an empty in-memory storage.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Inserts a file directly into memory storage.
    pub fn insert(&self, path: &str, bytes: impl Into<Vec<u8>>) -> Result<(), GlideError> {
        let clean = sanitize_relative_path(path, false)?;
        let mut guard = self
            .files
            .write()
            .map_err(|_| GlideError::Filesystem("memory storage lock poisoned".to_owned()))?;
        guard.insert(clean, (bytes.into(), SystemTime::now()));
        Ok(())
    }
}

impl Storage for MemoryStorage {
    fn exists(&self, path: &str) -> Result<bool, GlideError> {
        let clean = sanitize_relative_path(path, false)?;
        let guard = self
            .files
            .read()
            .map_err(|_| GlideError::Filesystem("memory storage lock poisoned".to_owned()))?;
        Ok(guard.contains_key(&clean))
    }

    fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, GlideError> {
        let clean = sanitize_relative_path(path, false)?;
        let guard = self
            .files
            .read()
            .map_err(|_| GlideError::Filesystem("memory storage lock poisoned".to_owned()))?;
        let Some((bytes, _)) = guard.get(&clean) else {
            return Err(GlideError::FileNotFound(clean));
        };
        if bytes.len() > max_bytes {
            return Err(GlideError::LimitExceeded(format!(
                "file size {} exceeds maximum {max_bytes} bytes",
                bytes.len()
            )));
        }
        Ok(bytes.clone())
    }

    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), GlideError> {
        self.insert(path, bytes.to_vec())
    }

    fn delete_dir(&self, path: &str) -> Result<(), GlideError> {
        let clean = sanitize_relative_path(path, false)?;
        let prefix = format!("{clean}/");
        let mut guard = self
            .files
            .write()
            .map_err(|_| GlideError::Filesystem("memory storage lock poisoned".to_owned()))?;
        guard.retain(|k, _| k != &clean && !k.starts_with(&prefix));
        Ok(())
    }

    fn metadata(&self, path: &str) -> Result<FileMetadata, GlideError> {
        let clean = sanitize_relative_path(path, false)?;
        let guard = self
            .files
            .read()
            .map_err(|_| GlideError::Filesystem("memory storage lock poisoned".to_owned()))?;
        let Some((bytes, mtime)) = guard.get(&clean) else {
            return Err(GlideError::FileNotFound(clean));
        };
        Ok(FileMetadata {
            size: bytes.len() as u64,
            last_modified: Some(*mtime),
        })
    }
}

/// Root-confined local filesystem [`Storage`] backend.
///
/// Rejects path traversal, absolute paths, and symbolic links escaping the configured root directory.
#[derive(Clone, Debug)]
pub struct LocalStorage {
    root: PathBuf,
}

impl LocalStorage {
    /// Creates a local storage rooted at `root`. The directory must exist.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, GlideError> {
        let canonical = fs::canonicalize(root.as_ref())
            .map_err(|e| GlideError::InvalidConfig(format!("local storage root is not accessible: {e}")))?;
        if !canonical.is_dir() {
            return Err(GlideError::InvalidConfig(
                "local storage root must be a directory".to_owned(),
            ));
        }
        Ok(Self { root: canonical })
    }

    /// Returns the canonical root directory path.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve_confined(&self, rel: &str, must_exist: bool) -> Result<PathBuf, GlideError> {
        if rel.starts_with('/') {
            return Err(GlideError::InvalidPath("absolute path not allowed".to_owned()));
        }
        let clean = sanitize_relative_path(rel, false)?;
        let rel_path = Path::new(&clean);
        for component in rel_path.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(GlideError::InvalidPath(
                    "non-normal path component rejected".to_owned(),
                ));
            }
        }

        // Walk each component from canonical root, rejecting any symlink escape.
        let mut cursor = self.root.clone();
        for component in rel_path.components() {
            cursor.push(component);
            if let Ok(meta) = fs::symlink_metadata(&cursor) {
                if meta.file_type().is_symlink() {
                    let target = fs::canonicalize(&cursor)
                        .map_err(|_| GlideError::InvalidPath("broken or unreadable symlink".to_owned()))?;
                    if !target.starts_with(&self.root) {
                        return Err(GlideError::InvalidPath(
                            "symlink escapes configured storage root".to_owned(),
                        ));
                    }
                }
            } else if must_exist {
                return Err(GlideError::FileNotFound(clean));
            }
        }

        if must_exist {
            let canonical = fs::canonicalize(&cursor).map_err(|_| GlideError::FileNotFound(clean))?;
            if !canonical.starts_with(&self.root) {
                return Err(GlideError::InvalidPath(
                    "resolved path escapes configured storage root".to_owned(),
                ));
            }
            Ok(canonical)
        } else {
            Ok(cursor)
        }
    }
}

impl Storage for LocalStorage {
    fn exists(&self, path: &str) -> Result<bool, GlideError> {
        match self.resolve_confined(path, true) {
            Ok(full) => Ok(full.is_file()),
            Err(GlideError::FileNotFound(_)) => Ok(false),
            Err(err) => Err(err),
        }
    }

    fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, GlideError> {
        let full = self.resolve_confined(path, true)?;
        let meta = fs::metadata(&full)
            .map_err(|e| GlideError::Filesystem(format!("Could not read metadata: {e}")))?;
        if !meta.is_file() {
            return Err(GlideError::FileNotFound(path.to_owned()));
        }
        if meta.len() > max_bytes as u64 {
            return Err(GlideError::LimitExceeded(format!(
                "file size {} exceeds maximum {max_bytes} bytes",
                meta.len()
            )));
        }
        let file = fs::File::open(&full)
            .map_err(|e| GlideError::Filesystem(format!("Could not read the image `{path}`: {e}")))?;
        let mut buf = Vec::new();
        file.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| GlideError::Filesystem(format!("Could not read the image `{path}`: {e}")))?;
        if buf.len() > max_bytes {
            return Err(GlideError::LimitExceeded(format!(
                "file size exceeds maximum {max_bytes} bytes"
            )));
        }
        Ok(buf)
    }

    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), GlideError> {
        let full = self.resolve_confined(path, false)?;
        if let Some(parent) = full.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| GlideError::Filesystem(format!("Could not create cache directory: {e}")))?;
            let canonical_parent = fs::canonicalize(parent)
                .map_err(|e| GlideError::Filesystem(format!("Could not verify cache directory: {e}")))?;
            if !canonical_parent.starts_with(&self.root) {
                return Err(GlideError::InvalidPath(
                    "cache directory escapes configured storage root".to_owned(),
                ));
            }
        }
        fs::write(&full, bytes)
            .map_err(|e| GlideError::Filesystem(format!("Could not write the image `{path}`: {e}")))
    }

    fn delete_dir(&self, path: &str) -> Result<(), GlideError> {
        let full = match self.resolve_confined(path, true) {
            Ok(p) => p,
            Err(GlideError::FileNotFound(_)) => return Ok(()),
            Err(e) => return Err(e),
        };
        if full == self.root {
            return Err(GlideError::InvalidPath(
                "refusing to delete storage root".to_owned(),
            ));
        }
        if full.is_dir() {
            fs::remove_dir_all(&full)
                .map_err(|e| GlideError::Filesystem(format!("Could not delete cache: {e}")))?;
        } else if full.is_file() {
            fs::remove_file(&full)
                .map_err(|e| GlideError::Filesystem(format!("Could not delete cache: {e}")))?;
        }
        Ok(())
    }

    fn metadata(&self, path: &str) -> Result<FileMetadata, GlideError> {
        let full = self.resolve_confined(path, true)?;
        let meta = fs::metadata(&full)
            .map_err(|e| GlideError::Filesystem(format!("Could not read metadata: {e}")))?;
        Ok(FileMetadata {
            size: meta.len(),
            last_modified: meta.modified().ok(),
        })
    }
}
