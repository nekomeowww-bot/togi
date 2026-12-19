use super::{ArrayData, CtorId, CtorPat, LitKey, Pat};

/// Specializes an array pattern by a length constructor: exact
/// lengths take elements front and back from the pattern; the
/// unbounded length takes that many leading elements (the segment's
/// `front` count, chosen so suffix elements always fall in the tail
/// slice), then a tail-array pattern for the remainder. A
/// middle-slice pattern other than a wildcard (or one matching only
/// the empty slice) does not specialize against the unbounded
/// length when its prefix is shorter than the front count.
pub(super) fn specialize_array_pat(ap: &ArrayData, ctor_id: &CtorId) -> Option<Vec<Pat>> {
  let middle_is_wildcard = matches!(ap.middle.as_ref(), Pat::Wildcard);
  let middle_matches_empty = matches!(
    ap.middle.as_ref(),
    Pat::Array(inner)
      if inner.exact == Some(0) && inner.prefix.is_empty() && inner.suffix.is_empty()
  );
  match ctor_id {
    CtorId::ArrayExact(length) => {
      let length = *length;
      let min = ap.prefix.len() + ap.suffix.len();
      if ap.exact.is_some_and(|exact| exact != length) || length < min {
        return None;
      }
      if !(middle_is_wildcard || (length == min && middle_matches_empty)) {
        return None;
      }
      let mut args = vec![Pat::Wildcard; length];
      for (index, pat) in ap.prefix.iter().enumerate() {
        args[index] = pat.clone();
      }
      for (offset, pat) in ap.suffix.iter().enumerate() {
        args[length - ap.suffix.len() + offset] = pat.clone();
      }
      Some(args)
    },
    CtorId::ArrayInterval { front, .. } => {
      if ap.exact.is_some() {
        return None;
      }
      let front = *front;
      if !middle_is_wildcard && ap.prefix.len() < front {
        return None;
      }
      let mut args: Vec<Pat> = (0 .. front)
        .map(|index| ap.prefix.get(index).cloned().unwrap_or(Pat::Wildcard))
        .collect();
      let tail = if ap.prefix.len() >= front {
        ArrayData {
          prefix: ap.prefix[front ..].to_vec(),
          middle: ap.middle.clone(),
          suffix: ap.suffix.clone(),
          exact: None,
        }
      } else {
        ArrayData {
          prefix: Vec::new(),
          middle: Box::new(Pat::Wildcard),
          suffix: ap.suffix.clone(),
          exact: None,
        }
      };
      args.push(Pat::Array(tail));
      Some(args)
    },
    _ => None,
  }
}

/// The minimum lengths of a constructor's argument columns: all
/// zero except an unbounded array segment's tail argument,
/// which holds at least `lo - front` elements (the segment's
/// lengths minus the leading elements split off). Without this,
/// a tail shorter than any segment value allows would read as a
/// spurious missing pattern.
pub(super) fn ctor_arg_mins(id: &CtorId, argc: usize) -> Vec<usize> {
  let mut mins = vec![0; argc];
  if let CtorId::ArrayInterval { lo, front } = id
    && let Some(last) = mins.last_mut()
  {
    *last = lo - front;
  }
  mins
}

/// The declared-field index a pattern field's runtime key names.
pub(super) fn field_index_for_key(fields: &[Option<String>], key: Option<&str>) -> Option<usize> {
  match key {
    None => (!fields.is_empty()).then_some(0),
    Some(key) => {
      if let Some(index) = fields
        .iter()
        .position(|field| field.as_deref() == Some(key))
      {
        return Some(index);
      }
      if key == "value" && fields.len() == 1 {
        return Some(0);
      }
      key
        .parse::<usize>()
        .ok()
        .filter(|index| *index < fields.len())
    },
  }
}

/// Parses an integer literal spelling (`1_000`, `0xFF`, `-1`) to
/// its value.
pub(super) fn parse_int_literal(text: &str) -> Option<i128> {
  let clean: String = text.chars().filter(|ch| *ch != '_').collect();
  let (sign, rest) = clean.strip_prefix('-').map_or_else(
    || (1_i128, clean.strip_prefix('+').unwrap_or(clean.as_str())),
    |rest| (-1_i128, rest),
  );
  let rest = rest.strip_suffix('n').unwrap_or(rest);
  let mut radix = 10_u32;
  let mut digits = rest;
  for (prefix, base) in [
    ("0x", 16),
    ("0X", 16),
    ("0b", 2),
    ("0B", 2),
    ("0o", 8),
    ("0O", 8),
  ] {
    if let Some(stripped) = rest.strip_prefix(prefix) {
      radix = base;
      digits = stripped;
      break;
    }
  }
  i128::from_str_radix(digits, radix)
    .ok()
    .map(|value| sign * value)
}

/// The literal key of a number literal as written.
pub(super) fn lit_key_number(text: &str) -> LitKey {
  let clean: String = text.chars().filter(|ch| *ch != '_').collect();
  if let Some(big) = clean.strip_suffix('n') {
    return LitKey::BigInt(big.to_owned());
  }
  if let Some(value) = parse_int_literal(&clean) {
    return LitKey::Int(value);
  }
  clean.parse::<f64>().map_or_else(
    |_| LitKey::Range(clean.clone()),
    |value| {
      let canonical = if value == 0.0 { 0.0 } else { value };
      LitKey::Float(canonical.to_bits())
    },
  )
}

/// The literal key of a literal *type's* text (`'left'`, `200`,
/// `true` as written in an annotation).
pub(super) fn lit_key_from_type_text(text: &str) -> LitKey {
  let text = text.trim();
  if let Some(inner) = text
    .strip_prefix('\'')
    .and_then(|rest| rest.strip_suffix('\''))
    .or_else(|| {
      text
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'))
    })
  {
    return LitKey::Str(unescape_string_literal(inner));
  }
  match text {
    "true" => LitKey::Bool(true),
    "false" => LitKey::Bool(false),
    _ => lit_key_number(text),
  }
}

/// Decodes the escapes of a quoted literal's inner text (the
/// common JavaScript escapes; an unknown escape keeps its char).
pub(super) fn unescape_string_literal(inner: &str) -> String {
  let mut out = String::new();
  let mut chars = inner.chars().peekable();
  while let Some(ch) = chars.next() {
    if ch != '\\' {
      out.push(ch);
      continue;
    }
    match chars.next() {
      Some('n') => out.push('\n'),
      Some('r') => out.push('\r'),
      Some('t') => out.push('\t'),
      Some('0') => out.push('\0'),
      Some('b') => out.push('\u{8}'),
      Some('f') => out.push('\u{c}'),
      Some('v') => out.push('\u{b}'),
      Some('x') => out.push(decode_hex_escape(&mut chars, 2)),
      Some('u') => out.push(decode_unicode_escape(&mut chars)),
      Some(other) => out.push(other),
      None => out.push('\\'),
    }
  }
  out
}

fn decode_unicode_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> char {
  if chars.peek() == Some(&'{') {
    chars.next();
    let mut hex = String::new();
    for ch in chars.by_ref() {
      if ch == '}' {
        break;
      }
      hex.push(ch);
    }
    u32::from_str_radix(&hex, 16)
      .ok()
      .and_then(char::from_u32)
      .unwrap_or('\u{fffd}')
  } else {
    decode_hex_escape(chars, 4)
  }
}

fn decode_hex_escape(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, digits: usize) -> char {
  let mut hex = String::new();
  while hex.len() < digits {
    match chars.peek() {
      Some(ch) if ch.is_ascii_hexdigit() => {
        hex.push(chars.next().expect("peeked a character"));
      },
      _ => break,
    }
  }
  u32::from_str_radix(&hex, 16)
    .ok()
    .and_then(char::from_u32)
    .unwrap_or('\u{fffd}')
}

/// Whether a normalized pattern contains a test the exhaustiveness
/// analysis could not read against its subject type.
pub(super) fn pat_contains_opaque(pat: &Pat) -> bool {
  match pat {
    Pat::Opaque | Pat::Never => true,
    Pat::Wildcard | Pat::Lit(_) => false,
    Pat::Or(alternatives) => alternatives.iter().any(pat_contains_opaque),
    Pat::Array(ap) =>
      ap.prefix
        .iter()
        .chain(ap.suffix.iter())
        .any(pat_contains_opaque)
        || pat_contains_opaque(&ap.middle),
    Pat::Ctor(ctor) => ctor.args.iter().any(pat_contains_opaque),
  }
}

/// Renders a pattern (a witness) in togi syntax for diagnostics:
/// `_`, literals, `Rect { .. }`, `Some(_)`, `[_, ..]`, …
pub(super) fn print_pat(pat: &Pat) -> String {
  match pat {
    Pat::Wildcard | Pat::Opaque | Pat::Never => "_".to_owned(),
    Pat::Lit(key) => print_lit_key(key),
    Pat::Or(alternatives) => alternatives
      .iter()
      .map(print_pat)
      .collect::<Vec<_>>()
      .join(" | "),
    Pat::Array(ap) => {
      let mut parts: Vec<String> = ap.prefix.iter().map(print_pat).collect();
      if ap.exact.is_none() {
        parts.push("..".to_owned());
      }
      parts.extend(ap.suffix.iter().map(print_pat));
      format!("[{}]", parts.join(", "))
    },
    Pat::Ctor(ctor) => print_ctor(ctor),
  }
}

pub(super) fn print_lit_key(key: &LitKey) -> String {
  match key {
    LitKey::Str(value) => format!(
      "'{}'",
      value
        .replace('\\', "\\\\")
        .replace('\'', "\\'")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
        .replace('\0', "\\0")
        .replace('\u{8}', "\\b")
        .replace('\u{c}', "\\f")
        .replace('\u{b}', "\\v")
    ),
    LitKey::Bool(value) => value.to_string(),
    LitKey::Int(value) => value.to_string(),
    LitKey::Float(bits) => {
      let value = f64::from_bits(*bits);
      if value.is_nan() {
        "Number::NaN".to_owned()
      } else if value == f64::INFINITY {
        "Number::Infinity".to_owned()
      } else if value == f64::NEG_INFINITY {
        "-Number::Infinity".to_owned()
      } else {
        format!("{value}")
      }
    },
    LitKey::BigInt(text) => format!("{text}n"),
    LitKey::Range(text) => text.clone(),
  }
}

pub(super) fn print_ctor(ctor: &CtorPat) -> String {
  match &ctor.id {
    CtorId::Bool(value) => value.to_string(),
    CtorId::Unit => "()".to_owned(),
    CtorId::Lit(key) => print_lit_key(key),
    CtorId::Core(name) =>
      if ctor.args.is_empty() {
        name.clone()
      } else {
        format!("{}({})", name, print_pat(&ctor.args[0]))
      },
    CtorId::Variant(_, name) => print_named_ctor(name, ctor),
    CtorId::Struct(decl) => print_named_ctor(&decl.name, ctor),
    CtorId::Tuple => {
      let parts: Vec<String> = ctor.args.iter().map(print_pat).collect();
      if parts.len() == 1 {
        format!("({},)", parts[0])
      } else {
        format!("({})", parts.join(", "))
      }
    },
    CtorId::Record => {
      if ctor.args.iter().all(|arg| matches!(arg, Pat::Wildcard)) {
        return "_".to_owned();
      }
      let mut parts: Vec<String> = Vec::new();
      for (index, arg) in ctor.args.iter().enumerate() {
        let name = ctor
          .arg_names
          .get(index)
          .and_then(|name| name.as_ref())
          .map_or("…", String::as_str);
        if matches!(arg, Pat::Wildcard) {
          continue;
        }
        parts.push(format!("{name}: {}", print_pat(arg)));
      }
      parts.push("..".to_owned());
      format!("{{ {} }}", parts.join(", "))
    },
    CtorId::ArrayExact(_) => {
      let parts: Vec<String> = ctor.args.iter().map(print_pat).collect();
      format!("[{}]", parts.join(", "))
    },
    CtorId::ArrayInterval { lo, .. } =>
      if *lo == 0 {
        "_".to_owned()
      } else {
        let mut parts: Vec<String> = (0 .. *lo).map(|_| "_".to_owned()).collect();
        parts.push("..".to_owned());
        format!("[{}]", parts.join(", "))
      },
  }
}

/// Prints a variant/struct witness: `Name`, `Name(..)` for a single
/// unnamed field, or `Name { … }` with named fields (and a trailing
/// `..` for multi-field constructors, ADR-0021).
pub(super) fn print_named_ctor(name: &str, ctor: &CtorPat) -> String {
  if ctor.args.is_empty() {
    return name.to_owned();
  }
  let named = ctor.arg_names.iter().any(Option::is_some);
  if ctor.args.iter().all(|arg| matches!(arg, Pat::Wildcard)) {
    return if named {
      format!("{name} {{ .. }}")
    } else {
      format!("{name}(..)")
    };
  }
  let multi = ctor.args.len() > 1;
  let mut parts: Vec<String> = Vec::new();
  for (index, arg) in ctor.args.iter().enumerate() {
    let field_name = ctor.arg_names.get(index).and_then(|field| field.as_ref());
    if multi && matches!(arg, Pat::Wildcard) {
      continue;
    }
    parts.push(match field_name {
      Some(field) if named => format!("{field}: {}", print_pat(arg)),
      _ => print_pat(arg),
    });
  }
  if multi
    && ctor
      .args
      .last()
      .is_some_and(|arg| matches!(arg, Pat::Wildcard))
  {
    parts.push("..".to_owned());
  }
  if named {
    format!("{name} {{ {} }}", parts.join(", "))
  } else {
    format!("{name}({})", parts.join(", "))
  }
}
