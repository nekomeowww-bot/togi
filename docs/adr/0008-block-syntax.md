# Rust-like syntax with braces for blocks, kept light elsewhere

Function bodies, `if`, `match` and loops use braces. Brace count is kept down elsewhere: single-expression functions use `= expr` (`fn double(x: Int) -> Int = x * 2`), closures have the same shape as named functions minus the name (`fn(x) = x * 2` or `fn(x) { ... }`), ADT constructors use parentheses (`Circle(radius: Float)`), and match arms are `pattern => expr`. There are no semicolons: a newline ends a statement unless the next line starts with an operator, `.` or `|>`, or the newline is inside brackets. Strings use single quotes with `'{expr}'` interpolation, the same embedding rule as JSX. Generics use `<T>`, with turbofish for explicit calls.

## Considered Options

- **Elixir-style `do ... end` blocks**: rejected after trying it on sample code; it read worse than braces.
- **Indentation-sensitive blocks**: rejected; one wrong indent changes meaning, which hurts copy-paste, diffs, LSP error recovery and generated code, and multi-line JSX fits it badly.
- **`->` match arms (Gleam, Elixir)**: rejected in favour of `=>`, which Rust and TypeScript programmers (and language models) write by habit. `->` is kept for return types.

## Consequences

- Common habits from other languages (`|x|` closures, `` `${x}` ``, `impl` blocks, `class`, `as`) get dedicated diagnostics with machine-applicable fixes, and an LLM eval of first-try and after-fix compile rates guides further syntax changes.
