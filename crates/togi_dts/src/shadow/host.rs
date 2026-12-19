use std::{sync::Arc, time::SystemTime};

use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_vfs::{Entries, FS, FileInfo, FileMode, bundled, osvfs};

/// Overlay file system: virtual shadow/sibling sources from memory,
/// everything else from tsrs's bundled libraries over the OS files.
pub(super) struct OverlayFs {
  files: FxHashMap<String, String>,
  directories: FxHashSet<String>,
  inner: Arc<dyn FS>,
}

impl OverlayFs {
  pub(super) fn new(files: FxHashMap<String, String>) -> Self {
    let mut directories = FxHashSet::default();
    for path in files.keys() {
      let mut dir = path.rsplit_once('/').map(|(parent, _)| parent);
      while let Some(parent) = dir {
        if parent.is_empty() {
          break;
        }
        directories.insert(parent.to_owned());
        dir = parent.rsplit_once('/').map(|(grandparent, _)| grandparent);
      }
    }
    Self {
      files,
      directories,
      inner: Arc::new(bundled::wrap_fs(osvfs::fs())),
    }
  }
}

impl FS for OverlayFs {
  fn use_case_sensitive_file_names(&self) -> bool {
    self.inner.use_case_sensitive_file_names()
  }

  fn file_exists(&self, path: &str) -> bool {
    self.files.contains_key(path) || self.inner.file_exists(path)
  }

  fn read_file(&self, path: &str) -> Option<String> {
    self
      .files
      .get(path)
      .cloned()
      .or_else(|| self.inner.read_file(path))
  }

  fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
    self.inner.write_file(path, data)
  }

  fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
    self.inner.append_file(path, data)
  }

  fn remove(&self, path: &str) -> Result<(), String> {
    self.inner.remove(path)
  }

  fn chtimes(&self, path: &str, a_time: SystemTime, m_time: SystemTime) -> Result<(), String> {
    self.inner.chtimes(path, a_time, m_time)
  }

  fn directory_exists(&self, path: &str) -> bool {
    self.directories.contains(path) || self.inner.directory_exists(path)
  }

  fn get_accessible_entries(&self, path: &str) -> Entries {
    let mut entries = self.inner.get_accessible_entries(path);
    for file in self.files.keys() {
      if let Some((parent, name)) = file.rsplit_once('/')
        && parent == path
        && !entries.files.iter().any(|existing| existing == name)
      {
        entries.files.push(name.to_owned());
      }
    }
    entries
  }

  fn stat(&self, path: &str) -> Option<FileInfo> {
    self.files.get(path).map_or_else(
      || self.inner.stat(path),
      |text| {
        Some(FileInfo {
          name: path.rsplit('/').next().unwrap_or(path).to_owned(),
          size: i64::try_from(text.len()).unwrap_or(i64::MAX),
          mode: FileMode::Perm,
          mod_time: None,
        })
      },
    )
  }

  fn realpath(&self, path: &str) -> String {
    if self.files.contains_key(path) {
      path.to_owned()
    } else {
      self.inner.realpath(path)
    }
  }
}
