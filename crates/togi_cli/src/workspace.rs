use std::{
  collections::BTreeSet,
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

use togi_syntax::FileKind;

pub use crate::paths::{absolute_normalized, common_ancestor, mirror_rel, normalize_path};

pub struct DiskFile {
  pub rel: String,
  pub text: String,
  pub kind: FileKind,
}

pub fn collect_disk_files(root: &Path) -> Result<Vec<DiskFile>, (PathBuf, std::io::Error)> {
  fn walk(
    base: &Path,
    current: &Path,
    out: &mut Vec<(String, PathBuf)>,
  ) -> Result<(), (PathBuf, std::io::Error)> {
    let entries = fs::read_dir(current).map_err(|error| (current.to_path_buf(), error))?;
    let mut paths: Vec<PathBuf> = entries.filter_map(Result::ok).map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
      if path.is_dir() {
        walk(base, &path, out)?;
      } else if path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| FileKind::from_extension(ext).is_some())
      {
        let rel = path
          .strip_prefix(base)
          .unwrap_or(&path)
          .to_string_lossy()
          .replace('\\', "/");
        out.push((rel, path));
      }
    }
    Ok(())
  }
  let mut found = Vec::new();
  walk(root, root, &mut found)?;
  found.sort();
  let mut files = Vec::new();
  for (rel, path) in found {
    let text = fs::read_to_string(&path).map_err(|error| (path.clone(), error))?;
    let kind = path
      .extension()
      .and_then(|ext| ext.to_str())
      .and_then(FileKind::from_extension)
      .expect("collect_disk_files only keeps .tg/.tgx files");
    files.push(DiskFile { rel, text, kind });
  }
  Ok(files)
}

pub fn write_output(path: &Path, contents: &str) -> Result<(), std::io::Error> {
  if let Some(parent) = path.parent() {
    fs::create_dir_all(parent)?;
  }
  fs::write(path, contents)
}

pub fn remove_stale_output(path: &Path) -> Result<(), std::io::Error> {
  match fs::remove_file(path) {
    Ok(()) => {
      eprintln!("removed stale output {}", path.display());
      Ok(())
    },
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(error) => Err(error),
  }
}

pub fn item_specifier(item: &togi_hir::Item) -> Option<&str> {
  match item {
    togi_hir::Item::Import(item) => item.source.as_deref(),
    togi_hir::Item::ExportNamed(item) => item.source.as_deref(),
    togi_hir::Item::ExportAll(item) => item.source.as_deref(),
    _ => None,
  }
}

pub fn sorted_package(
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
) -> (Vec<DiskFile>, Vec<togi_db::SourceFile>) {
  let mut order: Vec<usize> = (0 .. files.len()).collect();
  order.sort_by(|a, b| files[*a].rel.cmp(&files[*b].rel).then(a.cmp(b)));
  (
    order
      .iter()
      .map(|i| DiskFile {
        rel: files[*i].rel.clone(),
        text: files[*i].text.clone(),
        kind: files[*i].kind,
      })
      .collect(),
    order.iter().map(|i| file_ids[*i]).collect(),
  )
}

pub struct LoadedPackage {
  pub db: togi_db::Database,
  pub package: togi_db::Package,
  pub files: Vec<DiskFile>,
  pub file_ids: Vec<togi_db::SourceFile>,
}

pub fn load_package_dir(dir: &Path, verb: &str) -> Result<LoadedPackage, ExitCode> {
  let src = dir.join("src");
  if !src.is_dir() {
    eprintln!("error: {} has no src/ directory to {verb}", dir.display());
    return Err(ExitCode::from(2));
  }
  let files = match collect_disk_files(&src) {
    Ok(files) => files,
    Err((path, error)) => {
      eprintln!("error: cannot read {}: {error}", path.display());
      return Err(ExitCode::from(2));
    },
  };
  if files.is_empty() {
    eprintln!("error: no .tg/.tgx files under {}", src.display());
    return Err(ExitCode::from(2));
  }
  let db = togi_db::Database::default();
  let file_ids: Vec<togi_db::SourceFile> = files
    .iter()
    .map(|file| togi_db::SourceFile::new(&db, file.rel.clone(), file.text.clone(), file.kind))
    .collect();
  let package = togi_db::Package::new(&db, String::new(), file_ids.clone());
  Ok(LoadedPackage {
    db,
    package,
    files,
    file_ids,
  })
}

pub struct EntryFile {
  pub kind: FileKind,
  pub source: String,
  pub abs: PathBuf,
  pub dir: PathBuf,
  pub rel: String,
}

pub fn load_entry(path: &Path) -> Result<EntryFile, ExitCode> {
  let Some(kind) = path
    .extension()
    .and_then(|it| it.to_str())
    .and_then(FileKind::from_extension)
  else {
    eprintln!("error: {} is not a .tg or .tgx file", path.display());
    return Err(ExitCode::from(2));
  };
  let source = match fs::read_to_string(path) {
    Ok(source) => source,
    Err(error) => {
      eprintln!("error: cannot read {}: {error}", path.display());
      return Err(ExitCode::from(2));
    },
  };
  let abs = absolute_normalized(path);
  let dir = abs
    .parent()
    .map_or_else(|| PathBuf::from("/"), Path::to_path_buf);
  let rel = path
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or("main.tg")
    .to_owned();
  Ok(EntryFile {
    kind,
    source,
    abs,
    dir,
    rel,
  })
}

pub fn single_package(path: &Path) -> Result<(LoadedPackage, EntryFile), ExitCode> {
  let entry = load_entry(path)?;
  let db = togi_db::Database::default();
  let (files, file_ids) = discover_single_package(
    &db,
    &entry.rel,
    &entry.abs,
    &entry.dir,
    entry.source.clone(),
    entry.kind,
  )?;
  let (files, file_ids) = sorted_package(&files, &file_ids);
  let package = togi_db::Package::new(&db, String::new(), file_ids.clone());
  Ok((
    LoadedPackage {
      db,
      package,
      files,
      file_ids,
    },
    entry,
  ))
}

fn local_dependency_sources(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  abs_paths: &[PathBuf],
) -> Vec<PathBuf> {
  let mut out = Vec::new();
  for ((_, file_id), abs) in files.iter().zip(file_ids).zip(abs_paths) {
    let Some(importer_dir) = abs.parent() else {
      continue;
    };
    let tree = togi_hir::module_item_tree(db, *file_id);
    for item in &tree.items {
      let specifier = item_specifier(item);
      let Some(specifier) = specifier else {
        continue;
      };
      if !(specifier.starts_with("./") || specifier.starts_with("../"))
        || togi_hir::is_togi_specifier(specifier)
      {
        continue;
      }
      let is_dependency = Path::new(specifier)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
          ["js", "mjs", "cjs", "json"]
            .iter()
            .any(|known| ext.eq_ignore_ascii_case(known))
        });
      if !is_dependency {
        continue;
      }
      let source = normalize_path(&importer_dir.join(specifier));
      if source.is_file() {
        out.push(source);
      }
    }
  }
  out
}

pub fn rebase_to_common_ancestor(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  abs_paths: &[PathBuf],
) -> (Vec<DiskFile>, Vec<togi_db::SourceFile>, PathBuf) {
  let mut all: Vec<PathBuf> = abs_paths.to_vec();
  all.extend(local_dependency_sources(db, files, file_ids, abs_paths));
  let root = common_ancestor(&all);
  let mut rebased_files = Vec::with_capacity(files.len());
  let mut rebased_ids = Vec::with_capacity(files.len());
  for (disk, abs) in files.iter().zip(abs_paths) {
    let rel = abs.strip_prefix(&root).map_or_else(
      |_| disk.rel.clone(),
      |rel| rel.to_string_lossy().replace('\\', "/"),
    );
    rebased_ids.push(togi_db::SourceFile::new(
      db,
      rel.clone(),
      disk.text.clone(),
      disk.kind,
    ));
    rebased_files.push(DiskFile {
      rel,
      text: disk.text.clone(),
      kind: disk.kind,
    });
  }
  (rebased_files, rebased_ids, root)
}

pub fn discover_single_package(
  db: &togi_db::Database,
  entry_rel: &str,
  entry_abs: &Path,
  entry_dir: &Path,
  source: String,
  file_kind: FileKind,
) -> Result<(Vec<DiskFile>, Vec<togi_db::SourceFile>), ExitCode> {
  let mut disk_files: Vec<DiskFile> = Vec::new();
  let mut file_ids: Vec<togi_db::SourceFile> = Vec::new();
  let mut seen: BTreeSet<PathBuf> = BTreeSet::from([entry_abs.to_path_buf()]);
  let mut queue: Vec<(String, PathBuf, String, FileKind)> = vec![(
    entry_rel.to_owned(),
    entry_abs.to_path_buf(),
    source,
    file_kind,
  )];
  while let Some((rel, _abs, text, kind)) = queue.first().cloned() {
    queue.remove(0);
    let source_id = togi_db::SourceFile::new(db, rel.clone(), text.clone(), kind);
    let tree = togi_hir::module_item_tree(db, source_id);
    disk_files.push(DiskFile {
      rel: rel.clone(),
      text,
      kind,
    });
    file_ids.push(source_id);
    for item in &tree.items {
      let specifier = item_specifier(item);
      let Some(specifier) = specifier else {
        continue;
      };
      let Some(target_rel) = togi_hir::resolve_togi_specifier(&rel, specifier) else {
        continue;
      };
      let target_abs = normalize_path(&entry_dir.join(&target_rel));
      if seen.contains(&target_abs) {
        continue;
      }
      let Some(target_kind) = target_abs
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(FileKind::from_extension)
      else {
        continue;
      };
      if !target_abs.is_file() {
        continue;
      }
      let target_text = match fs::read_to_string(&target_abs) {
        Ok(text) => text,
        Err(error) => {
          eprintln!("error: cannot read {}: {error}", target_abs.display());
          return Err(ExitCode::from(2));
        },
      };
      seen.insert(target_abs.clone());
      queue.push((target_rel, target_abs, target_text, target_kind));
    }
  }
  Ok((disk_files, file_ids))
}
