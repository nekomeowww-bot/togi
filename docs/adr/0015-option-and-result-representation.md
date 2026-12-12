# `Option` is flat at runtime; nested `None` is a registered symbol

`Some(x)` is represented as `x` itself and `None` as `undefined`, so `Option<T>` is `T | undefined` in `.d.ts` and JavaScript values flow in and out with no conversion, including inside arrays. Emptiness checks use `== null`, so `T | null` from JavaScript APIs (such as `getElementById`) is also a valid `Option<T>`; exported functions normalise a top-level `Option` with `?? undefined` when returning, so the emitted `.d.ts` stays truthful. When `T` may itself be empty (an `Option`, `()`, `Unknown`, or a generic parameter), `Some(None)` is encoded as the primitive `Symbol.for('togi.none:1')` (depth `n` uses `'togi.none:n'`), with inline checks generated at construction and matching sites. `Result<T, E>` is `{ ok: true, value: T } | { ok: false, error: E }`, which TypeScript callers can narrow on `ok`. Both need no runtime helpers, so they work under `no_std` (ADR-0014).

## Considered Options

- **Always tagged (`{ some: true, value }`), as in Gleam**: rejected; it needs a conversion at every JavaScript boundary (O(n) for arrays) and gives an awkward `.d.ts`.
- **Flat with nesting collapsed, as in Kotlin**: rejected; `Some(None)` and `None` become indistinguishable in generic code, such as a `Map<K, Option<V>>` lookup.
- **A string-keyed box such as `{ '~togi/none': 1 }`**: rejected; an `Unknown` value from JSON could carry the same key, and boxing allocates. A registered symbol cannot come from JSON, allocates nothing, and is recognised across packages, versions and realms without a shared runtime module (an unregistered `Symbol()` would need one).

## Consequences

- TypeScript callers instantiating a togi generic with a type that includes `undefined` can observe the marker symbol; this is documented rather than hidden.
- `structuredClone` and `postMessage` throw on a nested `None` instead of silently corrupting it, and `JSON.stringify` drops it, so `#[derive(Encode)]` must encode `Option` explicitly.
- Generic code that builds or matches possibly-empty options compiles to longer inline checks.
