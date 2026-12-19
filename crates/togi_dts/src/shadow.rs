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
  path::{Path, PathBuf},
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
  collections::OrderedMap,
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

  // The project's nearest `tsconfig.json` (walking up from
  // `project_root`, stopping at the filesystem root or a
  // `node_modules` boundary) overrides the hardcoded defaults for
  // `lib`, `types`, `typeRoots`, `baseUrl`, and `paths`; anything it
  // does not set keeps the bundled `es2022`/`dom` libraries and the
  // `@types/node` auto-discovery below.
  let tsconfig = load_tsconfig(Path::new(&root));
  let node_root = node_types_root(Path::new(&root));
  let (types, type_roots) = shadow_types(tsconfig.as_ref(), node_root.as_deref());
  let lib = tsconfig
    .as_ref()
    .and_then(|config| config.lib.clone())
    .unwrap_or_else(|| vec!["es2022".to_owned(), "dom".to_owned()]);
  let paths = tsconfig.as_ref().and_then(|config| {
    config.paths.as_ref().map(|entries| {
      let mut map: OrderedMap<String, Option<Vec<String>>> = OrderedMap::default();
      for (pattern, substitutions) in entries {
        map.insert(pattern.clone(), Some(substitutions.clone()));
      }
      Arc::new(map)
    })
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
    lib: Some(lib),
    types,
    type_roots,
    base_url: tsconfig
      .as_ref()
      .and_then(|config| config.base_url.clone())
      .unwrap_or_default(),
    paths,
    paths_base_path: tsconfig
      .as_ref()
      .map_or_else(String::new, |config| config.paths_base_path.clone()),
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

/// The `types`/`typeRoots` pair for the shadow program: explicit
/// tsconfig values win; otherwise, when `@types/node` is installed
/// (and reachable from any explicit `typeRoots`), include it
/// explicitly so the ambient `node:*` declarations and globals
/// (`process`, `Buffer`, …) resolve from the real package instead of
/// failing as uninstalled. `typeRoots` points at the `@types`
/// directory that holds it.
fn shadow_types(
  tsconfig: Option<&TsconfigOptions>,
  node_root: Option<&str>,
) -> (Option<Vec<String>>, Option<Vec<String>>) {
  let explicit_roots = tsconfig.and_then(|config| config.type_roots.clone());
  let type_roots = explicit_roots
    .clone()
    .or_else(|| node_root.map(|dir| vec![dir.to_owned()]));
  let explicit_types = tsconfig.and_then(|config| config.types.clone());
  let types = explicit_types.or_else(|| {
    let node_reachable = node_root.is_some()
      && explicit_roots.as_ref().is_none_or(|roots| {
        roots
          .iter()
          .any(|root| Path::new(root).join("node").is_dir())
      });
    node_reachable.then(|| vec!["node".to_owned()])
  });
  (types, type_roots)
}

/// The subset of a project's `tsconfig.json` `compilerOptions` the
/// shadow checker honors. Paths are resolved against the config
/// file's directory (forward slashes); `paths` substitutions stay
/// as written, resolved by tsrs against `paths_base_path`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TsconfigOptions {
  lib: Option<Vec<String>>,
  types: Option<Vec<String>>,
  type_roots: Option<Vec<String>>,
  base_url: Option<String>,
  paths: Option<Vec<(String, Vec<String>)>>,
  paths_base_path: String,
}

/// Finds the nearest `tsconfig.json` at or above `start` (a
/// directory, or a file whose parent directory), stopping at the
/// filesystem root or a `node_modules` boundary.
fn find_tsconfig(start: &Path) -> Option<PathBuf> {
  let start_dir: &Path = if start.is_file() {
    start.parent()?
  } else {
    start
  };
  for dir in start_dir.ancestors() {
    if dir.file_name().is_some_and(|name| name == "node_modules") {
      break;
    }
    let candidate = dir.join("tsconfig.json");
    if candidate.is_file() {
      return Some(candidate);
    }
  }
  None
}

/// Loads the nearest `tsconfig.json` at or above `start`, if any
/// parses. An unreadable or malformed config is ignored (the
/// hardcoded defaults then apply, as before tsconfig support).
fn load_tsconfig(start: &Path) -> Option<TsconfigOptions> {
  let config_path = find_tsconfig(start)?;
  let text = std::fs::read_to_string(&config_path).ok()?;
  let config_dir = config_path.parent()?;
  parse_tsconfig_text(&text, config_dir)
}

/// Parses the honoured `compilerOptions` fields out of `text`
/// (JSONC: comments and trailing commas tolerated), resolving
/// `typeRoots`/`baseUrl` against `config_dir`.
fn parse_tsconfig_text(text: &str, config_dir: &Path) -> Option<TsconfigOptions> {
  let value = parse_jsonc(text)?;
  let root = value.as_object()?;
  let options = object_get(root, "compilerOptions")?.as_object()?;
  let resolve = |candidate: &str| resolve_config_path(config_dir, candidate);
  let type_roots = object_get(options, "typeRoots")
    .and_then(JsonValue::as_string_array)
    .map(|roots| roots.iter().map(|root| resolve(root)).collect::<Vec<_>>());
  let base_url = object_get(options, "baseUrl")
    .and_then(JsonValue::as_str)
    .map(resolve);
  let paths = object_get(options, "paths")
    .and_then(JsonValue::as_object)
    .map(|entries| {
      entries
        .iter()
        .filter_map(|(pattern, substitutions)| {
          substitutions
            .as_string_array()
            .map(|subs| (pattern.clone(), subs))
        })
        .collect()
    });
  // `paths` substitutions are relative to `baseUrl` when set, and
  // to the config file's directory otherwise (TypeScript semantics,
  // which tsrs applies via `paths_base_path`).
  let paths_base_path = base_url
    .clone()
    .unwrap_or_else(|| forward_slashes(config_dir));
  Some(TsconfigOptions {
    lib: object_get(options, "lib").and_then(JsonValue::as_string_array),
    types: object_get(options, "types").and_then(JsonValue::as_string_array),
    type_roots,
    base_url,
    paths,
    paths_base_path,
  })
}

/// `value` resolved against `dir` when relative, as a forward-slash
/// path string.
fn resolve_config_path(dir: &Path, value: &str) -> String {
  let value = value.replace('\\', "/");
  if value.starts_with('/')
    || value
      .get(1 .. 3)
      .is_some_and(|drive| drive == ":/" || drive == ":\\")
  {
    return value;
  }
  let mut relative = value.as_str();
  while let Some(rest) = relative.strip_prefix("./") {
    relative = rest;
  }
  if relative.is_empty() || relative == "." {
    return forward_slashes(dir);
  }
  forward_slashes(&dir.join(relative))
}

fn forward_slashes(path: &Path) -> String {
  path.to_string_lossy().replace('\\', "/")
}

/// A JSON value, just enough of JSONC for `tsconfig.json` parsing.
#[derive(Clone, Debug, PartialEq)]
enum JsonValue {
  Null,
  Bool,
  Number,
  String(String),
  Array(Vec<Self>),
  Object(Vec<(String, Self)>),
}

impl JsonValue {
  fn as_object(&self) -> Option<&[(String, Self)]> {
    match self {
      Self::Object(entries) => Some(entries),
      _ => None,
    }
  }

  fn as_str(&self) -> Option<&str> {
    match self {
      Self::String(text) => Some(text),
      _ => None,
    }
  }

  fn as_string_array(&self) -> Option<Vec<String>> {
    match self {
      Self::Array(items) => items
        .iter()
        .map(|item| item.as_str().map(ToOwned::to_owned))
        .collect(),
      _ => None,
    }
  }
}

fn object_get<'a>(object: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
  object
    .iter()
    .rev()
    .find(|(name, _)| name == key)
    .map(|(_, value)| value)
}

/// Parses JSONC text (comments and trailing commas tolerated).
fn parse_jsonc(text: &str) -> Option<JsonValue> {
  let cleaned = strip_trailing_commas(&strip_jsonc_comments(text));
  let chars: Vec<char> = cleaned.chars().collect();
  let mut parser = JsonParser {
    chars: &chars,
    pos: 0,
  };
  let value = parser.parse_value()?;
  parser.skip_whitespace();
  (parser.pos == chars.len()).then_some(value)
}

/// Removes `//` and `/* … */` comments outside string literals.
fn strip_jsonc_comments(text: &str) -> String {
  let chars: Vec<char> = text.chars().collect();
  let mut out = String::with_capacity(text.len());
  let mut index = 0_usize;
  let mut in_string = false;
  while index < chars.len() {
    let ch = chars[index];
    if in_string {
      out.push(ch);
      if ch == '\\' && index + 1 < chars.len() {
        out.push(chars[index + 1]);
        index += 2;
        continue;
      }
      if ch == '"' {
        in_string = false;
      }
      index += 1;
      continue;
    }
    if ch == '"' {
      in_string = true;
      out.push(ch);
      index += 1;
    } else if ch == '/' && chars.get(index + 1) == Some(&'/') {
      while index < chars.len() && chars[index] != '\n' {
        index += 1;
      }
    } else if ch == '/' && chars.get(index + 1) == Some(&'*') {
      index += 2;
      while index + 1 < chars.len() && !(chars[index] == '*' && chars[index + 1] == '/') {
        index += 1;
      }
      index = (index + 2).min(chars.len());
    } else {
      out.push(ch);
      index += 1;
    }
  }
  out
}

/// Removes commas that precede a closing `]` or `}` outside string
/// literals.
fn strip_trailing_commas(text: &str) -> String {
  let chars: Vec<char> = text.chars().collect();
  let mut out = String::with_capacity(text.len());
  let mut in_string = false;
  let mut escaped = false;
  for index in 0 .. chars.len() {
    let ch = chars[index];
    if in_string {
      out.push(ch);
      if escaped {
        escaped = false;
      } else if ch == '\\' {
        escaped = true;
      } else if ch == '"' {
        in_string = false;
      }
      continue;
    }
    if ch == '"' {
      in_string = true;
      out.push(ch);
    } else if ch == ',' {
      let next = chars[index + 1 ..]
        .iter()
        .find(|next| !next.is_whitespace())
        .copied();
      if !matches!(next, Some(']' | '}')) {
        out.push(ch);
      }
    } else {
      out.push(ch);
    }
  }
  out
}

/// A tiny recursive-descent JSON parser over pre-cleaned text.
struct JsonParser<'a> {
  chars: &'a [char],
  pos: usize,
}

impl JsonParser<'_> {
  fn skip_whitespace(&mut self) {
    while self
      .chars
      .get(self.pos)
      .is_some_and(|ch| ch.is_whitespace())
    {
      self.pos += 1;
    }
  }

  fn peek(&mut self) -> Option<char> {
    self.skip_whitespace();
    self.chars.get(self.pos).copied()
  }

  fn expect(&mut self, ch: char) -> Option<()> {
    (self.peek()? == ch).then(|| self.pos += 1)
  }

  fn parse_value(&mut self) -> Option<JsonValue> {
    match self.peek()? {
      '{' => self.parse_object(),
      '[' => self.parse_array(),
      '"' => self.parse_string().map(JsonValue::String),
      't' => self.parse_literal("true").map(|()| JsonValue::Bool),
      'f' => self.parse_literal("false").map(|()| JsonValue::Bool),
      'n' => self.parse_literal("null").map(|()| JsonValue::Null),
      _ => self.parse_number(),
    }
  }

  fn parse_literal(&mut self, literal: &str) -> Option<()> {
    let width = literal.chars().count();
    let matched = self.chars[self.pos ..]
      .iter()
      .take(width)
      .copied()
      .collect::<String>()
      == literal;
    matched.then(|| self.pos += width)
  }

  fn parse_number(&mut self) -> Option<JsonValue> {
    let start = self.pos;
    while self
      .chars
      .get(self.pos)
      .is_some_and(|ch| ch.is_ascii_digit() || matches!(ch, '-' | '+' | '.' | 'e' | 'E'))
    {
      self.pos += 1;
    }
    (self.pos > start).then_some(JsonValue::Number)
  }

  fn parse_string(&mut self) -> Option<String> {
    self.expect('"')?;
    let mut out = String::new();
    loop {
      let ch = *self.chars.get(self.pos)?;
      self.pos += 1;
      match ch {
        '"' => return Some(out),
        '\\' => {
          let escaped = *self.chars.get(self.pos)?;
          self.pos += 1;
          match escaped {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{0008}'),
            'f' => out.push('\u{000C}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
              let hex: String = self.chars.get(self.pos .. self.pos + 4)?.iter().collect();
              self.pos += 4;
              let mut code = u32::from_str_radix(&hex, 16).ok()?;
              // Combine a surrogate pair when one follows.
              if (0xD800 .. 0xDC00).contains(&code)
                && self.chars.get(self.pos) == Some(&'\\')
                && self.chars.get(self.pos + 1) == Some(&'u')
              {
                let low_hex: String = self
                  .chars
                  .get(self.pos + 2 .. self.pos + 6)?
                  .iter()
                  .collect();
                if let Ok(low) = u32::from_str_radix(&low_hex, 16)
                  && (0xDC00 .. 0xE000).contains(&low)
                {
                  code = 0x1_0000 + ((code - 0xD800) << 10) + (low - 0xDC00);
                  self.pos += 6;
                }
              }
              out.push(char::from_u32(code)?);
            },
            _ => return None,
          }
        },
        _ => out.push(ch),
      }
    }
  }

  fn parse_array(&mut self) -> Option<JsonValue> {
    self.expect('[')?;
    let mut items = Vec::new();
    if self.expect(']').is_some() {
      return Some(JsonValue::Array(items));
    }
    loop {
      items.push(self.parse_value()?);
      if self.expect(']').is_some() {
        return Some(JsonValue::Array(items));
      }
      self.expect(',')?;
    }
  }

  fn parse_object(&mut self) -> Option<JsonValue> {
    self.expect('{')?;
    let mut entries = Vec::new();
    if self.expect('}').is_some() {
      return Some(JsonValue::Object(entries));
    }
    loop {
      let key = self.parse_string()?;
      self.expect(':')?;
      let value = self.parse_value()?;
      entries.push((key, value));
      if self.expect('}').is_some() {
        return Some(JsonValue::Object(entries));
      }
      self.expect(',')?;
    }
  }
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

#[cfg(test)]
mod tests {
  use std::path::Path;

  use super::parse_tsconfig_text;

  #[test]
  fn tsconfig_jsonc_fields_resolve_against_config_dir() {
    let text = "{\n\
      // a comment\n\
      \"compilerOptions\": {\n\
        \"lib\": [\"es2022\", \"dom\",],\n\
        /* block */ \"types\": [\"node\"],\n\
        \"typeRoots\": [\"./types\"],\n\
        \"baseUrl\": \".\",\n\
        \"paths\": { \"@util/*\": [\"./src/util/*\"], },\n\
      },\n\
      }\n";
    let options = parse_tsconfig_text(text, Path::new("/proj")).expect("valid JSONC");
    assert_eq!(
      options.lib,
      Some(vec!["es2022".to_owned(), "dom".to_owned()])
    );
    assert_eq!(options.types, Some(vec!["node".to_owned()]));
    assert_eq!(options.type_roots, Some(vec!["/proj/types".to_owned()]));
    assert_eq!(options.base_url.as_deref(), Some("/proj"));
    assert_eq!(
      options.paths,
      Some(vec![("@util/*".to_owned(), vec![
        "./src/util/*".to_owned()
      ])])
    );
    assert_eq!(options.paths_base_path, "/proj");
  }

  #[test]
  fn tsconfig_without_base_url_bases_paths_on_config_dir() {
    let text = "{ \"compilerOptions\": { \"paths\": { \"@x\": [\"./x\"] } } }";
    let options = parse_tsconfig_text(text, Path::new("/proj")).expect("valid JSON");
    assert_eq!(options.base_url, None);
    assert_eq!(options.paths_base_path, "/proj");
    assert_eq!(options.lib, None);
  }

  #[test]
  fn malformed_tsconfig_is_none() {
    assert!(parse_tsconfig_text("{ nope", Path::new("/proj")).is_none());
    assert!(parse_tsconfig_text("{}", Path::new("/proj")).is_none());
  }
}
