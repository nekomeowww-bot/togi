//! Grammar rules. Each rule emits `biome_parser` events; the tree shape they
//! produce must match `togi.ungram`.

mod expression;
mod jsx;
mod list;
mod pattern;
mod types;

use biome_parser::{
  CompletedMarker,
  Marker,
  Parser,
  TokenSet,
  diagnostic::expected_node,
  parse_lists::{ParseNodeList, ParseSeparatedList},
  parse_recovery::{ParseRecoveryTokenSet, RecoveryError, RecoveryResult},
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
  token_set,
  token_source::TokenSource,
};
use biome_rowan::TextRange;

pub use self::expression::parse_expression;
use self::{
  expression::{
    literal,
    parse_if_condition,
    parse_member_name,
    parse_switch_habit,
    parse_throw_habit,
    starts_operand,
    switch_ahead,
  },
  list::Delimited,
  pattern::parse_pattern,
  types::{parse_field, parse_reference_type, parse_type, parse_type_parameters},
};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  parser::TogiParser,
};
use crate::{
  diagnostics::{Fix, TextEdit},
  grammar::types::{parse_effect_row, parse_effect_sum, parse_return_type},
};

/// Tokens that can start an item at the top level: a declaration, an import
/// or export, a doc comment or attribute, a top-level `let`, or the start of
/// an expression or assignment statement. Item recovery stops at the next
/// line that starts with one of these, so a junk line between items stays one
/// bogus item without swallowing the statement after it.
const ITEM_START: TokenSet<TogiSyntaxKind> = token_set![
  T![effect],
  T![fn],
  T![struct],
  T![enum],
  T![type],
  T![import],
  T![export],
  T![let],
  T![for],
  T![while],
  T![return],
  T![break],
  T![continue],
  T![if],
  T![new],
  T![unsafe],
  T![self],
  T![true],
  T![false],
  T![#],
  T!['('],
  T!['['],
  T!['{'],
  T![-],
  T![+],
  T![!],
  IDENT,
  TOGI_NUMBER_LITERAL,
  TOGI_STRING_LITERAL,
  TOGI_RAW_STRING_LITERAL,
  TOGI_MULTILINE_STRING_LITERAL,
  TOGI_RAW_MULTILINE_STRING_LITERAL,
  TOGI_STRING_HEAD,
  TOGI_MULTILINE_STRING_HEAD,
  ERROR_TOKEN
];

pub fn parse_module(p: &mut TogiParser) {
  let m = p.start();
  p.eat(UNICODE_BOM);
  ItemList.parse_list(p);
  m.complete(p, TOGI_MODULE);
}

/// Reports a second statement or item on the same line (ADR-0008).
pub fn expect_line_break(p: &mut TogiParser, what: &str, end: TogiSyntaxKind) {
  if !p.at(EOF) && !p.at(end) && !p.has_preceding_line_break() {
    p.error(p.err_builder(
      format!("expected a line break after the {what}"),
      p.cur_range(),
    ));
  }
}

/// Expects the `}` closing a block opened at `open_range`. An unclosed
/// block is reported at its opening brace, not at whatever follows it
/// (ADR-0008): the token found there usually starts the next item, which
/// still parses as an item.
pub fn expect_closing_brace(p: &mut TogiParser, open_range: TextRange) {
  if p.at(T!['}']) {
    p.bump(T!['}']);
  } else {
    p.error(p.err_builder("expected `}` to close the block opened here", open_range));
  }
}

/// Eats any `;` terminators after an item, statement or clause (ADR-0008):
/// togi ends those with a line break, not a semicolon. A `;` with more code
/// after it on the same line is replaced by a line break; a `;` at the end of
/// the line (or before the enclosing `}`/EOF) is simply removed. Returns
/// whether a replacement already separates the next element from this one,
/// so the caller can skip its line-break check.
fn eat_semicolons(p: &mut TogiParser, end: TogiSyntaxKind) -> bool {
  let mut separated = false;
  while p.at(T![;]) {
    let range = p.cur_range();
    // The `;` becomes skipped trivia on the next token: no list node has a
    // slot for it, and a stray token there would bogus-convert its parent.
    p.parse_as_skipped_trivia_tokens(|p| p.bump(T![;]));
    let at_end = p.at(end) || p.at(EOF);
    let replace = !at_end && !p.has_preceding_line_break();
    separated = separated || replace;
    let (hint, fix_message, replacement) = if replace {
      (
        "replace the `;` with a line break",
        "replace `;` with a line break",
        "\n",
      )
    } else {
      ("remove the `;`", "remove `;`", "")
    };
    p.error(
      p.err_builder(
        "unexpected `;`: togi ends statements with a line break",
        range,
      )
      .with_hint(hint),
    );
    p.add_fix(range, Fix {
      message: fix_message.to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: replacement.to_owned(),
      }],
    });
  }
  separated
}

/// Item keywords that can start the line after a broken foreign declaration
/// (`impl`/`class` without a body brace): recovery stops there instead of
/// swallowing the next item.
const FOREIGN_HEAD_STOP: TokenSet<TogiSyntaxKind> = token_set![
  T![fn],
  T![struct],
  T![enum],
  T![type],
  T![effect],
  T![import],
  T![export],
  T![#],
];

/// Parses an `impl` block or a `class` declaration (ADR-0005, ADR-0008) into
/// a bogus item/expression: the keyword, its head (`Type`, `Name extends …`),
/// and the balanced `{ … }` body are kept flat inside the bogus node, so
/// recovery stays local and the items after it still parse as items. The
/// diagnostic says what to write instead; there is no mechanical fix.
fn parse_foreign_form(
  p: &mut TogiParser,
  m: Marker,
  bogus_kind: TogiSyntaxKind,
) -> CompletedMarker {
  let is_impl = p.at(T![impl]);
  p.bump_any();
  while !p.at(T!['{']) && !p.at(EOF) {
    if p.has_preceding_line_break() && p.at_ts(FOREIGN_HEAD_STOP) {
      break;
    }
    p.bump_any();
  }
  if p.at(T!['{']) {
    let mut depth = 0_usize;
    loop {
      if p.at(EOF) {
        break;
      }
      if p.at(T!['{']) {
        depth += 1;
      } else if p.at(T!['}']) {
        depth -= 1;
      }
      p.bump_any();
      if depth == 0 {
        break;
      }
    }
  }
  let completed = m.complete(p, bogus_kind);
  let range = completed.range(p);
  if is_impl {
    p.error(
      p.err_builder("togi has no `impl` blocks", range)
        .with_hint("declare the method directly: `fn Type::method(self, …) { … }` (ADR-0005)"),
    );
  } else {
    p.error(
      p.err_builder("togi has no `class` declarations", range)
        .with_hint(
          "declare a `struct` and its methods as `fn Type::method(self, …) { … }`; \
       construct extern classes with `new` (ADR-0005)",
        ),
    );
  }
  completed
}

/// `@test` or `@[test]`: the attribute habit. The `@` (and any brackets)
/// and the name stay flat in a bogus item; the fix rewrites `@test` to
/// `#[test]`.
fn parse_at_attribute(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let at_range = p.cur_range();
  p.bump_any();
  let bracketed = p.at(T!['[']);
  if bracketed {
    p.bump(T!['[']);
  }
  let name_end = match parse_name(p) {
    Present(name) => name.range(p).end(),
    Absent => at_range.end(),
  };
  if bracketed && p.at(T![']']) {
    p.bump(T![']']);
  }
  let completed = m.complete(p, TOGI_BOGUS_ITEM);
  let _ = completed;
  p.error(
    p.err_builder("`@` is not togi syntax", at_range)
      .with_hint("attributes use `#[…]`: write `#[test]`"),
  );
  let mut edits = vec![TextEdit {
    range: at_range,
    replacement: if bracketed {
      "#".to_owned()
    } else {
      "#[".to_owned()
    },
  }];
  if !bracketed {
    edits.push(TextEdit {
      range: TextRange::empty(name_end),
      replacement: "]".to_owned(),
    });
  }
  p.add_fix(at_range, Fix {
    message: "rewrite `@test` as `#[test]`".to_owned(),
    edits,
  });
  completed
}

/// `interface Bar { x: Number }`: the TypeScript habit, kept flat in a
/// bogus item like `impl`/`class` so recovery stays local. No fix: the
/// declaration must be rewritten as a structural type.
fn parse_interface_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(IDENT);
  while !p.at(T!['{']) && !p.at(EOF) {
    if p.has_preceding_line_break() && p.at_ts(FOREIGN_HEAD_STOP) {
      break;
    }
    p.bump_any();
  }
  if p.at(T!['{']) {
    let mut depth = 0_usize;
    loop {
      if p.at(EOF) {
        break;
      }
      if p.at(T!['{']) {
        depth += 1;
      } else if p.at(T!['}']) {
        depth -= 1;
      }
      p.bump_any();
      if depth == 0 {
        break;
      }
    }
  }
  let completed = m.complete(p, TOGI_BOGUS_ITEM);
  let range = completed.range(p);
  p.error(
    p.err_builder("`interface` is not togi syntax", range)
      .with_hint("declare a structural type: `type Bar = { x: Number }`"),
  );
  completed
}

struct ItemList;

impl ParseNodeList for ItemList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_ITEM_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let item = parse_item(p);
    if item.is_present() && !eat_semicolons(p, EOF) {
      expect_line_break(p, "item", EOF);
    }
    item
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(EOF)
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    if let Present(item) = parsed {
      return Ok(item);
    }
    if p.at(EOF) {
      return Err(RecoveryError::Eof);
    }
    p.error(expected_node("item", p.cur_range(), p));
    // Skip to the next line that starts with an item, keeping the skipped tokens
    // in a bogus item so that nothing is lost.
    let m = p.start();
    p.bump_any();
    while !(p.at(EOF) || p.has_preceding_line_break() && p.at_ts(ITEM_START)) {
      p.bump_any();
    }
    Ok(m.complete(p, TOGI_BOGUS_ITEM))
  }
}

fn parse_item(p: &mut TogiParser) -> ParsedSyntax {
  // `@test` is the attribute habit (ADR-0008): kept in a bogus item, with a
  // fix to `#[test]`. The lexer stays silent on `@` so this is the only
  // diagnostic.
  if p.at(ERROR_TOKEN) && p.cur_text() == "@" {
    return Present(parse_at_attribute(p));
  }
  // `async fn`: a function is async when it awaits (ADR-0007), so drop the
  // keyword as skipped trivia and parse the declaration normally.
  if p.at(IDENT) && p.cur_text() == "async" && p.lookahead(1) == T![fn] {
    let range = p.cur_range();
    p.parse_as_skipped_trivia_tokens(|p| p.bump(IDENT));
    p.error(
      p.err_builder("`async` is not togi syntax", range)
        .with_hint(
          "a function is async when it awaits: drop `async`, write `fn name() { … }`, \
         and use `.await` inside",
        ),
    );
    p.add_fix(range, Fix {
      message: "drop `async`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: String::new(),
      }],
    });
  }
  if p.at(T![import]) {
    return Present(parse_import_declaration(p));
  }
  let m = p.start();
  let has_attributes = parse_attributes(p).is_present();
  // `pub` is the Rust spelling of `export` (ADR-0018): it is remapped to the
  // export token so the declaration parses normally, and the diagnostic's
  // fix rewrites it.
  let has_export = if p.at(T![pub]) {
    diagnose_pub(p);
    true
  } else if p.at(T![export]) {
    p.bump(T![export]);
    true
  } else {
    false
  };
  if has_export {
    // `export type * …` / `export type { … }` is not togi syntax (ADR-0018);
    // `export type Name = …` further down is, and is left alone.
    if p.at(T![type]) && (p.lookahead(1) == T![*] || p.lookahead(1) == T!['{']) {
      let range = p.cur_range();
      // Skipped trivia, as for semicolons: the declaration that follows has
      // no slot for a stray `type` token.
      p.parse_as_skipped_trivia_tokens(|p| p.bump(T![type]));
      p.error(
        p.err_builder("`export type` is not togi syntax", range)
          .with_hint(
            "drop `type`: write `export * from '…'` or `export { … } from '…'`; \
           the compiler erases type-only re-exports itself (ADR-0018)",
          ),
      );
      p.add_fix(range, Fix {
        message: "drop `type`".to_owned(),
        edits: vec![TextEdit {
          range,
          replacement: String::new(),
        }],
      });
    }
    match p.cur() {
      T!['{'] => return Present(parse_export_named_declaration(p, m)),
      T![*] => return Present(parse_export_all_declaration(p, m)),
      T![default] => return Present(parse_export_default_declaration(p, m)),
      _ => {},
    }
  }
  // `interface Name { … }` is the TypeScript habit: a structural `type`.
  if p.at(IDENT) && p.cur_text() == "interface" {
    return Present(parse_interface_declaration(p, m));
  }
  match p.cur() {
    T![fn] => Present(parse_fn_declaration(p, m)),
    T![struct] => Present(parse_struct_declaration(p, m)),
    T![enum] => Present(parse_enum_declaration(p, m)),
    T![type] => Present(parse_type_alias_declaration(p, m)),
    T![effect] => Present(parse_effect_declaration(p, m)),
    T![impl] | T![class] => Present(parse_foreign_form(p, m, TOGI_BOGUS_ITEM)),
    _ =>
      if has_attributes || has_export {
        p.error(p.err_builder(
          "expected a declaration after the attribute or `export`",
          p.cur_range(),
        ));
        m.abandon(p);
        Absent
      } else {
        m.abandon(p);
        parse_top_level_statement(p)
      },
  }
}

/// `pub` or `pub(crate)` before a declaration: the Rust habit (ADR-0018).
/// The token is remapped to `export` (and any `(…)` restriction is swallowed
/// with it) so the declaration parses as an exported one; the fix rewrites
/// the whole `pub(…)` to `export`.
fn diagnose_pub(p: &mut TogiParser) {
  let start = p.cur_range();
  p.bump_remap(T![export]);
  let mut end = start.end();
  if p.at(T!['(']) {
    // The `(…)` restriction has no slot in the declaration either, so it is
    // skipped as trivia along with the `pub` it followed.
    p.parse_as_skipped_trivia_tokens(|p| {
      let mut depth = 0_usize;
      loop {
        if p.at(EOF) {
          break;
        }
        if p.at(T!['(']) {
          depth += 1;
        } else if p.at(T![')']) {
          depth -= 1;
        }
        end = p.cur_range().end();
        p.bump_any();
        if depth == 0 {
          break;
        }
      }
    });
  }
  let range = TextRange::new(start.start(), end);
  p.error(
    p.err_builder("`pub` is not togi syntax", range)
      .with_hint("togi marks exports with `export`, as in JavaScript (ADR-0018)"),
  );
  p.add_fix(range, Fix {
    message: "replace `pub` with `export`".to_owned(),
    edits: vec![TextEdit {
      range,
      replacement: "export".to_owned(),
    }],
  });
}

/// A top-level statement: module-level code runs as in JavaScript
/// (`app.get(...)`, ADR-0018), reusing the block statement nodes — `let`,
/// `for`/`while`, assignment and expression statements, and (so the
/// semantic stage can reject them with a diagnostic rather than a parse
/// error) `return`, `break` and `continue`.
fn parse_top_level_statement(p: &mut TogiParser) -> ParsedSyntax {
  parse_statement(p)
}

/// Every ECMAScript import form (ADR-0031): `import { a, b } from 'x'`,
/// `import X from 'x'`, `import * as X from 'x'`, a default binding followed
/// by named or namespace specifiers (`import X, { a } from 'x'`,
/// `import X, * as Y from 'x'`), and the side-effect form `import 'x'` with
/// no bindings and no `from`. `import type …` is the TypeScript habit: the
/// `type` token is skipped as trivia and dropped by the diagnostic's fix, so
/// the specifiers parse normally (ADR-0018).
fn parse_import_declaration(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![import]);
  if p.at(T![type]) && matches!(p.lookahead(1), T!['{'] | T![*] | IDENT) {
    let range = p.cur_range();
    p.parse_as_skipped_trivia_tokens(|p| p.bump(T![type]));
    p.error(
      p.err_builder("`import type` is not togi syntax", range)
        .with_hint(
          "drop `type`: togi knows types from values, so it erases type-only \
         imports itself (ADR-0018)",
        ),
    );
    p.add_fix(range, Fix {
      message: "drop `type`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: String::new(),
      }],
    });
  }
  if p.cur().is_plain_string_literal() {
    // A side-effect import: `import './styles.css'`. The source clause has
    // no `from` token (see `togi.ungram`).
    parse_bare_module_source(p).ok();
  } else {
    let bindings = if p.at(IDENT) {
      let default_marker = p.start();
      parse_name(p).ok();
      let default = Present(default_marker.complete(p, TOGI_IMPORT_DEFAULT_SPECIFIER));
      if p.at(T![,]) {
        p.bump(T![,]);
        parse_import_specifiers(p)
          .or_add_diagnostic(p, |p, range| expected_node("import specifiers", range, p));
      }
      default
    } else {
      parse_import_specifiers(p)
    };
    bindings.or_add_diagnostic(p, |p, range| expected_node("import specifiers", range, p));
    if parse_module_source_clause(p).is_absent() {
      p.error(p.err_builder("expected `from` and a module string", p.cur_range()));
    }
  }
  m.complete(p, TOGI_IMPORT_DECLARATION)
}

/// The specifiers after a default binding, or standing alone: a namespace
/// specifier or a named import list. A lone default binding is parsed by
/// `parse_import_declaration` itself.
fn parse_import_specifiers(p: &mut TogiParser) -> ParsedSyntax {
  match p.cur() {
    T![*] => {
      let m = p.start();
      p.bump(T![*]);
      p.expect(T![as]);
      parse_name(p).or_add_diagnostic(p, |p, range| expected_node("namespace name", range, p));
      Present(m.complete(p, TOGI_NAMESPACE_SPECIFIER))
    },
    T!['{'] => {
      let m = p.start();
      p.bump(T!['{']);
      p.with_newlines(false, |p| {
        Delimited {
          list_kind: TOGI_IMPORT_SPECIFIER_LIST,
          close: T!['}'],
          element_name: "import specifier",
          bogus_kind: TOGI_BOGUS,
          parse_element: parse_import_specifier,
        }
        .parse_list(p);
      });
      p.expect(T!['}']);
      Present(m.complete(p, TOGI_NAMED_IMPORTS))
    },
    _ => Absent,
  }
}

/// `a` or `a as b` inside an import or export list. The first name may be any
/// keyword, as in JavaScript (`import { default as X } from 'x'`,
/// `export { default } from './a.tg'`): in an import a keyword must be
/// renamed with `as`, because the alias is the local binding name, which no
/// keyword can be. An export's alias is an exported name instead, so it may
/// be a keyword too (`export { handler as default }`); an import's alias is
/// a binding name, so it may not.
fn parse_module_specifier(p: &mut TogiParser, kind: TogiSyntaxKind, export: bool) -> ParsedSyntax {
  if !p.at(IDENT) && !p.cur().is_keyword() {
    return Absent;
  }
  let m = p.start();
  let keyword = p
    .cur()
    .is_keyword()
    .then(|| (p.cur_range(), p.cur_text().to_owned()));
  parse_name_or_keyword(p).ok();
  let mut has_as = false;
  if p.at(T![as]) {
    has_as = true;
    p.bump(T![as]);
    if export {
      parse_name_or_keyword(p).or_add_diagnostic(p, |p, range| expected_node("name", range, p));
    } else {
      parse_name(p).or_add_diagnostic(p, |p, range| expected_node("name", range, p));
    }
  }
  if !export
    && !has_as
    && let Some((range, keyword)) = keyword
  {
    p.error(
      p.err_builder(
        format!("`{keyword}` is a keyword and needs a local name in an import"),
        range,
      )
      .with_hint(format!(
        "rename it with `as`: `import {{ {keyword} as localName }} from '…'`"
      )),
    );
  }
  Present(m.complete(p, kind))
}

fn parse_import_specifier(p: &mut TogiParser) -> ParsedSyntax {
  parse_module_specifier(p, TOGI_IMPORT_SPECIFIER, false)
}

fn parse_export_specifier(p: &mut TogiParser) -> ParsedSyntax {
  parse_module_specifier(p, TOGI_EXPORT_SPECIFIER, true)
}

/// `'./styles.css'` with no `from`: the source of a side-effect import. The
/// caller has checked that a plain string literal is next.
fn parse_bare_module_source(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  literal(p, TOGI_STRING_LITERAL_EXPRESSION);
  Present(m.complete(p, TOGI_MODULE_SOURCE_CLAUSE))
}

/// `from './math.tg'`; the source is a plain string literal, never a template.
fn parse_module_source_clause(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![from]) {
    return Absent;
  }
  let m = p.start();
  p.bump(T![from]);
  if p.cur().is_plain_string_literal() {
    literal(p, TOGI_STRING_LITERAL_EXPRESSION);
  } else {
    p.error(p.err_builder("expected a module string", p.cur_range()));
  }
  Present(m.complete(p, TOGI_MODULE_SOURCE_CLAUSE))
}

/// `export { a, b } from './a.tg'`, or without `from` to export local names
/// (ADR-0018). The marker already holds any doc comments, attributes and the
/// `export` token.
fn parse_export_named_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T!['{']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_EXPORT_SPECIFIER_LIST,
      close: T!['}'],
      element_name: "export specifier",
      bogus_kind: TOGI_BOGUS,
      parse_element: parse_export_specifier,
    }
    .parse_list(p);
  });
  p.expect(T!['}']);
  parse_module_source_clause(p).ok();
  m.complete(p, TOGI_EXPORT_NAMED_DECLARATION)
}

/// `export * from './a.tg'` or `export * as ns from './a.tg'` (ADR-0018).
fn parse_export_all_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![*]);
  if p.at(T![as]) {
    p.bump(T![as]);
    parse_name(p).or_add_diagnostic(p, |p, range| expected_node("namespace name", range, p));
  }
  parse_module_source_clause(p).ok();
  m.complete(p, TOGI_EXPORT_ALL_DECLARATION)
}

/// `export default expr` (ADR-0018). The expression must start on the same
/// line, as with `return`: a value on the next line is the next item.
fn parse_export_default_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![default]);
  if p.has_preceding_line_break() {
    p.error(p.err_builder("expected an expression after `default`", p.cur_range()));
  } else {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  }
  m.complete(p, TOGI_EXPORT_DEFAULT_DECLARATION)
}

/// `#[...]` attributes on an item or variant (ADR-0009). Doc comments
/// (ADR-0010) are trivia, so they need no rule here; see `doc_comments.rs`.
fn parse_attributes(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(T![#]) {
    return Absent;
  }
  let m = p.start();
  let list = p.start();
  while p.at(T![#]) {
    parse_attribute(p);
  }
  list.complete(p, TOGI_ATTRIBUTE_LIST);
  Present(m.complete(p, TOGI_ATTRIBUTES))
}

fn parse_attribute(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![#]);
  p.expect(T!['[']);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("attribute name", range, p));
  if p.at(T!['(']) {
    let arguments = p.start();
    p.bump(T!['(']);
    p.with_newlines(false, |p| {
      Delimited {
        list_kind: TOGI_ATTRIBUTE_ARGUMENT_LIST,
        close: T![')'],
        element_name: "attribute argument",
        bogus_kind: TOGI_BOGUS,
        parse_element: parse_attribute_argument,
      }
      .parse_list(p);
    });
    p.expect(T![')']);
    arguments.complete(p, TOGI_ATTRIBUTE_ARGUMENTS);
  }
  p.expect(T![']']);
  m.complete(p, TOGI_ATTRIBUTE);
}

fn parse_attribute_argument(p: &mut TogiParser) -> ParsedSyntax {
  // Named attribute arguments use `:` like record fields (ADR-0009); Rust's
  // `=` gets a diagnostic whose fix is `:`, remapped so the argument parses
  // as a plain named argument either way.
  if p.at(IDENT) && p.lookahead(1) == T![:] {
    let m = p.start();
    parse_name(p).ok();
    p.bump(T![:]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    return Present(m.complete(p, TOGI_ATTRIBUTE_ASSIGNMENT));
  }
  if p.at(IDENT) && p.lookahead(1) == T![=] {
    let m = p.start();
    parse_name(p).ok();
    let range = p.cur_range();
    p.bump_remap(T![:]);
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
    let completed = m.complete(p, TOGI_ATTRIBUTE_ASSIGNMENT);
    p.error(
      p.err_builder(
        "expected `:` for a named attribute argument, not `=`",
        range,
      )
      .with_hint("named attribute arguments use `:` like record fields: `reason: '…'`"),
    );
    p.add_fix(range, Fix {
      message: "replace `=` with `:`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: ":".to_owned(),
      }],
    });
    return Present(completed);
  }
  parse_expression(p)
}

/// `fn name(params) -> Type with e = expr`, or a
/// method `fn Type::name(self, ...)`.
fn parse_fn_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![fn]);
  if at_method_receiver(p) {
    parse_method_receiver(p).ok();
    // Like `Type::name` in expressions, a method name may be a keyword
    // (`fn Map::new()`, `fn Int::from(n)`).
    parse_member_name(p);
  } else {
    parse_name(p).or_add_diagnostic(p, |p, range| expected_node("function name", range, p));
  }
  parse_type_parameters(p).ok();
  parse_parameters(p);
  parse_return_type(p).ok();
  parse_effect_row(p).ok();
  parse_function_body(p);
  m.complete(p, TOGI_FN_DECLARATION)
}

/// Whether the tokens at the cursor are a method receiver: a type name,
/// dotted or with arguments, followed by `::` (`Type::`, `Map<K, V>::`).
/// A plain `name<T>(...)` is a generic function, not a method, so the angle
/// brackets are skipped as a balanced run.
fn at_method_receiver(p: &mut TogiParser) -> bool {
  if !p.at(IDENT) {
    return false;
  }
  let mut index = 1;
  while p.lookahead(index) == T![.] && p.lookahead(index + 1) == IDENT {
    index += 2;
  }
  if p.lookahead(index) == T![<] {
    let mut depth = 0_usize;
    loop {
      match p.lookahead(index) {
        T![<] => depth += 1,
        T![>] => {
          depth -= 1;
          if depth == 0 {
            index += 1;
            break;
          }
        },
        EOF => return false,
        _ => {},
      }
      index += 1;
    }
  }
  p.lookahead(index) == T![::]
}

/// `Type::`, the receiver of a method declaration.
fn parse_method_receiver(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  parse_reference_type(p);
  p.bump(T![::]);
  Present(m.complete(p, TOGI_METHOD_RECEIVER))
}

/// What a lookahead scan of one delimited run (`( … )` or `{ … }`) found
/// at its own depth: a named first element (`name: …`), how many elements
/// it holds, and whether an element is a bare `..` rest.
pub struct DelimitedScan {
  pub(super) has_named: bool,
  pub(super) elements: usize,
  pub(super) has_rest: bool,
}

/// Scans the delimited run at the cursor without consuming it, at the
/// run's own depth only (nested brackets and `<…>` hide their contents).
/// The parser uses this to tell named-field braces from a single unnamed
/// field before the fields themselves are parsed.
pub fn scan_delimited(p: &mut TogiParser) -> DelimitedScan {
  let mut scan = DelimitedScan {
    has_named: false,
    elements: 0,
    has_rest: false,
  };
  let mut depth: i32 = 0;
  let mut at_element_start = false;
  for index in 0 .. 512usize {
    let kind = p.lookahead(index);
    match kind {
      EOF => break,
      T!['('] | T!['['] | T!['{'] | T![<] => {
        if depth == 1 && at_element_start {
          scan.elements += 1;
          at_element_start = false;
        }
        depth += 1;
        if index == 0 {
          at_element_start = true;
        }
      },
      T![')'] | T![']'] | T!['}'] | T![>] => {
        depth -= 1;
        if depth <= 0 {
          break;
        }
      },
      T![,] if depth == 1 => {
        at_element_start = true;
      },
      T![..] if depth == 1 && at_element_start => {
        scan.has_rest = true;
        scan.elements += 1;
        at_element_start = false;
      },
      _ if depth == 1 && at_element_start => {
        scan.elements += 1;
        if (kind == IDENT || kind.is_keyword()) && p.lookahead(index + 1) == T![:] {
          scan.has_named = true;
        }
        at_element_start = false;
      },
      _ => {},
    }
  }
  scan
}

/// The `{ … }` or `( … )` fields of a struct or variant declaration
/// (ADR-0021): named fields use braces, a single unnamed field uses
/// parentheses. The wrong delimiter for the field shape is a habit
/// diagnostic whose fix swaps the delimiters.
fn parse_declaration_fields(
  p: &mut TogiParser,
  fields_kind: TogiSyntaxKind,
  brace_example: &str,
  paren_example: &str,
) {
  let brace = p.at(T!['{']);
  let open_range = p.cur_range();
  let scan = scan_delimited(p);
  let close = if brace { T!['}'] } else { T![')'] };
  let fields = p.start();
  p.bump_any();
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_FIELD_LIST,
      close,
      element_name: "field",
      bogus_kind: TOGI_BOGUS,
      parse_element: parse_field,
    }
    .parse_list(p);
  });
  let close_range = p.cur_range();
  if brace {
    expect_closing_brace(p, open_range);
  } else {
    p.expect(T![')']);
  }
  fields.complete(p, fields_kind);
  if !brace && scan.has_named {
    p.error(
      p.err_builder("fields use `{ … }`, not `( … )`", open_range)
        .with_hint(format!("declare the fields in braces: `{brace_example}`")),
    );
    p.add_fix(open_range, Fix {
      message: "replace `( … )` with `{ … }`".to_owned(),
      edits: vec![
        TextEdit {
          range: open_range,
          replacement: "{".to_owned(),
        },
        TextEdit {
          range: close_range,
          replacement: "}".to_owned(),
        },
      ],
    });
  } else if brace && !scan.has_named && scan.elements == 1 {
    p.error(
      p.err_builder("fields use `( … )`, not `{ … }`", open_range)
        .with_hint(format!(
          "a single unnamed field uses parentheses: `{paren_example}`"
        )),
    );
    p.add_fix(open_range, Fix {
      message: "replace `{ … }` with `( … )`".to_owned(),
      edits: vec![
        TextEdit {
          range: open_range,
          replacement: "(".to_owned(),
        },
        TextEdit {
          range: close_range,
          replacement: ")".to_owned(),
        },
      ],
    });
  }
}

/// `struct Order { items: Array<Item> }` or the newtype `struct UserId(String)`.
fn parse_struct_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![struct]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("struct name", range, p));
  parse_type_parameters(p).ok();
  if p.at(T!['{']) || p.at(T!['(']) {
    parse_declaration_fields(
      p,
      TOGI_STRUCT_FIELDS,
      "struct Point { x: Number, y: Number }",
      "struct UserId(String)",
    );
  }
  m.complete(p, TOGI_STRUCT_DECLARATION)
}

/// `enum Shape { Circle(Number), Rect { width: Number }, Empty }` (ADR-0020).
fn parse_enum_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![enum]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("enum name", range, p));
  parse_type_parameters(p).ok();
  let open_range = p.cur_range();
  p.expect(T!['{']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_VARIANT_LIST,
      close: T!['}'],
      element_name: "variant",
      bogus_kind: TOGI_BOGUS,
      parse_element: parse_enum_variant,
    }
    .parse_list(p);
  });
  expect_closing_brace(p, open_range);
  m.complete(p, TOGI_ENUM_DECLARATION)
}

fn parse_enum_variant(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) && !p.at(T![#]) {
    return Absent;
  }
  let m = p.start();
  parse_attributes(p).ok();
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("variant name", range, p));
  if p.at(T!['{']) || p.at(T!['(']) {
    parse_declaration_fields(
      p,
      TOGI_VARIANT_FIELDS,
      "Rect { width: Number, height: Number }",
      "Circle(Number)",
    );
  }
  Present(m.complete(p, TOGI_ENUM_VARIANT))
}

/// `type User = { name: String }`: `type` only ever names a structural type.
fn parse_type_alias_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![type]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("type name", range, p));
  parse_type_parameters(p).ok();
  if p.at(T![=]) {
    let eq_range = p.cur_range();
    p.bump(T![=]);
    if parse_type(p).is_absent() {
      p.error(
        p.err_builder("expected a type after `=`", eq_range)
          .with_hint("add the type on the same line as the `=`"),
      );
    }
  } else {
    p.expect(T![=]);
  }
  m.complete(p, TOGI_TYPE_ALIAS_DECLARATION)
}

/// `effect Log { fn log(message: String) -> () }` (ADR-0016) or the alias
/// `effect App = Async + Js + Log` (ADR-0007). The two shapes share the
/// `effect name` prefix and complete as different node kinds.
fn parse_effect_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![effect]);
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
  // A generic effect: `effect State<S> { … }` (ADR-0016).
  parse_type_parameters(p).ok();
  if p.at(T![=]) {
    p.bump(T![=]);
    parse_effect_sum(p).or_add_diagnostic(p, |p, range| expected_node("effect name", range, p));
    return m.complete(p, TOGI_EFFECT_ALIAS_DECLARATION);
  }
  if p.at(T!['{']) {
    let open_range = p.cur_range();
    p.bump(T!['{']);
    p.with_newlines(true, |p| EffectOperationList.parse_list(p));
    expect_closing_brace(p, open_range);
  } else {
    p.error(p.err_builder(
      "expected `{` with the effect operations or `=` with an effect alias",
      p.cur_range(),
    ));
  }
  m.complete(p, TOGI_EFFECT_DECLARATION)
}

struct EffectOperationList;

impl ParseNodeList for EffectOperationList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_EFFECT_OPERATION_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let operation = parse_effect_operation(p);
    if operation.is_present() && !eat_semicolons(p, T!['}']) {
      expect_line_break(p, "effect operation", T!['}']);
    }
    operation
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(T!['}'])
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(TOGI_BOGUS, token_set![T!['}']]).enable_recovery_on_line_break(),
      |p, range| expected_node("effect operation", range, p),
    )
  }
}

/// `fn log(message: String) -> ()` or `ctl abort(reason: String) -> Never`.
/// An operation is a signature only: typed parameters and an optional return
/// type (an omitted `-> ()` reads the same as on functions, ADR-0008).
fn parse_effect_operation(p: &mut TogiParser) -> ParsedSyntax {
  let kind = match p.cur() {
    T![fn] => TOGI_EFFECT_FN_OPERATION,
    T![ctl] => TOGI_EFFECT_CTL_OPERATION,
    _ => return Absent,
  };
  let m = p.start();
  p.bump_any();
  parse_name(p).or_add_diagnostic(p, |p, range| expected_node("operation name", range, p));
  parse_parameters(p);
  parse_return_type(p).ok();
  Present(m.complete(p, kind))
}

pub fn parse_name(p: &mut TogiParser) -> ParsedSyntax {
  if !p.at(IDENT) {
    return Absent;
  }
  let m = p.start();
  p.bump(IDENT);
  Present(m.complete(p, TOGI_NAME))
}

/// A name that may be a keyword, remapped to an identifier token so that it
/// fits a `TogiName` slot: an imported or exported name such as `default`.
/// The text keeps the keyword spelling; recording that it was a keyword is
/// the caller's job, before this remaps it.
fn parse_name_or_keyword(p: &mut TogiParser) -> ParsedSyntax {
  if p.at(IDENT) {
    return parse_name(p);
  }
  if !p.cur().is_keyword() {
    return Absent;
  }
  let m = p.start();
  p.bump_remap(IDENT);
  Present(m.complete(p, TOGI_NAME))
}

/// `(a, b: T)`. A method's first parameter may be `self`.
fn parse_parameters(p: &mut TogiParser) {
  // Without `(` there is no parameters node at all (the slot stays
  // empty, as for struct fields): completing an empty node would
  // leave its list slot missing, and the typed `items()` accessor
  // panics on that shape instead of reading as no parameters.
  if !p.at(T!['(']) {
    p.expect(T!['(']);
    return;
  }
  let m = p.start();
  p.bump(T!['(']);
  p.with_newlines(false, |p| {
    Delimited {
      list_kind: TOGI_PARAMETER_LIST,
      close: T![')'],
      element_name: "parameter",
      bogus_kind: TOGI_BOGUS,
      parse_element: parse_parameter,
    }
    .parse_list(p);
  });
  p.expect(T![')']);
  m.complete(p, TOGI_PARAMETERS);
}

fn parse_parameter(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  if p.at(T![self]) {
    // `self` stays a name (a method's receiver is never a pattern): it is
    // an identifier pattern whose name token is the remapped `self`
    // keyword, as member names after `.` already are.
    let pattern = p.start();
    let name = p.start();
    p.bump_remap(IDENT);
    name.complete(p, TOGI_NAME);
    pattern.complete(p, TOGI_IDENTIFIER_PATTERN);
  } else if parse_pattern(p).is_absent() {
    m.abandon(p);
    return Absent;
  }
  // `a?: Int` is the TypeScript optional-parameter habit (ADR-0008): the
  // `?` is skipped as trivia and the annotation still parses.
  if p.at(T![?]) {
    let range = p.cur_range();
    p.parse_as_skipped_trivia_tokens(|p| p.bump(T![?]));
    p.error(
      p.err_builder("togi has no optional parameters", range)
        .with_hint(
          "togi has no optional parameters; take an `Option`: `a: Option<Int>`, \
         and pass `None` where the argument is absent",
        ),
    );
  }
  if p.at(T![:]) {
    parse_type_annotation(p);
  }
  // `b = 2` is the JavaScript/TypeScript default-parameter habit
  // (ADR-0008): diagnosed at the `=`, and the default value is skipped as
  // trivia so the parameter list still parses.
  if p.at(T![=]) {
    let range = p.cur_range();
    p.parse_as_skipped_trivia_tokens(|p| {
      let mut depth = 0_i32;
      loop {
        if p.at(EOF) || (depth == 0 && (p.at(T![,]) || p.at(T![')']))) {
          break;
        }
        if matches!(p.cur(), T!['('] | T!['['] | T!['{']) {
          depth += 1;
        } else if matches!(p.cur(), T![')'] | T![']'] | T!['}']) {
          depth -= 1;
          if depth < 0 {
            break;
          }
        }
        p.bump_any();
      }
    });
    p.error(
      p.err_builder("togi has no default parameters", range)
        .with_hint(
          "togi has no default parameters; take an `Option` and unwrap it in \
         the body, or pass the value explicitly",
        ),
    );
  }
  Present(m.complete(p, TOGI_PARAMETER))
}

/// `: Type`; the caller has checked the `:` is next.
fn parse_type_annotation(p: &mut TogiParser) {
  let m = p.start();
  p.bump(T![:]);
  parse_type(p).or_add_diagnostic(p, |p, range| expected_node("type", range, p));
  m.complete(p, TOGI_TYPE_ANNOTATION);
}

/// The expression after an `=` the caller is sitting on. A missing
/// expression is reported at the `=` itself, not at the first token of the
/// next line, which already starts something else.
fn parse_expression_after_eq(p: &mut TogiParser) -> ParsedSyntax {
  let eq_range = p.cur_range();
  let operator = p.cur().to_string().unwrap_or("=");
  p.bump_any();
  match parse_expression(p) {
    Present(expression) => Present(expression),
    Absent => {
      p.error(
        p.err_builder(
          format!("expected an expression after `{operator}`"),
          eq_range,
        )
        .with_hint(format!(
          "add the expression on the same line as the `{operator}`"
        )),
      );
      Absent
    },
  }
}

/// `= expr` or a block. A block whose contents look like record fields
/// (`fn f() { x: 1 }`) is the record-body habit (ADR-0008): the `{` starts
/// a block, and a record body is written `= { x: 1 }`.
fn parse_function_body(p: &mut TogiParser) {
  match p.cur() {
    T![=] => {
      let m = p.start();
      parse_expression_after_eq(p).ok();
      m.complete(p, TOGI_EXPRESSION_BODY);
    },
    T!['{'] if expression::at_record_start(p) => {
      let open_range = p.cur_range();
      let diagnostics_before = p.diagnostics_len();
      let fixes_before = p.fixes_len();
      parse_block(p);
      // The block's own errors (the `:` after the field name) are the
      // habit's cascade: one diagnostic at the `{` stands instead.
      p.truncate_diagnostics(diagnostics_before, fixes_before);
      p.error(
        p.err_builder("this `{` is a block, not a record body", open_range)
          .with_hint("a record body is `= { x: 1 }`: write the body after `=`"),
      );
      p.add_fix(open_range, Fix {
        message: "make the body a record body: `= { … }`".to_owned(),
        edits: vec![TextEdit {
          range: TextRange::empty(open_range.start()),
          replacement: "= ".to_owned(),
        }],
      });
    },
    T!['{'] => {
      parse_block(p);
    },
    _ => p.error(p.err_builder(
      "expected `=` or `{` to start the function body",
      p.cur_range(),
    )),
  }
}

/// `{ statements }`, where line breaks separate statements.
pub fn parse_block(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let open_range = p.cur_range();
  p.bump(T!['{']);
  p.with_newlines(true, |p| StatementList.parse_list(p));
  expect_closing_brace(p, open_range);
  m.complete(p, TOGI_BLOCK_EXPRESSION)
}

/// Whether the current token starts a top-level item on a fresh line: the
/// signature of a missing `}` above a block, where the block's statement
/// list ends so the following items still parse as items. A local `fn`
/// (`fn name(…)`, ticket 04) is a statement inside the block, so a `fn`
/// ends the list only at column zero — the flush-left shape of the
/// items after a missing `}` — never when indented as block content.
fn at_item_line_start(p: &mut TogiParser) -> bool {
  if !p.has_preceding_line_break() {
    return false;
  }
  match p.cur() {
    T![fn] => p.lookahead(1) == IDENT && at_column_zero(p),
    // `export fn` does not end the block: inside a block it is the
    // local-`fn` diagnostic (ticket 04), handled as a statement.
    T![export] => p.lookahead(1) != T![fn],
    T![struct] | T![enum] | T![type] | T![effect] | T![import] | T![#] => true,
    _ => false,
  }
}

/// Whether the current token is the first thing on its line (no
/// indentation): how top-level items after a missing `}` present.
fn at_column_zero(p: &TogiParser) -> bool {
  let offset = usize::from(p.cur_range().start());
  let before = &p.source().text()[.. offset.min(p.source().text().len())];
  before.rsplit('\n').next().is_none_or(str::is_empty)
}

/// Whether the cursor starts a local `fn` declaration: `fn` plus a plain
/// name (no method receiver) opening a parameter list or generics. A
/// `fn (` closure head is an expression, not a declaration.
fn at_local_fn(p: &mut TogiParser) -> bool {
  p.at(T![fn]) && p.lookahead(1) == IDENT && (p.lookahead(2) == T!['('] || p.lookahead(2) == T![<])
}

struct StatementList;

impl ParseNodeList for StatementList {
  type Kind = TogiSyntaxKind;
  type Parser<'source> = TogiParser<'source>;

  const LIST_KIND: Self::Kind = TOGI_STATEMENT_LIST;

  fn parse_element(&mut self, p: &mut Self::Parser<'_>) -> ParsedSyntax {
    let statement = parse_statement(p);
    if statement.is_present() && !eat_semicolons(p, T!['}']) {
      expect_line_break(p, "statement", T!['}']);
    }
    statement
  }

  fn is_at_list_end(&self, p: &mut Self::Parser<'_>) -> bool {
    p.at(T!['}']) || at_item_line_start(p)
  }

  fn recover(&mut self, p: &mut Self::Parser<'_>, parsed: ParsedSyntax) -> RecoveryResult {
    parsed.or_recover_with_token_set(
      p,
      &ParseRecoveryTokenSet::new(TOGI_BOGUS_STATEMENT, token_set![T!['}']])
        .enable_recovery_on_line_break(),
      |p, range| expected_node("statement", range, p),
    )
  }
}

fn parse_statement(p: &mut TogiParser) -> ParsedSyntax {
  // `const`/`var` are the JS habit for `let`; `loop { … }` is Rust's for
  // `while true { … }` (ADR-0008). Both parse as their togi form under a
  // habit diagnostic.
  if p.at(IDENT) && matches!(p.cur_text(), "const" | "var") {
    return Present(parse_let_statement(p));
  }
  if p.at(IDENT) && p.cur_text() == "loop" {
    return Present(parse_loop_statement(p));
  }
  // `throw e` is the JavaScript habit: there is no `throw` statement
  // (ADR-0013); the habit diagnostic points to `panic(…)`.
  if p.at(IDENT) && p.cur_text() == "throw" {
    return Present(parse_throw_habit(p, TOGI_BOGUS_STATEMENT));
  }
  // `switch (x) { case … }` is the JavaScript habit for `match` (ADR-0008).
  if p.at(IDENT) && p.cur_text() == "switch" && switch_ahead(p) {
    return Present(parse_switch_habit(p, TOGI_BOGUS_STATEMENT));
  }
  // A local `fn` declaration (ticket 04): hoisted within the block. An
  // `export` before it is diagnosed and dropped by the fix — a local
  // `fn` is private to its block.
  if at_local_fn(p) {
    let m = p.start();
    return Present(parse_fn_declaration(p, m));
  }
  if p.at(T![export]) && p.lookahead(1) == T![fn] {
    let m = p.start();
    let range = p.cur_range();
    p.bump(T![export]);
    p.error(
      p.err_builder("a local `fn` cannot be exported", range)
        .with_hint("drop `export`: a `fn` declared inside a block is private to that block"),
    );
    p.add_fix(range, Fix {
      message: "remove `export`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: String::new(),
      }],
    });
    return Present(parse_fn_declaration(p, m));
  }
  match p.cur() {
    T![let] => Present(parse_let_statement(p)),
    T![return] => Present(parse_return_statement(p)),
    T![for] => Present(parse_for_statement(p)),
    T![while] => Present(parse_while_statement(p)),
    T![break] => Present(literal(p, TOGI_BREAK_STATEMENT)),
    T![continue] => Present(literal(p, TOGI_CONTINUE_STATEMENT)),
    _ => parse_expression_or_assignment_statement(p),
  }
}

/// `let pat (: Type)? = expr (else { ... })?`
///
/// An `else` on the line after the initializer still binds to this `let`:
/// it cannot start a statement, so the newline rule does not end the
/// statement before it.
/// `loop { … }`: kept in a bogus statement; the fix rewrites the keyword
/// to `while true`, after which the block parses as a `while` body.
fn parse_loop_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  let range = p.cur_range();
  p.bump(IDENT);
  if p.at(T!['{']) {
    parse_block(p);
  } else {
    p.error(p.err_builder("expected `{` after `loop`", p.cur_range()));
  }
  let completed = m.complete(p, TOGI_BOGUS_STATEMENT);
  p.error(
    p.err_builder("`loop` is not togi syntax", range)
      .with_hint("an endless loop is `while true { … }`"),
  );
  p.add_fix(range, Fix {
    message: "replace `loop` with `while true`".to_owned(),
    edits: vec![TextEdit {
      range,
      replacement: "while true".to_owned(),
    }],
  });
  completed
}

fn parse_let_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  if p.at(T![let]) {
    p.bump(T![let]);
  } else {
    // `const x = …` / `var x = …`: remapped to `let` so the statement
    // parses normally under its habit diagnostic.
    let range = p.cur_range();
    let keyword = p.cur_text().to_owned();
    p.bump_remap(T![let]);
    p.error(
      p.err_builder(format!("`{keyword}` is not togi syntax"), range)
        .with_hint("declare with `let`: `let name = …` (`let mut name = …` when it changes)"),
    );
    p.add_fix(range, Fix {
      message: format!("replace `{keyword}` with `let`"),
      edits: vec![TextEdit {
        range,
        replacement: "let".to_owned(),
      }],
    });
  }
  parse_pattern(p).or_add_diagnostic(p, |p, range| expected_node("pattern", range, p));
  if p.at(T![:]) {
    parse_type_annotation(p);
  }
  if p.at(T![=]) {
    parse_expression_after_eq(p).ok();
  } else {
    p.error(p.err_builder("expected `=` after the pattern", p.cur_range()));
  }
  if p.at(T![else]) {
    let else_clause = p.start();
    p.bump(T![else]);
    if p.at(T!['{']) {
      parse_block(p);
    } else {
      p.error(p.err_builder("expected `{` in the let-else clause", p.cur_range()));
    }
    else_clause.complete(p, TOGI_LET_ELSE_CLAUSE);
  }
  m.complete(p, TOGI_LET_STATEMENT)
}

/// `return` or `return expr`. A value on the next line is a new statement,
/// not the returned value: the newline rule ends the `return`.
fn parse_return_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![return]);
  if !p.has_preceding_line_break() {
    parse_expression(p).ok();
  } else if starts_operand(p, 0) {
    // `return⏎value`: the value is a new (dead) statement, never the
    // returned one — say so instead of silently returning nothing.
    p.error(
      p.err_builder(
        "an expression on the line after `return` is a new statement",
        p.cur_range(),
      )
      .with_hint(
        "put the value on the same line as the `return`: `return value`; \
         a line break after `return` ends it",
      ),
    );
  }
  m.complete(p, TOGI_RETURN_STATEMENT)
}

/// `for pat in expr { ... }`
fn parse_for_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![for]);
  // `for (let k = 0; k < 3; k++) { … }` is the C-style habit: the whole
  // parenthesized head and the body stay in one bogus statement, so the
  // body produces no further diagnostics.
  if p.at(T!['(']) && p.lookahead(1) == T![let] {
    let mut depth = 0_usize;
    loop {
      if p.at(EOF) {
        break;
      }
      if p.at(T!['(']) {
        depth += 1;
      } else if p.at(T![')']) {
        depth -= 1;
      }
      p.bump_any();
      if depth == 0 {
        break;
      }
    }
    if p.at(T!['{']) {
      parse_block(p);
    }
    let completed = m.complete(p, TOGI_BOGUS_STATEMENT);
    p.error(
      p.err_builder(
        "C-style `for` loops are not togi syntax",
        completed.range(p),
      )
      .with_hint(
        "iterate over a range: `for k in 0..3 { … }`, or `0..=3` when the \
           end is included; there is no `++` step",
      ),
    );
    return completed;
  }
  parse_pattern(p).or_add_diagnostic(p, |p, range| expected_node("pattern", range, p));
  // `for x of xs` is the JS habit: `of` remaps to `in` under its diagnostic.
  if p.at(IDENT) && p.cur_text() == "of" {
    let range = p.cur_range();
    p.bump_remap(T![in]);
    p.error(
      p.err_builder("expected `in` in a `for` loop, not `of`", range)
        .with_hint("iterate with `in`: `for x in xs`"),
    );
    p.add_fix(range, Fix {
      message: "replace `of` with `in`".to_owned(),
      edits: vec![TextEdit {
        range,
        replacement: "in".to_owned(),
      }],
    });
  } else {
    p.expect(T![in]);
  }
  // A bare struct literal in the iterable would clash with the body
  // block's `{` (ADR-0008): banned until parenthesized.
  p.with_struct_literals_banned(true, |p| {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  });
  if p.at(T!['{']) {
    parse_block(p);
  } else {
    p.error(p.err_builder("expected `{` to start the for body", p.cur_range()));
  }
  m.complete(p, TOGI_FOR_STATEMENT)
}

/// `while cond { ... }` or `while let pat = expr { ... }`; the condition is
/// the same as an `if` condition.
fn parse_while_statement(p: &mut TogiParser) -> CompletedMarker {
  let m = p.start();
  p.bump(T![while]);
  parse_if_condition(p);
  if p.at(T!['{']) {
    parse_block(p);
  } else {
    p.error(p.err_builder("expected `{` to start the while body", p.cur_range()));
  }
  m.complete(p, TOGI_WHILE_STATEMENT)
}

/// An expression statement, or an assignment `target = value` (or a compound
/// `target += value`) when an assignment operator follows the expression. Only a path, member or index expression is an
/// assignment target; anything else is diagnosed at the `=`.
fn parse_expression_or_assignment_statement(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  if p.at_ts(INCREMENT) {
    return parse_prefix_increment(p, m);
  }
  let first_kind = p.cur();
  let first_range = p.cur_range();
  let first_text = p.cur_text().to_owned();
  let expression = parse_expression(p);
  if expression.is_absent() {
    m.abandon(p);
    return Absent;
  }
  if p.at_ts(INCREMENT) && !p.has_preceding_line_break() {
    return parse_postfix_increment(p, m, expression);
  }
  if p.at_ts(ASSIGNMENT_OPERATORS) {
    if !matches!(
      expression.kind(p),
      Some(TOGI_PATH_EXPRESSION | TOGI_MEMBER_EXPRESSION | TOGI_INDEX_EXPRESSION)
    ) {
      p.error(p.err_builder(
        "expected a name, member or index to assign to",
        p.cur_range(),
      ));
    }
    parse_expression_after_eq(p).ok();
    return Present(m.complete(p, TOGI_ASSIGNMENT_STATEMENT));
  }
  // A statement starting with unary `+`/`-`/`!` and followed by more
  // statements computes a value nobody uses: the usual cause is a leading
  // operator meant to continue the line above (ADR-0008). A final
  // expression in a block is the block's value, so it is left alone.
  if matches!(first_kind, T![+] | T![-] | T![!]) && !p.at(T!['}']) && !p.at(EOF) {
    p.error(
      p.err_builder(
        "a line starting with a unary operator is a new statement",
        first_range,
      )
      .with_hint(format!(
        "this line does not continue the line above; to continue it, \
         end the previous line with `{first_text}` instead"
      )),
    );
  }
  Present(m.complete(p, TOGI_EXPRESSION_STATEMENT))
}

const ASSIGNMENT_OPERATORS: TokenSet<TogiSyntaxKind> =
  token_set![T![=], T![+=], T![-=], T![*=], T![/=], T![%=]];

const INCREMENT: TokenSet<TogiSyntaxKind> = token_set![T![++], T![--]];

/// `x++` / `x--` (a JavaScript habit, ADR-0008): diagnosed with a fix to
/// `x += 1` / `x -= 1`, kept in a bogus statement.
fn parse_postfix_increment(
  p: &mut TogiParser,
  m: Marker,
  expression: ParsedSyntax,
) -> ParsedSyntax {
  let range = p.cur_range();
  let (operator, compound) = increment_spelling(p.cur());
  let target_end = match expression {
    Present(target) => target.range(p).end(),
    Absent => range.start(),
  };
  p.error(
    p.err_builder(format!("togi has no `{operator}`"), range)
      .with_hint(format!("write `{compound} 1`")),
  );
  p.add_fix(range, Fix {
    message: format!("replace `{operator}` with `{compound} 1`"),
    edits: vec![TextEdit {
      range: TextRange::new(target_end, range.end()),
      replacement: format!(" {compound} 1"),
    }],
  });
  p.bump_any();
  Present(m.complete(p, TOGI_BOGUS_STATEMENT))
}

/// `++x` / `--x` at the start of a statement: like `x++`, with a fix that
/// moves the operator after the target as `x += 1`.
fn parse_prefix_increment(p: &mut TogiParser, m: Marker) -> ParsedSyntax {
  let range = p.cur_range();
  let (operator, compound) = increment_spelling(p.cur());
  p.bump_any();
  let expression = parse_expression(p);
  p.error(
    p.err_builder(format!("togi has no `{operator}`"), range)
      .with_hint(format!("write `{compound} 1` after the target")),
  );
  if let Present(target) = expression {
    let target = target.range(p);
    p.add_fix(range, Fix {
      message: format!("replace `{operator}` with `{compound} 1`"),
      edits: vec![
        TextEdit {
          range: TextRange::new(range.start(), target.start()),
          replacement: String::new(),
        },
        TextEdit {
          range: TextRange::empty(target.end()),
          replacement: format!(" {compound} 1"),
        },
      ],
    });
  }
  Present(m.complete(p, TOGI_BOGUS_STATEMENT))
}

const fn increment_spelling(kind: TogiSyntaxKind) -> (&'static str, &'static str) {
  if matches!(kind, T![--]) {
    ("--", "-=")
  } else {
    ("++", "+=")
  }
}
