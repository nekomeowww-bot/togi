# The compiler is a set of salsa queries from the first semantic stage

`togi_db` defines the incremental database on salsa, and every stage after parsing (HIR lowering, name resolution, type checking, `.d.ts` and JavaScript emission) is a salsa query over it, from the first line of `togi_hir` on. Inputs are source files (package-relative path, text, file kind) and the package description; everything else is derived. The CLI runs the same queries once and the LSP keeps the database alive between edits, so `togi build` and `sumu lsp` never disagree, and an edit recomputes only the queries whose inputs changed. Queries are split along what changes independently: a module's export table depends on its item signatures only, so editing a function body re-checks that body but not its importers.

## Considered Options

- **Plain functions now, salsa later**: rejected. Retrofitting incrementality means re-cutting every stage into queries with stable identities; rust-analyzer's history shows the cut is easiest to get right before the stages grow.
- **A hand-written cache keyed by file hash**: rejected; it recomputes whole modules and reinvents dependency tracking that salsa already does.

## Consequences

- HIR and query results must be `Eq + Hash` (or opt out with `no_eq`), so the HIR stores CST positions as ranges/pointers, not red-tree nodes.
- salsa is pre-1.0 and pinned exactly, like Biome and tsrs; bumps are deliberate.
