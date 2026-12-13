//! The `togi` compiler CLI.

use std::{
  fs,
  path::{Path, PathBuf},
  process::ExitCode,
};

use clap::{Parser, Subcommand};
use togi_syntax::{FileKind, parse};

#[derive(Parser)]
#[command(name = "togi", version, about = "The togi compiler")]
struct Cli {
  #[command(subcommand)]
  command: Command,
}

#[derive(Subcommand)]
enum Command {
  /// Parse a `.tg` / `.tgx` file and print its syntax tree. Diagnostics go to
  /// stderr; the exit code is 1 when there are any.
  Parse {
    /// The file to parse.
    file: PathBuf,
  },
  /// Compile a `.tg` file to JavaScript. Diagnostics go to stderr; the exit
  /// code is 1 when there are any, 2 on usage or I/O errors.
  Build {
    /// The `.tg` file to compile.
    file: PathBuf,
    /// Write `<name>.js` (and its source map) here instead of next to the
    /// source file.
    #[arg(long)]
    out_dir: Option<PathBuf>,
  },
}

fn main() -> ExitCode {
  match Cli::parse().command {
    Command::Parse { file } => parse_file(&file),
    Command::Build { file, out_dir } => build_file(&file, out_dir.as_deref()),
  }
}

fn build_file(file: &Path, out_dir: Option<&Path>) -> ExitCode {
  let Some(file_kind) = file
    .extension()
    .and_then(|it| it.to_str())
    .and_then(FileKind::from_extension)
  else {
    eprintln!("error: {} is not a .tg or .tgx file", file.display());
    return ExitCode::from(2);
  };
  let source = match fs::read_to_string(file) {
    Ok(source) => source,
    Err(error) => {
      eprintln!("error: cannot read {}: {error}", file.display());
      return ExitCode::from(2);
    },
  };
  // Package-relative path: diagnostics and source maps name the file by its
  // file name only, never by a host path.
  let file_name = file
    .file_name()
    .and_then(|name| name.to_str())
    .unwrap_or("main.tg")
    .to_owned();
  let db = togi_db::Database::default();
  let source_file = togi_db::SourceFile::new(&db, file_name.clone(), source.clone(), file_kind);
  // A single file is a one-file package (ADR-0035 inputs).
  let _package = togi_db::Package::new(&db, String::new(), vec![source_file]);

  let diagnostics = togi_hir::module_diagnostics(&db, source_file);
  if !diagnostics.is_empty() {
    for diagnostic in &diagnostics {
      eprint!("{}", diagnostic.render(&file_name, &source));
    }
    return ExitCode::FAILURE;
  }
  let togi_codegen::EmitOutput { code, source_map } = togi_codegen::emit_js(&db, source_file);
  let Some(code) = code else {
    eprintln!("error: internal error: emission produced no code for {file_name}");
    return ExitCode::from(2);
  };
  let out_dir = out_dir.map_or_else(
    || {
      file
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf)
    },
    Path::to_path_buf,
  );
  if let Err(error) = fs::create_dir_all(&out_dir) {
    eprintln!("error: cannot create {}: {error}", out_dir.display());
    return ExitCode::from(2);
  }
  let stem = file
    .file_stem()
    .and_then(|name| name.to_str())
    .unwrap_or("main");
  let js_path = out_dir.join(format!("{stem}.js"));
  if let Err(error) = fs::write(&js_path, &code) {
    eprintln!("error: cannot write {}: {error}", js_path.display());
    return ExitCode::from(2);
  }
  if let Some(source_map) = source_map {
    let map_path = out_dir.join(format!("{stem}.js.map"));
    if let Err(error) = fs::write(&map_path, source_map) {
      eprintln!("error: cannot write {}: {error}", map_path.display());
      return ExitCode::from(2);
    }
  }
  ExitCode::SUCCESS
}

fn parse_file(file: &PathBuf) -> ExitCode {
  let Some(file_kind) = file
    .extension()
    .and_then(|it| it.to_str())
    .and_then(FileKind::from_extension)
  else {
    eprintln!("error: {} is not a .tg or .tgx file", file.display());
    return ExitCode::from(2);
  };
  let source = match fs::read_to_string(file) {
    Ok(source) => source,
    Err(error) => {
      eprintln!("error: cannot read {}: {error}", file.display());
      return ExitCode::from(2);
    },
  };
  let parse = parse(&source, file_kind);
  println!("{:#?}", parse.syntax());
  let path = file.display().to_string();
  for diagnostic in parse.diagnostics() {
    eprint!("{}", diagnostic.render(&path, &source));
  }
  if parse.has_errors() {
    ExitCode::FAILURE
  } else {
    ExitCode::SUCCESS
  }
}
