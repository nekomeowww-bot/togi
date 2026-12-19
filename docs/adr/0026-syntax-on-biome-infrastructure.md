# The syntax layer reuses Biome's parser infrastructure and a logos lexer

togi prefers reusing maintained libraries over writing infrastructure by hand, which is why tsrs and oxc were chosen for the TypeScript and JavaScript sides. Neither offers anything generic for parsing a new language, so `togi_syntax` builds on Biome's shared crates instead: `biome_rowan` for the lossless tree, `biome_parser` for event-based tree building, error recovery and list parsing, and `biome_diagnostics` for diagnostics with fixes and their rendering. Biome uses the same crates for its JavaScript, CSS, JSON, GraphQL and HTML parsers, and `biome_formatter` and `biome_analyze` are the natural base for sumu's formatter and linter later. Token scanning is generated with `logos`, wrapped as Biome's token source. `SyntaxKind`, the typed AST and the node factory are generated from an `ungrammar` file by Biome's own `biome_syntax_codegen`, which is not published to crates.io and is therefore pulled as a commit-pinned git dependency (with its `biome_ungrammar` fork) behind a thin wrapper. Only the grammar rules themselves are written by hand. Biome's crates are pre-1.0 and are pinned to exact versions, as tsrs is.

## Considered Options

- **Plain `rowan` with a hand-written parser and lexer** (rust-analyzer's approach): rejected; it reimplements recovery, list parsing and diagnostics that Biome already ships.
- **`lelwel`**, which generates an error-recovering LL(1) parser from a grammar file: rejected; ADR-0008's newline continuation, JSX and string interpolation all need hand-written hooks anyway, it is a small ecosystem, and it brings no formatter or linter infrastructure.
- **tree-sitter**: rejected as the compiler front end. It adds a C runtime, and its generic error recovery cannot produce ADR-0008's habit diagnostics with fixes. A tree-sitter grammar for editor highlighting may still be written separately.
- **tsrs's scanner**: rejected; it needs `'static` input and emits TypeScript's token kinds, so `|>`, `::` and `'…{x}…'` would need a second scanning pass.

## Consequences

- Biome's crates change APIs between minor releases; version bumps are deliberate, like tsrs bumps.
- togi's tree types are `biome_rowan` types, so tools that build on rust-analyzer's `rowan` cannot share trees with togi.
