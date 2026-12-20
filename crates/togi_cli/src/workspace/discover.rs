use std::{
  collections::BTreeSet,
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

use togi_syntax::FileKind;

use super::{DiskFile, item_specifier};
use crate::paths::{common_ancestor, normalize_path};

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

/// Re-key files by path relative to their common ancestor directory.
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

/// Discover the transitive `.tg`/`.tgx` imports of a single entry file.
///
/// # Errors
///
/// Returns an error (already reported on stderr) on I/O or usage problems.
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
          crate::report::print_error(format!("cannot read {}", target_abs.display()), error);
          return Err(ExitCode::from(2));
        },
      };
      seen.insert(target_abs.clone());
      queue.push((target_rel, target_abs, target_text, target_kind));
    }
  }
  Ok((disk_files, file_ids))
}
