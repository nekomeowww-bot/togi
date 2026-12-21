//! Syntax diagnostics: a message, a byte range, a stable `togi/…` code, and
//! optional machine-applicable fixes. The stored form is plain data (the
//! normalized message, the span, the advice events captured from the Biome
//! diagnostic, and the fixes); rendering goes through `miette` (see
//! [`render_report`]).
//!
//! Every diagnostic renders in one style (ADR-0008): lowercase, backticks
//! around code, no trailing period, and no hint unless the parser knows what
//! to write instead. The generic messages inherited from `biome_parser`
//! (`Expected …`, the `Remove X` hint, the duplicated detail frame) are
//! rewritten in [`normalize`](crate::diagnostics) at conversion time: a
//! rebuilt diagnostic carries the normalized message and no advice.

use std::{fmt, io};

use biome_parser::diagnostic::ParseDiagnostic;
use biome_rowan::TextRange;

/// The code of a generic syntax error with no more specific habit.
pub const SYNTAX_CODE: &str = "togi/syntax";

/// The message of the diagnostic at a `{` whose interpolation does not parse
/// (or, in `togi_hir`, does not resolve): the brace was probably meant as
/// literal text. Shared so both stages read identically.
pub const BRACE_INTERPOLATION_MESSAGE: &str =
  "`{` starts an interpolation; write `\\{` for a literal brace, or use a raw string `r'…'`";

/// The stable code of [`BRACE_INTERPOLATION_MESSAGE`].
pub const BRACE_INTERPOLATION_CODE: &str = "togi/habit-template-brace";

/// A text replacement that is part of a [`Fix`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
  /// The range to replace.
  pub range: TextRange,
  /// The new text.
  pub replacement: String,
}

/// Whether a [`Fix`] is safe to apply automatically.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FixSafety {
  /// Safe to apply automatically without changing intent.
  #[default]
  Exact,
  /// A likely guess or template, shown but not blindly auto-applied.
  Suggestion,
}

impl FixSafety {
  /// The JSON spelling of the safety.
  #[must_use]
  pub const fn as_str(self) -> &'static str {
    match self {
      Self::Exact => "exact",
      Self::Suggestion => "suggestion",
    }
  }
}

/// A machine-applicable fix: applying all its edits resolves the diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fix {
  /// What the fix does, for people.
  pub message: String,
  /// Whether applying it automatically is safe.
  pub safety: FixSafety,
  /// The edits, in source order, not overlapping.
  pub edits: Vec<TextEdit>,
}

impl Fix {
  /// An exact fix: safe to apply automatically.
  #[must_use]
  pub fn exact(message: impl Into<String>, edits: Vec<TextEdit>) -> Self {
    Self {
      message: message.into(),
      safety: FixSafety::Exact,
      edits,
    }
  }

  /// A suggestion fix: a likely guess, not blindly auto-applied.
  #[must_use]
  pub fn suggestion(message: impl Into<String>, edits: Vec<TextEdit>) -> Self {
    Self {
      message: message.into(),
      safety: FixSafety::Suggestion,
      edits,
    }
  }
}

/// One advice event captured from the wrapped Biome diagnostic: a log
/// line, a list, or a code frame. Only the patterns the hint/detail
/// derivation reads are kept; list contents are dropped.
#[derive(Debug, Clone)]
enum AdviceEvent {
  Log(String),
  List,
  Frame(Option<TextRange>),
}

/// Collects a `ParseDiagnostic`'s advices into plain [`AdviceEvent`]s.
#[derive(Default)]
struct AdviceCollector {
  events: Vec<AdviceEvent>,
}

/// Renders one Biome markup display (not std `Display`) to plain text.
fn markup_to_string(text: &dyn biome_diagnostics::console::fmt::Display) -> String {
  let mut buf: Vec<u8> = Vec::new();
  let mut write = biome_diagnostics::console::fmt::Termcolor(
    biome_diagnostics::termcolor::NoColor::new(&mut buf),
  );
  let mut formatter = biome_diagnostics::console::fmt::Formatter::new(&mut write);
  let _ = text.fmt(&mut formatter);
  String::from_utf8_lossy(&buf).into_owned()
}

impl biome_diagnostics::Visit for AdviceCollector {
  fn record_log(
    &mut self,
    _category: biome_diagnostics::LogCategory,
    text: &dyn biome_diagnostics::console::fmt::Display,
  ) -> io::Result<()> {
    self.events.push(AdviceEvent::Log(markup_to_string(text)));
    Ok(())
  }

  fn record_list(
    &mut self,
    _list: &[&dyn biome_diagnostics::console::fmt::Display],
  ) -> io::Result<()> {
    self.events.push(AdviceEvent::List);
    Ok(())
  }

  fn record_frame(&mut self, location: biome_diagnostics::Location<'_>) -> io::Result<()> {
    self.events.push(AdviceEvent::Frame(location.span));
    Ok(())
  }
}

/// A problem found while parsing, as plain data: normalized message, span,
/// derived hint/details, and fixes.
#[derive(Debug, Clone)]
pub struct SyntaxDiagnostic {
  code: &'static str,
  message: String,
  span: Option<TextRange>,
  fixes: Vec<Fix>,
  /// Standalone advice logs (habit hints), joined. Detail/list logs are
  /// excluded: they belong to a frame/list, not free-text advice.
  hint: Option<String>,
  /// `(message, span)` per detail advice (a log immediately followed by
  /// its frame), for renderers that show related locations.
  details: Vec<(String, Option<TextRange>)>,
}

impl SyntaxDiagnostic {
  pub(crate) fn new(inner: ParseDiagnostic, fixes: Vec<Fix>) -> Self {
    let (inner, code) = normalize(inner);
    let message = inner.message.to_string();
    let span = inner.span();
    let mut collector = AdviceCollector::default();
    // The collector never fails; the error type is the visitor protocol's.
    let _ = biome_diagnostics::Diagnostic::advices(&inner, &mut collector);
    let advices = collector.events;
    let hint = standalone_logs(&advices);
    let details = detail_pairs(&advices);
    Self {
      code,
      message,
      span,
      fixes,
      hint,
      details,
    }
  }

  /// The stable code: `togi/syntax` for generic parse errors, a specific
  /// `togi/habit-…` code for a habit diagnostic.
  #[must_use]
  pub const fn code(&self) -> &'static str {
    self.code
  }

  /// The message, without location or code.
  #[must_use]
  pub fn message(&self) -> &str {
    &self.message
  }

  /// Where the problem is.
  #[must_use]
  pub const fn range(&self) -> Option<TextRange> {
    self.span
  }

  /// Fixes that resolve the problem, if any.
  #[must_use]
  pub fn fixes(&self) -> &[Fix] {
    &self.fixes
  }

  /// The free-text hint from the parser (for example "declare with `let`"),
  /// if the diagnostic carries a standalone hint advice.
  #[must_use]
  pub fn hint(&self) -> Option<&str> {
    self.hint.as_deref()
  }

  /// Detail advices as `(message, span)` pairs: the log line a detail
  /// carries and the frame it points at. Generic diagnostics are rebuilt
  /// without advice in `normalize`, so this is normally empty.
  #[must_use]
  pub fn detail_advices(&self) -> &[(String, Option<TextRange>)] {
    &self.details
  }

  /// Renders the diagnostic with a code frame, as `togi parse` prints it.
  #[must_use]
  pub fn render(&self, path: &str, source: &str) -> String {
    render_report(self.clone().into(), path, source)
  }

  /// Like [`Self::render`], but terminal-aware (colors and clickable
  /// codes on an interactive terminal).
  #[must_use]
  pub fn render_terminal(&self, path: &str, source: &str) -> String {
    render_terminal_report(self.clone().into(), path, source)
  }
}

/// The standalone log advices (not introducing a frame or a list), joined
/// with newlines: the habit hints.
fn standalone_logs(events: &[AdviceEvent]) -> Option<String> {
  let logs: Vec<&str> = events
    .iter()
    .enumerate()
    .filter_map(|(index, event)| match event {
      AdviceEvent::Log(text)
        if !matches!(
          events.get(index + 1),
          Some(AdviceEvent::Frame(_) | AdviceEvent::List)
        ) =>
        Some(text.as_str()),
      _ => None,
    })
    .collect();
  (!logs.is_empty()).then(|| logs.join("\n"))
}

/// `(message, span)` per log immediately followed by its frame.
fn detail_pairs(events: &[AdviceEvent]) -> Vec<(String, Option<TextRange>)> {
  events
    .windows(2)
    .filter_map(|pair| match pair {
      [AdviceEvent::Log(message), AdviceEvent::Frame(span)] => Some((message.clone(), *span)),
      _ => None,
    })
    .collect()
}

impl fmt::Display for SyntaxDiagnostic {
  fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
    f.write_str(&self.message)
  }
}

impl std::error::Error for SyntaxDiagnostic {}

/// The miette mapping shared with `togi_db::Diagnostic`: primary span from
/// `range`, detail locations as labelled spans, and the hint plus each
/// fix (`fix: …` lines) as the help text.
impl miette::Diagnostic for SyntaxDiagnostic {
  fn code(&self) -> Option<Box<dyn fmt::Display + '_>> {
    Some(Box::new(self.code))
  }

  fn severity(&self) -> Option<miette::Severity> {
    Some(miette::Severity::Error)
  }

  fn url(&self) -> Option<Box<dyn fmt::Display + '_>> {
    Some(Box::new(error_code_url(self.code)))
  }

  fn help(&self) -> Option<Box<dyn fmt::Display + '_>> {
    help_text(self.hint.as_deref(), &self.fixes)
  }

  fn labels(&self) -> Option<Box<dyn Iterator<Item = miette::LabeledSpan> + '_>> {
    let mut labels = Vec::new();
    if let Some(range) = self.span {
      labels.push(miette::LabeledSpan::new_primary_with_span(
        None,
        source_span(range),
      ));
    }
    for (message, span) in &self.details {
      if let Some(span) = span {
        labels.push(miette::LabeledSpan::new_with_span(
          Some(message.clone()),
          source_span(*span),
        ));
      }
    }
    Some(Box::new(labels.into_iter()))
  }
}

/// The help text for a diagnostic with an optional hint and machine fixes:
/// the hint first, then one `fix: …` line per fix.
#[must_use]
pub fn help_text<'a>(
  hint: Option<&'a str>,
  fixes: &'a [Fix],
) -> Option<Box<dyn fmt::Display + 'a>> {
  let mut lines: Vec<String> = Vec::new();
  if let Some(hint) = hint {
    lines.push(hint.to_owned());
  }
  for fix in fixes {
    lines.push(format!("fix: {}", fix.message));
  }
  (!lines.is_empty()).then(|| Box::new(lines.join("\n")) as Box<dyn fmt::Display + '_>)
}

/// A byte range as a miette source span (offset, length).
#[must_use]
pub fn source_span(range: TextRange) -> miette::SourceSpan {
  let start = usize::from(range.start());
  let len = usize::from(range.end()) - start;
  (start, len).into()
}

/// The documentation URL for a diagnostic code: its anchor in
/// `docs/errors.md` in the togi repository (the anchor is the code with
/// `/` replaced by `-`).
#[must_use]
pub fn error_code_url(code: &str) -> String {
  format!(
    "https://github.com/togi-lang/togi/blob/main/docs/errors.md#{}",
    code.replace('/', "-")
  )
}

/// Installs the terminal-aware miette hook once.
///
/// Unicode graphical output at width 80 with one context line, with
/// color and terminal hyperlinks auto-detected from the terminal
/// (stderr). An interactive terminal gets colors and clickable error
/// codes; piped output is plain graphical with documentation URLs
/// printed as text.
pub fn install_terminal_hook() {
  static HOOK: std::sync::Once = std::sync::Once::new();
  HOOK.call_once(|| {
    let _ = miette::set_hook(Box::new(|_| {
      Box::new(
        miette::MietteHandlerOpts::new()
          .unicode(true)
          .width(80)
          .context_lines(1)
          .build(),
      )
    }));
  });
}

/// Renders a diagnostic report against `source` (the file at `path`).
///
/// Uses the one handler configuration every togi surface shares: unicode
/// graphical output, no color, no terminal links, width 80, one context
/// line. Pinned so snapshot output is deterministic.
#[must_use]
pub fn render_report(report: miette::Report, path: &str, source: &str) -> String {
  let report = report.with_source_code(miette::NamedSource::new(path, source.to_owned()));
  let handler =
    miette::GraphicalReportHandler::new_themed(miette::GraphicalTheme::unicode_nocolor())
      .with_width(80)
      .with_context_lines(1)
      .with_urls(false);
  let mut out = String::new();
  let diagnostic: &dyn miette::Diagnostic = report.as_ref();
  let _ = handler.render_report(&mut out, diagnostic);
  if !out.ends_with('\n') {
    out.push('\n');
  }
  out
}

/// Like [`render_report`], but through the terminal-aware handler.
///
/// Installed by [`install_terminal_hook`]: an interactive terminal gets
/// colors and clickable error-code links; piped output is plain graphical
/// with the code's documentation URL printed as text.
#[must_use]
pub fn render_terminal_report(report: miette::Report, path: &str, source: &str) -> String {
  install_terminal_hook();
  let report = report.with_source_code(miette::NamedSource::new(path, source.to_owned()));
  let mut out = format!("{report:?}");
  if !out.ends_with('\n') {
    out.push('\n');
  }
  out
}

/// Rewrites a generic `biome_parser` message into the one togi style and
/// assigns its stable code. A rewritten diagnostic is rebuilt without
/// advice, which drops the duplicated `Expected … here` detail frame and
/// the `Remove X` hint (deleting the found token is not known to parse).
/// Habit diagnostics keep their message and hint; only their code is new.
fn normalize(diagnostic: ParseDiagnostic) -> (ParseDiagnostic, &'static str) {
  let message = diagnostic.message.to_string();
  let code = code_for_message(&message);
  if let Some(normalized) = normalize_generic(&message) {
    let span = diagnostic.span();
    return (ParseDiagnostic::new(normalized, span), code);
  }
  (diagnostic, code)
}

/// The stable code for a diagnostic message: a specific `togi/habit-…`
/// code for the habit messages the grammar emits, `togi/syntax` otherwise.
fn code_for_message(message: &str) -> &'static str {
  for (prefix, code) in HABIT_CODES {
    if message.starts_with(prefix) {
      return code;
    }
  }
  SYNTAX_CODE
}

/// Habit message prefix → stable code.
pub const HABIT_CODES: &[(&str, &str)] = &[
  (
    "`|x|` closures are not togi syntax",
    "togi/habit-pipe-closure",
  ),
  (
    "backtick template strings are not togi syntax",
    "togi/habit-string-quote",
  ),
  (
    "double-quoted strings are not togi syntax",
    "togi/habit-string-quote",
  ),
  ("`pub` is not togi syntax", "togi/habit-pub"),
  ("`import type` is not togi syntax", "togi/habit-import-type"),
  ("`export type` is not togi syntax", "togi/habit-export-type"),
  (
    "unexpected `;`: togi ends statements with a line break",
    "togi/habit-semicolon",
  ),
  (
    "expected `+` between effects, not `,`",
    "togi/habit-effect-comma",
  ),
  (
    "`..` is not spread syntax in a record",
    "togi/habit-record-spread",
  ),
  ("`..` is not spread syntax", "togi/habit-record-spread"),
  (
    "expected `:` for a named attribute argument, not `=`",
    "togi/habit-attribute-equals",
  ),
  ("togi has no `++`", "togi/habit-increment"),
  ("togi has no `--`", "togi/habit-increment"),
  ("togi has no `impl` blocks", "togi/habit-impl"),
  ("togi has no `class` declarations", "togi/habit-class"),
  (
    "`as` casts are only allowed inside `unsafe { … }` or as an argument to an extern (JS) call",
    "togi/habit-as-cast",
  ),
  ("`fn` closures are not togi syntax", "togi/habit-fn-closure"),
  ("`async` is not togi syntax", "togi/habit-async"),
  ("prefix `await` is not togi syntax", "togi/habit-await"),
  ("prefix `try` is not togi syntax", "togi/habit-try"),
  (
    "expected `->` for a return type, not `:`",
    "togi/habit-return-type",
  ),
  ("`const` is not togi syntax", "togi/habit-let-keyword"),
  ("`var` is not togi syntax", "togi/habit-let-keyword"),
  ("`interface` is not togi syntax", "togi/habit-interface"),
  ("`loop` is not togi syntax", "togi/habit-loop"),
  (
    "expected `in` in a `for` loop, not `of`",
    "togi/habit-for-of",
  ),
  (
    "C-style `for` loops are not togi syntax",
    "togi/habit-for-loop",
  ),
  ("`??` is not togi syntax", "togi/habit-nullish"),
  ("`? :` is not togi syntax", "togi/habit-ternary"),
  (
    "`?.` is not optional chaining in togi",
    "togi/habit-optional-chain",
  ),
  (
    "expected `::` before the type arguments",
    "togi/habit-turbofish",
  ),
  ("fields use `( … )`, not `{ … }`", "togi/habit-brace-fields"),
  ("fields use `{ … }`, not `( … )`", "togi/habit-brace-fields"),
  (
    "a struct literal here would clash with the body block",
    "togi/habit-struct-literal-header",
  ),
  (
    "a `{` after `=>` starts a block, not a record",
    "togi/habit-arm-record",
  ),
  (
    "records cannot contain statements",
    "togi/habit-record-block",
  ),
  ("`boolean` is not a togi type", "togi/habit-type-names"),
  ("`void` is not a togi type", "togi/habit-type-names"),
  ("`null` is not a togi type", "togi/habit-type-names"),
  (
    "`[]` after a type is not togi syntax",
    "togi/habit-array-type",
  ),
  (
    "`?` after a type is not togi syntax",
    "togi/habit-optional-type",
  ),
  ("`@` is not togi syntax", "togi/habit-attribute"),
  (
    "`${` is not togi syntax in a togi string",
    "togi/habit-template-dollar",
  ),
  (
    "`{{` starts a record interpolation in a togi string",
    "togi/habit-template-brace",
  ),
  (
    "`{` starts an interpolation; write `\\{` for a literal brace, or use a raw string `r'…'`",
    "togi/habit-template-brace",
  ),
  (
    "a line starting with a unary operator is a new statement",
    "togi/habit-leading-operator",
  ),
  (
    "an expression on the line after `return` is a new statement",
    "togi/habit-return-newline",
  ),
  ("`switch` is not togi syntax", "togi/habit-switch"),
  ("`typeof` is not togi syntax", "togi/habit-typeof"),
  ("`null` is not a togi value", "togi/habit-null-value"),
  (
    "togi has no default parameters",
    "togi/habit-default-parameter",
  ),
  (
    "togi has no optional parameters",
    "togi/habit-optional-parameter",
  ),
  (
    "this `{` is a block, not a record body",
    "togi/habit-fn-record-body",
  ),
  (
    "object method shorthand is not togi syntax",
    "togi/habit-method-shorthand",
  ),
  (
    "regular-expression literals are not togi syntax",
    "togi/habit-regex-literal",
  ),
  ("expected `,` between type fields", "togi/habit-type-comma"),
  (
    "expected `,` between record fields",
    "togi/habit-record-comma",
  ),
  (
    "assignment is a statement, not a value",
    "togi/habit-assignment-expression",
  ),
];

/// The togi-style rewrite of a generic `biome_parser` message, if `message`
/// is one: `Expected a item but instead found '}'.` becomes
/// ``expected an item but instead found `}` ``, and an `expected … but
/// instead found …` token message (with its `Remove X` hint) is kept as
/// text but rebuilt without advice by the caller.
fn normalize_generic(message: &str) -> Option<String> {
  if let Some(rest) = message.strip_prefix("Expected ") {
    let (expected, found) = rest.split_once(" but instead found ")?;
    let found = found.strip_suffix('.').unwrap_or(found);
    let found = if found == "the end of the file" {
      found.to_owned()
    } else {
      let inner = found
        .strip_prefix('\'')
        .and_then(|it| it.strip_suffix('\''))
        .unwrap_or(found);
      format!("`{inner}`")
    };
    return Some(format!("expected {expected} but instead found {found}"));
  }
  if message.contains(" but instead found ") || message.contains(" but instead the file ends") {
    // Token expectations already use backticks, except the `expected_token_any`
    // list, which single-quotes its tokens; restyle those quotes.
    let (head, tail) = message.split_once(" but instead ").unwrap_or((message, ""));
    return Some(format!("{} but instead {tail}", restyle_quotes(head)));
  }
  if message == "Unexpected value or character." {
    return Some("unexpected value or character".to_owned());
  }
  None
}

/// Restyles the single-quoted tokens of an `expected_token_any` head
/// (`'a', or 'b'`) as backticked tokens.
fn restyle_quotes(head: &str) -> String {
  let mut out = String::with_capacity(head.len());
  let mut chars = head.chars();
  while let Some(character) = chars.next() {
    if character == '\'' {
      let mut token = String::new();
      let mut closed = false;
      for next in chars.by_ref() {
        if next == '\'' {
          closed = true;
          break;
        }
        token.push(next);
      }
      if closed {
        out.push('`');
        out.push_str(&token);
        out.push('`');
        continue;
      }
      out.push('\'');
      out.push_str(&token);
      break;
    }
    out.push(character);
  }
  out
}
