# `togi build` emits modules; bundling is the user's bundler, through an unplugin

`togi build` compiles each module to one `.js` file (plus its source map and, later, its `.d.ts`), the way `tsc`, Gleam and ReScript emit, and never bundles. Applications bundle with whatever bundler they already use. The `@togi-lang/unplugin` npm package ships a single unplugin instance (the default export, built on `createUnplugin` from the unjs `unplugin` package; consumers call `togi.vite()`, `togi.rollup()`, `togi.rolldown()`, `togi.esbuild()`, `togi.webpack()`, and so on), so a single implementation serves Vite, Rolldown, Rollup, webpack, Rspack, esbuild and Bun; `@togi-lang/togi` itself ships only the `togi` CLI wrapper and the programmatic `compileFile` API the plugins call. The plugin's `load` hook returns JS and a source map for `.tg` and `.tgx` modules. It gets them from `compileFile`, which uses the optional `togi_napi` native addon when one is present — a native binding that keeps one salsa database alive for the build, so watch mode recompiles only what changed — and otherwise falls back transparently to invoking the `togi` binary (always when `togiBin` or `$TOGI_BIN` is set). In plugin mode, codegen keeps `.tg` specifiers in imports, so the bundler resolves them back to the plugin. Gleam (`vite-gleam`) and ReScript (whose `.res.js` output any bundler consumes) leave bundling to the JS toolchain in the same way. The compiler resolves package specifiers with `oxc_resolver`, the resolver that rolldown and Vite use. This means `togi check` finds the same files the bundler later loads, and the files the `.d.ts` reader needs (ADR-0001).

## Considered Options

- **Embedding the `rolldown` crate in `togi build`.** Rejected after a spike (December 2026) with rolldown 1.5.0, which shares oxc 0.162.0 with togi. It worked in both modes: every run fixture executed, source maps pointed at `.tg` lines, and the output was byte-identical across build directories. The costs were these:
  - The `togi` binary grew 4.6×, a clean build took 3.2× as long, and `togi_cli` gained 136 transitive dependencies.
  - Library output gained a `_virtual/_rolldown/runtime.js` chunk, and CommonJS interop injected `__toESM` and other helpers. Both conflict with ADR-0014 and ADR-0033.
  - The salsa database is not `Sync`, so compilation ran serialised behind a mutex.
  - rolldown's lazy module graph duplicated the package discovery that salsa needs before rolldown starts.

  A JS-side plugin gets the bundler's features without these costs.

## Consequences

- Helpers that rolldown injects while bundling CommonJS dependencies belong to the application bundle, not to togi's output. ADR-0014 constrains what `togi build` emits.
- Watch mode and HMR come from Vite or rolldown. `togi build --watch`, if added, only re-emits modules from the salsa database.
