//! Shadow TypeScript checking (ADR-0019, slice A): run tsrs in-process
//! over a generated shadow `.ts` file and read the results back.
//!
//! The shadow file lives only in an overlay file system: tsrs's bundled
//! TypeScript libraries (`lib.es*.d.ts`, `lib.dom.d.ts`) and the real
//! files under `project_root` (`node_modules`, `@types/*`) come from
//! disk, while the shadow source (and any virtual sibling `.d.ts`
//! files for local togi modules) are served from memory. Semantic
//! diagnostics are collected for the shadow file only, and each named
//! probe binding's type is projected to [`ProjectedType`].

use std::{
  collections::{HashMap, HashSet},
  path::Path,
  sync::Arc,
  time::SystemTime,
};

use tsrs_ast::Node;
use tsrs_checker::{Checker, ObjectFlags, Type, TypeFlags};
use tsrs_compiler::{Context, ProgramOptions, new_compiler_host, new_program};
use tsrs_core::{
  CompilerOptions,
  ModuleKind,
  ModuleResolutionKind,
  P,
  ScriptTarget,
  Tristate,
  tspath::ComparePathsOptions,
};
use tsrs_tsoptions::new_parsed_command_line;
use tsrs_vfs::{Entries, FS, FileInfo, FileMode, bundled, osvfs};

/// One request to check a generated shadow TypeScript file against the
/// project rooted at `project_root`.
pub struct ShadowCheckRequest<'a> {
  /// Directory holding `node_modules` and any real sibling files.
  pub project_root: &'a Path,
  /// Name of the virtual shadow file, relative to `project_root`
  /// (for example `__togi_shadow__.ts`).
  pub virtual_file_name: &'a str,
  /// The shadow file's TypeScript source.
  pub source: &'a str,
  /// Binding names declared in `source` (for example
  /// `const __togi_probe_0 = ...`) whose types should be projected.
  pub probes: &'a [String],
  /// Extra virtual files served alongside the shadow file, as
  /// `(name relative to project_root, source)` pairs, for example
  /// `("./local.d.ts", "...")` for a local togi module.
  pub sibling_files: &'a [(&'a str, &'a str)],
}

/// A semantic diagnostic from the shadow file, with a byte range and
/// 1-based line/column into [`ShadowCheckRequest::source`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShadowDiagnostic {
  /// TypeScript error code (for example `2345` for TS2345).
  pub code: u32,
  /// The localized diagnostic message.
  pub message: String,
  /// Byte offset of the start of the span in the shadow source.
  pub start: usize,
  /// Byte offset of the end of the span in the shadow source.
  pub end: usize,
  /// 1-based line of `start`.
  pub line: u32,
  /// 1-based column (in bytes from the line start) of `start`.
  pub column: u32,
}

/// A TypeScript type projected into the subset togi can represent.
///
/// Anything outside the subset (records, functions, classes, untagged
/// unions, conditional/mapped types, ...) is [`ProjectedType::Extern`];
/// `any` and `unknown` are [`ProjectedType::Unknown`] (ADR-0004).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ProjectedType {
  /// `string` (including string literals).
  String,
  /// `number` (including number literals).
  Number,
  /// `bigint`.
  BigInt,
  /// `boolean`.
  Bool,
  /// `void` (and a bare `undefined`).
  Void,
  /// `never`.
  Never,
  /// `any` or `unknown` (ADR-0004), or a probe that was not found.
  Unknown,
  /// `Array<T>` / `readonly T[]` / `T[]`.
  Array(Box<Self>),
  /// `T | undefined` / `T | null`.
  Option(Box<Self>),
  /// `Promise<T>` (and `PromiseLike<T>`).
  Promise(Box<Self>),
  /// `Map<K, V>`.
  Map(Box<Self>, Box<Self>),
  /// `Set<T>`.
  Set(Box<Self>),
  /// A tuple type `[A, B, ...]`.
  Tuple(Vec<Self>),
  /// Any other (extern) type.
  Extern,
}

/// The outcome of [`check_shadow_ts`].
pub struct ShadowCheckResult {
  /// Semantic diagnostics for the shadow file only, in source order.
  pub diagnostics: Vec<ShadowDiagnostic>,
  /// `(probe name, projected type)` in the order probes were requested.
  /// A probe with no matching binding projects to `Unknown`.
  pub probe_types: Vec<(String, ProjectedType)>,
}

/// Checks `req.source` as shadow TypeScript against the real project
/// at `project_root`, using tsrs in-process.
///
/// Each call builds a fresh TypeScript program over the bundled
/// libraries plus `project_root/node_modules`; there is no caching
/// between calls in this slice.
#[must_use]
pub fn check_shadow_ts(req: &ShadowCheckRequest<'_>) -> ShadowCheckResult {
  let root = normalized_root(req.project_root);
  let shadow_path = join_virtual(&root, req.virtual_file_name);

  let mut files: HashMap<String, String> = HashMap::new();
  files.insert(shadow_path.clone(), req.source.to_owned());
  for (name, text) in req.sibling_files {
    files.insert(join_virtual(&root, name), (*text).to_owned());
  }
  let fs: Arc<dyn FS> = Arc::new(OverlayFs::new(files));
  let host = new_compiler_host(
    &root,
    Arc::clone(&fs),
    &bundled::lib_path(),
    None,
    None,
    None,
  );

  // When `@types/node` is installed, include it explicitly: with
  // `types: ["node"]` the ambient `node:*` module declarations and
  // globals (`process`, `Buffer`, …) resolve from the real package
  // instead of failing as uninstalled. `typeRoots` points at the
  // `@types` directory that holds it.
  let (types, type_roots) = node_types_root(Path::new(&root)).map_or((None, None), |types_dir| {
    (Some(vec!["node".to_owned()]), Some(vec![types_dir]))
  });
  let options = CompilerOptions {
    strict: Tristate::True,
    strict_null_checks: Tristate::True,
    no_implicit_any: Tristate::True,
    strict_function_types: Tristate::True,
    no_implicit_this: Tristate::True,
    no_emit: Tristate::True,
    skip_lib_check: Tristate::True,
    target: ScriptTarget::ES2022,
    module: ModuleKind::ES_NEXT,
    module_resolution: ModuleResolutionKind::BUNDLER,
    lib: Some(vec!["es2022".to_owned(), "dom".to_owned()]),
    types,
    type_roots,
    ..CompilerOptions::default()
  };
  let parsed = new_parsed_command_line(
    P::new(options),
    vec![shadow_path.clone()],
    Vec::new(),
    ComparePathsOptions {
      use_case_sensitive_file_names: true,
      current_directory: root.clone(),
    },
  );

  let ctx = Context::default();
  let program = match new_program(&ctx, ProgramOptions::new(P::new(parsed), host)) {
    Ok(program) => program,
    Err(error) => return failed(&format!("failed to create TypeScript program: {error:?}")),
  };
  program.bind_source_files();
  let Some(file) = program.get_source_file(&shadow_path) else {
    return failed("shadow file is not in the TypeScript program");
  };

  let diagnostics = program
    .get_semantic_diagnostics(&ctx, Some(file))
    .iter()
    .filter(|diagnostic| diagnostic.file() == Some(file))
    .map(|diagnostic| shadow_diagnostic(diagnostic, req.source))
    .collect();

  let mut probe_nodes: HashMap<String, P<Node>> = HashMap::new();
  for &statement in file.statements().nodes() {
    collect_probes(statement, req.probes, &mut probe_nodes);
  }

  let mut checker = program.get_type_checker(&ctx);
  let mut probe_types = Vec::with_capacity(req.probes.len());
  for probe in req.probes {
    let projected = probe_nodes
      .get(probe.as_str())
      .map_or(ProjectedType::Unknown, |&node| {
        let ty = checker.get_type_at_location(node);
        project_type(&mut checker, ty, 0)
      });
    probe_types.push((probe.clone(), projected));
  }
  drop(checker);

  ShadowCheckResult {
    diagnostics,
    probe_types,
  }
}

/// The result for a request that could not build a program at all: no
/// probes resolved, one synthetic diagnostic at the shadow start.
fn failed(message: &str) -> ShadowCheckResult {
  ShadowCheckResult {
    diagnostics: vec![ShadowDiagnostic {
      code: 0,
      message: message.to_owned(),
      start: 0,
      end: 0,
      line: 1,
      column: 1,
    }],
    probe_types: Vec::new(),
  }
}

/// The `@types` directory holding an installed `@types/node` at or
/// above `root` (forward slashes), if any.
fn node_types_root(root: &Path) -> Option<String> {
  let mut current: Option<&Path> = Some(root);
  while let Some(dir) = current {
    let types_dir = dir.join("node_modules").join("@types");
    if types_dir.join("node").is_dir() {
      return Some(types_dir.to_string_lossy().replace('\\', "/"));
    }
    current = dir.parent();
  }
  None
}

/// `project_root` as a forward-slash path string, canonicalized when
/// it exists so symlinked roots match the paths tsrs resolves.
fn normalized_root(root: &Path) -> String {
  let path = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
  path.to_string_lossy().replace('\\', "/")
}

/// `name` (relative, or absolute) joined under `root`, forward slashes.
fn join_virtual(root: &str, name: &str) -> String {
  let name = name.replace('\\', "/");
  if name.starts_with('/') || name.contains("://") {
    return name;
  }
  let name = name.strip_prefix("./").unwrap_or(&name);
  format!("{root}/{name}")
}

/// Line/column (1-based) of byte `start` in `source`.
fn line_column(source: &str, start: usize) -> (u32, u32) {
  let upto = &source.as_bytes()[.. start.min(source.len())];
  let (mut line, mut column) = (1_u32, 1_u32);
  for &byte in upto {
    if byte == b'\n' {
      line += 1;
      column = 1;
    } else {
      column += 1;
    }
  }
  (line, column)
}

fn shadow_diagnostic(diagnostic: &tsrs_ast::Diagnostic, source: &str) -> ShadowDiagnostic {
  let start = diagnostic.pos().map_or(0, |pos| pos as usize);
  let end = diagnostic.end().map_or(start, |end| end as usize);
  let (line, column) = line_column(source, start);
  let mut message = diagnostic.localize();
  for chained in diagnostic.message_chain() {
    message.push_str(": ");
    message.push_str(&chained.localize());
  }
  ShadowDiagnostic {
    code: u32::try_from(diagnostic.code()).unwrap_or(0),
    message,
    start,
    end,
    line,
    column,
  }
}

/// Records the name node of each variable declaration whose name is a
/// requested probe, recursing into nested statements.
fn collect_probes(node: P<Node>, probes: &[String], out: &mut HashMap<String, P<Node>>) {
  if tsrs_ast::generated::is_variable_declaration(node) {
    let name = node.as_variable_declaration().name;
    let text = tsrs_scanner::get_text_of_node(name);
    if probes.iter().any(|probe| probe == &text) {
      out.entry(text).or_insert(name);
    }
  }
  node.for_each_child(&mut |child| {
    collect_probes(child, probes, out);
    false
  });
}

const MAX_DEPTH: usize = 16;

/// Projects a tsrs type to [`ProjectedType`]; see that enum for the
/// mapping. Depth-capped so recursive types terminate as `Extern`.
fn project_type(checker: &mut Checker, ty: P<Type>, depth: usize) -> ProjectedType {
  if depth > MAX_DEPTH {
    return ProjectedType::Extern;
  }
  let flags = ty.flags();
  if flags.intersects(TypeFlags::Any | TypeFlags::Unknown) {
    return ProjectedType::Unknown;
  }
  if flags.intersects(TypeFlags::Never) {
    return ProjectedType::Never;
  }
  if flags.intersects(TypeFlags::StringLike) {
    return ProjectedType::String;
  }
  if flags.intersects(TypeFlags::NumberLike) {
    return ProjectedType::Number;
  }
  if flags.intersects(TypeFlags::BigIntLike) {
    return ProjectedType::BigInt;
  }
  if flags.intersects(TypeFlags::BooleanLike) {
    return ProjectedType::Bool;
  }
  if flags.intersects(TypeFlags::Union) {
    return project_union(checker, ty, depth);
  }
  if flags.intersects(TypeFlags::Void | TypeFlags::Undefined | TypeFlags::Null) {
    return ProjectedType::Void;
  }
  if flags.intersects(TypeFlags::TypeParameter) {
    return checker
      .get_constraint_of_type_parameter_exported(ty)
      .map_or(ProjectedType::Unknown, |constraint| {
        project_type(checker, constraint, depth + 1)
      });
  }
  if flags.intersects(TypeFlags::Object) {
    return project_object(checker, ty, depth);
  }
  ProjectedType::Extern
}

fn project_union(checker: &mut Checker, ty: P<Type>, depth: usize) -> ProjectedType {
  let members: Vec<P<Type>> = ty.types().to_vec();
  let non_nullish: Vec<P<Type>> = members
    .iter()
    .copied()
    .filter(|member| {
      !member
        .flags()
        .intersects(TypeFlags::Undefined | TypeFlags::Null | TypeFlags::Void)
    })
    .collect();
  if non_nullish.is_empty() {
    return ProjectedType::Void;
  }
  if non_nullish.len() == 1 && non_nullish.len() < members.len() {
    return ProjectedType::Option(Box::new(project_type(checker, non_nullish[0], depth + 1)));
  }
  if non_nullish.iter().all(|member| {
    member
      .flags()
      .intersects(TypeFlags::BooleanLiteral | TypeFlags::Boolean)
  }) {
    return ProjectedType::Bool;
  }
  // Any other union (literal unions, untagged object unions, ...) has
  // no single `ProjectedType`; it stays an extern type this slice.
  ProjectedType::Extern
}

fn project_object(checker: &mut Checker, ty: P<Type>, depth: usize) -> ProjectedType {
  let object_flags = ty.object_flags();
  if !object_flags.intersects(ObjectFlags::Reference) {
    return ProjectedType::Extern;
  }
  if ty
    .target()
    .is_some_and(|target| target.object_flags().intersects(ObjectFlags::Tuple))
  {
    let elements: Vec<P<Type>> = checker.get_type_arguments(ty).to_vec();
    return ProjectedType::Tuple(
      elements
        .iter()
        .map(|&element| project_type(checker, element, depth + 1))
        .collect(),
    );
  }
  let Some(name) = type_symbol_name(ty) else {
    return ProjectedType::Extern;
  };
  let arguments: Vec<P<Type>> = checker.get_type_arguments(ty).to_vec();
  let mut argument = |index: usize| {
    arguments.get(index).map_or(ProjectedType::Unknown, |&arg| {
      project_type(checker, arg, depth + 1)
    })
  };
  match name.as_str() {
    "Array" | "ReadonlyArray" => ProjectedType::Array(Box::new(argument(0))),
    "Promise" | "PromiseLike" => ProjectedType::Promise(Box::new(argument(0))),
    "Map" | "ReadonlyMap" => ProjectedType::Map(Box::new(argument(0)), Box::new(argument(1))),
    "Set" | "ReadonlySet" => ProjectedType::Set(Box::new(argument(0))),
    _ => ProjectedType::Extern,
  }
}

/// The name of the type `ty` refers to (through its reference target,
/// or its alias), if any.
fn type_symbol_name(ty: P<Type>) -> Option<String> {
  if let Some(alias) = ty.alias()
    && let Some(symbol) = alias.symbol()
  {
    return Some(symbol.name().to_owned());
  }
  let target = if ty.object_flags().intersects(ObjectFlags::Reference) {
    ty.target().unwrap_or(ty)
  } else {
    ty
  };
  target
    .symbol()
    .or_else(|| ty.symbol())
    .map(|symbol| symbol.name().to_owned())
}

/// Overlay file system: virtual shadow/sibling sources from memory,
/// everything else from tsrs's bundled libraries over the OS files.
struct OverlayFs {
  files: HashMap<String, String>,
  directories: HashSet<String>,
  inner: Arc<dyn FS>,
}

impl OverlayFs {
  fn new(files: HashMap<String, String>) -> Self {
    let mut directories = HashSet::new();
    for path in files.keys() {
      let mut dir = path.rsplit_once('/').map(|(parent, _)| parent);
      while let Some(parent) = dir {
        if parent.is_empty() {
          break;
        }
        directories.insert(parent.to_owned());
        dir = parent.rsplit_once('/').map(|(grandparent, _)| grandparent);
      }
    }
    Self {
      files,
      directories,
      inner: Arc::new(bundled::wrap_fs(osvfs::fs())),
    }
  }
}

impl FS for OverlayFs {
  fn use_case_sensitive_file_names(&self) -> bool {
    self.inner.use_case_sensitive_file_names()
  }

  fn file_exists(&self, path: &str) -> bool {
    self.files.contains_key(path) || self.inner.file_exists(path)
  }

  fn read_file(&self, path: &str) -> Option<String> {
    self
      .files
      .get(path)
      .cloned()
      .or_else(|| self.inner.read_file(path))
  }

  fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
    self.inner.write_file(path, data)
  }

  fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
    self.inner.append_file(path, data)
  }

  fn remove(&self, path: &str) -> Result<(), String> {
    self.inner.remove(path)
  }

  fn chtimes(&self, path: &str, a_time: SystemTime, m_time: SystemTime) -> Result<(), String> {
    self.inner.chtimes(path, a_time, m_time)
  }

  fn directory_exists(&self, path: &str) -> bool {
    self.directories.contains(path) || self.inner.directory_exists(path)
  }

  fn get_accessible_entries(&self, path: &str) -> Entries {
    let mut entries = self.inner.get_accessible_entries(path);
    for file in self.files.keys() {
      if let Some((parent, name)) = file.rsplit_once('/')
        && parent == path
        && !entries.files.iter().any(|existing| existing == name)
      {
        entries.files.push(name.to_owned());
      }
    }
    entries
  }

  fn stat(&self, path: &str) -> Option<FileInfo> {
    self.files.get(path).map_or_else(
      || self.inner.stat(path),
      |text| {
        Some(FileInfo {
          name: path.rsplit('/').next().unwrap_or(path).to_owned(),
          size: i64::try_from(text.len()).unwrap_or(i64::MAX),
          mode: FileMode::Perm,
          mod_time: None,
        })
      },
    )
  }

  fn realpath(&self, path: &str) -> String {
    if self.files.contains_key(path) {
      path.to_owned()
    } else {
      self.inner.realpath(path)
    }
  }
}
