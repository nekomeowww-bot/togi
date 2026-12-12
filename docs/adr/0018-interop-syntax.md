# `new` constructs extern classes only; `export default` is the one JavaScript-style export

togi has no classes (ADR-0005), yet library classes must be constructed, so `new` stays but only accepts extern types (`new THREE.Mesh(geometry, material)`); togi types are built with constructors and functions. Ordinary exports use `pub`, but platforms such as Cloudflare Workers and Bun require a default export, so a module may write `export default expr`. It mirrors the JavaScript `import ... from` syntax togi already uses and is what JavaScript programmers and language models write by habit; `export` is not otherwise a keyword. Components return `Jsx`, the element type of the configured JSX runtime (`jsxImportSource`), like TypeScript's `JSX.Element`.

## Considered Options

- **`Type::new(...)` or a plain call for extern classes**: rejected; it hides that a JavaScript constructor runs, and `new` is what every JavaScript example shows.
- **`pub default expr`**: rejected; it would be togi-only spelling for a JavaScript-only concept.
