use std::{
  collections::{BTreeMap, BTreeSet},
  fmt::Write as _,
  fs,
  io::{Read as _, Write as _},
  path::{Component, Path, PathBuf},
  process::{Command as ProcessCommand, ExitCode, Stdio},
  time::{Duration, Instant},
};

use togi_cli::{
  json::{DiagSink, json_string, report_build_gate},
  workspace::{
    DiskFile,
    absolute_normalized,
    load_package_dir,
    normalize_path,
    rebase_to_common_ancestor,
    single_package,
    sorted_package,
    write_output,
  },
};

use crate::{
  proptest::{
    FUZZ_CASES,
    PROPERTY_CASES,
    collect_contract_tests,
    collect_property_tests,
    render_contract_tests,
    render_prop_tests,
  },
  run::{EmitRequest, emit_package_and_link, prepare_temp},
};

/// Options for `sumu test` beyond the target and name filter.
#[derive(Clone, Copy, Default)]
#[allow(
  clippy::struct_excessive_bools,
  reason = "four independent CLI flags; grouping them would churn every constructor for no gain"
)]
pub struct TestOptions {
  /// Rewrite inline snapshot literals and `file:` snapshots to the
  /// actual rendered values.
  pub update: bool,
  /// Generate `--fuzz` case counts for property tests.
  pub fuzz: bool,
  /// Run mutation testing over exported functions (`--mutate`).
  pub mutate: bool,
  /// External `--seed` for generated cases; `None` keeps the default
  /// deterministic derivation byte-identical.
  pub seed: Option<u64>,
  /// Emit the machine-readable JSON report instead of human lines
  /// (`--json`): stdout is a single
  /// `{tests:[{name,status,counterexample?,seed?,message?,output?}],passed,failed}`
  /// object (statuses `passed`/`failed`/`skipped`; seeds stay decimal
  /// strings so full u64 precision survives). Per-test `console.*`
  /// output — including the stdout-writing `dir`/`dirxml`/`table`/
  /// `count`/`timeLog`/`timeEnd` (plus `trace`/`assert`/`group`) —
  /// is captured into that test's `output` field (lines joined by
  /// `\n`, present only when non-empty) instead of polluting
  /// stdout; output produced outside any test (module loading)
  /// goes to stderr, so stdout stays exactly one JSON object.
  /// Direct `process.stdout.write` is the documented residual: it
  /// is not captured and still pollutes stdout.
  pub json: bool,
}

pub fn test_command(path: &Path, filter: Option<&str>, options: TestOptions) -> ExitCode {
  if path.is_dir() {
    let loaded = match load_package_dir(path, "test") {
      Ok(loaded) => loaded,
      Err(code) => return code,
    };
    let src_abs = absolute_normalized(&path.join("src"));
    let abs_paths: Vec<PathBuf> = loaded
      .files
      .iter()
      .map(|file| normalize_path(&src_abs.join(&file.rel)))
      .collect();
    let (files, file_ids, common_root) =
      rebase_to_common_ancestor(&loaded.db, &loaded.files, &loaded.file_ids, &abs_paths);
    run_tests(&loaded.db, &files, &file_ids, &common_root, filter, options)
  } else {
    let (loaded, entry) = match single_package(path) {
      Ok(found) => found,
      Err(code) => return code,
    };
    let abs_paths: Vec<PathBuf> = loaded
      .files
      .iter()
      .map(|file| normalize_path(&entry.dir.join(&file.rel)))
      .collect();
    let (disk_files, file_ids, common_root) =
      rebase_to_common_ancestor(&loaded.db, &loaded.files, &loaded.file_ids, &abs_paths);
    let (sorted_files, sorted_ids) = sorted_package(&disk_files, &file_ids);
    run_tests(
      &loaded.db,
      &sorted_files,
      &sorted_ids,
      &common_root,
      filter,
      options,
    )
  }
}

pub fn report_unhandled_test_effects(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> bool {
  let mut reported = false;
  for (disk, file_id) in files.iter().zip(file_ids) {
    let tree = togi_hir::module_item_tree(db, *file_id);
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      if !item.is_test {
        continue;
      }
      if filter.is_some_and(|pattern| !item.name.contains(pattern)) {
        continue;
      }
      let row = togi_types::fn_effect_row(db, package, *file_id, item.id);
      // The `std` prelude effects (ADR-0016/0030) are supplied by the
      // runner's seeded handlers (see `render_runner`); the natives
      // need none. Only a declared custom effect stays unhandled.
      let custom: Vec<String> = row
        .sorted_effects()
        .iter()
        .filter(|app| !app.is_native() && app.decl.module != "core")
        .map(togi_types::EffectApp::display)
        .collect();
      if !custom.is_empty() {
        eprintln!(
          "error: {}: test `{}` performs unhandled effect(s) {} \
           ('sumu test' supplies no handlers; handle the effect inside the test)",
          disk.rel,
          item.name,
          custom.join(", ")
        );
        reported = true;
      }
    }
  }
  reported
}

/// The seeded `std` handlers the generated runner passes to every
/// test function (ADR-0016/0030/0032): `Random` reproducible from a
/// seed derived exactly like the property seeds (FNV-1a over
/// `<test name>#<case index>`, mixed with `--seed` when given —
/// except a `--seed` replaying a printed default case seed (the
/// `Rotate` case in `proptest`): there the default derivation for
/// the replayed case is used unchanged, so handler draws reproduce
/// the original run exactly),
/// `Net` refusing by default, `Clock`/`Task` on a virtual clock the
/// seeded scheduler advances in `sleep`, and `Console` captured.
/// The handlers are synchronous: `Task` runs its closures one at a
/// time in input order, so `allMap` preserves that order. A closure
/// returning a thenable (an async closure the sync signatures admit)
/// fails the test loudly instead of leaking a `Promise` where a value
/// was typed; `spawn` instead captures a synchronous throw like the
/// production `spawnTask`, so an unjoined spawn failure does not by
/// itself fail the test. Test functions whose rows need no evidence
/// ignore the extra argument.
const STD_HANDLERS_JS: &str = r"function sumuMakeStdHandlers(seedText, ignoreSeedOption) {
  const encoder = new TextEncoder();
  let hash = 0xcbf29ce484222325n;
  for (const byte of encoder.encode(seedText)) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  if (!ignoreSeedOption && sumuSeedOption !== null) {
    // Hash the full decimal seed string, never a truncated numeric
    // form, so distinct u64 seeds (0 vs 2^32) do not alias in the low
    // 32 bits. The no-seed path above is untouched, keeping default
    // Random sequences byte-identical.
    for (const byte of encoder.encode(String(sumuSeedOption))) {
      hash ^= BigInt(byte);
      hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
    }
  }
  let state = Number(hash & 0xffffffffn) >>> 0;
  if (state === 0) { state = 0x9e3779b9; }
  const nextRandom = () => {
    state = (state + 0x6d2b79f5) | 0;
    let t = state;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
  let virtualNow = 0;
  const consoleEntries = [];
  const isThenable = value => value !== null
    && (typeof value === 'object' || typeof value === 'function')
    && typeof value.then === 'function';
  const unsupportedTaskError = () => {
    const error = new Error('Task: async closures are not supported by the sumu test runner (a Task closure returned a thenable); handle the async work inside the test or use the production handlers');
    error.sumuUnsupportedTask = true;
    return error;
  };
  const runSyncTask = task => {
    const result = task();
    if (isThenable(result)) {
      result.then(() => {}, () => {});
      throw unsupportedTaskError();
    }
    return result;
  };
  return {
    Clock: { now: () => virtualNow },
    Console: {
      log: message => { consoleEntries.push(message); },
      error: message => { consoleEntries.push(message); },
      warn: message => { consoleEntries.push(message); },
    },
    Random: {
      randomInt: (min, max) => {
        const lo = Math.ceil(min);
        const hi = Math.floor(max);
        if (!Number.isFinite(lo) || !Number.isFinite(hi) || hi < lo) {
          throw new RangeError('randomInt: empty range ' + min + '..' + max);
        }
        return lo + Math.floor(nextRandom() * (hi - lo + 1));
      },
    },
    Net: {
      fetch: url => {
        throw new Error('Net effect refused: sumu test supplies no network handler (fetch not available): ' + url);
      },
    },
    Task: {
      sleep: ms => {
        if (!Number.isFinite(ms) || ms < 0) {
          throw new RangeError('sleep: ms must be finite and >= 0, got ' + ms);
        }
        virtualNow += ms;
      },
      spawn: task => {
        try {
          runSyncTask(task);
        } catch (error) {
          if (error && error.sumuUnsupportedTask) { throw error; }
          // Captured like the production `spawnTask`: the failure is
          // held on the (here unjoined, sync-signature) handle, so an
          // unjoined spawn failure must not fail the test by itself.
        }
      },
      all: tasks => tasks.map(task => runSyncTask(task)),
      race: tasks => {
        if (tasks.length === 0) { throw new RangeError('race: at least one task is required'); }
        let firstError;
        let hasError = false;
        for (const task of tasks) {
          try { return runSyncTask(task); } catch (error) {
            if (error && error.sumuUnsupportedTask) { throw error; }
            if (!hasError) { hasError = true; firstError = error; }
          }
        }
        throw firstError;
      },
      allMap: (items, f) => items.map(item => runSyncTask(() => f(item))),
    },
  };
}
function sumuPropSeed(testName, caseIndex) {
  const encoder = new TextEncoder();
  let hash = 0xcbf29ce484222325n;
  for (const byte of encoder.encode(testName + '#' + caseIndex)) {
    hash ^= BigInt(byte);
    hash = (hash * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return hash;
}
function sumuRotateStart(testName, caseCount) {
  if (sumuSeedOption === null) { return -1; }
  const target = Number(sumuSeedOption);
  for (let index = 0; index < caseCount; index += 1) {
    if (Number(sumuPropSeed(testName, index)) === target) { return index; }
  }
  return -1;
}
function sumuCaseHandlers(testName, caseIndex, caseCount) {
  const rotateStart = sumuRotateStart(testName, caseCount);
  if (rotateStart < 0) {
    return sumuMakeStdHandlers(testName + '#' + caseIndex, false);
  }
  const effective = caseCount > 0 ? (rotateStart + caseIndex) % caseCount : rotateStart;
  return sumuMakeStdHandlers(testName + '#' + effective, true);
}
";

/// The greedy counterexample shrinker embedded in the runner: for a
/// failing case it substitutes each parameter with smaller entries
/// from that parameter's Rust-rendered shrink pool (smallest first),
/// re-invoking the test with freshly seeded handlers each trial, and
/// keeps a substitution only while the failure reproduces (a `false`
/// return for bool property tests, a throw otherwise; for
/// contract-derived tests a case skipped by the tested function's
/// own `requires`/parameter refinement never counts as failing —
/// matched exactly against that function's name, so a callee's
/// violated precondition is a real failure, not a skip). Passes
/// repeat until no substitution is accepted, bounded by a fixed
/// trial budget, so shrinking is
/// deterministic. Seed semantics: the printed seed stays the
/// ORIGINAL failing case's seed (replaying it reruns that case and
/// re-shrinks deterministically to the same line), while the printed
/// counterexample is the shrunk one. After the pool passes, a bare
/// `Int` parameter (detected from its pool: every entry a bare
/// integer, which is exactly the `Int` pool's shape — `Number` pools
/// carry fractions and nested/`Option` pools are not bare numbers)
/// gets a numeric phase: probe a few bounds for a non-failing value
/// (`0`, the half, the toward-zero neighbour, the away neighbour,
/// `1`, `-1`), then binary-search between that passing bound and the
/// failing value to an adjacent pass/fail pair. The search assumes
/// nothing about monotonicity — on a non-monotone predicate it still
/// ends at *some* adjacent failing boundary — and the adopted value
/// is re-verified failing before it is reported, so a passing value
/// is never printed as a counterexample. Evaluations are bounded
/// twice over: the shared trial budget, plus a per-parameter cap of
/// 32 (probes + search + the final re-verification), so adversarial
/// predicates cannot make shrinking run away. All other parameter
/// shapes keep the pool-only behaviour unchanged.
const SHRINK_JS: &str = r"
function sumuValueKey(value) {
  return value === undefined ? 'undefined' : JSON.stringify(value);
}
function sumuIsPreconditionSkip(message, fnName) {
  const requiresPrefix = 'contract violation: requires in ';
  if (message.startsWith(requiresPrefix)) {
    const rest = message.slice(requiresPrefix.length);
    return rest === fnName || rest.startsWith(fnName + ' (');
  }
  const refinementPrefix = 'refinement violation: parameter ';
  if (message.startsWith(refinementPrefix)) {
    return fnName !== null && message.endsWith(' in ' + fnName);
  }
  return false;
}
async function sumuTrialOutcome(fn, args, makeHandlers, kind, fnName) {
  try {
    const result = await fn(...args, makeHandlers());
    return { failed: kind === 'bool' && result === false, message: null };
  } catch (error) {
    const message = error && error.message ? error.message : String(error);
    if (kind === 'contract' && sumuIsPreconditionSkip(message, fnName)) {
      return { failed: false, message: message };
    }
    return { failed: true, message: message };
  }
}
async function sumuShrinkCounterexample(fn, args, argDisplays, shrink, shrinkDisplays, makeHandlers, kind, originalMessage, fnName) {
  const pools = shrink || [];
  const displayPools = shrinkDisplays || [];
  let current = args.slice();
  let displays = (argDisplays || args.map(() => '')).slice();
  let message = originalMessage;
  let indexes = current.map((value, param) => {
    const pool = pools[param] || [];
    const key = sumuValueKey(value);
    const at = pool.findIndex(candidate => sumuValueKey(candidate) === key);
    return at < 0 ? pool.length : at;
  });
  let budget = 200;
  let improved = true;
  while (improved && budget > 0) {
    improved = false;
    for (let param = 0; param < current.length && budget > 0; param += 1) {
      const pool = pools[param] || [];
      const poolDisplays = displayPools[param] || [];
      for (let candidate = 0; candidate < indexes[param] && budget > 0; candidate += 1) {
        budget -= 1;
        const trial = current.slice();
        trial[param] = pool[candidate];
        const outcome = await sumuTrialOutcome(fn, trial, makeHandlers, kind, fnName);
        if (outcome.failed) {
          current = trial;
          if (poolDisplays[candidate] !== undefined) { displays[param] = poolDisplays[candidate]; }
          indexes[param] = candidate;
          message = outcome.message;
          improved = true;
          break;
        }
      }
    }
  }
  for (let param = 0; param < current.length && budget > 0; param += 1) {
    const pool = pools[param] || [];
    const poolDisplays = displayPools[param] || [];
    const startValue = current[param];
    const isBareIntPool = pool.length > 0 && pool.every(value => typeof value === 'number' && Number.isInteger(value));
    if (!isBareIntPool || typeof startValue !== 'number' || !Number.isSafeInteger(startValue)) {
      continue;
    }
    // Display template for a wrapped bare Int (a newtype): borrow the
    // `Wrapper(<value>)` spelling from a pool entry, else plain digits.
    let displayPrefix = '';
    let displaySuffix = '';
    for (let i = 0; i < pool.length; i += 1) {
      const display = poolDisplays[i];
      if (typeof display !== 'string') { continue; }
      const needle = '(' + String(pool[i]) + ')';
      const at = display.indexOf(needle);
      if (at >= 0) {
        displayPrefix = display.slice(0, at + 1);
        displaySuffix = display.slice(at + needle.length - 1);
        break;
      }
    }
    let failing = startValue;
    let passing = null;
    let numericBudget = 32;
    const sign = failing < 0 ? -1 : 1;
    const probes = [];
    const addProbe = value => {
      if (Number.isSafeInteger(value) && value !== startValue && !probes.includes(value)) {
        probes.push(value);
      }
    };
    addProbe(0);
    addProbe(Math.trunc(startValue / 2));
    addProbe(startValue - sign);
    addProbe(startValue + sign);
    addProbe(1);
    addProbe(-1);
    for (const probe of probes) {
      if (probe === failing || budget <= 0 || numericBudget <= 1) { continue; }
      budget -= 1;
      numericBudget -= 1;
      const trial = current.slice();
      trial[param] = probe;
      const outcome = await sumuTrialOutcome(fn, trial, makeHandlers, kind, fnName);
      if (outcome.failed) {
        if (Math.abs(probe) < Math.abs(failing)) { failing = probe; }
      } else {
        passing = probe;
        break;
      }
    }
    while (passing !== null && Math.abs(failing - passing) > 1 && budget > 0 && numericBudget > 1) {
      const mid = passing + Math.trunc((failing - passing) / 2);
      if (mid === passing || mid === failing) { break; }
      budget -= 1;
      numericBudget -= 1;
      const trial = current.slice();
      trial[param] = mid;
      const outcome = await sumuTrialOutcome(fn, trial, makeHandlers, kind, fnName);
      if (outcome.failed) {
        failing = mid;
      } else {
        passing = mid;
      }
    }
    if (failing === startValue || budget <= 0 || numericBudget <= 0) { continue; }
    budget -= 1;
    numericBudget -= 1;
    const trial = current.slice();
    trial[param] = failing;
    const outcome = await sumuTrialOutcome(fn, trial, makeHandlers, kind, fnName);
    if (!outcome.failed) { continue; }
    current[param] = failing;
    displays[param] = displayPrefix + String(failing) + displaySuffix;
    message = outcome.message;
  }
  return { displays: displays, message: message };
}
";

#[allow(
  clippy::too_many_lines,
  reason = "the runner is one generated JS program; splitting it would scatter the template"
)]
pub fn render_runner(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
  options: TestOptions,
  snapshot_sites: &[SnapshotSite],
) -> String {
  render_runner_with_doctest_skips(
    db,
    package,
    files,
    file_ids,
    filter,
    options,
    snapshot_sites,
    &[],
  )
}

/// The modules the generated runner must import: modules holding a
/// (filter-matching) `#[test]` or a testable contract, plus every
/// module transitively imported or re-exported by one of those.
/// Any other module is left unimported, so its top-level effects
/// never run during `sumu test`; a kept module's own static imports
/// still execute whatever they pull in. Indices are positions in
/// `files`/`file_ids`, which the runner's module list (and the
/// contract metadata's module indices) also use, so skipped modules
/// become `null` placeholders rather than being dropped.
fn executable_module_indices(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> BTreeSet<usize> {
  let by_rel: BTreeMap<String, usize> = files
    .iter()
    .enumerate()
    .map(|(index, file)| (normalize_module_rel(&file.rel), index))
    .collect();
  let mut kept = BTreeSet::new();
  let mut edges: Vec<Vec<usize>> = Vec::new();
  for (index, file_id) in file_ids.iter().enumerate() {
    let tree = togi_hir::module_item_tree(db, *file_id);
    let mut targets = Vec::new();
    for item in &tree.items {
      match item {
        togi_hir::Item::Function(item) => {
          let matches = filter.is_none_or(|pattern| item.name.contains(pattern));
          if matches && (item.is_test || has_testable_contract(db, package, *file_id, &tree, item))
          {
            kept.insert(index);
          }
        },
        togi_hir::Item::Import(item) =>
          if let Some(specifier) = &item.source {
            targets.push(specifier.clone());
          },
        togi_hir::Item::ExportNamed(item) =>
          if let Some(specifier) = &item.source {
            targets.push(specifier.clone());
          },
        togi_hir::Item::ExportAll(item) =>
          if let Some(specifier) = &item.source {
            targets.push(specifier.clone());
          },
        _ => {},
      }
    }
    let from_rel = files.get(index).map_or("", |file| file.rel.as_str());
    edges.push(
      targets
        .iter()
        .filter_map(|specifier| resolve_module_index(&by_rel, from_rel, specifier))
        .collect(),
    );
  }
  let mut stack: Vec<usize> = kept.iter().copied().collect();
  while let Some(index) = stack.pop() {
    if let Some(targets) = edges.get(index) {
      for &target in targets {
        if kept.insert(target) {
          stack.push(target);
        }
      }
    }
  }
  kept
}

/// Whether `item` is a function `collect_contract_tests` derives
/// cases for: a plain exported, non-test function with a
/// `requires`/`ensures` clause and an empty (pure) effect row. This
/// mirrors that collector's admission test at the runner seam; a
/// candidate whose parameter types generate no cases is still kept
/// (its skip entry is reported by the runner), never dropped.
fn has_testable_contract(
  db: &togi_db::Database,
  package: togi_db::Package,
  file_id: togi_db::SourceFile,
  tree: &togi_hir::ModuleItemTree,
  item: &togi_hir::FnItem,
) -> bool {
  if item.is_test
    || item.is_method()
    || !item.generic_params.is_empty()
    || !item.is_exported_value(tree)
  {
    return false;
  }
  let body = togi_hir::function_body_with_source_map(db, file_id, item.id).body;
  !(body.requires.is_empty() && body.ensures.is_empty())
    && togi_types::fn_effect_row(db, package, file_id, item.id).is_empty()
}

fn normalize_module_rel(rel: &str) -> String {
  rel
    .replace('\\', "/")
    .split('/')
    .filter(|segment| !matches!(*segment, "" | "."))
    .collect::<Vec<_>>()
    .join("/")
}

/// The index of the package file a relative `specifier` written in
/// `from_rel` names, trying the written path and the usual source
/// extensions / index files.
fn resolve_module_index(
  by_rel: &BTreeMap<String, usize>,
  from_rel: &str,
  specifier: &str,
) -> Option<usize> {
  if !specifier.starts_with("./") && !specifier.starts_with("../") {
    return None;
  }
  let from = normalize_module_rel(from_rel);
  let mut parts: Vec<&str> = from
    .rsplit_once('/')
    .map_or_else(Vec::new, |(dir, _)| dir.split('/').collect());
  for segment in specifier.split('/') {
    match segment {
      "" | "." => {},
      ".." => {
        parts.pop()?;
      },
      other => parts.push(other),
    }
  }
  let joined = parts.join("/");
  let mut candidates = vec![
    joined.clone(),
    format!("{joined}.tg"),
    format!("{joined}.tgx"),
    format!("{joined}/index.tg"),
    format!("{joined}/index.tgx"),
  ];
  if let Some(stem) = joined.strip_suffix(".js") {
    candidates.push(format!("{stem}.tg"));
    candidates.push(format!("{stem}.tgx"));
  }
  candidates
    .iter()
    .find_map(|candidate| by_rel.get(candidate).copied())
}

/// As [`render_runner`], additionally reporting each skipped
/// doctest spelling (S13) from inside the runner, exactly like
/// the existing contract/property skips: a `skip <name>: <reason>`
/// line in text mode, a `skipped` entry in `--json` mode, and no
/// change to the passed/failed counts.
#[allow(
  clippy::too_many_arguments,
  clippy::too_many_lines,
  reason = "the runner needs the package, the filter/mode options and both site lists; the runner is one generated JS program"
)]
fn render_runner_with_doctest_skips(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
  options: TestOptions,
  snapshot_sites: &[SnapshotSite],
  skipped_doctests: &[SkippedDoctest],
) -> String {
  let executable = executable_module_indices(db, package, files, file_ids, filter);
  let mut imports = String::new();
  for (index, disk) in files.iter().enumerate() {
    // Skipped modules keep their slot as `null` so contract module
    // indices stay aligned, but are never imported.
    let entry = if executable.contains(&index) {
      let js_rel = Path::new(&disk.rel).with_extension("js");
      json_string(&format!(
        "./{}",
        js_rel.to_string_lossy().replace('\\', "/")
      ))
    } else {
      "null".to_owned()
    };
    let _ = writeln!(imports, "  {entry},");
  }
  let filter_js = filter.map_or_else(|| "null".to_owned(), json_string);
  let case_count = if options.fuzz {
    FUZZ_CASES
  } else {
    PROPERTY_CASES
  };
  let prop_js = render_prop_tests(&collect_property_tests(
    db,
    package,
    file_ids,
    filter,
    case_count,
    options.seed,
  ));
  let contract_js = render_contract_tests(&collect_contract_tests(
    db,
    package,
    file_ids,
    filter,
    options.seed,
  ));
  let fuzz_js = if options.fuzz { "true" } else { "false" };
  let snapshot_update_js = if options.update { "true" } else { "false" };
  let snapshot_expected_js = if options.update {
    // A flat watch list, not per-test: a `file:` site in a helper
    // fails under the calling test's name, so keying by the owning
    // function would miss it. `site.expected` is the decoded literal
    // (inline) or the existing snap contents — falling back to the
    // per-site sentinel when missing (file:) — computed at
    // collection, so already-matching file: snapshots pass during
    // `--update` and later sites in the same test stay reachable.
    let mut values: Vec<String> = Vec::new();
    for site in snapshot_sites {
      if !values.contains(&site.expected) {
        values.push(site.expected.clone());
      }
    }
    serde_json::to_string(&values).unwrap_or_else(|_| "[]".to_owned())
  } else {
    "[]".to_owned()
  };
  let seed_js = options
    .seed
    .map_or_else(|| "null".to_owned(), |seed| json_string(&seed.to_string()));
  let json_js = if options.json { "true" } else { "false" };
  let doctest_skips_js = {
    let entries: Vec<String> = skipped_doctests
      .iter()
      .map(|skipped| {
        format!(
          "{{\"name\":{},\"message\":{}}}",
          json_string(&skipped.test_name),
          json_string(&skipped.reason)
        )
      })
      .collect();
    format!("[{}]", entries.join(","))
  };
  let std_js = format!("const sumuSeedOption = {seed_js};\n{STD_HANDLERS_JS}{SHRINK_JS}");
  let runner = format!(
    "import {{ writeSync as sumuWriteSync }} from 'node:fs';\n{prop_js}{contract_js}{std_js}const filter = {filter_js};\n\
     const fuzz = {fuzz_js};\n\
     const snapshotUpdate = {snapshot_update_js};\n\
     const snapshotExpected = {snapshot_expected_js};\n\
     const jsonMode = {json_js};\n\
     const doctestSkips = {doctest_skips_js};\n\
     const testResults = [];\n\
     let sumuCurrentTest = 'loading test modules';\n\
     let sumuRunCompleted = false;\n\
     process.on('exit', () => {{\n\
       if (!sumuRunCompleted) {{\n\
         try {{ sumuWriteSync(2, 'sumu: test runner exited prematurely during ' + sumuCurrentTest + ' (no completion summary)\\n'); }} catch (ignored) {{}}\n\
       }}\n\
     }});\n\
     const sumuRealLog = console.log.bind(console);\n\
     let sumuCapturedOutput = null;\n\
     function sumuFormatConsoleArg(arg) {{\n\
       if (typeof arg === 'string') {{ return arg; }}\n\
       try {{ const text = JSON.stringify(arg); if (text !== undefined) {{ return text; }} }} catch (ignored) {{}}\n\
       return String(arg);\n\
     }}\n\
     function sumuCaptureConsole(...args) {{\n\
       const line = args.map(sumuFormatConsoleArg).join(' ');\n\
       if (sumuCapturedOutput !== null) {{ sumuCapturedOutput.push(line); }} else {{ process.stderr.write(line + '\\n'); }}\n\
     }}\n\
     if (jsonMode) {{\n\
       console.log = sumuCaptureConsole;\n\
       console.info = sumuCaptureConsole;\n\
       console.warn = sumuCaptureConsole;\n\
       console.error = sumuCaptureConsole;\n\
       console.debug = sumuCaptureConsole;\n\
       console.dir = sumuCaptureConsole;\n\
       console.dirxml = sumuCaptureConsole;\n\
       console.table = sumuCaptureConsole;\n\
       console.count = sumuCaptureConsole;\n\
       console.countReset = sumuCaptureConsole;\n\
       console.timeLog = sumuCaptureConsole;\n\
       console.timeEnd = sumuCaptureConsole;\n\
       console.trace = sumuCaptureConsole;\n\
       console.assert = (...args) => {{ if (!args[0]) {{ sumuCaptureConsole(...(args.length > 1 ? args.slice(1) : ['Assertion failed'])); }} }};\n\
       console.group = (...args) => {{ if (args.length > 0) {{ sumuCaptureConsole(...args); }} }};\n\
       console.groupCollapsed = console.group;\n\
       console.clear = () => {{}};\n\
     }}\n\
     function sumuBeginCapture() {{ if (jsonMode) {{ sumuCapturedOutput = []; }} }}\n\
     function sumuPushResult(entry) {{\n\
       if (jsonMode && sumuCapturedOutput !== null && sumuCapturedOutput.length > 0) {{ entry.output = sumuCapturedOutput.join('\\n'); }}\n\
       sumuCapturedOutput = null;\n\
       testResults.push(entry);\n\
     }}\n\
     function emitSnapshotActual(name, message) {{\n\
       if (!snapshotUpdate || jsonMode || typeof message !== 'string') {{ return; }}\n\
       const expecteds = snapshotExpected;\n\
       let best = null;\n\
       for (const expected of expecteds) {{\n\
         const prefix = 'inspect failed: expected ' + expected + ', got ';\n\
         if (message.startsWith(prefix) && (best === null || prefix.length > best.prefix.length)) {{\n\
           best = {{ expected: expected, prefix: prefix }};\n\
         }}\n\
       }}\n\
       if (best !== null) {{\n\
         console.log('__sumu_snapshot_actual__ ' + JSON.stringify({{ name: name, expected: best.expected, actual: message.slice(best.prefix.length) }}));\n\
       }}\n\
     }}\n\
     const modulePaths = [\n{imports}];\n\
     const modules = [];\n\
     for (const modulePath of modulePaths) {{\n\
       if (modulePath === null) {{ modules.push(null); continue; }}\n\
       sumuCurrentTest = 'loading module ' + modulePath;\n\
       modules.push(await import(modulePath));\n\
     }}\n\
     sumuCurrentTest = '(no test running)';\n\
     let passed = 0;\n\
     let failed = 0;\n\
     for (const mod of modules) {{\n\
       if (mod === null) {{ continue; }}\n\
       for (const [name, fn] of Object.entries(mod)) {{\n\
         if (!name.startsWith('$test_') || typeof fn !== 'function') {{\n\
           continue;\n\
         }}\n\
         const testName = name.slice('$test_'.length);\n\
         if (filter !== null && !testName.includes(filter)) {{\n\
           continue;\n\
         }}\n\
         const meta = Object.prototype.hasOwnProperty.call(propTests, testName) ? propTests[testName] : null;\n\
         if (meta !== null) {{\n\
           sumuCurrentTest = 'test ' + testName;\n\
           if (meta.skip !== null && meta.skip !== undefined) {{ if (jsonMode) {{ sumuPushResult({{ name: testName, status: 'skipped', message: meta.skip }}); }} else {{ console.log(`skip ${{testName}}: ${{meta.skip}}`); }} continue; }}\n\
           sumuBeginCapture();\n\
           let caseFailed = false;\n\
           for (let i = 0; i < meta.cases.length; i += 1) {{\n\
             try {{\n\
               const result = await fn(...meta.cases[i], sumuCaseHandlers(testName, i, meta.cases.length));\n\
                if (meta.bool && result === false) {{\n\
                  failed += 1;\n\
                  caseFailed = true;\n\
                  const shrunk = await sumuShrinkCounterexample(fn, meta.cases[i], meta.argDisplays[i], meta.shrink, meta.shrinkDisplays, () => sumuCaseHandlers(testName, i, meta.cases.length), 'bool', null, null);\n\
                  const display = shrunk.displays.join(', ');\n\
                  if (jsonMode) {{\n\
                    const entry = {{ name: testName, status: 'failed', counterexample: display, seed: meta.seeds[i] }};\n\
                    if (shrunk.message !== null) {{ entry.message = shrunk.message; }}\n\
                    sumuPushResult(entry);\n\
                  }} else if (shrunk.message !== null) {{\n\
                    console.log(`FAIL ${{testName}} (counterexample: ${{display}}): ${{shrunk.message}} seed: ${{meta.seeds[i]}}`);\n\
                  }} else {{\n\
                    console.log(`FAIL ${{testName}} (counterexample: ${{display}}) seed: ${{meta.seeds[i]}}`);\n\
                  }}\n\
                  break;\n\
                }}\n\
             }} catch (error) {{\n\
               failed += 1;\n\
               caseFailed = true;\n\
                const message = error && error.message ? error.message : String(error);\n\
                const shrunk = await sumuShrinkCounterexample(fn, meta.cases[i], meta.argDisplays[i], meta.shrink, meta.shrinkDisplays, () => sumuCaseHandlers(testName, i, meta.cases.length), meta.bool ? 'bool' : 'throw', message, null);\n\
                const display = shrunk.displays.join(', ');\n\
                const failMessage = shrunk.message === null ? message : shrunk.message;\n\
                if (jsonMode) {{\n\
                  sumuPushResult({{ name: testName, status: 'failed', counterexample: display, seed: meta.seeds[i], message: failMessage }});\n\
                }} else {{\n\
                  console.log(`FAIL ${{testName}} (counterexample: ${{display}}): ${{failMessage}} seed: ${{meta.seeds[i]}}`);\n\
                }}\n\
                if (shrunk.message !== null) {{ emitSnapshotActual(testName, shrunk.message); }}\n\
               break;\n\
             }}\n\
           }}\n\
            if (!caseFailed) {{\n\
              if (jsonMode) {{\n\
                sumuPushResult({{ name: testName, status: 'passed' }});\n\
              }} else {{\n\
                console.log(fuzz ? `ok ${{testName}} (${{meta.cases.length}} cases, fuzz)` : `ok ${{testName}} (${{meta.cases.length}} cases)`);\n\
              }}\n\
              passed += 1;\n\
            }}\n\
           continue;\n\
         }}\n\
         sumuCurrentTest = 'test ' + testName;\n\
         sumuBeginCapture();\n\
         try {{\n\
           await fn(sumuCaseHandlers(testName, 0, 1));\n\
            if (jsonMode) {{ sumuPushResult({{ name: testName, status: 'passed' }}); }} else {{ console.log(`ok ${{testName}}`); }}\n\
           passed += 1;\n\
         }} catch (error) {{\n\
           failed += 1;\n\
           const message = error && error.message ? error.message : String(error);\n\
            if (jsonMode) {{ sumuPushResult({{ name: testName, status: 'failed', message: message }}); }} else {{ console.log(`FAIL ${{testName}}: ${{message}}`); }}\n\
           emitSnapshotActual(testName, message);\n\
         }}\n\
       }}\n\
     }}\n\
     for (const skippedDoctest of doctestSkips) {{ if (jsonMode) {{ sumuPushResult({{ name: skippedDoctest.name, status: 'skipped', message: skippedDoctest.message }}); }} else {{ console.log(`skip ${{skippedDoctest.name}}: ${{skippedDoctest.message}}`); }} }}\n\
     for (const meta of contractTests) {{\n\
       if (filter !== null && !meta.fn.includes(filter)) {{\n\
         continue;\n\
       }}\n\
        if (meta.skip !== null) {{ if (jsonMode) {{ sumuPushResult({{ name: meta.name, status: 'skipped', message: meta.skip }}); }} else {{ console.log(`skip ${{meta.name}}: ${{meta.skip}} (no contract cases generated)`); }} continue; }}\n\
        const fn = modules[meta.module] ? modules[meta.module][meta.fn] : undefined;\n\
       if (typeof fn !== 'function') {{\n\
         continue;\n\
       }}\n\
       sumuCurrentTest = 'contract test ' + meta.name + ' (' + meta.fn + ')';\n\
       let ran = 0;\n\
       let caseFailed = false;\n\
       sumuBeginCapture();\n\
       for (let i = 0; i < meta.cases.length; i += 1) {{\n\
         try {{\n\
           await fn(...meta.cases[i], sumuCaseHandlers(meta.name, i, meta.cases.length));\n\
           ran += 1;\n\
         }} catch (error) {{\n\
           const message = error && error.message ? error.message : String(error);\n\
           if (sumuIsPreconditionSkip(message, meta.fn)) {{\n\
             continue;\n\
           }}\n\
           failed += 1;\n\
           caseFailed = true;\n\
            const shrunk = await sumuShrinkCounterexample(fn, meta.cases[i], meta.argDisplays[i], meta.shrink, meta.shrinkDisplays, () => sumuCaseHandlers(meta.name, i, meta.cases.length), 'contract', message, meta.fn);\n\
            const display = shrunk.displays.join(', ');\n\
            const failMessage = shrunk.message === null ? message : shrunk.message;\n\
            if (jsonMode) {{ sumuPushResult({{ name: meta.name, status: 'failed', counterexample: display, seed: meta.seeds[i], message: failMessage }}); }} else {{ console.log(`FAIL ${{meta.name}} (counterexample: ${{display}}): ${{failMessage}} seed: ${{meta.seeds[i]}}`); }}\n\
            emitSnapshotActual(meta.name, failMessage);\n\
           break;\n\
         }}\n\
       }}\n\
        if (!caseFailed && ran > 0) {{\n\
          if (jsonMode) {{ sumuPushResult({{ name: meta.name, status: 'passed' }}); }} else {{ console.log(`ok ${{meta.name}} (${{ran}} cases)`); }}\n\
          passed += 1;\n\
       }} else if (!caseFailed) {{\n\
          failed += 1;\n\
          if (jsonMode) {{ sumuPushResult({{ name: meta.name, status: 'failed', message: \"0 cases ran (all generated cases were skipped by requires or parameter refinements)\" }}); }} else {{ console.log(`FAIL ${{meta.name}}: 0 cases ran (all generated cases were skipped by 'requires' or parameter refinements)`); }}\n\
       }}\n\
     }}\n\
      if (jsonMode) {{ sumuRealLog(JSON.stringify({{ tests: testResults, passed: passed, failed: failed }})); }} else {{ console.log(`${{passed}} passed, ${{failed}} failed`); }}\n\
     sumuRunCompleted = true;\n\
     process.exit(failed === 0 ? 0 : 1);\n"
  );
  runner
}

/// The expected value substituted for a `file:` snapshot while
/// updating (and while the snapshot file is missing): a value no
/// rendered snapshot legitimately equals in practice, so the
/// `inspect` failure surfaces instead of passing.
const SNAPSHOT_UPDATE_SENTINEL: &str = "__sumu_snapshot_update__";

/// The per-site update sentinel substituted for a `file:` site's
/// expected while updating: encoding the site index lets the host
/// attribute a failure to that exact site (never to a same-named
/// site in another test or helper), unlike a shared sentinel.
fn snapshot_sentinel(index: usize) -> String {
  format!("__sumu_snapshot_{index}__")
}

/// The site index encoded by a per-site sentinel, if `expected` is
/// one (the shared sentinel and ordinary literals return `None`).
fn sentinel_site_index(expected: &str) -> Option<usize> {
  expected
    .strip_prefix("__sumu_snapshot_")?
    .strip_suffix("__")?
    .parse()
    .ok()
}

/// Line prefix of the runner's update-mode side channel: each
/// failing `inspect` whose expected value is a recorded snapshot
/// site also logs this prefix plus a JSON object
/// (`{"name":…,"expected":…,"actual":…}`) on its own line. The
/// actual is JSON-encoded, so it survives newlines (and a trailing
/// ` seed: <n>`) byte-faithfully — unlike scraping the human
/// `FAIL` line, whose rendered actual may span lines.
const SNAPSHOT_ACTUAL_PREFIX: &str = "__sumu_snapshot_actual__ ";

#[derive(serde::Deserialize)]
struct SnapshotActualPayload {
  name: String,
  expected: String,
  actual: String,
}

/// One `inspect` snapshot assertion in a test body: an inline
/// string-literal expectation, or a `file: 'name.snap'` golden.
#[derive(Clone, Debug)]
pub enum SnapshotKind {
  Inline {
    /// The literal exactly as written in the source.
    literal_text: String,
    /// Byte range of the literal in its file's source text.
    range: (usize, usize),
  },
  File {
    /// The snapshot file name as written.
    name: String,
    /// Byte range of the whole `file: 'name'` segment in the source.
    arg_range: (usize, usize),
  },
}

/// One pending inline rewrite: (payload index, file index, byte
/// range, literal as recorded, replacement literal).
type InlineEdit = (usize, usize, (usize, usize), String, String);

#[derive(Clone, Debug)]
pub struct SnapshotSite {
  pub file_index: usize,
  pub test_name: String,
  /// Expected text compared at runtime: the decoded literal for
  /// inline snapshots, or the existing `.snap` contents when present
  /// and quotable (falling back to the per-site update sentinel when
  /// missing, unreadable or unquotable) for `file:` snapshots.
  pub expected: String,
  pub kind: SnapshotKind,
}

fn byte_range(range: togi_syntax::TextRange) -> (usize, usize) {
  (usize::from(range.start()), usize::from(range.end()))
}

/// The byte range of the whole `file: <literal>` segment ending at
/// `value_range`: scans back over whitespace, the colon and the key
/// (verified to be `file`), so the rewrite replaces the segment
/// itself, never a guessed substring.
fn named_file_arg_range(source: &str, value_range: (usize, usize)) -> Option<(usize, usize)> {
  let bytes = source.as_bytes();
  let mut at = value_range.0;
  let skip_ws_back = |at: &mut usize| {
    while *at > 0 && matches!(bytes[*at - 1], b' ' | b'\t' | b'\n' | b'\r') {
      *at -= 1;
    }
  };
  skip_ws_back(&mut at);
  if at == 0 || bytes[at - 1] != b':' {
    return None;
  }
  at -= 1;
  skip_ws_back(&mut at);
  let key_end = at;
  while at > 0 && (bytes[at - 1].is_ascii_alphanumeric() || bytes[at - 1] == b'_') {
    at -= 1;
  }
  if source.get(at .. key_end) != Some("file") {
    return None;
  }
  Some((at, value_range.1))
}

/// Every `inspect` snapshot assertion in every (filter-matching)
/// test function, plus every `file:` assertion in any other
/// function (helpers included: the compiler emits nothing for the
/// `file:` form, so without collecting those sites a helper's
/// golden would never be compared), located through the HIR source
/// map: the callee must resolve to the `inspect` built-in, and the
/// expected/file argument must be a string literal whose CST range
/// is recorded. Inline sites stay test-body-scoped (their update
/// rewriting has no caller context to attribute a helper failure
/// to); `file:` sites are collected from all functions and
/// transformed the same way wherever they appear.
#[allow(
  clippy::too_many_lines,
  reason = "one scan over every test body: resolution, classification and range recording belong together"
)]
pub fn collect_snapshot_sites(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  origin_dir: &Path,
  filter: Option<&str>,
) -> Vec<SnapshotSite> {
  let mut sites = Vec::new();
  for (file_index, file_id) in file_ids.iter().enumerate() {
    let Some(disk) = files.get(file_index) else {
      continue;
    };
    let tree = togi_hir::module_item_tree(db, *file_id);
    for item in &tree.items {
      let togi_hir::Item::Function(item) = item else {
        continue;
      };
      // A matching test contributes both kinds; any other function
      // (helpers included) contributes only `file:` sites. A
      // non-matching test body itself is skipped.
      let is_matching_test =
        item.is_test && filter.is_none_or(|pattern| item.name.contains(pattern));
      if item.is_test && !is_matching_test {
        continue;
      }
      let with_map = togi_hir::function_body_with_source_map(db, *file_id, item.id);
      let resolved = togi_hir::resolve_body(db, package, *file_id, item.id);
      for expr in &with_map.body.exprs {
        let togi_hir::Expr::Call { callee, args, .. } = expr else {
          continue;
        };
        let is_inspect = resolved.exprs.iter().any(|(id, kind)| {
          *id == *callee && matches!(kind, togi_hir::ResolvedExpr::InspectBuiltin)
        });
        if !is_inspect {
          continue;
        }
        let mut positional: Vec<togi_hir::ExprId> = Vec::new();
        let mut file_value: Option<togi_hir::ExprId> = None;
        for arg in args {
          match arg {
            togi_hir::CallArg::Positional(value) => positional.push(*value),
            togi_hir::CallArg::Named { key, value } if key == "file" => file_value = Some(*value),
            _ => {},
          }
        }
        if let Some(value_id) = file_value
          && positional.len() == 1
          && let togi_hir::Expr::StringLiteral(name) = with_map.body.expr(value_id)
        {
          let value_range = byte_range(with_map.source_map.expr_range(value_id));
          if let Some(arg_range) = named_file_arg_range(&disk.text, value_range) {
            let expected = effective_file_expected(
              origin_dir,
              files,
              file_index,
              name,
              snapshot_sentinel(sites.len()),
            );
            sites.push(SnapshotSite {
              file_index,
              test_name: item.name.clone(),
              expected,
              kind: SnapshotKind::File {
                name: name.clone(),
                arg_range,
              },
            });
          }
          continue;
        }
        if is_matching_test
          && positional.len() >= 2
          && let togi_hir::Expr::StringLiteral(expected) = with_map.body.expr(positional[1])
        {
          let range = byte_range(with_map.source_map.expr_range(positional[1]));
          if let Some(literal_text) = disk.text.get(range.0 .. range.1) {
            sites.push(SnapshotSite {
              file_index,
              test_name: item.name.clone(),
              expected: expected.clone(),
              kind: SnapshotKind::Inline {
                literal_text: literal_text.to_owned(),
                range,
              },
            });
          }
        }
      }
    }
  }
  sites
}

/// The snapshot file for a `file:` site: next to the source file
/// that holds the assertion. Absolute names and `..` escapes are
/// refused (the site then never updates).
fn snapshot_path_for(
  origin_dir: &Path,
  files: &[DiskFile],
  file_index: usize,
  name: &str,
) -> Option<PathBuf> {
  let name_path = Path::new(name);
  let escapes = name_path.is_absolute()
    || name_path.components().any(|component| {
      matches!(
        component,
        Component::ParentDir | Component::RootDir | Component::Prefix(_)
      )
    });
  if escapes {
    return None;
  }
  let disk = files.get(file_index)?;
  let source_path = origin_dir.join(&disk.rel);
  Some(source_path.parent()?.join(name_path))
}

fn snapshot_path(origin_dir: &Path, files: &[DiskFile], site: &SnapshotSite) -> Option<PathBuf> {
  let SnapshotKind::File { name, .. } = &site.kind else {
    return None;
  };
  snapshot_path_for(origin_dir, files, site.file_index, name)
}

/// The runtime expected text for a `file:` snapshot site: the
/// existing snapshot contents when present and quotable as a togi
/// single-quoted literal, or [`SNAPSHOT_UPDATE_SENTINEL`] when
/// missing, unreadable, escaping `origin_dir`, or carrying unquotable
/// control characters. Reusing existing contents during `--update`
/// lets already-matching `file:` snapshots pass so later snapshots in
/// the same test can be reached and updated.
fn effective_file_expected(
  origin_dir: &Path,
  files: &[DiskFile],
  file_index: usize,
  name: &str,
  sentinel: String,
) -> String {
  let candidate = snapshot_path_for(origin_dir, files, file_index, name)
    .and_then(|path| read_snapshot(&path))
    .unwrap_or_else(|| sentinel.clone());
  if quote_togi_string(&candidate).is_some() {
    candidate
  } else {
    sentinel
  }
}

/// A snapshot file's expected text: the file contents with exactly
/// one trailing `\n` removed (the terminator `--update` writes).
/// Only `\n` is stripped: a `\r` before it belongs to the value
/// (a value ending in `\r` is written as `…\r\n` and must read
/// back with its `\r` intact).
fn read_snapshot(path: &Path) -> Option<String> {
  let text = fs::read_to_string(path).ok()?;
  Some(text.strip_suffix('\n').unwrap_or(&text).to_owned())
}

/// Quotes a rendered value as a togi single-quoted string literal
/// (escapes resolved by the lexer, `{` escaped so no interpolation
/// opens). `None` for values carrying control characters the
/// literal syntax cannot spell.
fn quote_togi_string(value: &str) -> Option<String> {
  let mut out = String::from("'");
  for ch in value.chars() {
    match ch {
      '\\' => out.push_str("\\\\"),
      '\'' => out.push_str("\\'"),
      '{' => out.push_str("\\{"),
      '\n' => out.push_str("\\n"),
      '\r' => out.push_str("\\r"),
      '\t' => out.push_str("\\t"),
      '\0' => out.push_str("\\0"),
      // The lexer treats these as line breaks, so a raw one inside
      // the literal would leave the rewritten source unparseable;
      // the `\u{…}` escape spells the same character.
      '\u{2028}' => out.push_str("\\u{2028}"),
      '\u{2029}' => out.push_str("\\u{2029}"),
      c if c.is_control() => return None,
      c => out.push(c),
    }
  }
  out.push('\'');
  Some(out)
}

/// One `@example` doctest (ADR-0010 + ADR-0032): a code block from a
/// declaration's `TSDoc` comment, run as a generated `#[test]` function
/// appended to the same file, so it compiles and runs in the module
/// context the example was written against through the ordinary test
/// pipeline.
#[derive(Clone, Debug)]
pub struct Doctest {
  pub file_index: usize,
  /// The generated test function name (`sumu_doctest_<owner>_<n>`),
  /// unique within its file.
  pub test_name: String,
  /// The example source, lines dedented from the doc comment.
  pub body: String,
}

/// One `@example` spelling that looks like an attempted example but
/// is not run (S13): reported to the user as a named skip with the
/// reason, never silently dropped. The name shares the
/// `sumu_doctest_<owner>_<n>` scheme and index sequence with
/// [`Doctest`], so an owner mixing run and skipped examples keeps
/// one numbering in `@example` order.
#[derive(Clone, Debug)]
pub struct SkippedDoctest {
  pub test_name: String,
  pub reason: String,
}

/// The doc-comment text of one `/** … */` piece as plain lines: the
/// delimiters removed and each line's leading `*` (plus one following
/// space) stripped, so fenced example code keeps its own indentation.
fn doc_comment_lines(text: &str) -> Vec<String> {
  let inner = text.strip_prefix("/**").unwrap_or(text);
  let inner = inner.strip_suffix("*/").unwrap_or(inner);
  inner
    .lines()
    .map(|line| {
      let trimmed = line.trim_start();
      let trimmed = trimmed.strip_prefix('*').unwrap_or(trimmed);
      trimmed.strip_prefix(' ').unwrap_or(trimmed).to_owned()
    })
    .collect()
}

/// Joins example lines, dropping leading/trailing blank lines.
fn example_body(lines: &[String]) -> String {
  let mut slice = lines;
  while slice.first().is_some_and(|line| line.trim().is_empty()) {
    slice = &slice[1 ..];
  }
  while slice.last().is_some_and(|line| line.trim().is_empty()) {
    slice = &slice[.. slice.len() - 1];
  }
  slice.join("\n")
}

/// Collects the lines of a fenced block starting after `*index`
/// (just past the opening fence), consuming the closing fence when
/// present.
fn collect_fence(lines: &[String], index: &mut usize) -> Vec<String> {
  let mut body = Vec::new();
  while *index < lines.len() {
    let line = &lines[*index];
    *index += 1;
    if line.trim_start().starts_with("```") {
      break;
    }
    body.push(line.clone());
  }
  body
}

/// Whether an inline remainder after `@example` is code: it must
/// parse as togi statement(s) inside a function body AND its
/// top-level form must contain a call expression. A remainder
/// that does not parse (a caption such as `Usage: add two numbers`)
/// is prose — emitting it as a doctest would fail compilation and
/// break the whole `sumu test` run under it. A bare single token
/// (one identifier or path, no call or operator) is also prose:
/// `Usage` parses as a bare path expression, but as a doctest body
/// it is an unresolved name that breaks the whole run, and a
/// caption is followed by prose or a fence, never by nothing.
/// Multi-token prose that merely parses as a bare name/path chain
/// or a binary expression (`read-only` as `read - only`,
/// `Count - 1`) is prose for the same reason; only a top-level
/// member/call/index chain containing a call (`inspect(x)`,
/// `foo().bar`) counts as code, so legitimate `inspect(...)`
/// examples are unaffected.
fn inline_example_is_code(rest: &str) -> bool {
  if rest.trim().is_empty() || is_bare_single_token(rest) {
    return false;
  }
  let parsed = example_probe_parse(rest);
  !parsed.has_errors() && probe_top_level_contains_call(&parsed)
}

/// Parses `rest` as the body of a probe function, for the inline
/// `@example` checks above and the skip reasons below.
fn example_probe_parse(rest: &str) -> togi_syntax::Parse {
  let probe = format!("fn __sumu_example_probe() {{\n{rest}\n}}\n");
  togi_syntax::parse(&probe, togi_syntax::FileKind::Tg)
}

/// Why a non-code inline remainder is reported as a skipped
/// doctest (S13), when it looks like an attempted example rather
/// than a caption: its first token contains a call (`inspect(…`,
/// `add(1, 2) == 999`), so a reader meant code. A remainder whose
/// first token has no `(` (`Usage: add two numbers`, `add two
/// numbers together`) or that is one bare token is prose and
/// returns `None` — the caption handling above stays silent.
fn inline_example_skip_reason(rest: &str) -> Option<String> {
  if rest.trim().is_empty() || is_bare_single_token(rest) {
    return None;
  }
  let first = rest.split_whitespace().next()?;
  if !first.contains('(') {
    return None;
  }
  if example_probe_parse(rest).has_errors() {
    Some(
      "inline @example does not parse as togi code \
       (trailing prose after the code?); remove the trailing \
       text or use a fenced block"
        .to_owned(),
    )
  } else {
    Some(
      "inline @example is not a call statement; use inspect(...) \
       or a fenced block"
        .to_owned(),
    )
  }
}

/// Whether any top-level statement of the probe function body is
/// a call-rooted form: an expression statement whose expression
/// is a member/call/index chain containing a call, or a `let`,
/// assignment or `return` statement whose value expression is
/// such a chain.
fn probe_top_level_contains_call(parsed: &togi_syntax::Parse) -> bool {
  use togi_syntax::{AnyTogiItem, AnyTogiStatement};
  for item in parsed.tree().items() {
    let AnyTogiItem::TogiFnDeclaration(declaration) = item else {
      continue;
    };
    let Ok(body) = declaration.body() else {
      continue;
    };
    let Some(block) = body.as_togi_block_expression() else {
      continue;
    };
    let statements = block.statements();
    for statement in &statements {
      let contains_call = match &statement {
        AnyTogiStatement::TogiExpressionStatement(statement) => statement
          .expression()
          .is_ok_and(|expression| expression_chain_contains_call(&expression)),
        AnyTogiStatement::TogiLetStatement(statement) => statement
          .initializer()
          .is_ok_and(|expression| expression_chain_contains_call(&expression)),
        AnyTogiStatement::TogiAssignmentStatement(statement) => statement
          .value()
          .is_ok_and(|expression| expression_chain_contains_call(&expression)),
        AnyTogiStatement::TogiReturnStatement(statement) => statement
          .value()
          .is_some_and(|expression| expression_chain_contains_call(&expression)),
        _ => false,
      };
      if contains_call {
        return true;
      }
    }
  }
  false
}

/// Whether `expression` is a member/call/index chain containing
/// a call expression: descend through member and index objects
/// (and parenthesized/await wrappers) looking for a call, so
/// `inspect(x)`, `obj.method(x)` and `foo()[0].bar` count, while
/// a bare name/path (`some.path`), an index with no call
/// (`items[0]`) and a binary expression (`read - only`,
/// `Count - 1`, whatever its operands) do not.
fn expression_chain_contains_call(expression: &togi_syntax::AnyTogiExpression) -> bool {
  use togi_syntax::AnyTogiExpression;
  match expression {
    AnyTogiExpression::TogiCallExpression(_) => true,
    AnyTogiExpression::TogiMemberExpression(member) => member
      .object()
      .is_ok_and(|object| expression_chain_contains_call(&object)),
    AnyTogiExpression::TogiIndexExpression(index) => index
      .object()
      .is_ok_and(|object| expression_chain_contains_call(&object)),
    AnyTogiExpression::TogiParenthesizedExpression(parenthesized) => parenthesized
      .expression()
      .is_ok_and(|inner| expression_chain_contains_call(&inner)),
    AnyTogiExpression::TogiAwaitExpression(await_expression) => await_expression
      .argument()
      .is_ok_and(|argument| expression_chain_contains_call(&argument)),
    _ => false,
  }
}

/// Whether `rest` is one bare identifier/path token: no whitespace,
/// and only identifier characters plus `.`/`::` separators (a call
/// or operator token such as `inspect(x)` or `x+1` is not bare).
fn is_bare_single_token(rest: &str) -> bool {
  let mut tokens = rest.split_whitespace();
  let Some(token) = tokens.next() else {
    return false;
  };
  if tokens.next().is_some() {
    return false;
  }
  let mut chars = token.chars();
  let Some(first) = chars.next() else {
    return false;
  };
  (first.is_alphabetic() || first == '_' || first == '$')
    && chars.all(|character| {
      character.is_alphanumeric()
        || character == '_'
        || character == '$'
        || character == '.'
        || character == ':'
    })
}

/// The outcome of one `@example` tag in a doc comment: a body to
/// run as a doctest, or a code-like spelling that is not run and
/// must be reported as a named skip (S13) instead of vanishing.
enum ExampleOutcome {
  Run(String),
  Skip(String),
}

/// Every `@example` outcome in one doc comment's lines: fenced
/// blocks (the documented form), and code trailing the tag on its
/// own line, run as doctests; code-like spellings in unsupported
/// shapes, reported as skips. Lines following a bare `@example`
/// tag are prose, never code, unless they open a fenced block —
/// capturing prose as a doctest would make the generated test
/// fail to compile and break the whole `sumu test` run under it.
/// Prose between a bare tag (or a caption remainder) and a
/// following fence is skipped, not captured, and does not hide
/// the fence; the next `@tag` line (or the end of the comment)
/// ends the search for that tag's fence. Pure prose after a bare
/// tag with no fence produces no outcome at all (long-standing
/// design); a following line that is itself code-like calls the
/// tag an attempted example and yields a skip.
fn example_outcomes(lines: &[String]) -> Vec<ExampleOutcome> {
  let mut outcomes = Vec::new();
  let mut index = 0;
  while index < lines.len() {
    let line = lines[index].trim_start();
    let Some(rest) = line.strip_prefix("@example") else {
      index += 1;
      continue;
    };
    if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
      index += 1;
      continue;
    }
    let rest = rest.trim();
    index += 1;
    if rest.starts_with("```") {
      let body = example_body(&collect_fence(lines, &mut index));
      outcomes.push(if body.is_empty() {
        ExampleOutcome::Skip("empty fenced @example block".to_owned())
      } else {
        ExampleOutcome::Run(body)
      });
    } else if !rest.is_empty() && inline_example_is_code(rest) {
      outcomes.push(ExampleOutcome::Run(rest.to_owned()));
    } else {
      // Bare tag, or a caption remainder that is not code: skip
      // prose lines until a fenced block (still this tag's example)
      // or the next `@tag` line / end of comment (prose-only tag).
      // A following `@example` line is left for the outer loop.
      let mut next = index;
      let mut found_fence = false;
      while next < lines.len() {
        let trimmed = lines[next].trim_start();
        if trimmed.starts_with("```") {
          index = next + 1;
          found_fence = true;
          let body = example_body(&collect_fence(lines, &mut index));
          outcomes.push(if body.is_empty() {
            ExampleOutcome::Skip("empty fenced @example block".to_owned())
          } else {
            ExampleOutcome::Run(body)
          });
          break;
        }
        if trimmed.starts_with('@') {
          break;
        }
        next += 1;
      }
      if !found_fence {
        // No fence for this tag: a code-like remainder, or a
        // code-like line after the bare tag, is an attempted
        // example in an unsupported spelling — name it as a skip
        // (S13) rather than dropping it without trace.
        if let Some(reason) = inline_example_skip_reason(rest) {
          outcomes.push(ExampleOutcome::Skip(reason));
        } else if lines[index .. next]
          .iter()
          .any(|line| inline_example_is_code(line.trim()))
        {
          outcomes.push(ExampleOutcome::Skip(
            "unfenced @example code after a bare tag is not run; \
             use a fenced block or put the code on the @example line"
              .to_owned(),
          ));
        }
        index = next;
      }
    }
  }
  outcomes
}

/// Every runnable `@example` body in one doc comment's lines; see
/// [`example_outcomes`] for the spellings that are skipped instead.
#[cfg(test)]
fn example_bodies(lines: &[String]) -> Vec<String> {
  example_outcomes(lines)
    .into_iter()
    .filter_map(|outcome| match outcome {
      ExampleOutcome::Run(body) => Some(body),
      ExampleOutcome::Skip(_) => None,
    })
    .collect()
}

/// The declared name of a named CST item (function, struct, enum or
/// type alias), for doctest naming.
fn declared_name(item: &togi_syntax::AnyTogiItem) -> Option<String> {
  use togi_syntax::AnyTogiItem;
  let name = match item {
    AnyTogiItem::TogiFnDeclaration(item) => item.name(),
    AnyTogiItem::TogiStructDeclaration(item) => item.name(),
    AnyTogiItem::TogiEnumDeclaration(item) => item.name(),
    AnyTogiItem::TogiTypeAliasDeclaration(item) => item.name(),
    _ => return None,
  };
  name
    .ok()?
    .value_token()
    .ok()
    .map(|token| token.text_trimmed().to_owned())
}

/// `owner` made safe as (part of) a generated identifier.
fn doctest_ident(owner: &str) -> String {
  let mut ident: String = owner
    .chars()
    .map(|ch| {
      if ch.is_ascii_alphanumeric() || ch == '_' {
        ch
      } else {
        '_'
      }
    })
    .collect();
  if ident.is_empty() || ident.starts_with(|ch: char| ch.is_ascii_digit()) {
    ident.insert(0, '_');
  }
  ident
}

/// Every `@example` doctest in the package (ADR-0010/0032), collected
/// through the CST: each item's leading `/** … */` trivia pieces (the
/// same source `togi_syntax`'s `doc_comments` accessors and the `.d.ts`
/// emitter read) are scanned for `@example` bodies. Only `.tg` files
/// contribute (a generated test cannot be appended inside a `.tgx`
/// component tree). A doctest is kept when its generated test name
/// matches the runner filter, exactly as the runner filters it.
pub fn collect_doctests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> Vec<Doctest> {
  collect_doctest_outcomes(db, files, file_ids, filter).0
}

/// Every skipped `@example` spelling in the package (S13), with the
/// same naming and filter as [`collect_doctests`], for reporting
/// as `skip <name>: <reason>` lines instead of dropping them.
pub fn collect_skipped_doctests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> Vec<SkippedDoctest> {
  collect_doctest_outcomes(db, files, file_ids, filter).1
}

/// Both doctest outcomes in the package, sharing one per-owner
/// index sequence in `@example` order (see [`SkippedDoctest`]).
fn collect_doctest_outcomes(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
) -> (Vec<Doctest>, Vec<SkippedDoctest>) {
  use togi_syntax::AstNode as _;
  let mut doctests = Vec::new();
  let mut skipped = Vec::new();
  for (file_index, file_id) in file_ids.iter().enumerate() {
    let Some(disk) = files.get(file_index) else {
      continue;
    };
    if disk.kind != togi_syntax::FileKind::Tg {
      continue;
    }
    let parsed = togi_db::parse(db, *file_id);
    let Some(module) = parsed.module() else {
      continue;
    };
    let items = module.items();
    // Names already taken in this file, so a generated test name can
    // never collide with a written declaration.
    let mut taken: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for item in &items {
      if let Some(name) = declared_name(&item) {
        taken.insert(name);
      }
    }
    for (index, item) in (&items).into_iter().enumerate() {
      let Some(first) = item.syntax().first_token() else {
        continue;
      };
      let mut lines: Vec<String> = Vec::new();
      for piece in first.leading_trivia().pieces() {
        if piece.kind().is_comment() && piece.text().starts_with("/**") {
          lines.extend(doc_comment_lines(piece.text()));
        }
      }
      if lines.is_empty() {
        continue;
      }
      // The item's position is only a fallback owner name; named
      // declarations carry theirs.
      let owner = declared_name(&item).unwrap_or_else(|| format!("item{index}"));
      for (example_index, outcome) in example_outcomes(&lines).into_iter().enumerate() {
        let stem = format!("sumu_doctest_{}_{}", doctest_ident(&owner), example_index);
        let mut test_name = stem.clone();
        let mut suffix = 1usize;
        while taken.contains(&test_name) {
          test_name = format!("{stem}_{suffix}");
          suffix += 1;
        }
        if filter.is_some_and(|pattern| !test_name.contains(pattern)) {
          continue;
        }
        taken.insert(test_name.clone());
        match outcome {
          ExampleOutcome::Run(body) => doctests.push(Doctest {
            file_index,
            test_name,
            body,
          }),
          ExampleOutcome::Skip(reason) => skipped.push(SkippedDoctest { test_name, reason }),
        }
      }
    }
  }
  (doctests, skipped)
}

/// The generated `#[test]` function running one doctest: the example
/// body verbatim, so an `inspect` mismatch surfaces as the ordinary
/// named test failure (`FAIL sumu_doctest_<owner>_<n>: …`).
fn render_doctest(doctest: &Doctest) -> String {
  format!(
    "\n#[test]\nfn {}() {{\n{}\n}}\n",
    doctest.test_name,
    doctest.body.trim()
  )
}

/// A package copy whose `file:` snapshot assertions are rewritten
/// to plain inline `inspect(value, '<expected>')` calls: the
/// snapshot contents when present and quotable, or the per-site
/// update sentinel when missing. The compiler's `file:` form emits
/// nothing today, so this in-memory rewrite is what makes both plain
/// and `--update` runs compare against the golden and surface actual
/// values on mismatch: already-matching `file:` sites pass during
/// `--update`, so later sites in the same test stay reachable.
///
/// `probe` names one inline site whose expected is rewritten to
/// the given value instead (see `run_snapshot_probe`); while
/// probing, `file:` sites keep their snapshot contents so sites
/// before the probed one pass or fail exactly as in a plain run.
pub struct TransformedPackage {
  pub db: togi_db::Database,
  pub files: Vec<DiskFile>,
  pub file_ids: Vec<togi_db::SourceFile>,
}

pub fn build_transformed_package(
  files: &[DiskFile],
  sites: &[SnapshotSite],
  origin_dir: &Path,
  update: bool,
  probe: Option<(usize, &str)>,
) -> Option<TransformedPackage> {
  build_transformed_package_with(files, sites, origin_dir, update, probe, &[])
}

/// As [`build_transformed_package`], additionally appending one
/// generated `#[test]` function per `@example` doctest to its file,
/// so doctests compile and run in their module's context through the
/// ordinary pipeline. The transform is needed whenever snapshots or
/// doctests are present.
fn build_transformed_package_with(
  files: &[DiskFile],
  sites: &[SnapshotSite],
  _origin_dir: &Path,
  _update: bool,
  probe: Option<(usize, &str)>,
  doctests: &[Doctest],
) -> Option<TransformedPackage> {
  if probe.is_none()
    && doctests.is_empty()
    && !sites
      .iter()
      .any(|site| matches!(site.kind, SnapshotKind::File { .. }))
  {
    return None;
  }
  if let Some((_, probe_expected)) = &probe
    && quote_togi_string(probe_expected).is_none()
  {
    return None;
  }
  let mut texts: Vec<String> = files.iter().map(|file| file.text.clone()).collect();
  for (file_index, text) in texts.iter_mut().enumerate() {
    let mut edits: Vec<((usize, usize), String)> = Vec::new();
    for (site_index, site) in sites
      .iter()
      .enumerate()
      .filter(|(_, site)| site.file_index == file_index)
    {
      let (range, expected) = match &site.kind {
        SnapshotKind::File { arg_range, .. } => {
          let expected = match probe {
            Some((probe_index, probe_expected)) if probe_index == site_index =>
              probe_expected.to_owned(),
            _ => site.expected.clone(),
          };
          (*arg_range, expected)
        },
        SnapshotKind::Inline { range, .. } => {
          let Some((probe_index, probe_expected)) = probe else {
            continue;
          };
          if probe_index != site_index {
            continue;
          }
          (*range, probe_expected.to_owned())
        },
      };
      let replacement = quote_togi_string(&expected)
        .unwrap_or_else(|| quote_togi_string(SNAPSHOT_UPDATE_SENTINEL).expect("sentinel quotes"));
      if text.get(range.0 .. range.1).is_some() {
        edits.push((range, replacement));
      }
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.0));
    for ((start, end), replacement) in edits {
      text.replace_range(start .. end, &replacement);
    }
    for doctest in doctests
      .iter()
      .filter(|doctest| doctest.file_index == file_index)
    {
      if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
      }
      text.push_str(&render_doctest(doctest));
    }
  }
  let db = togi_db::Database::default();
  let mut out_files = Vec::with_capacity(files.len());
  let mut file_ids = Vec::with_capacity(files.len());
  for (disk, text) in files.iter().zip(texts) {
    file_ids.push(togi_db::SourceFile::new(
      &db,
      disk.rel.clone(),
      text.clone(),
      disk.kind,
    ));
    out_files.push(DiskFile {
      rel: disk.rel.clone(),
      text,
      kind: disk.kind,
    });
  }
  Some(TransformedPackage {
    db,
    files: out_files,
    file_ids,
  })
}

/// The outcome of one captured node run, optionally bounded by a
/// timeout (see [`run_node_captured_timeout`]).
pub struct CapturedNodeRun {
  pub code: ExitCode,
  pub stdout: String,
  pub stderr: String,
  /// Whether the run was killed because its deadline passed (the
  /// suite therefore did not pass).
  pub timed_out: bool,
}

/// Runs node capturing stdout/stderr (the `--update` path needs the
/// failure text before printing anything).
pub fn run_node_captured(path: &Path) -> (ExitCode, String, String) {
  let run = run_node_captured_timeout(path, None);
  (run.code, run.stdout, run.stderr)
}

/// Runs node capturing stdout/stderr, killing the process once
/// `timeout` elapses (when given). Stdout/stderr are drained on
/// reader threads so a process filling a pipe cannot deadlock the
/// polling loop; after a kill the readers finish at pipe close.
pub fn run_node_captured_timeout(path: &Path, timeout: Option<Duration>) -> CapturedNodeRun {
  let mut child = match ProcessCommand::new("node")
    .arg(path)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped())
    .spawn()
  {
    Ok(child) => child,
    Err(error) => {
      togi_cli::report::print_error("cannot run node".to_owned(), error);
      return CapturedNodeRun {
        code: ExitCode::from(2),
        stdout: String::new(),
        stderr: String::new(),
        timed_out: false,
      };
    },
  };
  let mut stdout_handle = child.stdout.take().map(|mut pipe| {
    std::thread::spawn(move || {
      let mut buf = Vec::new();
      let _ = pipe.read_to_end(&mut buf);
      buf
    })
  });
  let mut stderr_handle = child.stderr.take().map(|mut pipe| {
    std::thread::spawn(move || {
      let mut buf = Vec::new();
      let _ = pipe.read_to_end(&mut buf);
      buf
    })
  });
  let deadline = timeout.map(|limit| Instant::now() + limit);
  let mut timed_out = false;
  let status = loop {
    match child.try_wait() {
      Ok(Some(status)) => break Some(status),
      Ok(None) => {
        if deadline.is_some_and(|limit| Instant::now() >= limit) {
          timed_out = true;
          let _ = child.kill();
          break child.wait().ok();
        }
        std::thread::sleep(Duration::from_millis(10));
      },
      Err(_) => {
        let _ = child.kill();
        break child.wait().ok();
      },
    }
  };
  let stdout = stdout_handle
    .take()
    .and_then(|handle| handle.join().ok())
    .unwrap_or_default();
  let stderr = stderr_handle
    .take()
    .and_then(|handle| handle.join().ok())
    .unwrap_or_default();
  let code = if timed_out {
    ExitCode::FAILURE
  } else {
    match status.and_then(|status| status.code()) {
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
    }
  };
  CapturedNodeRun {
    code,
    stdout: String::from_utf8_lossy(&stdout).into_owned(),
    stderr: String::from_utf8_lossy(&stderr).into_owned(),
    timed_out,
  }
}

/// Parses a runner summary line `<n> passed, <m> failed`.
pub fn parse_summary(line: &str) -> Option<(usize, usize)> {
  let (passed, failed) = line.trim().split_once(" passed, ")?;
  let failed = failed.strip_suffix(" failed")?;
  Some((passed.parse().ok()?, failed.parse().ok()?))
}

/// Whether captured stdout holds the human summary line.
fn has_summary(stdout: &str) -> bool {
  stdout.lines().any(|line| parse_summary(line).is_some())
}

/// Whether captured stdout's last non-empty line is the JSON report
/// object (`{"tests":…,"passed":…,"failed":…}`).
fn has_json_report(stdout: &str) -> bool {
  let Some(line) = stdout.lines().rev().find(|line| !line.trim().is_empty()) else {
    return false;
  };
  serde_json::from_str::<serde_json::Value>(line).is_ok_and(|value| {
    value.get("tests").is_some()
      && value
        .get("passed")
        .is_some_and(serde_json::Value::is_number)
      && value
        .get("failed")
        .is_some_and(serde_json::Value::is_number)
  })
}

/// The test or module named by the runner's premature-exit marker
/// on stderr, if present.
fn premature_exit_during(stderr: &str) -> Option<&str> {
  stderr.lines().find_map(|line| {
    line
      .strip_prefix("sumu: test runner exited prematurely during ")
      .and_then(|rest| rest.strip_suffix(" (no completion summary)"))
  })
}

/// Reports a runner run that ended without its completion summary
/// (a test or module called `process.exit`, say) and returns the
/// failure exit code: such a run never counts as passing, whatever
/// code the child exited with.
fn report_missing_summary(stderr: &str, json: bool) -> ExitCode {
  let what = if json {
    "JSON report"
  } else {
    "completion summary"
  };
  let during = premature_exit_during(stderr).map_or_else(
    || " (no completion summary printed)".to_owned(),
    |where_| format!(" during {where_}"),
  );
  togi_cli::report::print_message(&format!("test runner exited without a {what}{during}"));
  ExitCode::from(2)
}

/// Writes pending inline rewrites, grouped per file in descending
/// range order (so earlier offsets stay valid). A file whose
/// recorded range no longer holds the recorded literal is refused
/// wholesale rather than guessed at. Returns the updated runner
/// line indices and whether any write failed.
fn write_inline_edits(
  inline_edits: &[InlineEdit],
  files: &[DiskFile],
  origin_dir: &Path,
) -> (Vec<usize>, bool) {
  let mut write_failed = false;
  let mut updated_lines = Vec::new();
  let mut file_indices: Vec<usize> = inline_edits
    .iter()
    .map(|edit| edit.1)
    .collect::<std::collections::BTreeSet<_>>()
    .into_iter()
    .collect();
  file_indices.sort_unstable();
  for file_index in file_indices {
    let Some(disk) = files.get(file_index) else {
      continue;
    };
    let mut text = disk.text.clone();
    let mut edits: Vec<&InlineEdit> = inline_edits
      .iter()
      .filter(|edit| edit.1 == file_index)
      .collect();
    edits.sort_by_key(|edit| std::cmp::Reverse(edit.2.0));
    let mut file_ok = true;
    for edit in &edits {
      if text.get(edit.2.0 .. edit.2.1) != Some(edit.3.as_str()) {
        // The recorded range no longer holds the recorded literal:
        // refuse to guess at a rewrite of this file.
        eprintln!(
          "error: cannot update snapshot in {}: source changed since it was read",
          disk.rel
        );
        file_ok = false;
        break;
      }
    }
    if !file_ok {
      write_failed = true;
      continue;
    }
    for edit in &edits {
      text.replace_range(edit.2.0 .. edit.2.1, &edit.4);
    }
    let path = origin_dir.join(&disk.rel);
    match fs::write(&path, text) {
      Ok(()) => updated_lines.extend(edits.iter().map(|edit| edit.0)),
      Err(error) => {
        write_failed = true;
        togi_cli::report::print_error(format!("cannot write {}", path.display()), error);
      },
    }
  }
  (updated_lines, write_failed)
}

/// A disambiguation probe: re-run with one site's expected
/// rewritten to a probe value and report the outcome. The probe
/// takes the site index, the probe value (the original failure's
/// actual), and the original payload's name and expected, so the
/// verdict can reject a probe run in which the original failure
/// still reproduces. See `run_snapshot_probe`.
type SnapshotProbe<'a> = &'a dyn Fn(usize, &str, &str, &str) -> ProbeResult;

/// The outcome of one disambiguation probe run (see
/// `run_snapshot_probe`): whether the probed site failed against
/// the probe value (or the original failure still reproduced),
/// the probe run completed clean of both, or no verdict could be
/// reached.
enum ProbeResult {
  /// No payload in the probe run failed against the probe value,
  /// the original failure did not reproduce, and the runner
  /// completed: the probed site produced the original failure's
  /// actual (rewriting it to that actual made it pass, whatever
  /// else happened in the run).
  Passed,
  /// Some payload in the probe run failed expecting the probe
  /// value (the probed site executed against the probe value and
  /// its actual differs from it), or the original failure still
  /// reproduced (the probed site was never executed, or is not
  /// the failing site): the probed site is not the site that
  /// produced the original failure.
  FailedAtProbe,
  /// The probe could not run or could not be classified; no site
  /// may be rewritten on its basis.
  Inconclusive,
}

/// Parses a captured runner output's side-channel payloads: (line
/// index, decoded payload) per `inspect` failure.
fn parse_snapshot_payloads(stdout: &str) -> Vec<(usize, SnapshotActualPayload)> {
  let mut payloads = Vec::new();
  for (line_index, line) in stdout.lines().enumerate() {
    if let Some(json) = line.strip_prefix(SNAPSHOT_ACTUAL_PREFIX)
      && let Ok(payload) = serde_json::from_str::<SnapshotActualPayload>(json)
    {
      payloads.push((line_index, payload));
    }
  }
  payloads
}

/// Re-runs the suite with one site's expected rewritten to
/// `probe_expected`, to tell a passing site from the failing one
/// when several sites share the expected string a failure
/// reported. Sites before the probed one keep their plain
/// expectations (and `file:` sites their contents), so in
/// straight-line test bodies the outcome is exact: a failure
/// expecting the probe value proves the site passed originally;
/// a completed probe run with no such failure proves the probe
/// made the failing site pass. The verdict keys on payloads
/// only, never on outcome lines: another test's failure (its
/// payload carries its own expected string) must not sway it.
///
/// A completed run is not by itself enough: when the probed site
/// sits behind the original failure (a helper call after the
/// failing assertion, say), the probe never executes, no payload
/// expects the probe value, yet the original failure reproduces
/// untouched. That reproduction (a payload with the original
/// payload's name and expected) also fails the probe.
#[allow(
  clippy::too_many_arguments,
  reason = "a probe run needs the same inputs as a normal run plus the probed site"
)]
fn run_snapshot_probe(
  files: &[DiskFile],
  sites: &[SnapshotSite],
  origin_dir: &Path,
  filter: Option<&str>,
  options: TestOptions,
  site_index: usize,
  probe_expected: &str,
  original_name: &str,
  original_expected: &str,
  doctests: &[Doctest],
) -> ProbeResult {
  if quote_togi_string(probe_expected).is_none() {
    return ProbeResult::Inconclusive;
  }
  let Some(transformed) = build_transformed_package_with(
    files,
    sites,
    origin_dir,
    false,
    Some((site_index, probe_expected)),
    doctests,
  ) else {
    return ProbeResult::Inconclusive;
  };
  // The runner watches the probed site's probe value plus every
  // original site's expected, so its outcome arrives on the
  // side channel rather than only in the human FAIL lines.
  // Appending (not replacing) is load-bearing: when the probed
  // site is the only collected site with the original expected
  // `E`, replacing it drops `E` from the watch list, so an
  // uncollected inspect expecting `E` (a helper inline or a
  // doctest) whose failure is the true one emits no payload,
  // the reproduction check goes blind, and the probe passes
  // empty-handed. Keeping `E` watched lets that payload still
  // arrive and fail the probe. `render_runner` consumes these
  // sites only for the watch list; the transformed package
  // already rewrites the probed literal via the probe parameter.
  let mut probe_sites: Vec<SnapshotSite> = sites.to_vec();
  if let Some(site) = sites.get(site_index) {
    let mut probe_site = site.clone();
    probe_expected.clone_into(&mut probe_site.expected);
    probe_sites.push(probe_site);
  }
  let package = togi_db::Package::new(
    &transformed.db,
    origin_dir.to_string_lossy().into_owned(),
    transformed.file_ids.clone(),
  );
  let Ok(temp) = prepare_temp(origin_dir) else {
    return ProbeResult::Inconclusive;
  };
  let entry_rel = transformed
    .files
    .first()
    .map_or("main.tg", |file| file.rel.as_str());
  if emit_package_and_link(EmitRequest {
    db: &transformed.db,
    package,
    files: &transformed.files,
    file_ids: &transformed.file_ids,
    entry_rel,
    temp: temp.path(),
    test_mode: true,
    base_dir: origin_dir,
  })
  .is_err()
  {
    return ProbeResult::Inconclusive;
  }
  let probe_options = TestOptions {
    update: true,
    fuzz: options.fuzz,
    mutate: false,
    seed: options.seed,
    json: false,
  };
  let runner = render_runner(
    &transformed.db,
    package,
    &transformed.files,
    &transformed.file_ids,
    filter,
    probe_options,
    &probe_sites,
  );
  let runner_path = temp.path().join("run-tests.mjs");
  if write_output(&runner_path, &runner).is_err() {
    return ProbeResult::Inconclusive;
  }
  let (_, stdout, _) = run_node_captured(&runner_path);
  // Payloads only: a site rewritten to the probe value that now
  // fails reports `expected == probe_expected`; the probed
  // failing site instead passes (its payload disappears), and
  // other tests' payloads carry their own expected strings. A
  // payload still reporting the original failure (`name` and
  // `expected` unchanged) proves the probed site never ran or
  // is not the failing site, even when no payload expects the
  // probe value.
  if parse_snapshot_payloads(&stdout).iter().any(|(_, payload)| {
    payload.expected == probe_expected
      || (payload.name == original_name && payload.expected == original_expected)
  }) {
    return ProbeResult::FailedAtProbe;
  }
  // No failure at the probe value: the probed site is the
  // originator when the runner ran to completion (its summary
  // line is present); a missing summary means the probe run
  // itself broke and proves nothing.
  if stdout.lines().any(|line| parse_summary(line).is_some()) {
    ProbeResult::Passed
  } else {
    ProbeResult::Inconclusive
  }
}

/// Applies `--update` to a captured runner output: each failing
/// `inspect` with a recorded snapshot site rewrites its inline
/// literal (verified against the recorded CST range and literal
/// text) or its snapshot file, using the actual value from the
/// runner's JSON-encoded side-channel line (see
/// `SNAPSHOT_ACTUAL_PREFIX`) — never by scraping the human `FAIL`
/// line, whose rendered actual may span lines or end in text
/// resembling a seed suffix. Returns the output to print (updated
/// failures read as `ok … (snapshot updated)`, side-channel lines
/// removed, summary counts adjusted), how many snapshots were
/// updated, and whether any write failed.
#[allow(
  clippy::too_many_lines,
  reason = "payload matching, snapshot writes and output rewriting belong together"
)]
fn apply_snapshot_updates(
  stdout: &str,
  sites: &[SnapshotSite],
  files: &[DiskFile],
  origin_dir: &Path,
  probe: Option<SnapshotProbe<'_>>,
) -> (String, usize, bool) {
  let lines: Vec<String> = stdout.lines().map(ToOwned::to_owned).collect();
  let trailing_newline = stdout.ends_with('\n') || stdout.is_empty();
  let payloads = parse_snapshot_payloads(stdout);
  let mut used: Vec<usize> = Vec::new();
  // (payload index, site index)
  let mut matched: Vec<(usize, usize)> = Vec::new();
  for (payload_index, (_, payload)) in payloads.iter().enumerate() {
    // A `file:` failure against a missing snap reports its per-site
    // sentinel, which names the exact site whatever test or helper
    // called it.
    if let Some(site_index) = sentinel_site_index(&payload.expected) {
      if !used.contains(&site_index)
        && sites
          .get(site_index)
          .is_some_and(|site| matches!(site.kind, SnapshotKind::File { .. }))
      {
        used.push(site_index);
        matched.push((payload_index, site_index));
      }
      continue;
    }
    // A failure against an existing snap reports its contents as
    // expected; an inline failure reports its literal. Candidates
    // are the unused sites with that expected in source order:
    // `file:` sites match by content alone (helper sites attribute
    // by content, since the payload name is the calling test, not
    // the helper function), inline sites only within their test.
    //
    // Every candidate is probed (in source order: a passing
    // candidate fails its probe, the failing one passes it),
    // including a lone inline site in the failing test itself:
    // content alone can be coincidence there too, e.g. an
    // uncollected helper inline failure whose expected happens
    // to equal a passing snapshot's contents in the same test,
    // and such a lone candidate must never steal the payload.
    // Unprobed acceptance is only the fallback for when no probe
    // is available at all, and then only a lone inline site in
    // the failing test itself.
    let candidates: Vec<usize> = sites
      .iter()
      .enumerate()
      .filter(|(site_index, site)| {
        !used.contains(site_index)
          && site.expected == payload.expected
          && (matches!(site.kind, SnapshotKind::File { .. }) || site.test_name == payload.name)
      })
      .map(|(site_index, _)| site_index)
      .collect();
    let same_test_inline = |site_index: usize| {
      sites.get(site_index).is_some_and(|site| {
        matches!(site.kind, SnapshotKind::Inline { .. }) && site.test_name == payload.name
      })
    };
    let site_index = if candidates.is_empty() {
      None
    } else if let Some(probe) = probe {
      let mut found = None;
      for candidate in &candidates {
        match probe(
          *candidate,
          &payload.actual,
          &payload.name,
          &payload.expected,
        ) {
          ProbeResult::FailedAtProbe => {},
          ProbeResult::Passed => {
            found = Some(*candidate);
            break;
          },
          ProbeResult::Inconclusive => break,
        }
      }
      found
    } else {
      // No probe available: accept unprobed only a lone inline
      // site in the failing test itself.
      match candidates.as_slice() {
        [only] if same_test_inline(*only) => Some(*only),
        _ => None,
      }
    };
    if let Some(site_index) = site_index {
      used.push(site_index);
      matched.push((payload_index, site_index));
    }
  }
  let mut write_failed = false;
  // Payload indices whose snapshot was rewritten.
  let mut updated_payloads: Vec<usize> = Vec::new();
  // File snapshots first, then inline literals grouped per file
  // (descending ranges so earlier offsets stay valid).
  let mut inline_edits: Vec<InlineEdit> = Vec::new();
  for (payload_index, site_index) in &matched {
    let site = &sites[*site_index];
    let actual = &payloads[*payload_index].1.actual;
    match &site.kind {
      SnapshotKind::File { .. } => {
        let Some(path) = snapshot_path(origin_dir, files, site) else {
          continue;
        };
        let write_result = path
          .parent()
          .map_or(Ok(()), fs::create_dir_all)
          .and_then(|()| fs::write(&path, format!("{actual}\n")));
        match write_result {
          Ok(()) => updated_payloads.push(*payload_index),
          Err(error) => {
            write_failed = true;
            togi_cli::report::print_error(
              format!("cannot write snapshot {}", path.display()),
              error,
            );
          },
        }
      },
      SnapshotKind::Inline {
        literal_text,
        range,
        ..
      } =>
        if let Some(replacement) = quote_togi_string(actual) {
          inline_edits.push((
            *payload_index,
            site.file_index,
            *range,
            literal_text.clone(),
            replacement,
          ));
        },
    }
  }
  let (inline_updated, inline_failed) = write_inline_edits(&inline_edits, files, origin_dir);
  updated_payloads.extend(inline_updated);
  write_failed |= inline_failed;
  let updated = updated_payloads.len();
  // Side-channel lines never print; an updated failure's whole
  // `FAIL` record (which may span lines when either expected or
  // actual does) collapses to one `ok` line. The record ends at its
  // payload line; scan back to the matching `FAIL <name>:` or
  // `FAIL <name> (` header after the previous payload line.
  let mut dropped: std::collections::BTreeSet<usize> =
    payloads.iter().map(|(line_index, _)| *line_index).collect();
  let mut replacements: std::collections::BTreeMap<usize, String> =
    std::collections::BTreeMap::new();
  for payload_index in &updated_payloads {
    let (payload_line, payload) = &payloads[*payload_index];
    let search_from = payloads
      .iter()
      .map(|(line_index, _)| *line_index)
      .filter(|line_index| line_index < payload_line)
      .max()
      .map_or(0, |previous| previous + 1);
    let marker =
      format!("inspect failed: expected {}, got ", payload.expected).replace("\r\n", "\n");
    let fail_colon = format!("FAIL {}:", payload.name);
    let fail_paren = format!("FAIL {} (", payload.name);
    if let Some(start) = (search_from .. *payload_line).rev().find(|&index| {
      (lines[index].starts_with(&fail_colon) || lines[index].starts_with(&fail_paren))
        && lines[index .. *payload_line].join("\n").contains(&marker)
    }) {
      replacements.insert(start, format!("ok {} (snapshot updated)", payload.name));
      dropped.extend(start .. *payload_line);
    }
  }
  let mut out_lines: Vec<String> = Vec::new();
  for (index, line) in lines.iter().enumerate() {
    if let Some(replacement) = replacements.get(&index) {
      out_lines.push(replacement.clone());
    } else if !dropped.contains(&index) {
      out_lines.push(line.clone());
    }
  }
  if updated > 0
    && let Some(summary_at) = out_lines
      .iter()
      .rposition(|line| parse_summary(line).is_some())
    && let Some((passed, failed)) = parse_summary(&out_lines[summary_at].clone())
  {
    out_lines[summary_at] = format!(
      "{} passed, {} failed",
      passed + updated,
      failed.saturating_sub(updated)
    );
  }
  let mut out = out_lines.join("\n");
  if trailing_newline && !out.is_empty() {
    out.push('\n');
  }
  (out, updated, write_failed)
}

/// Prints a captured runner run's output and returns its exit
/// code — unless the completion summary (human line or JSON
/// report) is missing because the child exited prematurely, which
/// always fails. `--json` keeps stdout last so it stays the single
/// report object; stderr passes through untouched.
fn finish_captured_run(run: &CapturedNodeRun, json: bool) -> ExitCode {
  if json {
    if !run.stderr.is_empty() {
      let _ = std::io::stderr().lock().write_all(run.stderr.as_bytes());
    }
    let _ = std::io::stdout().lock().write_all(run.stdout.as_bytes());
    if !has_json_report(&run.stdout) {
      return report_missing_summary(&run.stderr, true);
    }
  } else {
    let _ = std::io::stdout().lock().write_all(run.stdout.as_bytes());
    if !run.stderr.is_empty() {
      let _ = std::io::stderr().lock().write_all(run.stderr.as_bytes());
    }
    if !has_summary(&run.stdout) {
      return report_missing_summary(&run.stderr, false);
    }
  }
  run.code
}

/// `--json` runs: capture so stdout stays the runner's single JSON
/// report object; stderr passes through untouched and the node's
/// exit code is the result — unless the report is missing (the
/// child exited prematurely), which always fails.
fn run_node_json(runner_path: &Path) -> ExitCode {
  finish_captured_run(&run_node_captured_timeout(runner_path, None), true)
}

/// `--update` runs: capture the runner output, apply snapshot
/// updates from it, and require the completion summary — a run
/// that exited prematurely never counts as an update success.
fn run_snapshot_update(
  runner_path: &Path,
  files: &[DiskFile],
  sites: &[SnapshotSite],
  origin_dir: &Path,
  filter: Option<&str>,
  options: TestOptions,
  doctests: &[Doctest],
) -> ExitCode {
  let (code, stdout, stderr) = run_node_captured(runner_path);
  if !stderr.is_empty() {
    let _ = std::io::stderr().lock().write_all(stderr.as_bytes());
  }
  let probe =
    |site_index: usize, probe_expected: &str, original_name: &str, original_expected: &str| {
      run_snapshot_probe(
        files,
        sites,
        origin_dir,
        filter,
        options,
        site_index,
        probe_expected,
        original_name,
        original_expected,
        doctests,
      )
    };
  let (out, updated, write_failed) =
    apply_snapshot_updates(&stdout, sites, files, origin_dir, Some(&probe));
  let _ = std::io::stdout().lock().write_all(out.as_bytes());
  if write_failed {
    return ExitCode::from(2);
  }
  if !has_summary(&out) {
    return report_missing_summary(&stderr, false);
  }
  if updated > 0 {
    let failed = out
      .lines()
      .rev()
      .find_map(parse_summary)
      .map_or(1, |(_, failed)| failed);
    return if failed == 0 {
      ExitCode::SUCCESS
    } else {
      ExitCode::FAILURE
    };
  }
  code
}

fn run_tests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  origin_dir: &Path,
  filter: Option<&str>,
  options: TestOptions,
) -> ExitCode {
  if options.mutate {
    return crate::mutate::run_mutation_tests(db, files, file_ids, origin_dir, filter, options);
  }
  let original_package = togi_db::Package::new(
    db,
    origin_dir.to_string_lossy().into_owned(),
    file_ids.to_vec(),
  );
  let sites = collect_snapshot_sites(db, original_package, files, file_ids, origin_dir, filter);
  let doctests = collect_doctests(db, files, file_ids, filter);
  let skipped_doctests = collect_skipped_doctests(db, files, file_ids, filter);
  let transformed =
    build_transformed_package_with(files, &sites, origin_dir, options.update, None, &doctests);
  let (eff_db, eff_files, eff_ids): (&togi_db::Database, &[DiskFile], &[togi_db::SourceFile]) =
    transformed
      .as_ref()
      .map_or((db, files, file_ids), |transformed| {
        (&transformed.db, &transformed.files, &transformed.file_ids)
      });
  let package = togi_db::Package::new(
    eff_db,
    origin_dir.to_string_lossy().into_owned(),
    eff_ids.to_vec(),
  );
  let mut sink = DiagSink::Stderr;
  if report_build_gate(eff_db, package, eff_files, eff_ids, origin_dir, &mut sink)
    || report_unhandled_test_effects(eff_db, package, eff_files, eff_ids, filter)
  {
    return ExitCode::FAILURE;
  }
  let temp = match prepare_temp(origin_dir) {
    Ok(temp) => temp,
    Err(code) => return code,
  };
  let entry_rel = eff_files
    .first()
    .map_or("main.tg", |file| file.rel.as_str());
  if let Err(code) = emit_package_and_link(EmitRequest {
    db: eff_db,
    package,
    files: eff_files,
    file_ids: eff_ids,
    entry_rel,
    temp: temp.path(),
    test_mode: true,
    base_dir: origin_dir,
  }) {
    return code;
  }
  let runner = render_runner_with_doctest_skips(
    eff_db,
    package,
    eff_files,
    eff_ids,
    filter,
    options,
    &sites,
    &skipped_doctests,
  );
  let runner_path = temp.path().join("run-tests.mjs");
  if let Err(error) = write_output(&runner_path, &runner) {
    togi_cli::report::print_error(format!("cannot write {}", runner_path.display()), error);
    return ExitCode::from(2);
  }
  if options.update {
    run_snapshot_update(
      &runner_path,
      files,
      &sites,
      origin_dir,
      filter,
      options,
      &doctests,
    )
  } else if options.json {
    run_node_json(&runner_path)
  } else {
    // Captured, not inherited: see finish_captured_run.
    finish_captured_run(&run_node_captured_timeout(&runner_path, None), false)
  }
}

#[cfg(test)]
mod tests {
  use togi_cli::workspace::DiskFile;

  use super::{Doctest, collect_doctests, collect_skipped_doctests, example_bodies};

  fn lines(text: &str) -> Vec<String> {
    text.lines().map(ToOwned::to_owned).collect()
  }

  #[test]
  fn example_bodies_read_fenced_and_inline_forms_only() {
    let fenced = lines("@example\n```\ninspect(add(1, 2), '4')\n```");
    assert_eq!(example_bodies(&fenced), ["inspect(add(1, 2), '4')"]);
    let fenced_lang = lines("@example\n```togi\nlet x = 1\ninspect(x, '1')\n```\n@param a");
    assert_eq!(example_bodies(&fenced_lang), ["let x = 1\ninspect(x, '1')"]);
    let inline = lines("@example inspect(add(1, 2), '4')");
    assert_eq!(example_bodies(&inline), ["inspect(add(1, 2), '4')"]);
    // A caption remainder that does not parse as togi is prose, not
    // a doctest body.
    let caption = lines("@example Usage: add two numbers");
    assert_eq!(example_bodies(&caption), Vec::<String>::new());
    let caption_words = lines("@example add two numbers together");
    assert_eq!(example_bodies(&caption_words), Vec::<String>::new());
    // Prose between a bare tag and a fence is skipped; the fence is
    // still this tag's example.
    let prose_then_fence =
      lines("@example\nHere is how you call it:\n```\ninspect(add(1, 2), '4')\n```");
    assert_eq!(example_bodies(&prose_then_fence), [
      "inspect(add(1, 2), '4')"
    ]);
    // A caption on the tag line likewise does not hide a later fence.
    let caption_then_fence =
      lines("@example Usage: add two numbers\n```\ninspect(add(1, 2), '4')\n```");
    assert_eq!(example_bodies(&caption_then_fence), [
      "inspect(add(1, 2), '4')"
    ]);
    // Unfenced lines after a bare `@example` are prose, even when
    // they look like code: capturing them would generate a doctest
    // out of explanatory text.
    let unfenced = lines("@example\ninspect(add(1, 2), '4')\n@returns sum");
    assert_eq!(example_bodies(&unfenced), Vec::<String>::new());
    let prose = lines("@example\nHere is how you call it:\ninspect(add(1, 2), '4')");
    assert_eq!(example_bodies(&prose), Vec::<String>::new());
    // A fence after blank lines still belongs to the tag.
    let blank_then_fence = lines("@example\n\n```\ninspect(add(1, 2), '4')\n```");
    assert_eq!(example_bodies(&blank_then_fence), [
      "inspect(add(1, 2), '4')"
    ]);
    // Prose after a bare tag does not hide a later example.
    let later = lines("@example\nSome prose.\n@example inspect(add(1, 2), '4')");
    assert_eq!(example_bodies(&later), ["inspect(add(1, 2), '4')"]);
    assert_eq!(
      example_bodies(&lines("Adds two numbers.")),
      Vec::<String>::new()
    );
    assert_eq!(
      example_bodies(&lines("@examples not a tag")),
      Vec::<String>::new()
    );
  }

  #[test]
  fn collect_doctests_finds_examples_through_the_cst() {
    let text = "/**\n * @example\n * ```\n * inspect(add(1, 2), '4')\n * ```\n */\nexport fn add(a: Int, b: Int) -> Int = a + b\n\n/** @example inspect(mul(2, 3), '6') */\nexport fn mul(a: Int, b: Int) -> Int = a * b\n";
    let db = togi_db::Database::default();
    let file_id = togi_db::SourceFile::new(
      &db,
      "m.tg".to_owned(),
      text.to_owned(),
      togi_syntax::FileKind::Tg,
    );
    let files = vec![DiskFile {
      rel: "m.tg".to_owned(),
      text: text.to_owned(),
      kind: togi_syntax::FileKind::Tg,
    }];
    let doctests = collect_doctests(&db, &files, &[file_id], None);
    assert_eq!(doctests.len(), 2);
    assert_eq!(doctests[0].test_name, "sumu_doctest_add_0");
    assert_eq!(doctests[0].body, "inspect(add(1, 2), '4')");
    assert_eq!(doctests[1].test_name, "sumu_doctest_mul_0");
    assert_eq!(doctests[1].body, "inspect(mul(2, 3), '6')");
    // The runner filter matches on the generated test name.
    let filtered = collect_doctests(&db, &files, &[file_id], Some("mul"));
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].test_name, "sumu_doctest_mul_0");
  }

  #[test]
  fn collect_doctests_ignores_prose_after_a_bare_example_tag() {
    // Regression: prose following `@example` must not become a
    // doctest (it would not compile and would fail every test run),
    // while the inline and fenced forms on sibling items still do.
    let text = "/**\n * Adds.\n * @example\n * Here is how you call it:\n * just add the numbers\n */\nexport fn add(a: Int, b: Int) -> Int = a + b\n\n/** @example inspect(mul(2, 3), '6') */\nexport fn mul(a: Int, b: Int) -> Int = a * b\n";
    let db = togi_db::Database::default();
    let file_id = togi_db::SourceFile::new(
      &db,
      "m.tg".to_owned(),
      text.to_owned(),
      togi_syntax::FileKind::Tg,
    );
    let files = vec![DiskFile {
      rel: "m.tg".to_owned(),
      text: text.to_owned(),
      kind: togi_syntax::FileKind::Tg,
    }];
    let doctests = collect_doctests(&db, &files, &[file_id], None);
    assert_eq!(doctests.len(), 1);
    assert_eq!(doctests[0].test_name, "sumu_doctest_mul_0");
    assert_eq!(doctests[0].body, "inspect(mul(2, 3), '6')");
  }

  #[test]
  fn collect_skipped_doctests_names_code_like_spellings() {
    // S13/#71: the three code-like spellings from the repro are
    // collected as named skips (never run, never dropped), while
    // pure prose after a bare tag stays silent and runnable forms
    // on sibling items still collect as doctests.
    let text = "/**\n * @example\n * inspect(add(1, 2), '999')\n */\nexport fn add(a: Int, b: Int) -> Int = a + b\n\n/** @example addEq(1, 2) == 999 */\nexport fn addEq(a: Int, b: Int) -> Int = a + b\n\n/** @example inspect(addProse(1, 2), '999') — wrong on purpose */\nexport fn addProse(a: Int, b: Int) -> Int = a + b\n\n/**\n * @example\n * Here is how you call it:\n * just add the numbers\n */\nexport fn prose(a: Int, b: Int) -> Int = a + b\n\n/** @example inspect(mul(2, 3), '6') */\nexport fn mul(a: Int, b: Int) -> Int = a * b\n";
    let db = togi_db::Database::default();
    let file_id = togi_db::SourceFile::new(
      &db,
      "m.tg".to_owned(),
      text.to_owned(),
      togi_syntax::FileKind::Tg,
    );
    let files = vec![DiskFile {
      rel: "m.tg".to_owned(),
      text: text.to_owned(),
      kind: togi_syntax::FileKind::Tg,
    }];
    let skipped = collect_skipped_doctests(&db, &files, &[file_id], None);
    let names: Vec<&str> = skipped.iter().map(|skip| skip.test_name.as_str()).collect();
    assert_eq!(names, [
      "sumu_doctest_add_0",
      "sumu_doctest_addEq_0",
      "sumu_doctest_addProse_0"
    ]);
    assert!(
      skipped[0].reason.contains("unfenced @example"),
      "{skipped:?}"
    );
    assert!(
      skipped[1].reason.contains("is not a call statement"),
      "{skipped:?}"
    );
    assert!(skipped[2].reason.contains("does not parse"), "{skipped:?}");
    // The runnable sibling still collects, and nothing runs for
    // the skipped spellings.
    let doctests = collect_doctests(&db, &files, &[file_id], None);
    assert_eq!(doctests.len(), 1);
    assert_eq!(doctests[0].test_name, "sumu_doctest_mul_0");
    assert_eq!(
      example_bodies(&lines("@example\ninspect(add(1, 2), '4')")),
      Vec::<String>::new()
    );
  }

  #[test]
  fn transformed_package_appends_doctest_functions() {
    let disk = DiskFile {
      rel: "m.tg".to_owned(),
      text: "export fn add(a: Int, b: Int) -> Int = a + b\n".to_owned(),
      kind: togi_syntax::FileKind::Tg,
    };
    let doctests = vec![Doctest {
      file_index: 0,
      test_name: "sumu_doctest_add_0".to_owned(),
      body: "inspect(add(1, 2), '4')".to_owned(),
    }];
    let transformed = super::build_transformed_package_with(
      std::slice::from_ref(&disk),
      &[],
      std::path::Path::new("."),
      false,
      None,
      &doctests,
    )
    .expect("doctests alone need the transform");
    assert!(
      transformed.files[0]
        .text
        .contains("#[test]\nfn sumu_doctest_add_0() {\ninspect(add(1, 2), '4')\n}")
    );
    // Without sites or doctests there is still nothing to transform.
    assert!(
      super::build_transformed_package_with(
        std::slice::from_ref(&disk),
        &[],
        std::path::Path::new("."),
        false,
        None,
        &[],
      )
      .is_none()
    );
  }

  #[test]
  fn runner_skips_modules_without_tests_or_contracts() {
    // A module with neither `#[test]`s nor a testable contract must
    // not be imported by the runner (its top-level side effects must
    // not run), unless a module that has tests imports it.
    let texts = [
      (
        "main.tg",
        "import * as h from './helper.tg'\n\n#[test]\nfn works() {\n  inspect(h.value(), '1')\n}\n",
      ),
      ("helper.tg", "export fn value() -> Int = 1\n"),
      ("stray.tg", "export fn unused() -> Int = 2\n"),
      (
        "contract.tg",
        "#[requires(n >= 0)]\nexport fn clamped(n: Int) -> Int = n\n",
      ),
    ];
    let db = togi_db::Database::default();
    let files: Vec<DiskFile> = texts
      .iter()
      .map(|(rel, text)| DiskFile {
        rel: (*rel).to_owned(),
        text: (*text).to_owned(),
        kind: togi_syntax::FileKind::Tg,
      })
      .collect();
    let file_ids: Vec<togi_db::SourceFile> = texts
      .iter()
      .map(|(rel, text)| {
        togi_db::SourceFile::new(
          &db,
          (*rel).to_owned(),
          (*text).to_owned(),
          togi_syntax::FileKind::Tg,
        )
      })
      .collect();
    let package = togi_db::Package::new(&db, ".".to_owned(), file_ids.clone());
    let runner = super::render_runner_with_doctest_skips(
      &db,
      package,
      &files,
      &file_ids,
      None,
      super::TestOptions::default(),
      &[],
      &[],
    );
    for kept in ["./main.js", "./helper.js", "./contract.js"] {
      assert!(
        runner.contains(&format!("\"{kept}\"")),
        "runner must import {kept}:\n{runner}"
      );
    }
    assert!(
      !runner.contains("\"./stray.js\""),
      "runner must not import a module with no tests or contracts:\n{runner}"
    );
  }

  #[test]
  fn completion_summary_detection() {
    assert!(super::has_summary("ok a\n2 passed, 0 failed\n"));
    assert!(!super::has_summary("FAIL a: nope\n"));
    assert!(!super::has_summary(""));
    assert!(super::has_json_report(
      "{\"tests\":[],\"passed\":0,\"failed\":0}\n"
    ));
    assert!(!super::has_json_report("FAIL a: nope\n"));
    assert!(!super::has_json_report("{\"tests\":[]}"));
    assert!(!super::has_json_report(""));
    assert_eq!(
      super::premature_exit_during(
        "sumu: test runner exited prematurely during test sneaky (no completion summary)\n"
      ),
      Some("test sneaky")
    );
    assert_eq!(super::premature_exit_during("node: boom\n"), None);
  }
}
