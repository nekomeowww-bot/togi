//! Bare npm package `@togi` interface loading (ADR-0028).
//!
//! Resolves a bare specifier against `node_modules` walking up from
//! the package root, reads the resolved `.d.ts`, and when it carries
//! a supported `/** @togi-interface 1 */` header, turns its
//! `@togi fn …` tags into real function types (parameters, return,
//! effect row) instead of the interim `Extern` hole. Self-contained
//! (no `togi_dts` dependency, which would cycle) with a tiny JSON
//! reader for `package.json`.

use std::{
  collections::BTreeSet,
  path::{Path, PathBuf},
};

use togi_db::{Db, Package};

use crate::ty::{DeclKey, EffectApp, EffectRow, Type};

/// The interface-format version this crate understands.
pub const SUPPORTED_INTERFACE_VERSION: u32 = 1;

// ---------- minimal JSON ----------
#[derive(Debug, Clone)]
#[allow(clippy::use_self, reason = "variant payloads name the enum")]
enum Json {
  Str(String),
  Obj(Vec<(String, Json)>),
  Arr(Vec<Json>),
  Other,
}

impl Json {
  fn get(&self, key: &str) -> Option<&Self> {
    match self {
      Self::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
      _ => None,
    }
  }

  fn as_str(&self) -> Option<&str> {
    match self {
      Self::Str(s) => Some(s),
      _ => None,
    }
  }
}

struct JsonParser {
  chars: Vec<char>,
  pos: usize,
}

impl JsonParser {
  fn new(text: &str) -> Self {
    Self {
      chars: text.chars().collect(),
      pos: 0,
    }
  }

  fn peek(&self) -> Option<char> {
    self.chars.get(self.pos).copied()
  }

  fn bump(&mut self) -> Option<char> {
    let c = self.peek()?;
    self.pos += 1;
    Some(c)
  }

  fn ws(&mut self) {
    while matches!(self.peek(), Some(c) if c.is_whitespace()) {
      self.pos += 1;
    }
  }

  fn parse_value(&mut self) -> Json {
    self.ws();
    match self.peek() {
      Some('{') => {
        self.bump();
        let mut entries = Vec::new();
        loop {
          self.ws();
          if self.peek() == Some('}') {
            self.bump();
            break;
          }
          let Json::Str(key) = self.parse_value() else {
            break;
          };
          self.ws();
          if self.peek() == Some(':') {
            self.bump();
          }
          let val = self.parse_value();
          entries.push((key, val));
          self.ws();
          if self.peek() == Some(',') {
            self.bump();
          } else if self.peek() == Some('}') {
            self.bump();
            break;
          } else {
            break;
          }
        }
        Json::Obj(entries)
      },
      Some('[') => {
        self.bump();
        let mut items = Vec::new();
        loop {
          self.ws();
          if self.peek() == Some(']') {
            self.bump();
            break;
          }
          items.push(self.parse_value());
          self.ws();
          if self.peek() == Some(',') {
            self.bump();
          } else if self.peek() == Some(']') {
            self.bump();
            break;
          } else {
            break;
          }
        }
        Json::Arr(items)
      },
      Some('"') => Json::Str(self.parse_string()),
      _ => {
        while matches!(self.peek(), Some(c) if !matches!(c, ','|'}'|']'|':') && !c.is_whitespace())
        {
          self.pos += 1;
        }
        Json::Other
      },
    }
  }

  fn parse_string(&mut self) -> String {
    let mut out = String::new();
    self.bump(); // opening quote
    while let Some(c) = self.bump() {
      match c {
        '"' => break,
        '\\' => match self.bump() {
          Some('n') => out.push('\n'),
          Some('t') => out.push('\t'),
          Some('r') => out.push('\r'),
          Some(other) => out.push(other),
          None => break,
        },
        other => out.push(other),
      }
    }
    out
  }
}

fn parse_json(text: &str) -> Option<Json> {
  let mut p = JsonParser::new(text);
  p.ws();
  p.peek()?;
  Some(p.parse_value())
}

// ---------- package resolution ----------
/// Splits a bare specifier into (package, subpath): `pkg` →
/// (`pkg`, ""), `pkg/a/b` → (`pkg`, "a/b"), `@s/pkg/x` →
/// (`@s/pkg`, "x"). `None` for relative/absolute specifiers.
#[must_use]
pub fn split_bare(specifier: &str) -> Option<(String, String)> {
  if specifier.is_empty()
    || specifier.starts_with("./")
    || specifier.starts_with("../")
    || specifier.starts_with('/')
    || specifier == "."
    || specifier == ".."
  {
    return None;
  }
  let segs: Vec<&str> = specifier.split('/').collect();
  if segs.first().is_some_and(|f| f.starts_with('@')) {
    if segs.len() < 2 || segs[1].is_empty() || segs[0].len() < 2 {
      return None;
    }
    Some((format!("{}/{}", segs[0], segs[1]), segs[2 ..].join("/")))
  } else {
    if segs.first().is_none_or(|f| f.is_empty()) {
      return None;
    }
    Some((segs[0].to_owned(), segs[1 ..].join("/")))
  }
}

fn find_pkg_dir(root: &str, pkg: &str) -> Option<PathBuf> {
  if root.is_empty() {
    return None;
  }
  let base = Path::new(root);
  for anc in base.ancestors() {
    let cand = anc.join("node_modules").join(pkg);
    if cand.join("package.json").is_file() || cand.is_dir() {
      return Some(cand);
    }
  }
  None
}

/// Whether `key` (an `exports` key like `./dist/*`) matches `sub`
/// (`./dist/secret.js`), returning the `*` capture if a pattern.
enum ExportMatch {
  Exact,
  Star(String),
}

fn match_export_key(key: &str, sub: &str) -> Option<ExportMatch> {
  if let Some(star) = key.find('*') {
    let (pre, suf) = (&key[.. star], &key[star + 1 ..]);
    if sub.len() >= pre.len() + suf.len() && sub.starts_with(pre) && sub.ends_with(suf) {
      return Some(ExportMatch::Star(
        sub[pre.len() .. sub.len() - suf.len()].to_owned(),
      ));
    }
    None
  } else if key == sub {
    Some(ExportMatch::Exact)
  } else {
    None
  }
}

fn cond_strings(value: &Json, out: &mut Vec<String>) {
  match value {
    Json::Str(s) => out.push(s.clone()),
    Json::Arr(items) =>
      for item in items {
        cond_strings(item, out);
      },
    Json::Obj(entries) => {
      for preferred in ["types", "typings", "import", "default", "require"] {
        if let Some(v) = entries.iter().find(|(k, _)| k == preferred).map(|(_, v)| v) {
          let before = out.len();
          cond_strings(v, out);
          if out.len() > before {
            return;
          }
        }
      }
      for (_, v) in entries {
        cond_strings(v, out);
      }
    },
    Json::Other => {},
  }
}

fn add_candidate(cands: &mut Vec<PathBuf>, pkg_dir: &Path, rel: &str) {
  let rel = rel.strip_prefix("./").unwrap_or(rel);
  if rel.is_empty() {
    return;
  }
  let path = pkg_dir.join(rel);
  cands.push(path.clone());
  let name = path
    .file_name()
    .and_then(|n| n.to_str())
    .unwrap_or_default();
  if matches!(
    path.extension().and_then(|e| e.to_str()),
    Some("js" | "mjs" | "cjs")
  ) {
    cands.push(path.with_extension("d.ts"));
  } else if !name.contains('.') {
    cands.push(path.with_extension("d.ts"));
    cands.push(path.join("index.d.ts"));
  }
}

/// Resolves the `.d.ts` for `sub` under `pkg_dir` per `package.json`
/// `exports` (`.`/`./sub`, string or condition object, `*` patterns),
/// falling back to `types`/`typings`. First existing file wins. When
/// `exports` is present and does not match `sub`, there is no fallback
/// to direct-path / `index.d.ts` resolution (the exports boundary).
fn resolve_dts(pkg_dir: &Path, pkg_json: Option<&Json>, sub: &str) -> Option<PathBuf> {
  let mut cands: Vec<PathBuf> = Vec::new();
  let key = if sub.is_empty() {
    ".".to_owned()
  } else {
    format!("./{sub}")
  };
  if let Some(json) = pkg_json {
    let mut has_exports = false;
    let mut exports_matched = false;
    match json.get("exports") {
      Some(Json::Str(s)) => {
        has_exports = true;
        if sub.is_empty() {
          exports_matched = true;
          add_candidate(&mut cands, pkg_dir, s);
        }
      },
      Some(Json::Obj(entries)) => {
        has_exports = true;
        // Conditional-exports shorthand (Node): keys not starting with
        // `.` are conditions for the package root `"."` only.
        if !entries.is_empty() && entries.iter().all(|(k, _)| !k.starts_with('.')) {
          if sub.is_empty() {
            exports_matched = true;
            let whole = Json::Obj(entries.clone());
            let mut strings = Vec::new();
            cond_strings(&whole, &mut strings);
            for s in strings {
              add_candidate(&mut cands, pkg_dir, &s);
            }
          }
        } else {
          // Exact key first, then patterns in written order
          // (longest prefix wins, as in Node).
          let mut scored: Vec<(usize, &String, &Json, ExportMatch)> = Vec::new();
          for (k, v) in entries {
            if let Some(cap) = match_export_key(k, &key) {
              let score = k.find('*').unwrap_or(k.len());
              scored.push((score, k, v, cap));
            }
          }
          exports_matched = !scored.is_empty();
          scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.len().cmp(&a.1.len())));
          for (_, _, v, cap) in scored {
            let mut strings = Vec::new();
            cond_strings(v, &mut strings);
            for s in strings {
              let s = match &cap {
                ExportMatch::Star(c) if s.contains('*') => s.replace('*', c),
                _ => s,
              };
              add_candidate(&mut cands, pkg_dir, &s);
            }
          }
        }
      },
      Some(Json::Arr(items)) => {
        has_exports = true;
        if sub.is_empty() {
          exports_matched = true;
          for item in items {
            let mut strings = Vec::new();
            cond_strings(item, &mut strings);
            for s in strings {
              add_candidate(&mut cands, pkg_dir, &s);
            }
          }
        }
      },
      Some(_) => {
        has_exports = true;
      },
      None => {},
    }
    if has_exports && !exports_matched {
      return None;
    }
    if sub.is_empty() && (cands.is_empty() || !has_exports) {
      for field in ["types", "typings"] {
        if let Some(s) = json.get(field).and_then(Json::as_str) {
          add_candidate(&mut cands, pkg_dir, s);
        }
      }
    }
    if has_exports {
      return cands.into_iter().find(|p| p.is_file());
    }
  }
  if sub.is_empty() {
    add_candidate(&mut cands, pkg_dir, "index.d.ts");
    add_candidate(&mut cands, pkg_dir, "dist/index.d.ts");
  } else {
    add_candidate(&mut cands, pkg_dir, &format!("./{sub}"));
  }
  cands.into_iter().find(|p| p.is_file())
}

/// The function type of `imported` from bare package `specifier`,
/// when its `.d.ts` carries a supported `@togi` interface.
///
/// `None` (the interim `Extern` fallback) for uninstalled packages,
/// non-togi `.d.ts` files, unsupported future interface versions,
/// and non-function exports.
#[must_use]
pub fn bare_pkg_fn_type(
  db: &dyn Db,
  package: Package,
  specifier: &str,
  imported: &str,
) -> Option<Type> {
  let (pkg, sub) = split_bare(specifier)?;
  let root = package.root(db);
  let pkg_dir = find_pkg_dir(root, &pkg)?;
  let pkg_json = fs_read_json(&pkg_dir.join("package.json"));
  let dts = resolve_dts(&pkg_dir, pkg_json.as_ref(), &sub)?;
  let text = std::fs::read_to_string(&dts).ok()?;
  let version = interface_version(&text)?;
  if version != SUPPORTED_INTERFACE_VERSION {
    return None;
  }
  let module_key = format!("node_modules/{pkg}");
  for sig in fn_tag_signatures(&text) {
    if let Some(ty) = parse_fn_signature(&sig, &module_key) {
      // parse_fn_signature extracts the name; compare via helper
      if fn_signature_name(&sig).as_deref() == Some(imported) {
        return Some(ty);
      }
    }
  }
  None
}

fn fs_read_json(path: &Path) -> Option<Json> {
  let text = std::fs::read_to_string(path).ok()?;
  parse_json(&text)
}

fn interface_version(dts: &str) -> Option<u32> {
  let after = dts.split("@togi-interface").nth(1)?;
  let rest = after.trim_start();
  let digits_len = rest.chars().take_while(char::is_ascii_digit).count();
  if digits_len == 0 {
    return None;
  }
  // Strict: the integer must be the whole token (`1.5` / `1x` are not `1`).
  let next = rest.chars().nth(digits_len);
  if next.is_some_and(|c| !(c.is_whitespace() || c == '*')) {
    return None;
  }
  rest[.. digits_len].parse().ok()
}

/// Every `@togi fn …` tag body, in source order.
fn fn_tag_signatures(dts: &str) -> Vec<String> {
  let mut out = Vec::new();
  let mut rest = dts;
  while let Some(index) = rest.find("@togi") {
    let after = &rest[index + "@togi".len() ..];
    if after.starts_with('-')
      || after
        .chars()
        .next()
        .is_some_and(|ch| ch.is_alphanumeric() || ch == '_')
    {
      rest = after;
      continue;
    }
    let line_end = after.find('\n').unwrap_or(after.len());
    let comment_end = after.find("*/").unwrap_or(after.len());
    let end = line_end.min(comment_end);
    let text = after[.. end].trim().trim_start_matches('*').trim();
    let body = strip_attrs(text);
    if body.starts_with("fn ") {
      out.push(text.to_owned());
    }
    rest = &after[end ..];
  }
  out
}

fn strip_attrs(signature: &str) -> &str {
  let mut body = signature.trim_start();
  while let Some(rest) = body.strip_prefix("#[")
    && let Some(end) = rest.find(']')
  {
    body = rest[end + 1 ..].trim_start();
  }
  body
}

fn fn_signature_name(signature: &str) -> Option<String> {
  let body = strip_attrs(signature);
  let after = body.strip_prefix("fn")?.trim_start();
  // Method `fn Type::name(…)` is not a plain exported function.
  let end = after
    .find(|ch: char| !(ch.is_alphanumeric() || ch == '_' || ch == '$'))
    .unwrap_or(after.len());
  if after[end ..].starts_with("::") {
    return None;
  }
  let name = &after[.. end];
  if name.is_empty() {
    None
  } else {
    Some(name.to_owned())
  }
}

// ---------- togi signature text -> Type ----------
fn split_top_level(text: &str, sep: char) -> Vec<String> {
  let mut parts = Vec::new();
  let mut depth: i32 = 0;
  let mut cur = String::new();
  let mut prev: Option<char> = None;
  for ch in text.chars() {
    match ch {
      '<' | '(' | '{' | '[' => {
        depth += 1;
        cur.push(ch);
      },
      '>' if prev == Some('-') => cur.push(ch),
      '>' | ')' | '}' | ']' => {
        depth -= 1;
        cur.push(ch);
      },
      _ if ch == sep && depth <= 0 => {
        parts.push(cur.trim().to_owned());
        cur.clear();
      },
      _ => cur.push(ch),
    }
    prev = Some(ch);
  }
  if !cur.trim().is_empty() || parts.is_empty() {
    parts.push(cur.trim().to_owned());
  }
  parts
}

/// The text after the top-level ` with ` in `text`, if any.
fn split_with(text: &str) -> (&str, Option<&str>) {
  let mut depth: i32 = 0;
  let bytes = text.as_bytes();
  let mut i = 0;
  while i < text.len() {
    match bytes[i] {
      b'<' | b'(' | b'{' | b'[' => depth += 1,
      b'>' if i > 0 && bytes[i - 1] == b'-' => {},
      b'>' | b')' | b'}' | b']' => depth -= 1,
      _ if depth <= 0 && text[i ..].starts_with(" with ") => {
        return (&text[.. i], Some(text[i + 6 ..].trim()));
      },
      _ => {},
    }
    i += text[i ..].chars().next().map_or(1, char::len_utf8);
  }
  (text, None)
}

struct TypeCtx {
  generics: Vec<String>,
  owner: String,
  module: String,
}

#[allow(clippy::too_many_lines, reason = "one branch per type shape")]
fn parse_type(text: &str, ctx: &TypeCtx) -> Type {
  let text = text.trim();
  if text.is_empty() {
    return Type::unknown();
  }
  // Function type `fn(A, B) -> R with Row`.
  if let Some(rest) = text.strip_prefix("fn") {
    let rest = rest.trim_start();
    if let Some(open) = rest.find('(')
      && let Some(close) = matching(rest, open, '(', ')')
    {
      let params_text = &rest[open + 1 .. close];
      let tail = &rest[close + 1 ..];
      if let Some(arrow) = tail.find("->") {
        let (ret_text, row_text) = split_with(tail[arrow + 2 ..].trim());
        let params: Vec<Type> = if params_text.trim().is_empty() {
          Vec::new()
        } else {
          split_top_level(params_text, ',')
            .iter()
            .map(|p| parse_type(param_ty_text(p), ctx))
            .collect()
        };
        let row = row_text.map_or_else(EffectRow::empty, |r| parse_row(r, ctx));
        return Type::function_with_effects(params, parse_type(ret_text, ctx), row);
      }
    }
  }
  // Union `A | B` (split before `<…>`-application parsing below
  // would misread `|` inside brackets only at depth 0 — safe here).
  let union_parts = split_top_level(text, '|');
  if union_parts.len() > 1 {
    return Type::new(crate::ty::TypeData::Union(
      union_parts.iter().map(|p| parse_type(p, ctx)).collect(),
    ));
  }
  // Tuple `(A, B)` / unit `()`.
  if text.starts_with('(')
    && let Some(close) = matching(text, 0, '(', ')')
    && close == text.len() - 1
  {
    let inner = &text[1 .. close];
    if inner.trim().is_empty() {
      return Type::unit();
    }
    let elems: Vec<Type> = split_top_level(inner, ',')
      .iter()
      .map(|p| parse_type(p, ctx))
      .collect();
    return if elems.len() == 1 {
      elems.into_iter().next().unwrap_or_else(Type::unit)
    } else {
      Type::tuple(elems)
    };
  }
  // Record `{ a: T, b: U }`.
  if text.starts_with('{')
    && let Some(close) = matching(text, 0, '{', '}')
    && close == text.len() - 1
  {
    let inner = &text[1 .. close];
    let mut fields = Vec::new();
    if !inner.trim().is_empty() {
      for part in split_top_level(inner, ',') {
        if let Some(colon) = top_level_colon(&part) {
          fields.push((
            part[.. colon].trim().to_owned(),
            parse_type(&part[colon + 1 ..], ctx),
          ));
        }
      }
    }
    return Type::new(crate::ty::TypeData::Record {
      fields,
      tail: crate::ty::RowTail::Open,
    });
  }
  // Application / plain name.
  let (name, args_text) = match text.find('<') {
    Some(lt) if matching(text, lt, '<', '>').is_some_and(|c| c == text.len() - 1) =>
      (&text[.. lt], Some(&text[lt + 1 .. text.len() - 1])),
    _ => (text, None),
  };
  let name = name.trim();
  let args: Vec<Type> = args_text.map_or_else(Vec::new, |a| {
    if a.trim().is_empty() {
      Vec::new()
    } else {
      split_top_level(a, ',')
        .iter()
        .map(|p| parse_type(p, ctx))
        .collect()
    }
  });
  match name {
    "Int" => Type::int(),
    "Number" | "Float" | "Float64" => Type::number(),
    "String" | "Str" => Type::string(),
    "Bool" | "Boolean" => Type::bool_(),
    "BigInt" => Type::big_int(),
    "Unit" | "()" => Type::unit(),
    "Never" => Type::never(),
    "Unknown" | "Dynamic" => Type::unknown(),
    "Extern" => Type::extern_(),
    "Array" | "List" if args.len() == 1 => Type::array(args.into_iter().next().unwrap()),
    "Map" if args.len() == 2 => {
      let mut it = args.into_iter();
      Type::map(it.next().unwrap(), it.next().unwrap())
    },
    "Set" if args.len() == 1 => Type::set(args.into_iter().next().unwrap()),
    "Promise" if args.len() == 1 => Type::promise(args.into_iter().next().unwrap()),
    "Option" if args.len() == 1 => Type::option(args.into_iter().next().unwrap()),
    "Result" if args.len() == 2 => {
      let mut it = args.into_iter();
      Type::result(it.next().unwrap(), it.next().unwrap())
    },
    _ => {
      if let Some(idx) = ctx.generics.iter().position(|g| g == name) {
        return Type::param(
          ctx.owner.clone(),
          u32::try_from(idx).unwrap_or(u32::MAX),
          name.to_owned(),
        );
      }
      // A dotted name (`mod.Type`): the last segment is the name.
      let bare = name.rsplit("::").next().unwrap_or(name);
      let bare = bare.rsplit('.').next().unwrap_or(bare);
      if ["Option", "Result"].contains(&bare) && !args.is_empty() {
        let key = DeclKey::core(bare);
        return Type::nominal(key, args);
      }
      Type::nominal(DeclKey::new(ctx.module.clone(), bare.to_owned()), args)
    },
  }
}

fn matching(text: &str, open: usize, open_ch: char, close_ch: char) -> Option<usize> {
  let mut depth: i32 = 0;
  let mut prev: Option<char> = None;
  for (i, ch) in text.char_indices().skip_while(|(i, _)| *i < open) {
    // The `>` of `->` (e.g. inside `Array<fn() -> Int>`) does not close `<…>`.
    let is_arrow_gt = close_ch == '>' && ch == '>' && prev == Some('-');
    if ch == open_ch {
      depth += 1;
    } else if ch == close_ch && !is_arrow_gt {
      depth -= 1;
      if depth == 0 {
        return Some(i);
      }
    }
    prev = Some(ch);
  }
  None
}

fn top_level_colon(text: &str) -> Option<usize> {
  let mut depth: i32 = 0;
  let mut prev: Option<char> = None;
  for (i, ch) in text.char_indices() {
    match ch {
      '<' | '(' | '{' | '[' => depth += 1,
      '>' if prev == Some('-') => {},
      '>' | ')' | '}' | ']' => depth -= 1,
      ':' if depth <= 0 => return Some(i),
      _ => {},
    }
    prev = Some(ch);
  }
  None
}

/// The type text of one parameter (`name: T`, `mut name: T`, or a
/// bare `T`).
fn param_ty_text(param: &str) -> &str {
  top_level_colon(param).map_or_else(
    || param.trim(),
    |colon| {
      let head = param[.. colon].trim();
      let head = head.strip_prefix("mut ").unwrap_or(head).trim();
      if !head.contains("::")
        && head
          .chars()
          .next()
          .is_some_and(|c| c.is_alphabetic() || c == '_')
        && head
          .chars()
          .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
      {
        param[colon + 1 ..].trim()
      } else {
        param.trim()
      }
    },
  )
}

fn parse_row(row: &str, ctx: &TypeCtx) -> EffectRow {
  let mut out = EffectRow::empty();
  for part in split_top_level(row, '+') {
    let part = part.trim();
    if part.is_empty() {
      continue;
    }
    let (name, args_text) = match part.find('<') {
      Some(lt) if matching(part, lt, '<', '>').is_some_and(|c| c == part.len() - 1) =>
        (part[.. lt].trim(), Some(&part[lt + 1 .. part.len() - 1])),
      _ => (part, None),
    };
    let bare = name.rsplit("::").next().unwrap_or(name);
    let bare = bare.rsplit('.').next().unwrap_or(bare);
    let args: Vec<Type> = args_text.map_or_else(Vec::new, |a| {
      if a.trim().is_empty() {
        Vec::new()
      } else {
        split_top_level(a, ',')
          .iter()
          .map(|p| parse_type(p, ctx))
          .collect()
      }
    });
    let decl = if bare == "Async" || bare == "Js" {
      DeclKey::core(bare)
    } else {
      DeclKey::new(ctx.module.clone(), bare.to_owned())
    };
    out.effects.push(EffectApp {
      decl,
      name: bare.to_owned(),
      args,
    });
  }
  out
}

/// Parses `fn name<…>(params) -> Ret with Row` into a function type;
/// `None` when the shape is not a plain function or has no
/// parameters/return (an unannotated parameter degrades to
/// `Unknown`, matching the interim discipline).
fn parse_fn_signature(signature: &str, module: &str) -> Option<Type> {
  let name = fn_signature_name(signature)?;
  let body = strip_attrs(signature);
  let after_name = body.strip_prefix("fn")?.trim_start();
  let rest = &after_name[name.len() ..];
  // Optional generics `<T, E>` between name and `(`.
  let (generics, rest) = if let Some(stripped) = rest.strip_prefix('<') {
    // find matching '>' — reuse matching on a reconstructed view
    let full = format!("<{stripped}");
    let close = matching(&full, 0, '<', '>')?;
    let inner = &full[1 .. close];
    let gens = split_top_level(inner, ',')
      .iter()
      .map(|g| {
        g.trim()
          .trim_start_matches("type ")
          .split_whitespace()
          .next()
          .unwrap_or_default()
          .trim_end_matches(|c: char| !(c.is_alphanumeric() || c == '_'))
          .to_owned()
      })
      .filter(|g| !g.is_empty())
      .collect();
    (gens, &rest[close + 1 ..])
  } else {
    (Vec::new(), rest)
  };
  let open = rest.find('(')?;
  let close = matching(rest, open, '(', ')')?;
  let params_text = &rest[open + 1 .. close];
  let tail = &rest[close + 1 ..];
  let arrow = tail.find("->")?;
  let (ret_text, row_text) = split_with(tail[arrow + 2 ..].trim());
  let owner = format!("{module}#{name}");
  let ctx = TypeCtx {
    generics,
    owner,
    module: module.to_owned(),
  };
  let params: Vec<Type> = if params_text.trim().is_empty() {
    Vec::new()
  } else {
    split_top_level(params_text, ',')
      .iter()
      .map(|p| {
        let ty_text = param_ty_text(p);
        if ty_text.is_empty() || ty_text == p.trim() && !p.contains(':') {
          // Unannotated parameter: keep `Unknown` (lenient hole).
          if p.contains(':') {
            parse_type(ty_text, &ctx)
          } else {
            Type::unknown()
          }
        } else {
          parse_type(ty_text, &ctx)
        }
      })
      .collect()
  };
  let row = row_text.map_or_else(EffectRow::empty, |r| parse_row(r, &ctx));
  Some(Type::function_with_effects(
    params,
    parse_type(ret_text, &ctx),
    row,
  ))
}

// ---------- pure extern annotations and lists (ADR-0016, sources 2+3) ----------

/// The `togi.pureFunctions` entries of a parsed `package.json`: the
/// frozen config key (ADR-0016's project-config purity source). Only
/// an array of strings counts; every other shape reads as no list.
fn pure_function_entries(json: &Json) -> Vec<String> {
  match json.get("togi").and_then(|togi| togi.get("pureFunctions")) {
    Some(Json::Arr(items)) => items
      .iter()
      .filter_map(|item| match item {
        Json::Str(entry) => Some(entry.clone()),
        _ => None,
      })
      .collect(),
    _ => Vec::new(),
  }
}

/// The `togi.pureFunctions` list of the nearest `package.json` at or
/// above `root` (the importing package's own config, mirroring the
/// `strictContracts` reader in `togi_cli`): the first readable
/// `package.json` decides, even when it carries no list.
fn app_pure_functions(root: &str) -> Vec<String> {
  if root.is_empty() {
    return Vec::new();
  }
  for dir in Path::new(root).ancestors() {
    if let Some(json) = fs_read_json(&dir.join("package.json")) {
      return pure_function_entries(&json);
    }
  }
  Vec::new()
}

/// Whether a `togi.pureFunctions` entry names `imported` (bare), or
/// the qualified `specifier/imported` / `specifier.imported` forms.
fn pure_entry_names(entry: &str, specifier: &str, imported: &str) -> bool {
  entry == imported
    || entry == format!("{specifier}/{imported}")
    || entry == format!("{specifier}.{imported}")
}

/// Every string leaf of an `exports` value (used to find the
/// JavaScript entry behind a condition object).
fn all_export_strings(value: &Json, out: &mut Vec<String>) {
  match value {
    Json::Str(text) => out.push(text.clone()),
    Json::Arr(items) =>
      for item in items {
        all_export_strings(item, out);
      },
    Json::Obj(entries) =>
      for (_, value) in entries {
        all_export_strings(value, out);
      },
    Json::Other => {},
  }
}

/// Candidate JavaScript entries for `sub` of the package at
/// `pkg_dir`: the `exports` strings that are `.js`/`.mjs`/`.cjs`
/// (never `.d.ts`), the `.d.ts` sibling substitutions, and the
/// conventional `index.js` / `dist/index.js` fallbacks.
fn js_candidates(
  pkg_dir: &Path,
  sub: &str,
  pkg_json: Option<&Json>,
  dts: Option<&Path>,
) -> Vec<PathBuf> {
  let mut candidates: Vec<PathBuf> = Vec::new();
  let mut push = |path: PathBuf| {
    if !candidates.contains(&path) {
      candidates.push(path);
    }
  };
  if let Some(json) = pkg_json
    && let Some(exports) = json.get("exports")
  {
    let key = if sub.is_empty() {
      ".".to_owned()
    } else {
      format!("./{sub}")
    };
    let target = match exports {
      Json::Obj(entries)
        if !entries.is_empty() && entries.iter().all(|(k, _)| !k.starts_with('.')) =>
        Some(exports.clone()),
      _ => entries_get(exports, &key).cloned(),
    };
    if let Some(target) = &target {
      let mut strings = Vec::new();
      all_export_strings(target, &mut strings);
      for text in strings {
        let rel = text.strip_prefix("./").unwrap_or(&text);
        let is_js = ["js", "mjs", "cjs"]
          .iter()
          .any(|ext| rel.ends_with(&format!(".{ext}")));
        if is_js && !rel.ends_with(".d.ts") {
          push(pkg_dir.join(rel));
        }
      }
    }
  }
  if let Some(dts) = dts
    && let Some(file_name) = dts.file_name().and_then(|name| name.to_str())
    && let Some(stem) = [".d.ts", ".d.mts", ".d.cts"]
      .iter()
      .find_map(|suffix| file_name.strip_suffix(suffix))
  {
    let parent = dts.parent().unwrap_or(pkg_dir);
    for ext in ["js", "mjs", "cjs"] {
      push(parent.join(format!("{stem}.{ext}")));
    }
  }
  if sub.is_empty() {
    push(pkg_dir.join("index.js"));
    push(pkg_dir.join("dist/index.js"));
  }
  candidates
}

fn entries_get<'a>(value: &'a Json, key: &str) -> Option<&'a Json> {
  match value {
    Json::Obj(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
    _ => None,
  }
}

/// Reads one leading word (a JS identifier or keyword) starting at
/// `text`, skipping whitespace and comments before it; returns the
/// word and the remainder after it.
fn next_word(text: &str) -> Option<(String, &str)> {
  let mut rest = text.trim_start();
  loop {
    if let Some(stripped) = rest.strip_prefix("//") {
      rest = stripped.split('\n').nth(1).map_or("", str::trim_start);
    } else if let Some(stripped) = rest.strip_prefix("/*") {
      rest = stripped.split("*/").nth(1).map_or("", str::trim_start);
    } else {
      break;
    }
  }
  let end = rest
    .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$'))
    .unwrap_or(rest.len());
  if end == 0 {
    return None;
  }
  Some((rest[.. end].to_owned(), &rest[end ..]))
}

/// The name declared right after a `/* @__NO_SIDE_EFFECTS__ */`
/// marker: `export (declare)? (default)? (async)? function NAME`,
/// `export (const|let|var) NAME`, and the `default` alias of the
/// `export default …` forms. Anything else (a call-site annotation,
/// a plain expression) names nothing.
fn pure_decl_name(after: &str) -> Option<BTreeSet<String>> {
  let (mut word, mut rest) = next_word(after)?;
  let mut is_default = false;
  if word == "export" {
    (word, rest) = next_word(rest)?;
  }
  if word == "declare" {
    (word, rest) = next_word(rest)?;
  }
  if word == "default" {
    is_default = true;
    (word, rest) = next_word(rest)?;
  }
  if word == "async" {
    (word, rest) = next_word(rest)?;
  }
  let mut names = BTreeSet::new();
  if matches!(word.as_str(), "function" | "const" | "let" | "var") {
    if word == "function"
      && let Some(stripped) = rest.trim_start().strip_prefix('*')
    {
      rest = stripped;
    }
    let (name, _) = next_word(rest)?;
    names.insert(name);
  } else if is_default {
    // `export default <expression>`: the default binding itself is
    // the annotated declaration.
    names.insert("default".to_owned());
  }
  if is_default {
    names.insert("default".to_owned());
  }
  if names.is_empty() { None } else { Some(names) }
}

/// The export names carrying a `/* @__NO_SIDE_EFFECTS__ */`
/// annotation in `text` (ADR-0016 source 2): the marker inside a
/// block comment immediately preceding the export's declaration.
fn annotated_pure_names(text: &str) -> BTreeSet<String> {
  let mut names = BTreeSet::new();
  let mut rest = text;
  while let Some(at) = rest.find("@__NO_SIDE_EFFECTS__") {
    let after = &rest[at + "@__NO_SIDE_EFFECTS__".len() ..];
    let Some(end) = after.find("*/") else {
      break;
    };
    let tail = &after[end + 2 ..];
    if let Some(declared) = pure_decl_name(tail) {
      names.extend(declared);
    }
    rest = tail;
  }
  names
}

/// Whether any candidate file exists and annotates `imported` pure.
fn any_file_annotates_pure(candidates: &[PathBuf], imported: &str) -> bool {
  candidates.iter().any(|path| {
    std::fs::read_to_string(path).is_ok_and(|text| annotated_pure_names(&text).contains(imported))
  })
}

/// Whether the bare package's `imported` export is known pure.
///
/// ADR-0016 sources 2+3: annotated `/* @__NO_SIDE_EFFECTS__ */` in
/// its JavaScript (or `.d.ts`), listed in the dependency's own
/// `togi.pureFunctions`, or listed in the importing package's
/// `togi.pureFunctions` (bare or qualified entries). The annotation
/// is read from the resolved files by this crate's own scan: the
/// `togi_dts` `JSDoc` seam reads `/** */` comments off `.d.ts`
/// declarations through tsrs, whose program never loads the `.js`
/// the annotation lives in, and a plain `/* */` marker is not a
/// `JSDoc` node there.
#[must_use]
pub fn bare_pkg_fn_is_pure(db: &dyn Db, package: Package, specifier: &str, imported: &str) -> bool {
  let Some((pkg, sub)) = split_bare(specifier) else {
    return false;
  };
  let root = package.root(db);
  if app_pure_functions(root)
    .iter()
    .any(|entry| pure_entry_names(entry, specifier, imported))
  {
    return true;
  }
  let Some(pkg_dir) = find_pkg_dir(root, &pkg) else {
    return false;
  };
  let pkg_json = fs_read_json(&pkg_dir.join("package.json"));
  if let Some(json) = &pkg_json
    && pure_function_entries(json).iter().any(|entry| {
      pure_entry_names(entry, specifier, imported) || pure_entry_names(entry, &pkg, imported)
    })
  {
    return true;
  }
  let dts = resolve_dts(&pkg_dir, pkg_json.as_ref(), &sub);
  let mut candidates = js_candidates(&pkg_dir, &sub, pkg_json.as_ref(), dts.as_deref());
  if let Some(dts) = &dts {
    candidates.push(dts.clone());
  }
  any_file_annotates_pure(&candidates, imported)
}

/// Whether the relative specifier's `imported` export is annotated pure.
///
/// The annotation is read from the file the specifier resolves to
/// (relative to `from_dir`, the importing source file's directory).
/// Relative targets carry no package config of their own, so only
/// the annotation counts.
#[must_use]
pub fn relative_fn_is_pure(from_dir: &Path, specifier: &str, imported: &str) -> bool {
  if !specifier.starts_with("./") && !specifier.starts_with("../") {
    return false;
  }
  let base = from_dir.join(specifier);
  let mut candidates = vec![base.clone()];
  for ext in ["js", "mjs", "cjs", "ts", "d.ts"] {
    candidates.push(base.with_extension(ext));
  }
  for file in ["index.js", "index.mjs", "index.d.ts"] {
    candidates.push(base.join(file));
  }
  any_file_annotates_pure(&candidates, imported)
}

#[cfg(test)]
mod pure_tests {
  use super::{annotated_pure_names, parse_json, pure_decl_name, pure_function_entries};

  #[test]
  fn annotation_precedes_export_function() {
    let text = "/* @__NO_SIDE_EFFECTS__ */\nexport function pureAdd(a, b) { return a + b }\n";
    assert_eq!(
      annotated_pure_names(text).into_iter().collect::<Vec<_>>(),
      ["pureAdd"]
    );
  }

  #[test]
  fn annotation_forms_and_non_declarations() {
    let text = "export function raw(a) { return a }\n\
      /* @__NO_SIDE_EFFECTS__ */ export const inc = (a) => a + 1\n\
      /* @__NO_SIDE_EFFECTS__ */\nconst tally = (a) => a\n\
      foo(/* @__NO_SIDE_EFFECTS__ */ bar())\n\
      /** doc @__NO_SIDE_EFFECTS__ */ export async function load() {}\n";
    let names = annotated_pure_names(text);
    assert!(names.contains("inc"), "{names:?}");
    assert!(names.contains("tally"), "{names:?}");
    assert!(names.contains("load"), "{names:?}");
    assert!(!names.contains("raw"), "{names:?}");
    assert!(!names.contains("bar"), "{names:?}");
  }

  #[test]
  fn default_export_names_default() {
    let names = pure_decl_name("export default function main() {}").unwrap();
    assert!(
      names.contains("main") && names.contains("default"),
      "{names:?}"
    );
  }

  #[test]
  fn pure_functions_entries_read_the_frozen_key() {
    let json = parse_json("{\"togi\":{\"pureFunctions\":[\"a\", 1, \"b/c\"]}}").unwrap();
    assert_eq!(pure_function_entries(&json), ["a", "b/c"]);
    let other = parse_json("{\"togi\":{\"strictContracts\":true}}").unwrap();
    assert_eq!(pure_function_entries(&other), Vec::<String>::new());
  }
}
