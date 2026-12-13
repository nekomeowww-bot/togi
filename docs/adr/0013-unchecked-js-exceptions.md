# JavaScript exceptions are unchecked; postfix `.try` turns them into `Result`

Any JavaScript call can throw and `.d.ts` files do not say which ones do, yet libraries use exceptions for expected failures (`fetch`, `JSON.parse`, zod's `parse`). JavaScript exceptions, and togi's own panics (`unreachable`, failed assertions), are therefore unchecked, like Rust panics. Where a failure is expected, postfix `.try` catches anything thrown while evaluating the expression before it and returns `Result<T, Unknown>`; the error is `Unknown` because JavaScript can throw any value, so it must be decoded before use (ADR-0004). `.try` composes with the other postfix operators, and order sets the scope: `readFile(path, 'utf8').await.try?` waits, catches a rejection, then propagates. togi's own fallible APIs always return `Result`. Code that must fail hard calls the built-ins `panic(message)` or `unreachable()`, which return `Never` and compile to an inline `throw new Error(...)`; there is no `throw` statement. sumu warns when a call to a function documented with `@throws` is not wrapped in `.try`.

## Considered Options

- **Every extern call returns `Result`**: rejected; far too noisy (any DOM call can throw).
- **A checked `Throw` effect**: rejected; nearly every function would declare it, so it would carry no information.
- **`try { ... }` blocks**: rejected in favour of postfix `.try`, which chains with `.await` and `?`, keeps pipelines linear and makes the caught scope exactly one expression. Several statements can still be caught through a closure.

## Consequences

- `.try` compiles to an inline `try`/`catch`, so it works under `no_std` (ADR-0014).
