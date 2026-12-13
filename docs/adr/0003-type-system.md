# Bidirectional HM with rows, nominal enums and no subtyping

togi checks types bidirectionally with Hindley-Milner unification inside function bodies. Named functions declare their parameter types, as in both TypeScript and Rust. Exported functions also declare their return type, as Rust requires and TypeScript's `isolatedDeclarations` does, because it is part of the package's interface; a private function may omit it, and it is then inferred from the body as in TypeScript (an omitted return type means "inferred", not `()`). Closures and locals are inferred, and local `let` bindings are not generalised. Records are structural and row-polymorphic (`type User = { name: String }` is an alias, like a TypeScript object type): a record type in a parameter is open, so a function taking `{ name: String }` accepts any record with at least that field, the way TypeScript accepts a wider object that is not a fresh literal, while a fresh record literal with fields the expected type does not have is an error, as TypeScript's excess-property check; algebraic data types are nominal `enum`s and compile to discriminated unions (ADR-0020). There is no subtyping in the core language.

Required signatures keep method calls (`x.f()`, which need the receiver's type), `.d.ts` emission and error messages tractable; full program-wide inference would trade all three for less typing.

## Considered Options

- **Full HM inference without required signatures**: rejected for the reasons above.
- **TypeScript-style structural subtyping**: rejected; it is the root of most unsound casts. TypeScript constructs that need it live only at the FFI boundary: untagged unions (such as `string | Buffer | URL`) become extern union types that can only be taken apart by matching on runtime type, and overloaded extern functions are resolved bidirectionally from known argument types. togi's own functions cannot be overloaded.

## Consequences

- Literal unions (`'left' | 'center' | 'right'`) are written directly and map one-to-one to TypeScript. There are no general polymorphic variants.
- There is one `Number` type with `Int` as a refinement, plus `BigInt` (ADR-0017), not Rust's sized integers.
- Optional properties and "value or `undefined`" unions from `.d.ts` become `Option`.
- Refinement types (`Int where 0 <= self`) are layered on top and checked with an SMT solver, Liquid Haskell style.
