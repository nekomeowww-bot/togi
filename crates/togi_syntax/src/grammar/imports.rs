use biome_parser::{
  CompletedMarker,
  Marker,
  Parser,
  diagnostic::expected_node,
  parse_lists::ParseSeparatedList,
  parsed_syntax::ParsedSyntax::{self, Absent, Present},
};

use super::{
  expression::{literal, parse_expression},
  list::Delimited,
  parse_name,
  parse_name_or_keyword,
};
#[allow(
  clippy::enum_glob_use,
  reason = "syntax kinds read like grammar terminals"
)]
use crate::{
  TogiSyntaxKind::{self, *},
  diagnostics::{Fix, FixSafety, TextEdit},
  parser::TogiParser,
};
/// Every ECMAScript import form (ADR-0031): `import { a, b } from 'x'`,
/// `import X from 'x'`, `import * as X from 'x'`, a default binding followed
/// by named or namespace specifiers (`import X, { a } from 'x'`,
/// `import X, * as Y from 'x'`), and the side-effect form `import 'x'` with
/// no bindings and no `from`. `import type …` is the TypeScript habit: the
/// `type` token is skipped as trivia and dropped by the diagnostic's fix, so
/// the specifiers parse normally (ADR-0018).
pub(super) fn parse_import_declaration(p: &mut TogiParser) -> CompletedMarker {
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
      safety: FixSafety::Exact,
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
pub(super) fn parse_import_specifiers(p: &mut TogiParser) -> ParsedSyntax {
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
pub(super) fn parse_module_specifier(
  p: &mut TogiParser,
  kind: TogiSyntaxKind,
  export: bool,
) -> ParsedSyntax {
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
pub(super) fn parse_import_specifier(p: &mut TogiParser) -> ParsedSyntax {
  parse_module_specifier(p, TOGI_IMPORT_SPECIFIER, false)
}
pub(super) fn parse_export_specifier(p: &mut TogiParser) -> ParsedSyntax {
  parse_module_specifier(p, TOGI_EXPORT_SPECIFIER, true)
}
/// `'./styles.css'` with no `from`: the source of a side-effect import. The
/// caller has checked that a plain string literal is next.
pub(super) fn parse_bare_module_source(p: &mut TogiParser) -> ParsedSyntax {
  let m = p.start();
  literal(p, TOGI_STRING_LITERAL_EXPRESSION);
  Present(m.complete(p, TOGI_MODULE_SOURCE_CLAUSE))
}
/// `from './math.tg'`; the source is a plain string literal, never a template.
pub(super) fn parse_module_source_clause(p: &mut TogiParser) -> ParsedSyntax {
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
pub(super) fn parse_export_named_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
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
pub(super) fn parse_export_all_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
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
pub(super) fn parse_export_default_declaration(p: &mut TogiParser, m: Marker) -> CompletedMarker {
  p.bump(T![default]);
  if p.has_preceding_line_break() {
    p.error(p.err_builder("expected an expression after `default`", p.cur_range()));
  } else {
    parse_expression(p).or_add_diagnostic(p, |p, range| expected_node("expression", range, p));
  }
  m.complete(p, TOGI_EXPORT_DEFAULT_DECLARATION)
}
