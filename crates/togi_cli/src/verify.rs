use std::{fs, path::Path, process::ExitCode};

use crate::{
  json::render_receipt_json,
  workspace::{LoadedPackage, load_package_dir, single_package, write_output},
};

pub fn verify_command(
  path: &Path,
  only: Option<&str>,
  json: bool,
  strict: bool,
  emit_smt: Option<&Path>,
  emit_lean: Option<&Path>,
) -> ExitCode {
  let Some(loaded) = verify_package_inputs(path) else {
    return ExitCode::from(2);
  };
  let LoadedPackage { db, package, .. } = &loaded;
  let receipt = togi_verify::verify_package(db, *package, only);
  if let Some(dir) = emit_smt
    && let Err(code) = emit_smt_files(&receipt, dir)
  {
    return code;
  }
  if let Some(dir) = emit_lean
    && let Err(code) = emit_lean_files(&receipt, dir)
  {
    return code;
  }
  if json {
    println!("{}", render_receipt_json(&receipt));
  } else {
    print_receipt(&receipt);
  }
  let has_error_diagnostic = receipt
    .diagnostics
    .iter()
    .any(|diagnostic| diagnostic.severity == "error");
  if strict {
    if receipt.is_strictly_proven() && !has_error_diagnostic {
      ExitCode::SUCCESS
    } else {
      ExitCode::FAILURE
    }
  } else if receipt.diagnostics.is_empty() && receipt.errors == 0 {
    ExitCode::SUCCESS
  } else {
    ExitCode::FAILURE
  }
}

fn verify_package_inputs(path: &Path) -> Option<LoadedPackage> {
  if path.is_dir() {
    load_package_dir(path, "verify").ok()
  } else {
    single_package(path).ok().map(|(loaded, _entry)| loaded)
  }
}

fn emit_smt_files(receipt: &togi_verify::VerificationReceipt, dir: &Path) -> Result<(), ExitCode> {
  if let Err(error) = fs::create_dir_all(dir) {
    eprintln!("error: cannot create {}: {error}", dir.display());
    return Err(ExitCode::from(2));
  }
  for function in &receipt.functions {
    for obligation in togi_verify::smt::emit_obligations(function) {
      let filename = togi_verify::smt::obligation_filename(
        &function.file,
        &function.function,
        &obligation.kind,
        obligation.name.as_deref(),
        obligation.index,
      );
      let path = dir.join(filename);
      if let Err(error) = write_output(&path, &obligation.content) {
        eprintln!("error: cannot write {}: {error}", path.display());
        return Err(ExitCode::from(2));
      }
    }
  }
  Ok(())
}

fn emit_lean_files(receipt: &togi_verify::VerificationReceipt, dir: &Path) -> Result<(), ExitCode> {
  if let Err(error) = fs::create_dir_all(dir) {
    eprintln!("error: cannot create {}: {error}", dir.display());
    return Err(ExitCode::from(2));
  }
  let mut files: Vec<String> = Vec::new();
  for function in &receipt.functions {
    if !files.contains(&function.file) {
      files.push(function.file.clone());
    }
  }
  for file in &files {
    let lean_path = {
      let rel = Path::new(file);
      let stem = rel.with_extension("lean");
      dir.join(stem)
    };
    let content = togi_verify::lean::emit_lean_for_file(receipt, &receipt.functions, file);
    if let Err(error) = write_output(&lean_path, &content) {
      eprintln!("error: cannot write {}: {error}", lean_path.display());
      return Err(ExitCode::from(2));
    }
  }
  let axioms_path = dir.join("axioms.json");
  if let Err(error) = write_output(
    &axioms_path,
    &togi_verify::lean::axioms_json(&receipt.axioms),
  ) {
    eprintln!("error: cannot write {}: {error}", axioms_path.display());
    return Err(ExitCode::from(2));
  }
  Ok(())
}

fn print_receipt(receipt: &togi_verify::VerificationReceipt) {
  println!("verification receipt");
  println!(
    "  contract obligations: {} ({} runtime-guarded, {} proven, {} counterexample, {} errors)",
    receipt.obligation_count(),
    receipt.runtime_guarded,
    receipt.proven,
    receipt.counterexamples,
    receipt.errors,
  );
  println!(
    "  verified: {} proven, {} runtime-guarded contract(s)",
    receipt.proven, receipt.runtime_guarded
  );
  println!("  diagnostics: {}", receipt.diagnostic_count());
  if !receipt.axioms.is_empty() {
    println!("  axioms: {}", receipt.axioms.len());
    for axiom in &receipt.axioms {
      println!(
        "  axiom {}: {} ({})",
        axiom.function, axiom.callee, axiom.reason
      );
    }
  }
  for obligation in &receipt.obligations {
    let name = obligation
      .name
      .as_ref()
      .map_or_else(String::new, |name| format!(" ({name})"));
    println!(
      "  {}: {} {}{} [{}]",
      obligation.file, obligation.function, obligation.kind, name, obligation.status,
    );
    if let Some(model) = &obligation.counterexample {
      println!(
        "  counterexample for {} {}{}: {}",
        obligation.function, obligation.kind, name, model
      );
    }
  }
  for diagnostic in &receipt.spec_slop {
    println!(
      "  spec-slop {}: {} ({})",
      diagnostic.file, diagnostic.message, diagnostic.code
    );
  }
  if !receipt.open_goals.is_empty() {
    println!("  open goals:");
    for goal in &receipt.open_goals {
      println!("  open goal {}:", goal.goal_name);
      println!("{}", goal.lean_skeleton);
    }
  }
  for diagnostic in &receipt.diagnostics {
    println!(
      "  {} {}: {} ({})",
      diagnostic.severity, diagnostic.file, diagnostic.message, diagnostic.code,
    );
  }
}
