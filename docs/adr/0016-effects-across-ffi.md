# Effects across the JavaScript boundary: `fn` and `ctl` operations, native `Js` and `Async`

A togi closure handed to JavaScript runs whenever JavaScript decides, synchronously (`Array.prototype.map`, React render) or later (event handlers, `setTimeout`). Whether that is safe depends on how the effect is implemented, not on when the callback runs, so effect declarations say it, as in Koka:

- **`fn` operations** (`effect Log { fn log(message: String) -> () }`): the handler clause is a plain function whose return value is the operation's result, with no `resume`. Such effects compile to parameter passing, need no runtime (so they work under `no_std`, ADR-0014), and may cross into JavaScript: when a closure is handed to an extern, it binds the handlers in scope at that moment, so a fake clock or logger installed by a test still applies when JavaScript calls back later.
- **`ctl` operations** (`effect Abort { ctl abort(reason: String) -> Never }`): the handler receives a one-shot `resume`. They need an unbroken stack of togi generator frames, so a closure that still performs one cannot be handed to JavaScript (a compile error says to handle the effect inside the callback), and they belong to `std`.

`Async` may cross only where the callback's declared return type accepts a `Promise`; handing an `Async` closure to a parameter that returns plain `void` is an error, because that is how JavaScript's floating-promise bugs happen (`onClick={async () => ...}`). Fire-and-forget must be written explicitly with `spawn`.

There are only two native effects, which cannot be handled: `Async` and `Js` (the call may touch the JavaScript world, including writing extern objects). `Clock`, `Random`, `Console` and `Net` are ordinary `fn` effects declared by `std`, bound to the JavaScript implementations at the program entry and swappable in tests.

Every extern call performs `Js` unless it is known to be pure, from, in order: togi's list of pure built-ins (`Math.*`, non-mutating `String` and `Array` methods), a `/* @__NO_SIDE_EFFECTS__ */` annotation on the function in the library's JavaScript (read with oxc), or a declaration in the project config. A function without `Js` is plain togi code, which the verifier can reason about and hermetic tests can require.

## Considered Options

- **Separate `Mut` effect for writing extern objects**: folded into `Js`; mutation is one way of touching the JavaScript world.
- **Treating extern calls as pure by default**: rejected; nothing in `.d.ts` says so, and it would make the verifier and hermetic tests unsound.
- **Using `package.json` `sideEffects` as the purity source**: rejected. It describes side effects of *importing* a module, not of *calling* its functions: `lodash-es` and `immer` declare `sideEffects: false` yet export functions that mutate arguments or global state.

## Consequences

- togi emits ecosystem metadata from what it knows: the compiler computes each package's `sideEffects` field from which modules have effectful top-level code, and adds `/* @__NO_SIDE_EFFECTS__ */` to exported functions without `Js`, so downstream bundlers tree-shake more.
- A closure called after its `handle` block has ended still uses the handler it bound when it was handed to JavaScript. This is documented behaviour.
