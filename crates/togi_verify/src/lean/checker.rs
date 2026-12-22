//! Local Lean 4 driver: runs the `lean` binary over emitted `.lean`
//! files (or an in-memory obligation script) and classifies the
//! outcome as proven, sorry-bearing, failed, or unavailable.

use std::{
  collections::BTreeSet,
  io::Write as _,
  path::{Path, PathBuf},
  process::{Command, Stdio},
  time::{Duration, Instant},
};

use super::{callee_defs, callee_returns, emit_term, function_env, lean_ident};
use crate::ir::VFunction;

/// The outcome of one local Lean 4 check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeanCheckResult {
  /// `lean` exited 0 with no `sorry` warnings: the script is proven.
  Proven,
  /// `lean` exited 0 but a declaration uses `sorry` (valid Lean 4
  /// syntax/types, proof incomplete); payload is stdout+stderr.
  HasSorry(String),
  /// `lean` exited nonzero or timed out; payload is stdout+stderr.
  Failed(String),
  /// The `lean` binary could not be started; payload is the error.
  Unavailable(String),
}

/// A Lean 4 checker backend: anything that can check one `.lean`
/// file (or source snippet) with a local `lean` invocation.
pub trait LeanChecker {
  /// Checks the `.lean` file at `path`.
  fn check_file(&self, path: &Path) -> LeanCheckResult;

  /// Checks `source` by writing it to a temporary `.lean` file,
  /// running [`LeanChecker::check_file`] on it, and cleaning up.
  fn check_source(&self, source: &str) -> LeanCheckResult {
    let mut temp_file = match tempfile::Builder::new()
      .prefix("togi-lean-check-")
      .suffix(".lean")
      .tempfile()
    {
      Ok(file) => file,
      Err(error) => {
        return LeanCheckResult::Failed(format!("cannot write temp lean file: {error}"));
      },
    };
    let write_result = temp_file.write_all(source.as_bytes());
    let write_result = match write_result {
      Ok(()) => temp_file.flush(),
      Err(error) => Err(error),
    };
    if let Err(error) = write_result {
      return LeanCheckResult::Failed(format!(
        "cannot write temp lean file {}: {error}",
        temp_file.path().display()
      ));
    }
    self.check_file(temp_file.path())
  }
}

/// The `lean` process driver.
///
/// Resolves the binary from `TOGI_LEAN_BIN` (if set and non-empty)
/// else `lean` on `PATH`, drains stdout/stderr on background
/// threads so a large output can never deadlock the child on a
/// full pipe, and kills the child after `timeout`.
#[derive(Debug, Clone)]
pub struct LocalLeanChecker {
  /// The `lean` binary to run.
  pub binary: PathBuf,
  /// How long one invocation may run before it is killed.
  pub timeout: Duration,
}

impl Default for LocalLeanChecker {
  fn default() -> Self {
    Self {
      binary: default_binary(),
      timeout: Duration::from_secs(30),
    }
  }
}

/// The binary `LocalLeanChecker::default()` runs: `TOGI_LEAN_BIN`
/// when set and non-empty, else `lean`.
#[must_use]
pub fn default_binary() -> PathBuf {
  match std::env::var_os("TOGI_LEAN_BIN") {
    Some(value) if !value.is_empty() => PathBuf::from(value),
    _ => PathBuf::from("lean"),
  }
}

impl LocalLeanChecker {
  /// A checker with the default 30s timeout.
  #[must_use]
  pub fn new() -> Self {
    Self::default()
  }

  /// A checker allowing `timeout` per invocation.
  #[must_use]
  pub fn with_timeout(timeout: Duration) -> Self {
    Self {
      binary: default_binary(),
      timeout,
    }
  }
}

/// Drains one pipe on a background thread so output can never fill
/// the pipe buffer (and deadlock the child) while the main thread
/// polls for exit. Mirrors `smt::solver::spawn_reader`.
fn spawn_reader<R>(mut pipe: R) -> std::thread::JoinHandle<Vec<u8>>
where
  R: std::io::Read + Send + 'static,
{
  std::thread::spawn(move || {
    let mut buf = Vec::new();
    let _ = pipe.read_to_end(&mut buf);
    buf
  })
}

fn join_reader(handle: Option<std::thread::JoinHandle<Vec<u8>>>) -> Vec<u8> {
  handle.map_or_else(Vec::new, |handle| handle.join().unwrap_or_default())
}

fn combined(stdout: &[u8], stderr: &[u8]) -> String {
  let mut text = String::from_utf8_lossy(stdout).into_owned();
  let err = String::from_utf8_lossy(stderr);
  if !err.is_empty() {
    if !text.is_empty() && !text.ends_with('\n') {
      text.push('\n');
    }
    text.push_str(&err);
  }
  text
}

impl LeanChecker for LocalLeanChecker {
  fn check_file(&self, path: &Path) -> LeanCheckResult {
    let mut child = match Command::new(&self.binary)
      .arg(path)
      .stdin(Stdio::null())
      .stdout(Stdio::piped())
      .stderr(Stdio::piped())
      .spawn()
    {
      Ok(child) => child,
      Err(error) => {
        return LeanCheckResult::Unavailable(format!(
          "cannot run {}: {error}",
          self.binary.display()
        ));
      },
    };
    let stdout_reader = child.stdout.take().map(spawn_reader);
    let stderr_reader = child.stderr.take().map(spawn_reader);
    let deadline = Instant::now() + self.timeout;
    let status = loop {
      match child.try_wait() {
        Ok(Some(status)) => break status,
        Ok(None) => {
          if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            let text = combined(&join_reader(stdout_reader), &join_reader(stderr_reader));
            let message = if text.trim().is_empty() {
              format!("lean timed out after {:?}", self.timeout)
            } else {
              format!("lean timed out after {:?}:\n{text}", self.timeout)
            };
            return LeanCheckResult::Failed(message);
          }
          std::thread::sleep(Duration::from_millis(10));
        },
        Err(error) => {
          let _ = child.kill();
          let _ = child.wait();
          drop(join_reader(stdout_reader));
          drop(join_reader(stderr_reader));
          return LeanCheckResult::Unavailable(format!(
            "cannot wait on {}: {error}",
            self.binary.display()
          ));
        },
      }
    };
    let _ = child.wait();
    let text = combined(&join_reader(stdout_reader), &join_reader(stderr_reader));
    if !status.success() {
      let message = if text.trim().is_empty() {
        format!("lean exited with {status} on {}", path.display())
      } else {
        text
      };
      return LeanCheckResult::Failed(message);
    }
    if text.contains("declaration uses `sorry`") || text.contains("declaration uses 'sorry'") {
      return LeanCheckResult::HasSorry(text);
    }
    LeanCheckResult::Proven
  }
}

/// The candidate tactic proof for one obligation over `functions`.
///
/// `first | omega | decide | (simp_all <;> omega)`, plus a trailing
/// alternative unfolding the emitted helper defs — `omega` alone
/// treats a sibling call (`_root_.inc x`) as an opaque atom, so a
/// true goal through a helper needs the helper's equation lemma in
/// the simp set. `--emit-lean` reuses this exact tactic for proven
/// obligations, but only after [`try_prove_obligation`] checked it.
#[must_use]
pub fn candidate_proof(functions: &[VFunction]) -> String {
  let mut emitted_defs: BTreeSet<String> = BTreeSet::new();
  for helper in functions {
    if helper.body.is_some() {
      emitted_defs.insert(lean_ident(&helper.function));
    }
  }
  let unfold = if emitted_defs.is_empty() {
    String::new()
  } else {
    let names: Vec<String> = emitted_defs
      .iter()
      .map(|name| format!("_root_.{name}"))
      .collect();
    format!(" | (simp_all [{}] <;> omega)", names.join(", "))
  };
  format!("first | omega | decide | (simp_all <;> omega){unfold}")
}

/// Tries to prove one `ensures` obligation with Lean 4.
///
/// Emits every pure helper `def` of `functions` (in order,
/// including `function` itself so self/helper calls resolve;
/// calls are `_root_.`-qualified per `super::callee_defs`, so a
/// callee absent from `functions` fails closed instead of
/// resolving to a Lean prelude namesake),
/// then `theorem <goal> <params> <requires-hypotheses> : <target>
/// := by first | omega | decide | (simp_all <;> omega)`, and runs
/// it through `checker`. The trailing `omega` matters: bare
/// `simp_all` closes some goals only up to an arithmetic tautology
/// (e.g. `0 < n ∨ n ≤ 0` for a Bool-valued
/// `result == true || result == false` clause), which `omega`
/// discharges; `<;>` (not `;`) so a goal `simp_all` closes outright
/// using a hypothesis does not leave `omega` with no goals.
/// `set_option linter.unusedVariables false` keeps unused
/// hypotheses/params from emitting noisy warnings.
#[allow(
  clippy::format_push_string,
  reason = "one formatted append per line reads clearer"
)]
pub fn try_prove_obligation(
  checker: &dyn LeanChecker,
  functions: &[VFunction],
  function: &VFunction,
  goal: &str,
  clause_expr: &crate::ir::VExpr,
) -> LeanCheckResult {
  let mut script = String::from("set_option linter.unusedVariables false\n\n");
  let callees = callee_returns(functions);
  let defs = callee_defs(functions);
  let mut emitted_defs: BTreeSet<String> = BTreeSet::new();
  for helper in functions {
    let Some(body) = &helper.body else { continue };
    // One `def` per emitted name: a duplicate root `def` would
    // fail the whole script, and the first definition is the one
    // `_root_.` call resolution (see `callee_defs`) selects.
    if !emitted_defs.insert(lean_ident(&helper.function)) {
      continue;
    }
    let params: Vec<String> = helper
      .params
      .iter()
      .map(|(name, ty)| format!("({} : {})", lean_ident(name), ty.lean_name()))
      .collect();
    let ret = helper.return_type.lean_name();
    let name = lean_ident(&helper.function);
    let env = function_env(helper);
    let body_term = emit_term(body, &env, &callees, &defs);
    if params.is_empty() {
      script.push_str(&format!("def {name} : {ret} := {body_term}\n\n"));
    } else {
      script.push_str(&format!(
        "def {name} {} : {ret} := {body_term}\n\n",
        params.join(" ")
      ));
    }
  }
  let proof = candidate_proof(functions);
  let (skeleton, _, _) =
    super::theorem_for_with_proof(function, &callees, &defs, goal, clause_expr, &proof);
  script.push_str(&skeleton);
  script.push('\n');
  checker.check_source(&script)
}
