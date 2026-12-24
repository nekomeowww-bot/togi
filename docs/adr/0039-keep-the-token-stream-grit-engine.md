# Keep the token-stream GritQL engine; revisit `grit-pattern-matcher` adoption only on dialect pressure

> Superseded by ADR-0040: the token-stream engine is deleted in
> favour of ast-grep YAML rules over the rowan CST.

ADR-0034 planned to implement `grit-util`'s tree traits for the `biome_rowan`
tree, adapting Biome's `biome_grit_patterns` binding, because Biome's
integration fixes its target languages in an enum. The shipped engine in
`sumu_migrate` is instead a focused token-stream matcher (1680 lines):
patterns are token sequences with `$capture`, `$...spread`, `where`
constraints and `or` alternation, matching over significant CST tokens, plus
`register_diagnostic` clauses for lint rules. A re-evaluation for adopting
`grit-pattern-matcher` 0.5.2 / `biome_grit_patterns` 0.7.3 (both published)
found the published integration still closes over JS/CSS/JSON target
languages, so using it for togi means vendoring the generic machinery
(tree/node adapters, pattern compiler, execution context — on the order of
15–25k lines across ~30 files) plus writing a togi target language and its
pattern compiler from scratch, and porting every existing `.grit` file and
built-in migration to real GritQL pattern syntax.

## Considered Options

- **Adopt via vendoring Biome's binding**: rejected for now. It trades a
  working 1680-line engine for a large vendored copy that must be kept
  current by hand, and the port breaks existing rule files for semantics no
  current rule needs.
- **Depend on `biome_grit_patterns` as-is**: impossible for togi sources; its
  target-language enum is closed.
- **Keep the token-stream engine and extend it on demand**: chosen. Each new
  GritQL feature (e.g. `register_diagnostic`, already landed) is added to the
  existing matcher, which is exactly the surface `sumu migrate` codemods and
  project lint rules use today.

## Consequences

- The `.grit` dialect sumu accepts is the documented subset, not stock
  GritQL: patterns are token sequences, so structural patterns that need
  togi node kinds must be expressed textually or stay built-in rules.
- Revisit when a concrete need appears that token matching cannot express
  reasonably (AST-structural patterns, `accumulate`/`contains` over node
  trees, or scale), at which point the vendoring cost is justified by that
  need rather than paid speculatively.
- ADR-0034's other commitments stand: GritQL for project rules/codemods,
  rules listed in `package.json`, diagnostics defaulting to errors.
