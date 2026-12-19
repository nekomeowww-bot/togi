use std::{path::Path, process::ExitCode};

use crate::{
  json::{DiagSink, report_diagnostics, report_extern_diagnostics},
  workspace::{DiskFile, load_package_dir, single_package},
};

/// Type-check the file or package at `path` without emitting output.
pub fn check(path: &Path, types: bool, json: bool) -> ExitCode {
  if path.is_dir() {
    check_package_dir(path, types, json)
  } else {
    check_single_file(path, types, json)
  }
}

fn print_types(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
) {
  for (disk, file) in files.iter().zip(file_ids) {
    println!("--- {}", disk.rel);
    print!("{}", togi_types::dump_types(db, package, *file));
  }
}

fn check_package_dir(dir: &Path, types: bool, json: bool) -> ExitCode {
  let loaded = match load_package_dir(dir, "check") {
    Ok(loaded) => loaded,
    Err(code) => return code,
  };
  let mut sink = DiagSink::new(json);
  let mut any = report_diagnostics(
    &loaded.db,
    loaded.package,
    &loaded.files,
    &loaded.file_ids,
    &mut sink,
  );
  if !any {
    any = report_extern_diagnostics(
      &loaded.db,
      loaded.package,
      &loaded.files,
      &loaded.file_ids,
      dir,
      &mut sink,
    );
  }
  if types && !json {
    print_types(&loaded.db, loaded.package, &loaded.files, &loaded.file_ids);
  }
  sink.finish();
  if any {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}

fn check_single_file(file: &Path, types: bool, json: bool) -> ExitCode {
  let (loaded, entry) = match single_package(file) {
    Ok(found) => found,
    Err(code) => return code,
  };
  let mut sink = DiagSink::new(json);
  let mut any = report_diagnostics(
    &loaded.db,
    loaded.package,
    &loaded.files,
    &loaded.file_ids,
    &mut sink,
  );
  if !any {
    any = report_extern_diagnostics(
      &loaded.db,
      loaded.package,
      &loaded.files,
      &loaded.file_ids,
      &entry.dir,
      &mut sink,
    );
  }
  if types && !json {
    print_types(&loaded.db, loaded.package, &loaded.files, &loaded.file_ids);
  }
  sink.finish();
  if any {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}
