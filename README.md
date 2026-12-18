# togi

togi (研ぎ) is a programming language that compiles to `.js`, interoperating with JavaScript. TypeScript declaration (`.d.ts`) output is emitted alongside the `.js` (ADR-0001), and extern (JavaScript) interactions are additionally checked against shadow TypeScript in-process (ADR-0019). Source files use the `.tg` and `.tgx` extensions. The compiler is implemented in Rust; the JavaScript standard library lives in [`packages/std`](./packages/std).

## togi vs sumu

- **togi** is the compiler core: what constitutes a legal program (syntax, HIR, types, `.d.ts` and JS codegen, verification, and the `togi` CLI).
- **sumu** (澄む) is the tooling brand, versioned in lockstep with togi: formatter, linter, LSP, codemods/migrations, and the `sumu` CLI.

Both live in this monorepo and share the incremental database in `crates/togi_db`.

## Documentation

- [Syntax reference](./docs/syntax.md): every togi construct with a short example, plus a table of what the compiler supports today.

## Development

```bash
just build        # cargo build --workspace && pnpm build
just fmt          # cargo fmt + eslint --fix
just lint         # cargo clippy -D warnings + pnpm lint
just test         # cargo test --workspace + pnpm test
just typecheck    # pnpm typecheck
just togi --help  # run the togi CLI
just sumu --help  # run the sumu CLI
```

Equivalent plain commands: `cargo build --workspace`, `cargo test --workspace`, `cargo clippy --workspace --all-targets -- -D warnings`, `pnpm install`, `pnpm lint`, `pnpm typecheck`, `pnpm test`.

## Layout

- `crates/` — Rust workspace. Each directory is named after its package (e.g. `crates/togi_syntax`, `crates/sumu_cli`).
- `packages/` — pnpm workspace: `togi`, `sumu`, and `@togi-lang/std`.
