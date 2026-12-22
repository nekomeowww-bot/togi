# @togi-lang/unplugin

Universal bundler plugin for togi `.tg` / `.tgx` modules, built with
`createUnplugin` from [`unplugin`](https://github.com/unjs/unplugin)
and on `compileFile` from [`@togi-lang/togi`](../togi). One plugin
factory adapts to Vite, Rollup, Rolldown, esbuild, Webpack, Rspack,
Farm, Rsbuild, Bun, and unloader through the accessors unplugin
prescribes; this package adds no bundler of its own.

```ts
import { togi } from '@togi-lang/unplugin'

// Vite
export default {
  plugins: [togi.vite()],
}

// Rollup
export default {
  plugins: [togi.rollup()],
}

// esbuild
import { build } from 'esbuild'

await build({ plugins: [togi.esbuild()] })
```

`togiPlugin()` and `togiEsbuildPlugin()` remain as convenience
wrappers returning the Vite and esbuild plugins directly.

Each factory resolves relative `.tg` / `.tgx` specifiers — and the
`.js` specifiers `togi build` emits for them when only the `.tg`
source exists — and compiles each module in its `load` hook,
returning JavaScript with a source map pointing back at the `.tg`
source (and, through esbuild, an inline source map with the loader
matching preserved JSX). Editing a `.tg` file invalidates its modules
for Vite HMR. All factories accept the same options as `compileFile`
(`togiBin`, `cwd`), so an explicit binary or `$TOGI_BIN` always wins
over the optional native addon. See [`@togi-lang/togi`](../togi) for
the programmatic API.
