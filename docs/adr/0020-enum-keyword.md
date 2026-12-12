# `enum` declares nominal types; `type` is only ever a structural alias

Nominal algebraic data types are declared with `enum`, as in Rust, Swift and MoonBit: `enum Shape { Circle(radius: Number), Rect(width: Number, height: Number), Empty }`. `type` only ever names a structural type (`type User = { name: String }`, `type Align = 'left' | 'center'`). The ML-style `type Shape = | Circle(...) | Rect(...)` made two opposite semantics look alike, and `type Pet = Cat | Dog` could be read either as an ADT with two new variants or as an untagged union of existing types, which togi does not have (ADR-0003). Literal unions remain the choice for values that are strings on the TypeScript side (CSS values, HTTP methods, event names); `enum` is for togi's own nominal types and anything carrying data.

At runtime a variant without data is its name as a string (`'Empty'`), and a variant with data is an object whose discriminant field is `type` (`{ type: 'Circle', radius: 1 }`), the convention of serde's internally tagged enums and most TypeScript code, so the emitted `.d.ts` is an ordinary discriminated union. Matching first checks `typeof x === 'string'`. `Option` and `Result` are declared as enums in `core` but keep their special representation (ADR-0015).

## Considered Options

- **`tag` as the discriminant** (ReScript): rejected; `type` is what serde users and TypeScript programmers expect to see in the data.
- **TypeScript-style `enum`**: not adopted; it creates a runtime object and numeric enums are unsound. togi's `enum` compiles to plain data.

## Consequences

- A variant cannot have a field named `type`; the compiler reports the clash and asks for a rename.
