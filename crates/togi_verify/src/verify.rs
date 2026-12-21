use std::{
  collections::{BTreeMap, BTreeSet},
  path::{Path, PathBuf},
};

use togi_db::Diagnostic;

use crate::{
  discharge::{Discharge, count_status, resolve_open_goal},
  ir::{AxiomEntry, VFunction},
  receipt::{VerificationDiagnostic, VerificationReceipt},
  smt::{self, Solver, SolverResult, Z3Solver},
};

fn range_of(diagnostic: &Diagnostic) -> (u32, u32) {
  diagnostic.range().map_or((0, 0), |range| {
    (u32::from(range.start()), u32::from(range.end()))
  })
}

fn spec_slop(file: &str, message: &str, start: u32, end: u32) -> VerificationDiagnostic {
  VerificationDiagnostic {
    file: file.to_owned(),
    code: "togi/spec-slop".to_owned(),
    message: message.to_owned(),
    severity: "warning".to_owned(),
    start,
    end,
  }
}

struct PendingFunction {
  file: String,
  display_name: String,
  plain_name: String,
  file_index: usize,
  /// Callee names (as written in this file) whose type/purity came
  /// from another package's `@togi` tags, mapped to the receipt
  /// axiom reason naming that package and tag origin file.
  package_tags: BTreeMap<String, String>,
}

struct Collected {
  pending: Vec<PendingFunction>,
  bodies: Vec<togi_hir::BodyWithSourceMap>,
  error_ranges_by_file: Vec<Vec<(u32, u32)>>,
}

/// Every `.d.ts` file under `dir`, recursively, in path order.
fn dts_files_under(dir: &Path, out: &mut Vec<PathBuf>) {
  let Ok(entries) = std::fs::read_dir(dir) else {
    return;
  };
  let mut paths: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
  paths.sort();
  for path in paths {
    if path.is_dir() {
      dts_files_under(&path, out);
    } else if path.extension().is_some_and(|ext| ext == "ts")
      && path
        .file_name()
        .is_some_and(|name| name.to_string_lossy().ends_with(".d.ts"))
    {
      out.push(path);
    }
  }
}

/// The `node_modules/<pkg>` directory visible from `root` (walking
/// up ancestors, as package resolution does), if any.
fn pkg_dir_of(root: &str, pkg: &str) -> Option<PathBuf> {
  if root.is_empty() {
    return None;
  }
  Path::new(root).ancestors().find_map(|ancestor| {
    let candidate = ancestor.join("node_modules").join(pkg);
    (candidate.join("package.json").is_file() || candidate.is_dir()).then_some(candidate)
  })
}

/// The fn names carried by `@togi fn …` tags in one `.d.ts` text, in
/// source order (attributes before `fn` are skipped over).
fn togi_fn_tag_names(text: &str) -> Vec<String> {
  let mut names = Vec::new();
  let mut rest = text;
  while let Some(index) = rest.find("@togi") {
    let after = &rest[index + "@togi".len() ..];
    if let Some(fn_at) = after.find("fn ") {
      let name_text = after[fn_at + 3 ..].trim_start();
      let end = name_text
        .find(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
        .unwrap_or(name_text.len());
      let name = &name_text[.. end];
      if !name.is_empty()
        && name_text[end ..].starts_with(['(', '<'])
        && !names.contains(&name.to_owned())
      {
        names.push(name.to_owned());
      }
    }
    rest = after;
  }
  names
}

/// The package-relative origin file of the `@togi` tag for
/// `imported` in package `pkg`: the first `.d.ts` under
/// `node_modules/<pkg>` (path order) whose tags name that fn,
/// rendered as `node_modules/<pkg>/<rel>` so the receipt carries
/// no absolute path.
fn tag_origin_file(root: &str, pkg: &str, imported: &str) -> Option<String> {
  let pkg_dir = pkg_dir_of(root, pkg)?;
  let mut files = Vec::new();
  dts_files_under(&pkg_dir, &mut files);
  for file in files {
    let Ok(text) = std::fs::read_to_string(&file) else {
      continue;
    };
    if !togi_fn_tag_names(&text).iter().any(|name| name == imported) {
      continue;
    }
    let rel = file.strip_prefix(&pkg_dir).unwrap_or(&file);
    let rel = rel.to_string_lossy().replace('\\', "/");
    return Some(format!("node_modules/{pkg}/{rel}"));
  }
  None
}

/// The receipt axiom reason for a callee whose type/purity was
/// taken from `specifier`'s `@togi` tags, when the tags really
/// provide `imported`: `None` for plain `.d.ts` dependencies, so
/// they keep the generic unverified-call axiom.
fn package_tag_reason(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  specifier: &str,
  imported: &str,
) -> Option<String> {
  let _ = togi_types::bare_pkg_fn_type(db, package, specifier, imported)?;
  let (pkg, _sub) = togi_types::split_bare(specifier)?;
  let root = package.root(db).to_owned();
  Some(tag_origin_file(&root, &pkg, imported).map_or_else(
    || format!("package tag from '{pkg}': {imported}"),
    |origin| format!("package tag from '{pkg}' ({origin}): {imported}"),
  ))
}

/// The `@togi`-tagged callees of one file: imported bare-package
/// bindings whose fn type really came from `@togi` tags
/// (`bare_pkg_fn_type`, ADR-0028), keyed by the callee name as
/// written at a call site. Namespace imports are expanded over
/// the tag names of the resolved `.d.ts`.
fn package_tags_of(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  tree: &togi_hir::ModuleItemTree,
) -> BTreeMap<String, String> {
  let mut tags: BTreeMap<String, String> = BTreeMap::new();
  for item in &tree.items {
    let togi_hir::Item::Import(import) = item else {
      continue;
    };
    let Some(source) = import.source.as_deref() else {
      continue;
    };
    if togi_types::split_bare(source).is_none() {
      continue;
    }
    for binding in &import.bindings {
      match binding.kind {
        togi_hir::ImportBindingKind::Namespace => {
          let Some((pkg, _)) = togi_types::split_bare(source) else {
            continue;
          };
          let root = package.root(db);
          let Some(pkg_dir) = pkg_dir_of(root, &pkg) else {
            continue;
          };
          let mut files = Vec::new();
          dts_files_under(&pkg_dir, &mut files);
          let mut names: BTreeSet<String> = BTreeSet::new();
          for file in files {
            if let Ok(text) = std::fs::read_to_string(&file) {
              names.extend(togi_fn_tag_names(&text));
            }
          }
          for imported in names {
            if let Some(reason) = package_tag_reason(db, package, source, &imported) {
              tags.insert(format!("{}.{}", binding.local, imported), reason);
            }
          }
        },
        togi_hir::ImportBindingKind::Named => {
          if let Some(reason) = package_tag_reason(db, package, source, &binding.imported) {
            tags.insert(binding.local.clone(), reason);
          }
        },
        togi_hir::ImportBindingKind::Default => {},
      }
    }
  }
  tags
}

fn collect(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
  receipt: &mut VerificationReceipt,
) -> Collected {
  let mut pending: Vec<PendingFunction> = Vec::new();
  let mut bodies: Vec<togi_hir::BodyWithSourceMap> = Vec::new();
  let mut error_ranges_by_file: Vec<Vec<(u32, u32)>> = Vec::new();
  for (file_index, file) in package.files(db).iter().copied().enumerate() {
    let file_path = file.path(db).to_owned();
    let diagnostics = togi_types::module_diagnostics(db, package, file);
    let mut error_ranges: Vec<(u32, u32)> = Vec::new();
    for diagnostic in &diagnostics {
      let (start, end) = range_of(diagnostic);
      if !diagnostic.is_warning() {
        error_ranges.push((start, end));
      }
      receipt.diagnostics.push(VerificationDiagnostic {
        file: file_path.clone(),
        code: diagnostic.code().to_owned(),
        message: diagnostic.message().to_owned(),
        severity: if diagnostic.is_warning() {
          "warning".to_owned()
        } else {
          "error".to_owned()
        },
        start,
        end,
      });
    }
    error_ranges_by_file.push(error_ranges);
    let tree = togi_hir::module_item_tree(db, file);
    let package_tags = package_tags_of(db, package, &tree);
    for item in &tree.items {
      // Struct invariants (ADR-0029) are runtime-guarded at
      // construction; list each one explicitly so `sumu verify`
      // never silently omits it.
      if let togi_hir::Item::Struct(item) = item {
        for (index, text) in item.invariants.iter().enumerate() {
          let function = format!("{}::invariant_{index}", item.name);
          if !matches_only(only_prefix, &file_path, &function) {
            continue;
          }
          receipt
            .obligations
            .push(crate::receipt::ContractObligation {
              file: file_path.clone(),
              function,
              kind: "invariant".to_owned(),
              name: Some(text.clone()),
              status: "runtime-guarded".to_owned(),
              counterexample: None,
              solver_status: None,
              unsupported_reason: None,
            });
        }
        continue;
      }
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      let function = item.receiver.as_ref().map_or_else(
        || item.name.clone(),
        |receiver| {
          format!(
            "{}::{}",
            receiver.names.last().map_or("", String::as_str),
            item.name
          )
        },
      );
      pending.push(PendingFunction {
        file: file_path.clone(),
        display_name: function,
        plain_name: item.name.clone(),
        file_index,
        package_tags: package_tags.clone(),
      });
      bodies.push(togi_hir::function_body_with_source_map(db, file, item.id));
    }
  }
  Collected {
    pending,
    bodies,
    error_ranges_by_file,
  }
}

fn pure_callees(
  pending: &[PendingFunction],
  bodies: &[togi_hir::BodyWithSourceMap],
) -> BTreeSet<String> {
  let mut pure_callees: BTreeSet<String> = BTreeSet::new();
  for (entry, with) in pending.iter().zip(bodies) {
    let has_effects = with
      .body
      .effects
      .as_ref()
      .is_some_and(|effects| !effects.is_empty());
    if !has_effects {
      pure_callees.insert(entry.plain_name.clone());
      pure_callees.insert(entry.display_name.clone());
    }
  }
  pure_callees.remove("result");
  pure_callees
}

fn lower_all(
  pending: &[PendingFunction],
  bodies: &[togi_hir::BodyWithSourceMap],
  pure_callees: &BTreeSet<String>,
  receipt: &mut VerificationReceipt,
) -> Vec<VFunction> {
  let mut axioms: Vec<AxiomEntry> = Vec::new();
  let mut functions: Vec<VFunction> = Vec::new();
  for (entry, with) in pending.iter().zip(bodies) {
    functions.push(crate::ir::lower_function_with_package_tags(
      &entry.file,
      &entry.display_name,
      &with.body,
      pure_callees,
      &mut axioms,
      &entry.package_tags,
    ));
  }
  axioms.sort();
  receipt.axioms = axioms;
  functions
}

fn check_result_slop(
  entry: &PendingFunction,
  with: &togi_hir::BodyWithSourceMap,
  receipt: &mut VerificationReceipt,
) {
  for (clause_index, clause) in with.body.ensures.iter().enumerate() {
    if !crate::ir::hir_references(&with.body, clause.expr, "result") {
      let (start, end) = with
        .source_map
        .ensures_ranges
        .get(clause_index)
        .map_or((0, 0), |range| {
          (u32::from(range.start()), u32::from(range.end()))
        });
      receipt.spec_slop.push(spec_slop(
        &entry.file,
        "ensures clause does not constrain result",
        start,
        end,
      ));
    }
  }
}

fn check_requires(
  function: &VFunction,
  solver: &dyn Solver,
  file: &str,
  receipt: &mut VerificationReceipt,
) -> bool {
  match smt::emit_requires_satisfiability(function) {
    Some(script) => match solver.check(&script) {
      SolverResult::Sat(_) => true,
      SolverResult::Unsat => {
        receipt
          .spec_slop
          .push(spec_slop(file, "unsatisfiable requires", 0, 0));
        false
      },
      SolverResult::Unknown(_) | SolverResult::Unavailable(_) => false,
    },
    None => false,
  }
}

fn matches_only(only_prefix: Option<&str>, file: &str, function: &str) -> bool {
  only_prefix.is_none_or(|prefix| file.starts_with(prefix) || function.starts_with(prefix))
}

/// Runs the whole-compiler diagnostics for every file of `package`
/// and discharges its contract obligations with `solver`.
///
/// Collects their contract clauses into a receipt. When `only_prefix`
/// is given, only obligations whose file path or function name starts
/// with it are listed (diagnostics are always package-wide).
#[must_use]
pub fn verify_package_with_solver(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
  solver: &dyn Solver,
) -> VerificationReceipt {
  let mut receipt = VerificationReceipt::default();
  let collected = collect(db, package, only_prefix, &mut receipt);
  let pure = pure_callees(&collected.pending, &collected.bodies);
  let functions = lower_all(&collected.pending, &collected.bodies, &pure, &mut receipt);

  for (index, (entry, with)) in collected.pending.iter().zip(&collected.bodies).enumerate() {
    let function = &functions[index];
    check_result_slop(entry, with, &mut receipt);
    let requires_satisfied = check_requires(function, solver, &entry.file, &mut receipt);
    if !matches_only(only_prefix, &entry.file, &entry.display_name) {
      continue;
    }
    Discharge {
      file: &entry.file,
      function_name: &entry.display_name,
      function,
      error_ranges: &collected.error_ranges_by_file[entry.file_index],
      requires_satisfied,
      solver,
    }
    .clauses(&mut receipt, with);
  }

  for obligation in &receipt.obligations {
    if obligation.kind != "ensures" || obligation.status == "proven" {
      continue;
    }
    let Some(function) = functions.iter().find(|function| {
      function.file == obligation.file && function.function == obligation.function
    }) else {
      continue;
    };
    if let Some(goal) = resolve_open_goal(function, obligation) {
      receipt.open_goals.push(goal);
    }
  }

  receipt.functions = functions
    .iter()
    .filter(|function| matches_only(only_prefix, &function.file, &function.function))
    .cloned()
    .collect();
  receipt.runtime_guarded = count_status(&receipt, "runtime-guarded");
  receipt.proven = count_status(&receipt, "proven");
  receipt.counterexamples = count_status(&receipt, "counterexample");
  receipt.errors = count_status(&receipt, "error");
  receipt
}

/// Runs the whole-compiler diagnostics for every file of `package`
/// and discharges its contracts with the default Z3 driver
/// (`TOGI_Z3_BIN` or `z3` on `PATH`).
///
/// Collects their contract clauses into a receipt. When `only_prefix`
/// is given, only obligations whose file path or function name starts
/// with it are listed (diagnostics are always package-wide).
#[must_use]
pub fn verify_package(
  db: &dyn togi_db::Db,
  package: togi_db::Package,
  only_prefix: Option<&str>,
) -> VerificationReceipt {
  verify_package_with_solver(db, package, only_prefix, &Z3Solver::new())
}
