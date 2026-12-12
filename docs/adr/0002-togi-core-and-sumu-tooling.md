# Language rules live in togi; sumu is tooling and cannot relax them

togi (compiler core) decides what a legal program is; sumu (formatter, linter, LSP, codemods) makes programs nicer and editing faster. Anti-slop guarantees such as "no `any`", "no `as` outside `unsafe`/`extern`", exhaustive matching and effect checking are compile errors in togi, not lints, so no suppression comment can switch them off. Both ship from one monorepo in lockstep versions and share one incremental database, so tooling never disagrees with the compiler.

## Consequences

- sumu lint suppressions must carry a reason (`#[allow(lint, reason = '...')]`), and the formatter has no options.
