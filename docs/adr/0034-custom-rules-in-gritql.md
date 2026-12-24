# Project lint rules and codemods are written in GritQL

> Superseded by ADR-0040: the rule language is ast-grep YAML over the
> rowan CST, not GritQL. This ADR's remaining commitments (rules
> listed in `package.json`, error-default findings, reasoned
> suppression) stand.
>
> Amended by ADR-0039: the engine shipped is a token-stream GritQL subset
> (`sumu_migrate::grit`), not a `grit-pattern-matcher` adaptation.

poteto's list needs rules a project writes for itself (custom lint rules, repo-wide codemods), while togi has no user macros (ADR-0009) and sumu's built-in rules cannot know every codebase. Projects therefore write both in GritQL, one structural pattern language for matching (`register_diagnostic`) and for rewriting (`=>`). The engine is the language-agnostic `grit-pattern-matcher` / `grit-util`; togi implements its tree traits for the `biome_rowan` tree (ADR-0026), adapting the JavaScript binding in `biome_grit_patterns` (MIT), because Biome's own integration fixes its target languages in an enum. Rewrites edit the lossless tree, so formatting and comments survive. Rules are listed in the `togi` field of `package.json`; lint rules default to errors whose suppression needs a reason (ADR-0002), and codemods run with `sumu migrate <file>.grit`. A library can ship GritQL migrations keyed by version in `togi.migrations`, which `sumu migrate` applies when a user upgrades it, extending the `@deprecated` replacements of ADR-0010 to arbitrary structural changes and letting libraries delete old APIs without stranding their users.

## Considered Options

- **ast-grep**: rejected; it needs a tree-sitter grammar for togi that would drift from the real parser.
- **Rule plugins written in togi**: rejected; sumu is Rust, so running them would mean embedding a JavaScript runtime.

## Consequences

- GritQL sees syntax only. Rules that need types (for example a `Promise` that is never awaited) remain built-in sumu rules.
