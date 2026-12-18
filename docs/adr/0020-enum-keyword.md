# `enum` declares nominal types; `type` is only ever a structural alias

Nominal algebraic data types are declared with `enum`, as in Rust, Swift and MoonBit: `enum Shape { Circle(Number), Rect { width: Number, height: Number }, Empty }`. Named-field variants use Rust-style braces (`Rect { width: Number, height: Number }`, `Circle { radius: Number }`); single-field unnamed variants use parentheses (`Circle(Number)`, `Some(T)`), and unit variants carry neither (`Empty`). `type` only ever names a structural type (`type User = { name: String }`, `type Align = 'left' | 'center'`). The ML-style `type Shape = | Circle(...) | Rect(...)` made two opposite semantics look alike, and `type Pet = Cat | Dog` could be read either as an ADT with two new variants or as an untagged union of existing types, which togi does not have (ADR-0003). Literal unions remain the choice for values that are strings on the TypeScript side (CSS values, HTTP methods, event names); `enum` is for togi's own nominal types and anything carrying data.

At runtime a variant without data is its name as a string (`'Empty'`), and a variant with data is an object whose discriminant field is `type` by default (`{ type: 'Circle', radius: 1 }`), the convention of serde's internally tagged enums and most TypeScript code, so the emitted `.d.ts` is an ordinary discriminated union. Matching first checks `typeof x === 'string'`. `Option` and `Result` are declared as enums in `core` but keep their special representation (ADR-0015).

## Considered Options

- **`tag` as the discriminant** (ReScript): rejected; `type` is what serde users and TypeScript programmers expect to see in the data.
- **A `Symbol.for(...)` key as the discriminant**, so that any field name stays free: rejected. Structured clone (`postMessage`, IndexedDB, `history.state`) and `JSON.stringify` silently drop symbol-keyed properties, which turns an enum value into an untagged object without any error; TypeScript callers would need to import a `unique symbol` constant, a runtime export at odds with `no_std` (ADR-0014); and the variant would be invisible in logs and `Object.keys`. A symbol works for nested `None` (ADR-0015) because there it is a value, which structured clone rejects loudly, not a key.
- **TypeScript-style `enum`**: not adopted; it creates a runtime object and numeric enums are unsound. togi's `enum` compiles to plain data.

## Consequences

- As in serde, which rejects a variant field that clashes with an internal tag, a variant field named like the discriminant is a compile error. Instead of renaming the field, the enum can pick another discriminant with `#[tag('kind')]` (the error offers this as a machine-applicable fix), so variants can carry a `type` field: `#[tag('kind')] enum Asset { Image { type: String, src: String } }` compiles to `{ kind: 'Image', type: 'image/png', src: '...' }`.
