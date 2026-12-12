# JavaScript naming conventions

Values and functions are camelCase; types, enum variants, structs and components are PascalCase; sumu enforces it. Every JavaScript API togi calls is camelCase and every exported togi name lands in `.d.ts`, so a Rust-style snake_case would leave two conventions side by side in every file and look foreign to TypeScript callers.

## Considered Options

- **snake_case for functions, as in Rust, Gleam and MoonBit**: rejected for the reasons above.
- **snake_case in togi with automatic renaming in output**: rejected; the same function would have two names, breaking search, stack traces and documentation.
