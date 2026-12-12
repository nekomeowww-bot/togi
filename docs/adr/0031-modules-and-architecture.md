# Files are modules, `package.json` `exports` is the public boundary, no import cycles

Each file is a module. A togi module imports another by its source path with the extension (`import { clamp } from './math.tg'`), which the compiler rewrites to `.js`, as TypeScript's `rewriteRelativeImportExtensions` does, so editors and readers see the file that exists on disk. Package specifiers resolve with Node's rules (`exports`, `imports`). One `import` brings in the type and the value of a name (ADR-0023), so there is no `import type`. Every other ECMAScript import form is accepted as written, because interop with JavaScript packages needs them: default plus named or namespace (`import React, { useState } from 'react'`, `import X, * as Y from 'x'`), side-effect imports (`import './styles.css'`), and `default` as a specifier name (`import { default as X } from 'x'`).

Visibility has two levels: items are private to their file unless `export`ed (ADR-0018), and an exported item is visible to every module of the package. What other packages see is decided by `package.json` `exports`: only the exports of the entry modules it names are public, so "exported but package-internal" needs no `pub(crate)`-style modifier. Import cycles between togi modules are compile errors, as in Gleam: they cause ESM temporal-dead-zone errors at runtime, block incremental compilation, and are a sign of tangled modules.

Architecture rules live in the `togi` field of `package.json` and are checked by sumu as errors whose suppression needs a reason (ADR-0002). A rule may forbid imports and also effects, which import rules alone cannot express: `{ "files": "src/domain/**", "denyImports": ["src/ui/**", "react"], "denyEffects": ["Js", "Async"] }` keeps a functional core free of JavaScript and I/O. sumu also reports dead code across the workspace, taking `exports`, `bin` and tests as roots: unused private items, exports no root reaches, and unused dependencies.

## Consequences

- Re-exports outside entry modules (barrel files) get a pedantic lint, since they hurt tree-shaking and blur module boundaries.
