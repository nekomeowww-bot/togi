# Concurrency primitives are operations of a handled effect

`Async` stays native (ADR-0016): it marks suspension and compiles to `async`/`await`. The primitives that decide ordering (`spawn`, `all`, `race` and sleeping) are operations of an ordinary `std` effect (working name `Task`), whose default handler, bound at the program entry, uses the JavaScript event loop and `Promise.all`/`Promise.race`. A test can install a seeded deterministic scheduler instead, or the exploring handler of ADR-0029, to replay or enumerate interleavings. Together with `Clock` and `Net` being handled effects, a computation without `Js` has no source of nondeterminism the test does not control, which is what deterministic simulation testing (FoundationDB, Antithesis) needs.

## Considered Options

- **Concurrency built into native `Async`**: rejected; a test could not control interleavings, so deterministic simulation and model checking of real code would be impossible.

## Consequences

- Determinism covers only computations without `Js`; extern promises resolve when JavaScript decides. Simulation tests require the absence of `Js`, as hermetic tests already do.
- The operations are `fn` operations, so they compile to parameter passing and work under `no_std` (ADR-0014).
