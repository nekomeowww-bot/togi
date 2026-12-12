# togi

Glossary for togi and sumu: togi compiles `.tg` / `.tgx` sources to `.js` + `.d.ts` and interoperates with JS/TS; sumu is the tooling brand (formatter, linter, LSP, codemods), versioned in lockstep with togi.

## Language

**togi**:
The language and its compiler core: what is a legal program. Lives in `crates/togi_{syntax,hir,types,dts,codegen,verify,db,cli}`.

**sumu**:
The developer tooling: formatter, linter, LSP, and codemods. Lives in `crates/sumu_{fmt,lint,lsp,migrate,cli}`.

## Conventions

- JS-side packages live in `packages/{togi,sumu,std}`; `@togi-lang/std` is the standard library placeholder.
- Architecture decision records live in `docs/adr/`; see `docs/agents/domain.md` for how to consume them.
