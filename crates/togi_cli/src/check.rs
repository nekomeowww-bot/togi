use std::{collections::BTreeMap, path::Path, process::ExitCode};

use togi_syntax::{AstNode as _, TogiFnDeclaration, TogiStructDeclaration, TogiSyntaxKind};

use crate::{
  json::{DiagSink, report_diagnostics, report_extern_diagnostics},
  workspace::{DiskFile, load_package_dir, single_package, strict_contracts_for_path},
};

/// Diagnostic code for one unproven contract obligation reported
/// under strictContracts mode (ADR-0029).
const UNPROVEN_CONTRACT_CODE: &str = "togi/unproven-contract";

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
  if !any && strict_contracts_for_path(dir) {
    any = report_strict_contracts(
      &loaded.db,
      loaded.package,
      &loaded.files,
      &loaded.file_ids,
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
  if !any && strict_contracts_for_path(file) {
    any = report_strict_contracts(
      &loaded.db,
      loaded.package,
      &loaded.files,
      &loaded.file_ids,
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

/// `strictContracts` mode (ADR-0029): discharge the package's contract
/// obligations with the same `togi_verify` receipt behind
/// `sumu verify --strict`, and report every obligation that is not
/// proven as an error. Runs only after the ordinary gates pass, so
/// `error`-status obligations (already reported there) are skipped.
fn report_strict_contracts(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  sink: &mut DiagSink,
) -> bool {
  let receipt = togi_verify::verify_package(db, package, None);
  if receipt.is_strictly_proven() {
    return false;
  }
  let ranges = contract_attribute_ranges(db, files, file_ids);
  let mut counters: BTreeMap<(String, String, String), usize> = BTreeMap::new();
  let mut any = false;
  for obligation in &receipt.obligations {
    let counter = counters
      .entry((
        obligation.file.clone(),
        obligation.function.clone(),
        obligation.kind.clone(),
      ))
      .or_insert(0);
    let index = *counter;
    *counter += 1;
    if obligation.status == "proven" || obligation.status == "error" {
      continue;
    }
    let Some(disk) = files.iter().find(|disk| disk.rel == obligation.file) else {
      continue;
    };
    let range = ranges
      .get(&(
        obligation.file.clone(),
        obligation.function.clone(),
        obligation.kind.clone(),
        index,
      ))
      .copied()
      .unwrap_or_else(|| togi_syntax::TextRange::new(0_u32.into(), 0_u32.into()));
    let mut message = format!(
      "unproven `{}` obligation on `{}` is runtime-guarded: strictContracts mode is enabled \
       (`togi.strictContracts` in package.json), so unproven contracts are errors",
      obligation.kind, obligation.function
    );
    if let Some(model) = &obligation.counterexample {
      use std::fmt::Write as _;
      let _ = write!(message, " (SMT counterexample: {model})");
    }
    sink.emit(
      &disk.rel,
      &disk.text,
      &togi_db::Diagnostic::new(UNPROVEN_CONTRACT_CODE, message, range).with_hint(
        "prove the obligation (`sumu verify` shows the receipt), or remove \
         `togi.strictContracts` from package.json",
      ),
    );
    any = true;
  }
  any
}

/// Source ranges of every contract attribute, keyed by
/// `(file, owner display name, kind, index among that kind on the
/// owner)` — the same keying the verification receipt uses, so an
/// obligation can be pointed at its clause. Struct invariants key on
/// `<Struct>::invariant_<i>`.
fn contract_attribute_ranges(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
) -> BTreeMap<(String, String, String, usize), togi_syntax::TextRange> {
  let mut ranges = BTreeMap::new();
  for (disk, file_id) in files.iter().zip(file_ids) {
    let Some(module) = togi_db::parse(db, *file_id).module() else {
      continue;
    };
    let mut counters: BTreeMap<(String, String), usize> = BTreeMap::new();
    for node in module.syntax().descendants() {
      match node.kind() {
        TogiSyntaxKind::TOGI_FN_DECLARATION => {
          let Some(decl) = TogiFnDeclaration::cast(node) else {
            continue;
          };
          let Ok(name) = decl.name() else { continue };
          let name = name.syntax().to_string().trim().to_owned();
          let display = decl
            .receiver()
            .and_then(|receiver| receiver.ty().ok())
            .map_or_else(
              || name.clone(),
              |ty| {
                let text = ty.syntax().to_string();
                let head = text.split('<').next().unwrap_or("").trim();
                let last = head.rsplit("::").next().unwrap_or(head).trim();
                format!("{last}::{name}")
              },
            );
          let Some(attrs) = decl.attributes() else {
            continue;
          };
          for attribute in &attrs.items() {
            let Ok(attr_name) = attribute.name() else {
              continue;
            };
            let kind = attr_name.syntax().to_string().trim().to_owned();
            if kind != "requires" && kind != "ensures" {
              continue;
            }
            let counter = counters.entry((display.clone(), kind.clone())).or_insert(0);
            ranges.insert(
              (disk.rel.clone(), display.clone(), kind, *counter),
              attribute.syntax().text_trimmed_range(),
            );
            *counter += 1;
          }
        },
        TogiSyntaxKind::TOGI_STRUCT_DECLARATION => {
          let Some(decl) = TogiStructDeclaration::cast(node) else {
            continue;
          };
          let Ok(name) = decl.name() else { continue };
          let name = name.syntax().to_string().trim().to_owned();
          let Some(attrs) = decl.attributes() else {
            continue;
          };
          let mut invariant_index = 0usize;
          for attribute in &attrs.items() {
            let Ok(attr_name) = attribute.name() else {
              continue;
            };
            if attr_name.syntax().to_string().trim() != "invariant" {
              continue;
            }
            ranges.insert(
              (
                disk.rel.clone(),
                format!("{name}::invariant_{invariant_index}"),
                "invariant".to_owned(),
                0,
              ),
              attribute.syntax().text_trimmed_range(),
            );
            invariant_index += 1;
          }
        },
        _ => {},
      }
    }
  }
  ranges
}
