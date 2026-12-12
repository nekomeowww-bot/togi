# `==` on `Number` is SameValueZero

`==` and numeric literal patterns compare `Number`s with SameValueZero: `NaN == NaN` and `0 == -0` are both true. It is an equivalence relation, which `derive(Eq)`, deduplication and literal patterns (including a `Number::NaN` arm) rely on, and it matches how JavaScript's own `Map`, `Set` and `Array.prototype.includes` compare, so "these keys are `==`" and "`Map` treats them as one key" never disagree. The compiler emits `x === 0` when one side is a non-`NaN` literal and `a === b` when both sides are `Int` (which excludes `NaN`), falling back to the inline `a === b || (a !== a && b !== b)`; no helper is needed, so it works under `no_std`. Ordering operators keep IEEE semantics as in JavaScript, and IEEE equality is available as `a.ieeeEquals(b)`. The `NaN` arm is written as the qualified constant `Number::NaN` (likewise `Number::Infinity`): a qualified path in a pattern names a constant or a variant, while a bare `NaN` would bind a new name and match every value, so sumu warns about bindings named `NaN` or `Infinity`.

## Considered Options

- **`===`** (IEEE 754): rejected; `x == x` fails for `NaN`, which breaks the guarantees above.
- **`Object.is`** (SameValue): rejected; `0 == -0` would be false, so `x * 0 == 0` fails for negative `x`, a hard-to-find bug.

## Consequences

- `==` on a generic type parameter is not allowed for now; generic code that needs equality takes a comparison function. Whether togi gets traits or typeclasses (for `Eq`, `Hash`, `Inspect`, ordering) is an open question.
