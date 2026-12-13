# Rust-like syntax with braces for blocks, kept light elsewhere

Function bodies, `if`, `match` and loops use braces. Brace count is kept down elsewhere: single-expression functions use `= expr` (`fn double(x: Int) -> Int = x * 2`), closures have the same shape as named functions minus the name (`fn(x) = x * 2` or `fn(x) { ... }`), enum variants use parentheses (`Circle(radius: Number)`), and match arms are `pattern => expr` (a `{` right after `=>` starts a block, so a record there is written `({ ... })`). There are no semicolons: a newline ends a statement unless the newline is inside brackets or the next line starts with a binary-only operator (`*`, `/`, `%`, `==`, `!=`, `&&`, `||`, `|>`, `.`, `?`). A line starting with `<`, `-`, `+` or `!` always starts a new statement, so that a component's closing JSX (`<button>`) and negative literal patterns (`-1 =>`) are not glued to the line before; split arithmetic by ending the line with the operator. Strings use single quotes with `'{expr}'` interpolation, the same embedding rule as JSX. Generics use `<T>`, with turbofish for explicit calls. Patterns bind named fields by name with punning (`Rect(width, height)`, `Rect(width: w)`, `Rect(width, ..)`), never by position. Rust's `if let`, `let ... else`, `return`, `for x in xs`, `while`, `while let`, `break`, `continue`, `a..b` ranges and an omitted `-> ()` are adopted as they are; `loop`, `break value` and loop labels are not, so an endless loop is `while true`. Assignment is a statement, never an expression; besides `=` it has Rust's and JavaScript's compound forms `+=`, `-=`, `*=`, `/=` and `%=` (`x += 1` is `x = x + 1` with the target evaluated once). There is no `++` or `--`, as in Rust; `x++` gets a diagnostic whose fix is `x += 1`.

## Considered Options

- **Elixir-style `do ... end` blocks**: rejected after trying it on sample code; it read worse than braces.
- **Indentation-sensitive blocks**: rejected; one wrong indent changes meaning, which hurts copy-paste, diffs, LSP error recovery and generated code, and multi-line JSX fits it badly.
- **`->` match arms (Gleam, Elixir)**: rejected in favour of `=>`, which Rust and TypeScript programmers (and language models) write by habit. `->` is kept for return types.

## Consequences

- Common habits from other languages (`|x|` closures, `` `${x}` ``, `impl` blocks, `class`, `as`) get dedicated diagnostics with machine-applicable fixes, and an LLM eval of first-try and after-fix compile rates guides further syntax changes.
