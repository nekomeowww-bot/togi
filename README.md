# togi

togi (研ぎ) compiles `.tg` / `.tgx` to `.js` + `.d.ts` (ADR-0001); extern (JavaScript) interactions are additionally checked against shadow TypeScript in-process (ADR-0019). Compiler: Rust. Standard library: [`packages/std`](./packages/std).

- **togi** — compiler core and the lean `rustc`-style CLI (`togi parse`/`check`/`build`): syntax, HIR, types, `.d.ts`/JS codegen.
- **sumu** (澄む) — tooling brand, versioned in lockstep, and the everyday `cargo`-style CLI (`sumu build [--watch]`/`check`/`run`/`test`/`verify`/`fmt`/`lint`/`lsp`/`migrate`): formatter, linter, LSP, codemods/migrations. It reuses `togi_cli`'s shared driver modules directly.

Both share the incremental database in `crates/togi_db`.

## Documentation

- [TypeScript → togi cheatsheet](./docs/cheatsheet.md)
- [Syntax reference](./docs/syntax.md)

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

## Layout

- `crates/` — Rust workspace; each directory is named after its package (e.g. `crates/togi_syntax`, `crates/sumu_cli`).
- `packages/` — pnpm workspace: `@togi-lang/{togi,sumu,unplugin,std}` (`togi` CLI wrapper & `compileFile` API, `sumu` CLI shim, `unplugin` bundler plugins, `std` effect handlers & model checker).
