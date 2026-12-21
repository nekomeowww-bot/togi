use std::{
  fmt::Write as _,
  path::{Path, PathBuf},
  process::ExitCode,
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
    collect_contract_tests,
    collect_property_tests,
    render_contract_tests,
    render_prop_tests,
  },
  run::{EmitRequest, emit_package_and_link, prepare_temp, run_node},
};

pub fn test_command(path: &Path, filter: Option<&str>) -> ExitCode {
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
    run_tests(&loaded.db, &files, &file_ids, &common_root, filter)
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
    run_tests(&loaded.db, &sorted_files, &sorted_ids, &common_root, filter)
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

fn render_runner(
  db: &togi_db::Database,
  package: togi_db::Package,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  filter: Option<&str>,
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
  let prop_js = render_prop_tests(&collect_property_tests(db, package, file_ids, filter));
  let contract_js = render_contract_tests(&collect_contract_tests(db, package, file_ids, filter));
  let runner = format!(
    "{prop_js}{contract_js}const filter = {filter_js};\n\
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
                 console.log(`FAIL ${{testName}} (counterexample: ${{meta.displays[i]}})`);\n\
                 break;\n\
               }}\n\
             }} catch (error) {{\n\
               failed += 1;\n\
               caseFailed = true;\n\
               const message = error && error.message ? error.message : String(error);\n\
               console.log(`FAIL ${{testName}} (counterexample: ${{meta.displays[i]}}): ${{message}}`);\n\
               break;\n\
             }}\n\
           }}\n\
           if (!caseFailed) {{\n\
             console.log(`ok ${{testName}} (${{meta.cases.length}} cases)`);\n\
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
           console.log(`FAIL ${{meta.name}} (counterexample: ${{meta.displays[i]}}): ${{message}}`);\n\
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

fn run_tests(
  db: &togi_db::Database,
  files: &[DiskFile],
  file_ids: &[togi_db::SourceFile],
  origin_dir: &Path,
  filter: Option<&str>,
) -> ExitCode {
  let package = togi_db::Package::new(
    db,
    origin_dir.to_string_lossy().into_owned(),
    file_ids.to_vec(),
  );
  let mut sink = DiagSink::Stderr;
  if report_build_gate(db, package, files, file_ids, origin_dir, &mut sink)
    || report_unhandled_test_effects(db, package, files, file_ids, filter)
  {
    return ExitCode::FAILURE;
  }
  let temp = match prepare_temp(origin_dir) {
    Ok(temp) => temp,
    Err(code) => return code,
  };
  let entry_rel = files.first().map_or("main.tg", |file| file.rel.as_str());
  if let Err(code) = emit_package_and_link(EmitRequest {
    db,
    package,
    files,
    file_ids,
    entry_rel,
    temp: temp.path(),
    test_mode: true,
    base_dir: origin_dir,
  }) {
    return code;
  }
  let runner = render_runner(db, package, files, file_ids, filter);
  let runner_path = temp.path().join("run-tests.mjs");
  if let Err(error) = write_output(&runner_path, &runner) {
    togi_cli::report::print_error(format!("cannot write {}", runner_path.display()), error);
    return ExitCode::from(2);
  }
  run_node(&runner_path, &[])
}
