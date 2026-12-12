# `new` constructs extern classes only; `export` marks what a module exports, as in JavaScript

togi has no classes (ADR-0005), yet library classes must be constructed, so `new` stays but only accepts extern types (`new THREE.Mesh(geometry, material)`); togi types are built with constructors and functions. Exports are written as in JavaScript: `export fn`, `export struct`, `export enum`, `export type`, `export effect`, re-exports `export { Size } from './shape.tg'`, wildcard re-exports `export * from './shapes.tg'` and `export * as shapes from './shapes.tg'`, and `export default expr` for platforms such as Cloudflare Workers and Bun that require a default export. `import` and `export` then read as a pair, the source says what the emitted JavaScript says, and it is what JavaScript programmers and language models write by habit. Module visibility is defined in ADR-0031. Components return `Jsx`, the element type of the configured JSX runtime (`jsxImportSource`), like TypeScript's `JSX.Element`.

## Considered Options

- **Rust's `pub` for ordinary exports, with `export` only for `export default`**: dropped; two spellings for one concept, and `pub` next to `import` looked inconsistent. `pub` stays reserved so that Rust habits get a diagnostic whose fix is `export`.
- **`export type *` and `import type`** (TypeScript): not adopted. TypeScript needs them because single-file transpilers cannot tell types from values; togi always can, since types and values are separate namespaces (ADR-0023), so it erases type-only re-exports itself and writes `export type` into `.d.ts` where needed. Hiding a type's constructors is an abstract-type question for the type declaration, not for re-exports. Both forms get a diagnostic whose fix drops `type`.
- **No `export *`**: dropped; keeping a barrel file in sync by hand is tedious (Rust has `pub use foo::*` for the same reason), and the compiler knows every module's exports statically, so the LSP and dead-code detection still see each name.

## Consequences

- Two wildcard re-exports that bring in the same name are a compile error. JavaScript silently leaves such a name out of the module, which is the kind of quiet failure togi avoids. Listing the name explicitly resolves it.
