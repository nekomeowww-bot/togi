use std::{
  fs,
  path::{Component, Path, PathBuf},
  process::{Command as ProcessCommand, ExitCode},
  time::{SystemTime, UNIX_EPOCH},
};

use togi_cli::{
  json::{DiagSink, report_build_gate},
  workspace::{
    DiskFile,
    item_specifier,
    mirror_rel,
    normalize_path,
    single_package,
    sorted_package,
    write_output,
  },
};

fn find_node_modules(start: &Path) -> Option<PathBuf> {
  let mut current = Some(start);
  while let Some(dir) = current {
    let candidate = dir.join("node_modules");
    if candidate.is_dir() {
      return Some(candidate);
    }
    current = dir.parent();
  }
  None
}

fn link_node_modules(temp: &Path, start: &Path) -> Result<(), ExitCode> {
  let Some(source) = find_node_modules(start) else {
    return Ok(());
  };
  let link = temp.join("node_modules");
  if fs::symlink_metadata(&link).is_ok() {
    return Ok(());
  }
  #[cfg(unix)]
  match std::os::unix::fs::symlink(&source, &link) {
    Ok(()) => Ok(()),
    Err(error) => {
      eprintln!(
        "error: cannot link {} into {}: {error}",
        source.display(),
        link.display()
      );
      Err(ExitCode::from(2))
    },
  }
  #[cfg(not(unix))]
  {
    let _ = source;
    Ok(())
  }
}

fn link_relative_imports(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  base_dir: &Path,
  temp: &Path,
) -> Result<(), ExitCode> {
  for (disk, file_id) in files.iter().zip(file_ids) {
    let tree = togi_hir::module_item_tree(db, *file_id);
    let importer_dir = Path::new(&disk.rel)
      .parent()
      .map_or_else(PathBuf::new, Path::to_path_buf);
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
      let source = normalize_path(&base_dir.join(&importer_dir).join(specifier));
      if !source.is_file() {
        continue;
      }
      let dest_rel = normalize_path(&importer_dir.join(specifier));
      if dest_rel
        .components()
        .any(|component| matches!(component, Component::ParentDir | Component::RootDir))
      {
        eprintln!(
          "error: import path escapes the common root: {specifier} (in {})",
          disk.rel
        );
        return Err(ExitCode::from(2));
      }
      let dest = temp.join(&dest_rel);
      if fs::symlink_metadata(&dest).is_ok() {
        continue;
      }
      if let Some(parent) = dest.parent()
        && let Err(error) = fs::create_dir_all(parent)
      {
        togi_cli::report::print_error(format!("cannot create {}", parent.display()), error);
        return Err(ExitCode::from(2));
      }
      let linked = {
        #[cfg(unix)]
        {
          std::os::unix::fs::symlink(&source, &dest).is_ok()
        }
        #[cfg(not(unix))]
        {
          false
        }
      };
      if !linked && let Err(error) = fs::copy(&source, &dest) {
        eprintln!(
          "error: cannot link {} into {}: {error}",
          source.display(),
          dest.display()
        );
        return Err(ExitCode::from(2));
      }
    }
  }
  Ok(())
}

pub struct TempDir {
  path: PathBuf,
}

impl TempDir {
  pub fn new() -> Result<Self, std::io::Error> {
    let nanos = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .map_or(0, |duration| duration.as_nanos());
    let pid = std::process::id();
    for attempt in 0_u32 .. 100 {
      let path = std::env::temp_dir().join(format!("togi-run-{pid}-{nanos}-{attempt}"));
      match fs::create_dir(&path) {
        Ok(()) => return Ok(Self { path }),
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {},
        Err(error) => return Err(error),
      }
    }
    Err(std::io::Error::new(
      std::io::ErrorKind::AlreadyExists,
      "cannot create a unique temporary directory",
    ))
  }

  pub fn path(&self) -> &Path {
    &self.path
  }
}

impl Drop for TempDir {
  fn drop(&mut self) {
    let _ = fs::remove_dir_all(&self.path);
  }
}

fn emit_package_to_temp(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  entry_rel: &str,
  temp: &Path,
  test_mode: bool,
) -> Result<PathBuf, ExitCode> {
  let mut entry_js = temp.join(Path::new(entry_rel).with_extension("js"));
  for (disk, file_id) in files.iter().zip(file_ids) {
    let rel_path = Path::new(&disk.rel);
    if rel_path
      .components()
      .any(|component| matches!(component, Component::ParentDir))
    {
      togi_cli::report::print_message(&format!(
        "module path escapes the common root: {}",
        disk.rel
      ));
      return Err(ExitCode::from(2));
    }
    let emitted = if test_mode {
      togi_codegen::emit_js_test(db, package, *file_id)
    } else {
      togi_codegen::emit_js(db, package, *file_id)
    };
    let Some(code) = emitted.code else {
      eprintln!(
        "error: internal error: emission produced no code for {}",
        disk.rel
      );
      return Err(ExitCode::from(2));
    };
    let js_path = temp.join(rel_path.with_extension("js"));
    if let Err(error) = write_output(&js_path, &code) {
      togi_cli::report::print_error(format!("cannot write {}", js_path.display()), error);
      return Err(ExitCode::from(2));
    }
    if disk.rel == entry_rel {
      entry_js = js_path;
    }
  }
  Ok(entry_js)
}

#[derive(Clone, Copy)]
pub struct EmitRequest<'a> {
  pub db: &'a togi_db::Database,
  pub package: togi_db::Package,
  pub files: &'a [DiskFile],
  pub file_ids: &'a [togi_db::SourceFile],
  pub entry_rel: &'a str,
  pub temp: &'a Path,
  pub test_mode: bool,
  pub base_dir: &'a Path,
}

pub fn emit_package_and_link(req: EmitRequest<'_>) -> Result<PathBuf, ExitCode> {
  let entry_js = emit_package_to_temp(
    req.db,
    req.package,
    req.files,
    req.file_ids,
    req.entry_rel,
    req.temp,
    req.test_mode,
  )?;
  link_relative_imports(req.db, req.files, req.file_ids, req.base_dir, req.temp)?;
  Ok(entry_js)
}

pub fn prepare_temp(origin: &Path) -> Result<TempDir, ExitCode> {
  let temp = match TempDir::new() {
    Ok(temp) => temp,
    Err(error) => {
      togi_cli::report::print_error("cannot create temporary directory".to_owned(), error);
      return Err(ExitCode::from(2));
    },
  };
  let package_json = temp.path().join("package.json");
  if let Err(error) = write_output(&package_json, "{ \"type\": \"module\" }\n") {
    togi_cli::report::print_error(format!("cannot write {}", package_json.display()), error);
    return Err(ExitCode::from(2));
  }
  link_node_modules(temp.path(), origin)?;
  Ok(temp)
}

pub fn run_node(path: &Path, args: &[String]) -> ExitCode {
  match ProcessCommand::new("node").arg(path).args(args).status() {
    Ok(status) => match status.code() {
      Some(code) if (0 ..= 255).contains(&code) =>
        ExitCode::from(u8::try_from(code).unwrap_or(u8::MAX)),
      Some(code) => {
        togi_cli::report::print_message(&format!("node exited with code {code}"));
        ExitCode::FAILURE
      },
      None => {
        togi_cli::report::print_message("node was terminated by a signal");
        ExitCode::FAILURE
      },
    },
    Err(error) => {
      togi_cli::report::print_error("cannot run node".to_owned(), error);
      ExitCode::from(2)
    },
  }
}

pub fn run_file(file: &Path, args: &[String]) -> ExitCode {
  let (loaded, entry) = match single_package(file) {
    Ok(found) => found,
    Err(code) => return code,
  };
  let db_owned = loaded.db;
  let abs_paths: Vec<PathBuf> = loaded
    .files
    .iter()
    .map(|f| normalize_path(&entry.dir.join(&f.rel)))
    .collect();
  let (disk_files, file_ids, common_root) = togi_cli::workspace::rebase_to_common_ancestor(
    &db_owned,
    &loaded.files,
    &loaded.file_ids,
    &abs_paths,
  );
  let entry_rel = mirror_rel(&entry.abs, &common_root);
  let (sorted_files, sorted_ids) = sorted_package(&disk_files, &file_ids);
  let package = togi_db::Package::new(
    &db_owned,
    common_root.to_string_lossy().into_owned(),
    sorted_ids.clone(),
  );
  let mut sink = DiagSink::Stderr;
  if report_build_gate(
    &db_owned,
    package,
    &sorted_files,
    &sorted_ids,
    &common_root,
    &mut sink,
  ) {
    return ExitCode::FAILURE;
  }
  let temp = match prepare_temp(&common_root) {
    Ok(temp) => temp,
    Err(code) => return code,
  };
  let entry_js = match emit_package_and_link(EmitRequest {
    db: &db_owned,
    package,
    files: &sorted_files,
    file_ids: &sorted_ids,
    entry_rel: &entry_rel,
    temp: temp.path(),
    test_mode: false,
    base_dir: &common_root,
  }) {
    Ok(path) => path,
    Err(code) => return code,
  };
  run_node(&entry_js, args)
}
