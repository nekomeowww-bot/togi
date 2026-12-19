use std::path::{Component, Path, PathBuf};

/// Normalize `.`/`..` components without touching the filesystem.
#[must_use]
pub fn normalize_path(path: &Path) -> PathBuf {
  let mut absolute = false;
  let mut parts: Vec<std::ffi::OsString> = Vec::new();
  for component in path.components() {
    match component {
      Component::RootDir | Component::Prefix(_) => {
        absolute = true;
      },
      Component::ParentDir =>
        if parts.last().is_some_and(|last| last != "..") {
          parts.pop();
        } else if !absolute {
          parts.push(std::ffi::OsString::from(".."));
        },
      Component::CurDir => {},
      Component::Normal(part) => parts.push(part.to_owned()),
    }
  }
  let mut out = if absolute {
    PathBuf::from("/")
  } else {
    PathBuf::new()
  };
  out.extend(parts);
  if out.as_os_str().is_empty() {
    out.push(".");
  }
  out
}

/// Make `path` absolute against the working directory, then normalize it.
#[must_use]
pub fn absolute_normalized(path: &Path) -> PathBuf {
  if path.is_absolute() {
    normalize_path(path)
  } else {
    normalize_path(&std::env::current_dir().unwrap_or_default().join(path))
  }
}

/// The deepest directory that is an ancestor of every path.
#[must_use]
pub fn common_ancestor(paths: &[PathBuf]) -> PathBuf {
  let dirs: Vec<PathBuf> = paths
    .iter()
    .filter_map(|path| path.parent().map(Path::to_path_buf))
    .collect();
  let Some(first) = dirs.first() else {
    return PathBuf::from("/");
  };
  let mut absolute = first.is_absolute();
  let mut prefix: Vec<std::ffi::OsString> = Vec::new();
  for component in first.components() {
    match component {
      Component::Normal(part) => prefix.push(part.to_owned()),
      Component::RootDir | Component::Prefix(_) => absolute = true,
      Component::CurDir | Component::ParentDir => {},
    }
  }
  for dir in &dirs[1 ..] {
    let mut common: Vec<std::ffi::OsString> = Vec::new();
    let mut components = dir.components().filter_map(|component| match component {
      Component::Normal(part) => Some(part.to_owned()),
      _ => None,
    });
    for part in &prefix {
      match components.next() {
        Some(next) if &next == part => common.push(part.clone()),
        _ => break,
      }
    }
    prefix = common;
  }
  let mut out = if absolute {
    PathBuf::from("/")
  } else {
    PathBuf::new()
  };
  out.extend(prefix);
  if out.as_os_str().is_empty() {
    return PathBuf::from("/");
  }
  out
}

/// `path` relative to `root` as a `/`-separated string (the mirrored
/// package-relative form); `path` itself when it is not under `root`.
#[must_use]
pub fn mirror_rel(path: &Path, root: &Path) -> String {
  path.strip_prefix(root).map_or_else(
    |_| path.to_string_lossy().into_owned(),
    |rel| rel.to_string_lossy().replace('\\', "/"),
  )
}
