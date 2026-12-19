use std::path::Path;

use togi_types::{Type, TypeData};

/// Whether `ty` has no opaque hole (no `Extern`/`Unknown`/free
/// variable/parameter anywhere), so a cast through it is exact.
pub(super) fn is_concrete(ty: &Type) -> bool {
  is_concrete_depth(ty, 0)
}

pub(super) fn is_concrete_depth(ty: &Type, depth: usize) -> bool {
  if depth > 64 {
    return false;
  }
  match ty.data() {
    TypeData::Unknown | TypeData::Extern | TypeData::Var(_) | TypeData::Param { .. } => false,
    TypeData::Nominal { decl, args, .. } if decl.module == "core" && decl.name == "Ref" => args
      .first()
      .is_some_and(|a| is_concrete_depth(a, depth + 1)),
    TypeData::Nominal { decl, args, .. } =>
      !(decl.module == "core" && decl.name == "Jsx")
        && args.iter().all(|a| is_concrete_depth(a, depth + 1)),
    TypeData::Array(elem) | TypeData::Set(elem) | TypeData::Promise(elem) =>
      is_concrete_depth(elem, depth + 1),
    TypeData::Map(key, value) =>
      is_concrete_depth(key, depth + 1) && is_concrete_depth(value, depth + 1),
    TypeData::Tuple(elems) | TypeData::Union(elems) =>
      elems.iter().all(|e| is_concrete_depth(e, depth + 1)),
    TypeData::Function { params, ret, .. } =>
      params.iter().all(|p| is_concrete_depth(p, depth + 1)) && is_concrete_depth(ret, depth + 1),
    TypeData::Record { fields, .. } => fields.iter().all(|(_, f)| is_concrete_depth(f, depth + 1)),
    _ => true,
  }
}

/// Exports of a `.d.ts` text that are type declarations
/// (`export interface X`, `export type X`).
pub(super) fn exported_type_names(dts: &str) -> Vec<String> {
  let mut names = Vec::new();
  for line in dts.lines() {
    let trimmed = line.trim();
    for prefix in ["export interface ", "export type "] {
      if let Some(rest) = trimmed.strip_prefix(prefix) {
        let name: String = rest
          .chars()
          .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
          .collect();
        if !name.is_empty() && !names.contains(&name) {
          names.push(name);
        }
      }
    }
  }
  names
}

/// Whether package `spec` (bare or `node:`) has installed types
/// under the `node_modules` of `effective_root` (the nearest
/// ancestor directory containing one).
pub(super) fn package_has_types(effective_root: &Path, spec: &str) -> bool {
  let Some(rest) = spec.strip_prefix("node:") else {
    return bare_package_has_types(effective_root, spec);
  };
  let _ = rest;
  has_types_node(effective_root)
}

pub(super) fn has_types_node(effective_root: &Path) -> bool {
  let mut current: Option<&Path> = Some(effective_root);
  while let Some(dir) = current {
    if dir.join("node_modules/@types/node").is_dir() {
      return true;
    }
    current = dir.parent();
  }
  false
}

pub(super) fn bare_package_has_types(effective_root: &Path, spec: &str) -> bool {
  let (package, types_name) = if let Some(stripped) = spec.strip_prefix('@') {
    let mut parts = stripped.splitn(2, '/');
    let scope = parts.next().unwrap_or("");
    let name = parts.next().unwrap_or("");
    if name.is_empty() {
      return false;
    }
    (format!("@{scope}/{name}"), format!("{scope}__{name}"))
  } else {
    let head = spec.split('/').next().unwrap_or(spec);
    (head.to_owned(), head.to_owned())
  };
  let nm = effective_root.join("node_modules");
  if nm.join("@types").join(&types_name).is_dir() {
    return true;
  }
  // A bare Node built-in name (`fs`, `path`, …) is typed by
  // `@types/node` when present.
  if !spec.contains('/') && is_node_builtin(spec) && has_types_node(effective_root) {
    return true;
  }
  let pkg_dir = nm.join(&package);
  if !pkg_dir.is_dir() {
    return false;
  }
  if dir_has_dts(&pkg_dir) {
    return true;
  }
  let manifest = pkg_dir.join("package.json");
  if let Ok(text) = std::fs::read_to_string(&manifest)
    && text.contains(".d.ts")
  {
    return true;
  }
  // One level down (`dist/index.d.ts` style entries).
  if let Ok(entries) = std::fs::read_dir(&pkg_dir) {
    for entry in entries.flatten() {
      if entry.path().is_dir() && dir_has_dts(&entry.path()) {
        return true;
      }
    }
  }
  false
}

pub(super) fn dir_has_dts(dir: &Path) -> bool {
  let Ok(entries) = std::fs::read_dir(dir) else {
    return false;
  };
  entries.flatten().any(|entry| {
    entry.path().extension().is_some_and(|ext| ext == "ts")
      && entry.path().to_string_lossy().ends_with(".d.ts")
  })
}

pub(super) fn is_node_builtin(name: &str) -> bool {
  matches!(
    name,
    "assert"
      | "buffer"
      | "child_process"
      | "cluster"
      | "console"
      | "constants"
      | "crypto"
      | "dgram"
      | "dns"
      | "domain"
      | "events"
      | "fs"
      | "http"
      | "http2"
      | "https"
      | "inspector"
      | "module"
      | "net"
      | "os"
      | "path"
      | "perf_hooks"
      | "process"
      | "punycode"
      | "querystring"
      | "readline"
      | "repl"
      | "stream"
      | "string_decoder"
      | "sys"
      | "timers"
      | "tls"
      | "trace_events"
      | "tty"
      | "url"
      | "util"
      | "v8"
      | "vm"
      | "wasi"
      | "worker_threads"
      | "zlib"
  )
}
