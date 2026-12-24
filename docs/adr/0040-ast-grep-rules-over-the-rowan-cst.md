# ast-grep YAML rules over the rowan CST, replacing the token-stream GritQL engine

> Supersedes ADR-0034's rule language and ADR-0039's engine choice.
> ADR-0034's other commitments stand: project rules/codemods listed in
> `package.json`, lint findings defaulting to errors, suppression
> needing a reason.

Project lint rules and `sumu migrate` codemods are ast-grep YAML rules
(`pattern:`/`fix:` plus relational matching), compiled by
`ast-grep-core`/`ast-grep-config` 0.51.4 against an adapter over
togi's `biome_rowan` CST in `sumu_migrate::astgrep`. There is no
tree-sitter grammar for togi and none is needed: 0.51's
`Language`/`Doc`/`SgNode` traits are parser-agnostic, so the adapter
wraps `TogiSyntaxElement`s directly (kinds from `TogiSyntaxKind`,
metavariables via a `λ` expando, patterns compiled per file kind so
`.tgx` patterns may spell JSX). A missing `language:` is injected as
`Togi`; rule files are `.yaml`/`.yml`.

This replaces the token-stream GritQL-subset engine ADR-0039 kept.
That engine matched token sequences, so capture bounds were a
perpetual hazard class (a capture could swallow a preceding `return`
and produce parseable-but-wrong output no syntax gate catches) and
the matcher backtracked badly on long argument lists. Structural
matching removes both: a metavariable captures a subtree, never a
keyword crossing. Rewrites apply bottom-up with rendered output
never rescanned (already-rewritten ranges are excluded from later
matches; original outer matches containing them still rewrite),
mirroring the old engine's recursive capture rewriting. The
hand-written engine (~1700 lines) is deleted.

## Considered Options

- **Keep `.grit` syntax, translate to ast-grep patterns internally**:
  rejected. The translation layer is the main cost and the token
  dialect's `$capture`-a-balanced-expression semantics do not map
  cleanly onto subtree metavariables. With no shipped users of the
  `.grit` dialect, compatibility buys nothing.
- **Patch the token engine** (keyword capture bounds, matcher step
  budget): rejected as the end state. It treats symptoms of token
  matching; structural patterns the dialect cannot express stay
  impossible.
- **Vendor `grit-pattern-matcher` machinery** (ADR-0034's original
  plan, ADR-0039's deferral): still rejected on cost; ast-grep-core
  now provides the same generic-trait adapter shape without
  vendoring, and its YAML relational rules cover the structural
  needs ADR-0039 listed as revisit triggers.
- **Adopt ast-grep core + YAML rules**: chosen.

## Consequences

- Rule files are YAML; `togi.lint.rules` entries and
  `sumu migrate <file>.yaml` point at them. The `.grit` dialect and
  `register_diagnostic` clauses are gone; a rule's `message:` is its
  diagnostic text (metavariables interpolated).
- `field()` on the rowan adapter always returns `None` (rowan has no
  field names). Basic structural matching is unaffected; relational
  rules that need named fields may be weaker for togi nodes until a
  field mapping exists.
- ast-grep-core/config are exact-pinned in `[workspace.dependencies]`
  like the oxc crates; version bumps stay deliberate.
- Built-in `sumu` rules and migrations are unaffected; only the
  project-rule/codemod surface changed.
