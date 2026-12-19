//! Verification of lowering, types, and generated output.
//!
//! `verify_package` (ADR-0029) runs the normal parse/HIR/type/contract
//! diagnostics for every file of a package and collects each function's
//! `#[requires]` / `#[ensures]` clauses into a structured receipt. A
//! clause that no diagnostic touches is `runtime-guarded` (codegen emits
//! a runtime assertion for it); a clause overlapping an error diagnostic
//! is an `error`.

use togi_db::Diagnostic;

/// Crate name.
pub const NAME: &str = "togi_verify";

/// Returns the crate name.
#[must_use]
pub const fn name() -> &'static str {
  NAME
}

/// Returns the name of the `togi_hir` dependency.
#[must_use]
pub const fn togi_hir_name() -> &'static str {
  togi_hir::name()
}

/// Returns the name of the `togi_types` dependency.
#[must_use]
pub const fn togi_types_name() -> &'static str {
  togi_types::name()
}

/// One `#[requires(...)]` / `#[ensures(...)]` clause of a function.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContractObligation {
  /// Package-relative path of the file declaring the function.
  pub file: String,
  /// The owning function's name (`Type::name` for a method).
  pub function: String,
  /// `"requires"` or `"ensures"`.
  pub kind: String,
  /// The clause label, when written (`#[requires(valid: …)]`).
  pub name: Option<String>,
  /// `"runtime-guarded"` when the clause checked cleanly and codegen
  /// asserts it at runtime, `"error"` when an error diagnostic overlaps
  /// the clause.
  pub status: String,
}

/// One compiler diagnostic found while verifying a package.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct VerificationDiagnostic {
  /// Package-relative path of the file the diagnostic belongs to.
  pub file: String,
  /// The stable diagnostic code (`togi/…`).
  pub code: String,
  /// The diagnostic message.
  pub message: String,
  /// `"error"` or `"warning"`.
  pub severity: String,
  /// Byte range of the problem in `file` (0..0 when there is none).
  pub start: u32,
  /// Byte range of the problem in `file` (0..0 when there is none).
  pub end: u32,
}

/// The verification receipt for one package (ADR-0029).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct VerificationReceipt {
  /// Every contract clause found, after the `only_prefix` filter.
  pub obligations: Vec<ContractObligation>,
  /// Every diagnostic found in the package.
  pub diagnostics: Vec<VerificationDiagnostic>,
  /// How many obligations are `runtime-guarded`.
  pub runtime_guarded: usize,
  /// How many obligations have status `error`.
  pub errors: usize,
}

impl VerificationReceipt {
  /// How many obligations the receipt lists.
  #[must_use]
  pub const fn obligation_count(&self) -> usize {
    self.obligations.len()
  }

  /// How many diagnostics the receipt lists.
  #[must_use]
  pub const fn diagnostic_count(&self) -> usize {
    self.diagnostics.len()
  }
}

fn range_of(diagnostic: &Diagnostic) -> (u32, u32) {
  diagnostic.range().map_or((0, 0), |range| {
    (u32::from(range.start()), u32::from(range.end()))
  })
}

const fn overlaps(start: u32, end: u32, other_start: u32, other_end: u32) -> bool {
  start < other_end && other_start < end
}

/// Runs the whole-compiler diagnostics for every file of `package`.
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
  let mut receipt = VerificationReceipt::default();
  for file in package.files(db).iter().copied() {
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
    let tree = togi_hir::module_item_tree(db, file);
    for item in &tree.items {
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
      // `function_body` is the position-free projection; the source-map
      // query additionally carries each clause's CST range, which the
      // error-overlap test needs.
      let with = togi_hir::function_body_with_source_map(db, file, item.id);
      for (kind, clauses, ranges) in [
        (
          "requires",
          &with.body.requires,
          &with.source_map.requires_ranges,
        ),
        (
          "ensures",
          &with.body.ensures,
          &with.source_map.ensures_ranges,
        ),
      ] {
        for (index, clause) in clauses.iter().enumerate() {
          if let Some(prefix) = only_prefix
            && !file_path.starts_with(prefix)
            && !function.starts_with(prefix)
          {
            continue;
          }
          let (start, end) = ranges.get(index).map_or((0, 0), |range| {
            (u32::from(range.start()), u32::from(range.end()))
          });
          let status = if error_ranges
            .iter()
            .any(|&(other_start, other_end)| overlaps(start, end, other_start, other_end))
          {
            "error"
          } else {
            "runtime-guarded"
          };
          receipt.obligations.push(ContractObligation {
            file: file_path.clone(),
            function: function.clone(),
            kind: kind.to_owned(),
            name: clause.name.clone(),
            status: status.to_owned(),
          });
        }
      }
    }
  }
  receipt.runtime_guarded = receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == "runtime-guarded")
    .count();
  receipt.errors = receipt
    .obligations
    .iter()
    .filter(|obligation| obligation.status == "error")
    .count();
  receipt
}

#[cfg(test)]
mod tests {
  use togi_db::{Database, Package, SourceFile};
  use togi_syntax::FileKind;

  use super::{name, verify_package};

  fn run_receipt(source: &str, only: Option<&str>) -> super::VerificationReceipt {
    let db = Database::default();
    let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
    let package = Package::new(&db, String::new(), vec![file]);
    verify_package(&db, package, only)
  }

  #[test]
  fn name_is_stable() {
    assert_eq!(name(), "togi_verify");
  }

  #[test]
  fn clean_contracts_are_runtime_guarded() {
    let source = "#[requires(valid: x > 0)]\n\
                  #[ensures(hit: result > x)]\n\
                  fn bump(x: Int) -> Int = x + 1\n";
    let receipt = run_receipt(source, None);
    assert_eq!(receipt.obligation_count(), 2, "{receipt:?}");
    assert_eq!(receipt.runtime_guarded, 2, "{receipt:?}");
    assert_eq!(receipt.errors, 0, "{receipt:?}");
    assert!(receipt.diagnostics.is_empty(), "{receipt:?}");
    assert_eq!(receipt.obligations[0].kind, "requires");
    assert_eq!(receipt.obligations[0].name.as_deref(), Some("valid"));
    assert_eq!(receipt.obligations[0].function, "bump");
    assert_eq!(receipt.obligations[1].kind, "ensures");
    assert_eq!(receipt.obligations[1].status, "runtime-guarded");
  }

  #[test]
  fn broken_contract_is_an_error_obligation() {
    let source = "#[requires(x)]\nfn f(x: Int) -> Int = x\n";
    let receipt = run_receipt(source, None);
    assert_eq!(receipt.obligation_count(), 1, "{receipt:?}");
    assert_eq!(receipt.obligations[0].status, "error", "{receipt:?}");
    assert_eq!(receipt.errors, 1, "{receipt:?}");
    assert!(!receipt.diagnostics.is_empty(), "{receipt:?}");
  }

  #[test]
  fn only_prefix_filters_obligations_by_function_name() {
    let source = "#[requires(x > 0)]\nfn bump(x: Int) -> Int = x\n\
                  #[requires(x > 0)]\nfn drop(x: Int) -> Int = x\n";
    let receipt = run_receipt(source, Some("bum"));
    assert_eq!(receipt.obligation_count(), 1, "{receipt:?}");
    assert_eq!(receipt.obligations[0].function, "bump", "{receipt:?}");
    let none = run_receipt(source, Some("nomatch"));
    assert_eq!(none.obligation_count(), 0, "{none:?}");
  }
}
