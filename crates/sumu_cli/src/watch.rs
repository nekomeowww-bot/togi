use std::{
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
  time::SystemTime,
};

use togi_cli::build::build;
use togi_syntax::FileKind;

fn watch_root(path: &Path) -> PathBuf {
  if path.is_dir() {
    let src = path.join("src");
    if src.is_dir() {
      src
    } else {
      path.to_path_buf()
    }
  } else {
    path
      .parent()
      .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
  }
}

/// A snapshot of every `.tg`/`.tgx` file under `root`: absolute path to
/// `(len, mtime)`. Unreadable entries are skipped, so a file vanishing
/// mid-scan reads as a change on the next poll rather than an error.
fn watch_snapshot(root: &Path) -> std::collections::BTreeMap<PathBuf, (u64, Option<SystemTime>)> {
  fn walk(
    current: &Path,
    out: &mut std::collections::BTreeMap<PathBuf, (u64, Option<SystemTime>)>,
  ) {
    let Ok(entries) = fs::read_dir(current) else {
      return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
      if path.is_dir() {
        walk(&path, out);
      } else if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| FileKind::from_extension(ext).is_some())
        && let Ok(metadata) = fs::metadata(&path)
      {
        let modified = metadata.modified().ok();
        out.insert(path, (metadata.len(), modified));
      }
    }
  }
  let mut snapshot = std::collections::BTreeMap::new();
  walk(root, &mut snapshot);
  snapshot
}

pub fn build_watch(
  path: &Path,
  out_dir: Option<&Path>,
  json: bool,
  max_cycles: Option<usize>,
) -> ExitCode {
  use std::io::Write as _;

  let root = watch_root(path);
  let mut snapshot = watch_snapshot(&root);
  let mut last = build(path, out_dir, json);
  let label = if path.is_dir() {
    root.clone()
  } else {
    path.to_path_buf()
  };
  println!("watching {}...", label.display());
  let _ = std::io::stdout().flush();
  if max_cycles == Some(0) {
    return last;
  }
  let mut cycles = 0_usize;
  loop {
    std::thread::sleep(std::time::Duration::from_millis(200));
    cycles += 1;
    let current = watch_snapshot(&root);
    if current != snapshot {
      snapshot = current;
      last = build(path, out_dir, json);
      println!("rebuilt {}...", label.display());
      let _ = std::io::stdout().flush();
    }
    if max_cycles.is_some_and(|max| cycles >= max) {
      break;
    }
  }
  last
}
