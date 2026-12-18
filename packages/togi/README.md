# @togi-lang/togi

Bundler plugin and programmatic compiler API for togi `.tg` / `.tgx`
modules (ADR-0036). Compilation is delegated to the `togi` binary; this
package adds no bundler of its own and has no runtime dependencies.

The binary is found from, in order: the `togiBin` option, `$TOGI_BIN`, a
workspace `target/release/togi` or `target/debug/togi` walking up from
the working directory, or `togi` on `PATH`.

## Vite, Rolldown, and Rollup

```ts
import { togiPlugin } from '@togi-lang/togi'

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
import { togiEsbuildPlugin } from '@togi-lang/togi'

await build({ plugins: [togiEsbuildPlugin()] })
```

## Programmatic API

```ts
import { compileFile } from '@togi-lang/togi'

const { code, dts, map } = compileFile('./src/main.tg', {
  // togiBin: '/path/to/togi',
})
```

`compileFile` runs `togi build` into a temporary directory and returns
the emitted `code`, parsed source `map`, and `dts` declarations. On
failure it throws `TogiCompileError` carrying the compiler diagnostics,
exit code, and a machine-readable `code` (`BINARY_NOT_FOUND`,
`COMPILE_FAILED`, `INVALID_EXTENSION`, `INVALID_OUTPUT`, or
`SOURCE_NOT_FOUND`).

`resolveTogiBinary` exposes the binary discovery described above.
