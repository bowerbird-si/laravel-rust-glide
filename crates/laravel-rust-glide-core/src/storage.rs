//! Storage abstraction for source, cache, and watermark disks, with in-memory and capability-confined local implementations.

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};

use crate::error::GlideError;
use crate::path::sanitize_relative_path;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Metadata returned for a cached or stored image file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct FileMetadata {
    /// File length in bytes.
    pub size: u64,
    /// Optional last-modified timestamp.
    pub last_modified: Option<SystemTime>,
}

impl FileMetadata {
    /// Constructs a [`FileMetadata`] instance.
    #[must_use]
    pub const fn new(size: u64, last_modified: Option<SystemTime>) -> Self {
        Self { size, last_modified }
    }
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

    /// Deletes cached variant files directly inside the leaf cache folder `path`.
    ///
    /// To prevent accidental deletion of unrelated sibling sources, implementations must delete
    /// only direct files within `path` and remove `path` itself only when empty (never recursively
    /// deleting nested source subdirectories).
    fn delete_dir(&self, path: &str) -> Result<(), GlideError>;

    /// Returns file metadata (size and optional last-modified timestamp) without reading the file
    /// body. Backends that do not track metadata cheaply return an error and callers omit the
    /// optional `Last-Modified` header.
    fn metadata(&self, _path: &str) -> Result<FileMetadata, GlideError> {
        Err(GlideError::Filesystem(
            "metadata is not supported by this storage backend".to_owned(),
        ))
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

type MemoryFileMap = BTreeMap<String, (Vec<u8>, SystemTime)>;

/// Thread-safe in-memory [`Storage`] backend for tests and framework-free usage.
///
/// Cloning a `MemoryStorage` shares the underlying in-memory store.
#[derive(Clone, Debug, Default)]
pub struct MemoryStorage {
    files: Arc<RwLock<MemoryFileMap>>,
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
        // Remove only direct child entries under `clean/` so nested source subtrees are untouched.
        guard.retain(|k, _| {
            if let Some(rest) = k.strip_prefix(&prefix) {
                rest.contains('/')
            } else {
                true
            }
        });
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
        Ok(FileMetadata::new(bytes.len() as u64, Some(*mtime)))
    }
}

/// Capability-confined local filesystem [`Storage`] backend backed by `cap-std`.
///
/// Holds an open directory handle for the root directory and performs every read, write, atomic
/// rename, and cache-folder cleanup relative to that handle, preventing TOCTOU symlink and rename
/// escapes outside the root and publishing cache writes atomically.
#[derive(Debug)]
pub struct LocalStorage {
    dir: Dir,
    root: PathBuf,
}

impl LocalStorage {
    /// Creates a local storage confined to `root`. The directory must exist.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, GlideError> {
        let canonical = std::fs::canonicalize(root.as_ref())
            .map_err(|e| GlideError::InvalidConfig(format!("local storage root is not accessible: {e}")))?;
        let dir = Dir::open_ambient_dir(&canonical, ambient_authority())
            .map_err(|e| GlideError::InvalidConfig(format!("local storage root could not be opened: {e}")))?;
        Ok(Self { dir, root: canonical })
    }

    /// Returns the canonical root directory path.
    #[must_use]
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn clean_rel(rel: &str) -> Result<PathBuf, GlideError> {
        if rel.starts_with('/') {
            return Err(GlideError::InvalidPath("absolute path not allowed".to_owned()));
        }
        let clean = sanitize_relative_path(rel, false)?;
        let rel_path = PathBuf::from(&clean);
        for component in rel_path.components() {
            if !matches!(component, Component::Normal(_)) {
                return Err(GlideError::InvalidPath(
                    "non-normal path component rejected".to_owned(),
                ));
            }
        }
        Ok(rel_path)
    }
}

fn map_cap_io_err(err: std::io::Error, path: &str, context: &str) -> GlideError {
    match err.kind() {
        std::io::ErrorKind::NotFound => GlideError::FileNotFound(path.to_owned()),
        std::io::ErrorKind::PermissionDenied => {
            GlideError::InvalidPath(format!("path rejected by directory confinement: {err}"))
        }
        _ => GlideError::Filesystem(format!("{context} `{path}`: {err}")),
    }
}

impl Storage for LocalStorage {
    fn exists(&self, path: &str) -> Result<bool, GlideError> {
        let rel = Self::clean_rel(path)?;
        match self.dir.metadata(&rel) {
            Ok(meta) => Ok(meta.is_file()),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(map_cap_io_err(err, path, "Could not stat")),
        }
    }

    fn read_bounded(&self, path: &str, max_bytes: usize) -> Result<Vec<u8>, GlideError> {
        let rel = Self::clean_rel(path)?;
        let file = self
            .dir
            .open(&rel)
            .map_err(|err| map_cap_io_err(err, path, "Could not read the image"))?;
        let meta = file
            .metadata()
            .map_err(|err| map_cap_io_err(err, path, "Could not inspect metadata"))?;
        if !meta.is_file() {
            return Err(GlideError::FileNotFound(path.to_owned()));
        }
        if meta.len() > max_bytes as u64 {
            return Err(GlideError::LimitExceeded(format!(
                "file size {} exceeds maximum {max_bytes} bytes",
                meta.len()
            )));
        }
        let mut buf = Vec::new();
        file.take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|err| map_cap_io_err(err, path, "Could not read the image"))?;
        if buf.len() > max_bytes {
            return Err(GlideError::LimitExceeded(format!(
                "file size exceeds maximum {max_bytes} bytes"
            )));
        }
        Ok(buf)
    }

    fn write(&self, path: &str, bytes: &[u8]) -> Result<(), GlideError> {
        let rel = Self::clean_rel(path)?;
        let parent = rel.parent().unwrap_or_else(|| Path::new(""));
        if !parent.as_os_str().is_empty() {
            self.dir
                .create_dir_all(parent)
                .map_err(|err| map_cap_io_err(err, path, "Could not create directory for"))?;
        }

        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);

        let mut created: Option<(PathBuf, cap_std::fs::File)> = None;
        for _ in 0..16 {
            let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_or(0, |d| d.subsec_nanos());
            let tmp_name = format!(".glide-tmp-{}-{nanos:09x}-{seq}", std::process::id());
            let tmp_rel = if parent.as_os_str().is_empty() {
                PathBuf::from(&tmp_name)
            } else {
                parent.join(&tmp_name)
            };
            match self.dir.open_with(&tmp_rel, &opts) {
                Ok(file) => {
                    created = Some((tmp_rel, file));
                    break;
                }
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(err) => {
                    return Err(map_cap_io_err(err, path, "Could not stage temporary file for"));
                }
            }
        }

        let Some((tmp_rel, mut file)) = created else {
            return Err(GlideError::Filesystem(format!(
                "Could not allocate unique temporary file for `{path}`"
            )));
        };

        let write_res = file.write_all(bytes).and_then(|()| file.flush());
        drop(file);
        if let Err(err) = write_res {
            let _ = self.dir.remove_file(&tmp_rel);
            return Err(map_cap_io_err(err, path, "Could not write the image"));
        }

        if let Err(err) = self.dir.rename(&tmp_rel, &self.dir, &rel) {
            let _ = self.dir.remove_file(&tmp_rel);
            return Err(map_cap_io_err(err, path, "Could not publish the image"));
        }
        Ok(())
    }

    fn delete_dir(&self, path: &str) -> Result<(), GlideError> {
        let rel = Self::clean_rel(path)?;
        let subdir = match self.dir.open_dir(&rel) {
            Ok(d) => d,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(err) => return Err(map_cap_io_err(err, path, "Could not open cache directory")),
        };

        let mut has_nested_dir = false;
        let entries = subdir
            .entries()
            .map_err(|err| map_cap_io_err(err, path, "Could not list cache directory"))?;
        for entry in entries {
            let entry = entry.map_err(|err| map_cap_io_err(err, path, "Could not read cache entry"))?;
            let ftype = entry
                .file_type()
                .map_err(|err| map_cap_io_err(err, path, "Could not inspect cache entry"))?;
            if ftype.is_dir() {
                has_nested_dir = true;
                continue;
            }
            let name = entry.file_name();
            subdir
                .remove_file(&name)
                .map_err(|err| map_cap_io_err(err, path, "Could not remove cached file"))?;
        }

        if !has_nested_dir {
            let _ = self.dir.remove_dir(&rel);
        }
        Ok(())
    }

    fn metadata(&self, path: &str) -> Result<FileMetadata, GlideError> {
        let rel = Self::clean_rel(path)?;
        let meta = self
            .dir
            .metadata(&rel)
            .map_err(|err| map_cap_io_err(err, path, "Could not stat"))?;
        let last_modified = meta.modified().ok().map(cap_time_to_system_time);
        Ok(FileMetadata::new(meta.len(), last_modified))
    }
}

fn cap_time_to_system_time(time: cap_std::time::SystemTime) -> SystemTime {
    time.into_std()
}
