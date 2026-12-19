# @togi-lang/unplugin

Bundler plugins for togi `.tg` / `.tgx` modules (ADR-0036), built on
`compileFile` from [`@togi-lang/togi`](../togi). This package adds no
bundler of its own; applications bundle with whatever bundler they
already use.

```ts
import { togiPlugin } from '@togi-lang/unplugin'

export default {
  plugins: [togiPlugin()],
}
```

The plugin (`name: 'togi'`, `enforce: 'pre'`) resolves relative `.tg` /
`.tgx` specifiers — and the `.js` specifiers `togi build` emits for them
when only the `.tg` source exists — and compiles each module in its
`load` hook, returning JavaScript with a source map pointing back at the
`.tg` source. Editing a `.tg` file invalidates its modules for HMR.

## esbuild

```ts
import { togiEsbuildPlugin } from '@togi-lang/unplugin'

await build({ plugins: [togiEsbuildPlugin()] })
```

Both plugins accept the same options as `compileFile` (`togiBin`, `cwd`),
so an explicit binary or `$TOGI_BIN` always wins over the optional
native addon. See [`@togi-lang/togi`](../togi) for the programmatic API.
