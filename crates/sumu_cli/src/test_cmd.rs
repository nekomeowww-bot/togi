use std::{
  fmt::Write as _,
  fs,
  io::Write as _,
  path::{Component, Path, PathBuf},
  process::{Command as ProcessCommand, ExitCode},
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
  run::{EmitRequest, emit_package_and_link, prepare_temp, run_node},
};

/// Options for `sumu test` beyond the target and name filter.
#[derive(Clone, Copy, Default)]
pub struct TestOptions {
  /// Rewrite inline snapshot literals and `file:` snapshots to the
  /// actual rendered values.
  pub update: bool,
  /// Generate `--fuzz` case counts for property tests.
  pub fuzz: bool,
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

fn report_unhandled_test_effects(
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
      let custom: Vec<String> = row
        .sorted_effects()
        .iter()
        .filter(|app| !app.is_native())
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

#[allow(
  clippy::too_many_lines,
  reason = "the runner is one generated JS program; splitting it would scatter the template"
)]
fn render_runner(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
  options: TestOptions,
  snapshot_sites: &[SnapshotSite],
) -> String {
  let mut imports = String::new();
  for disk in files {
    let js_rel = Path::new(&disk.rel).with_extension("js");
    let _ = writeln!(
      imports,
      "  await import('./{}'),",
      js_rel.to_string_lossy().replace('\\', "/")
    );
  }
  let filter_js = filter.map_or_else(|| "null".to_owned(), json_string);
  let case_count = if options.fuzz {
    FUZZ_CASES
  } else {
    PROPERTY_CASES
  };
  let prop_js = render_prop_tests(&collect_property_tests(
    db, package, file_ids, filter, case_count,
  ));
  let contract_js = render_contract_tests(&collect_contract_tests(db, package, file_ids, filter));
  let fuzz_js = if options.fuzz { "true" } else { "false" };
  let snapshot_update_js = if options.update { "true" } else { "false" };
  let snapshot_expected_js = if options.update {
    let mut by_test: std::collections::BTreeMap<String, Vec<String>> =
      std::collections::BTreeMap::new();
    for site in snapshot_sites {
      let expected = match &site.kind {
        SnapshotKind::Inline { expected, .. } => expected.clone(),
        SnapshotKind::File { .. } => SNAPSHOT_UPDATE_SENTINEL.to_owned(),
      };
      let values = by_test.entry(site.test_name.clone()).or_default();
      if !values.contains(&expected) {
        values.push(expected);
      }
    }
    serde_json::to_string(&by_test).unwrap_or_else(|_| "{}".to_owned())
  } else {
    "{}".to_owned()
  };
  let runner = format!(
    "{prop_js}{contract_js}const filter = {filter_js};\n\
     const fuzz = {fuzz_js};\n\
     const snapshotUpdate = {snapshot_update_js};\n\
     const snapshotExpected = {snapshot_expected_js};\n\
     function emitSnapshotActual(name, message) {{\n\
       if (!snapshotUpdate || typeof message !== 'string') {{ return; }}\n\
       const expecteds = snapshotExpected[name];\n\
       if (!expecteds) {{ return; }}\n\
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
     const modules = [\n{imports}];\n\
     let passed = 0;\n\
     let failed = 0;\n\
     for (const mod of modules) {{\n\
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
           let caseFailed = false;\n\
           for (let i = 0; i < meta.cases.length; i += 1) {{\n\
             try {{\n\
               const result = await fn(...meta.cases[i]);\n\
               if (meta.bool && result === false) {{\n\
                 failed += 1;\n\
                 caseFailed = true;\n\
                 console.log(`FAIL ${{testName}} (counterexample: ${{meta.displays[i]}}) seed: ${{meta.seeds[i]}}`);\n\
                 break;\n\
               }}\n\
             }} catch (error) {{\n\
               failed += 1;\n\
               caseFailed = true;\n\
               const message = error && error.message ? error.message : String(error);\n\
               console.log(`FAIL ${{testName}} (counterexample: ${{meta.displays[i]}}): ${{message}} seed: ${{meta.seeds[i]}}`);\n\
               emitSnapshotActual(testName, message);\n\
               break;\n\
             }}\n\
           }}\n\
           if (!caseFailed) {{\n\
             console.log(fuzz ? `ok ${{testName}} (${{meta.cases.length}} cases, fuzz)` : `ok ${{testName}} (${{meta.cases.length}} cases)`);\n\
             passed += 1;\n\
           }}\n\
           continue;\n\
         }}\n\
         try {{\n\
           await fn();\n\
           console.log(`ok ${{testName}}`);\n\
           passed += 1;\n\
         }} catch (error) {{\n\
           failed += 1;\n\
           const message = error && error.message ? error.message : String(error);\n\
           console.log(`FAIL ${{testName}}: ${{message}}`);\n\
           emitSnapshotActual(testName, message);\n\
         }}\n\
       }}\n\
     }}\n\
     for (const meta of contractTests) {{\n\
       if (filter !== null && !meta.fn.includes(filter)) {{\n\
         continue;\n\
       }}\n\
       if (meta.skip !== null) {{ console.log(`skip ${{meta.name}}: ${{meta.skip}} (no contract cases generated)`); continue; }}\n\
        const fn = modules[meta.module] ? modules[meta.module][meta.fn] : undefined;\n\
       if (typeof fn !== 'function') {{\n\
         continue;\n\
       }}\n\
       let ran = 0;\n\
       let caseFailed = false;\n\
       for (let i = 0; i < meta.cases.length; i += 1) {{\n\
         try {{\n\
           await fn(...meta.cases[i]);\n\
           ran += 1;\n\
         }} catch (error) {{\n\
           const message = error && error.message ? error.message : String(error);\n\
           if (message.includes('contract violation: requires') || message.includes('refinement violation: parameter')) {{\n\
             continue;\n\
           }}\n\
           failed += 1;\n\
           caseFailed = true;\n\
           console.log(`FAIL ${{meta.name}} (counterexample: ${{meta.displays[i]}}): ${{message}} seed: ${{meta.seeds[i]}}`);\n\
           emitSnapshotActual(meta.name, message);\n\
           break;\n\
         }}\n\
       }}\n\
       if (!caseFailed && ran > 0) {{\n\
         console.log(`ok ${{meta.name}} (${{ran}} cases)`);\n\
         passed += 1;\n\
       }} else if (!caseFailed) {{\n\
         failed += 1; console.log(`FAIL ${{meta.name}}: 0 cases ran (all generated cases were skipped by 'requires' or parameter refinements)`);\n\
       }}\n\
     }}\n\
     console.log(`${{passed}} passed, ${{failed}} failed`);\n\
     process.exit(failed === 0 ? 0 : 1);\n"
  );
  runner
}

/// The expected value substituted for a `file:` snapshot while
/// updating (and while the snapshot file is missing): a value no
/// rendered snapshot legitimately equals in practice, so the
/// `inspect` failure surfaces instead of passing.
const SNAPSHOT_UPDATE_SENTINEL: &str = "__sumu_snapshot_update__";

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
enum SnapshotKind {
  Inline {
    /// The decoded expected string.
    expected: String,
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
struct SnapshotSite {
  file_index: usize,
  test_name: String,
  kind: SnapshotKind,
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
/// test function, located through the HIR source map: the callee
/// must resolve to the `inspect` built-in, and the expected/file
/// argument must be a string literal whose CST range is recorded.
#[allow(
  clippy::too_many_lines,
  reason = "one scan over every test body: resolution, classification and range recording belong together"
)]
fn collect_snapshot_sites(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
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
      if !item.is_test {
        continue;
      }
      if filter.is_some_and(|pattern| !item.name.contains(pattern)) {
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
            sites.push(SnapshotSite {
              file_index,
              test_name: item.name.clone(),
              kind: SnapshotKind::File {
                name: name.clone(),
                arg_range,
              },
            });
          }
          continue;
        }
        if positional.len() >= 2
          && let togi_hir::Expr::StringLiteral(expected) = with_map.body.expr(positional[1])
        {
          let range = byte_range(with_map.source_map.expr_range(positional[1]));
          if let Some(literal_text) = disk.text.get(range.0 .. range.1) {
            sites.push(SnapshotSite {
              file_index,
              test_name: item.name.clone(),
              kind: SnapshotKind::Inline {
                expected: expected.clone(),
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
fn snapshot_path(origin_dir: &Path, files: &[DiskFile], site: &SnapshotSite) -> Option<PathBuf> {
  let SnapshotKind::File { name, .. } = &site.kind else {
    return None;
  };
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
  let disk = files.get(site.file_index)?;
  let source_path = origin_dir.join(&disk.rel);
  Some(source_path.parent()?.join(name_path))
}

/// A snapshot file's expected text: the file contents with one
/// trailing newline (the terminator `--update` writes) removed.
fn read_snapshot(path: &Path) -> Option<String> {
  let text = fs::read_to_string(path).ok()?;
  Some(
    text
      .strip_suffix("\r\n")
      .or_else(|| text.strip_suffix('\n'))
      .unwrap_or(&text)
      .to_owned(),
  )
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
      c if c.is_control() => return None,
      c => out.push(c),
    }
  }
  out.push('\'');
  Some(out)
}

/// A package copy whose `file:` snapshot assertions are rewritten
/// to plain inline `inspect(value, '<expected>')` calls: the
/// snapshot contents when present, the update sentinel while
/// updating or when missing. The compiler's `file:` form emits
/// nothing today, so this in-memory rewrite is what makes a plain
/// run compare against the golden and an `--update` run surface
/// the actual value in the failure message.
struct TransformedPackage {
  db: togi_db::Database,
  files: Vec<DiskFile>,
  file_ids: Vec<togi_db::SourceFile>,
}

fn build_transformed_package(
  files: &[DiskFile],
  sites: &[SnapshotSite],
  origin_dir: &Path,
  update: bool,
) -> Option<TransformedPackage> {
  if !sites
    .iter()
    .any(|site| matches!(site.kind, SnapshotKind::File { .. }))
  {
    return None;
  }
  let mut texts: Vec<String> = files.iter().map(|file| file.text.clone()).collect();
  for (file_index, text) in texts.iter_mut().enumerate() {
    let mut edits: Vec<((usize, usize), String)> = Vec::new();
    for site in sites.iter().filter(|site| site.file_index == file_index) {
      let SnapshotKind::File { arg_range, .. } = &site.kind else {
        continue;
      };
      let expected = if update {
        SNAPSHOT_UPDATE_SENTINEL.to_owned()
      } else {
        snapshot_path(origin_dir, files, site)
          .and_then(|path| read_snapshot(&path))
          .unwrap_or_else(|| SNAPSHOT_UPDATE_SENTINEL.to_owned())
      };
      let replacement = quote_togi_string(&expected)
        .unwrap_or_else(|| quote_togi_string(SNAPSHOT_UPDATE_SENTINEL).expect("sentinel quotes"));
      if text.get(arg_range.0 .. arg_range.1).is_some() {
        edits.push((*arg_range, replacement));
      }
    }
    edits.sort_by_key(|(range, _)| std::cmp::Reverse(range.0));
    for ((start, end), replacement) in edits {
      text.replace_range(start .. end, &replacement);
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

/// Runs node capturing stdout/stderr (the `--update` path needs the
/// failure text before printing anything).
fn run_node_captured(path: &Path) -> (ExitCode, String, String) {
  match ProcessCommand::new("node").arg(path).output() {
    Ok(output) => {
      let code = match output.status.code() {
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
      };
      (
        code,
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
      )
    },
    Err(error) => {
      togi_cli::report::print_error("cannot run node".to_owned(), error);
      (ExitCode::from(2), String::new(), String::new())
    },
  }
}

/// Parses a runner summary line `<n> passed, <m> failed`.
fn parse_summary(line: &str) -> Option<(usize, usize)> {
  let (passed, failed) = line.trim().split_once(" passed, ")?;
  let failed = failed.strip_suffix(" failed")?;
  Some((passed.parse().ok()?, failed.parse().ok()?))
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
) -> (String, usize, bool) {
  let lines: Vec<String> = stdout.lines().map(ToOwned::to_owned).collect();
  let trailing_newline = stdout.ends_with('\n') || stdout.is_empty();
  // (line index, decoded side-channel payload) per `inspect` failure.
  let mut payloads: Vec<(usize, SnapshotActualPayload)> = Vec::new();
  for (line_index, line) in lines.iter().enumerate() {
    if let Some(json) = line.strip_prefix(SNAPSHOT_ACTUAL_PREFIX)
      && let Ok(payload) = serde_json::from_str::<SnapshotActualPayload>(json)
    {
      payloads.push((line_index, payload));
    }
  }
  let mut used: Vec<usize> = Vec::new();
  // (payload index, site index)
  let mut matched: Vec<(usize, usize)> = Vec::new();
  for (payload_index, (_, payload)) in payloads.iter().enumerate() {
    for (site_index, site) in sites.iter().enumerate() {
      if used.contains(&site_index) || site.test_name != payload.name {
        continue;
      }
      let expected = match &site.kind {
        SnapshotKind::Inline { expected, .. } => expected.as_str(),
        SnapshotKind::File { .. } => SNAPSHOT_UPDATE_SENTINEL,
      };
      if expected == payload.expected {
        used.push(site_index);
        matched.push((payload_index, site_index));
        break;
      }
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
  // `FAIL` record (which may span lines when the actual does)
  // collapses to one `ok` line. The record ends at its payload
  // line; its start is the first line after the previous payload
  // line that opens the matching `FAIL` for this test.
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
    let marker = format!("inspect failed: expected {}, got ", payload.expected);
    let fail_prefix = format!("FAIL {}", payload.name);
    if let Some(start) = (search_from .. *payload_line)
      .find(|&index| lines[index].starts_with(&fail_prefix) && lines[index].contains(&marker))
    {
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

fn run_tests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  origin_dir: &Path,
  filter: Option<&str>,
  options: TestOptions,
) -> ExitCode {
  let original_package = togi_db::Package::new(
    db,
    origin_dir.to_string_lossy().into_owned(),
    file_ids.to_vec(),
  );
  let sites = collect_snapshot_sites(db, original_package, files, file_ids, filter);
  let transformed = build_transformed_package(files, &sites, origin_dir, options.update);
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
  let runner = render_runner(eff_db, package, eff_files, eff_ids, filter, options, &sites);
  let runner_path = temp.path().join("run-tests.mjs");
  if let Err(error) = write_output(&runner_path, &runner) {
    togi_cli::report::print_error(format!("cannot write {}", runner_path.display()), error);
    return ExitCode::from(2);
  }
  if options.update {
    let (code, stdout, stderr) = run_node_captured(&runner_path);
    if !stderr.is_empty() {
      let _ = std::io::stderr().lock().write_all(stderr.as_bytes());
    }
    let (out, updated, write_failed) = apply_snapshot_updates(&stdout, &sites, files, origin_dir);
    let _ = std::io::stdout().lock().write_all(out.as_bytes());
    if write_failed {
      return ExitCode::from(2);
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
  } else {
    run_node(&runner_path, &[])
  }
}
