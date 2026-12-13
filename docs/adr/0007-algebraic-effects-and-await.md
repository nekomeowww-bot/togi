# Algebraic effects with one-shot handlers; `.await` marks every concrete suspension point

Side effects are algebraic effects tracked in function types (`-> T with Async + Log`) and interpreted by handlers. Handlers are one-shot: a continuation resumes at most once, which keeps the JavaScript output cheap (tail-resumptive handlers compile to plain parameter passing, others to generators). Private functions have their effects inferred; exported functions must declare them, which effect aliases keep short (`effect App = Async + Js + Log`). Effects in a row are joined with `+` in both rows and aliases, as trait bounds are in Rust. Effect variables are lowercase names in effect position (`with e`), as in Koka. A handler may add a `return(value) => ...` clause that transforms the handled computation's result (identity by default), so `handle checkout(items) { return(order) => Ok(order), abort(reason) => Err(reason) }` turns an `Order` computation into a `Result`. A `handle` expression removes the handled effects from its computation's row; its clause bodies are ordinary code of the enclosing function, so their own effects (a `log` clause calling `console.log` performs `Js`) join the enclosing function's row, as in Koka. Effects are part of function types and stay type syntax rather than an attribute, because callback parameters need them too (`f: fn(T) -> U with e`).

`Async` is an effect, so higher-order functions such as `map` are effect-polymorphic and the function-colouring problem disappears. Every call whose effects definitely include `Async`, and every `Promise` value being awaited, must still be marked with a postfix `.await`, so suspension points (where other tasks can interleave) stay visible in plain text. Calls through an effect variable inside polymorphic code are not marked. Concurrency is explicit (`spawn`, `all`, `race`). The output is ordinary `async`/`await`, and `with Async` functions return `Promise` in `.d.ts`.

## Considered Options

- **Implicit awaiting, as in Koka**: rejected. It hides suspension points, makes concurrency implicit, and goes against what JavaScript and Rust programmers and language models expect.
- **`Promise` values with `.await` and no effect, as in Rust and JavaScript**: rejected. It brings back function colouring (`map_async`, `Promise.all` everywhere).

## Consequences

- The rule for "definitely includes `Async`" is new ground (Swift's `async`/`reasync` is the closest prior art) and needs validating in the prototype. The fallback is to require `.await` on every suspension.
- Swapping handlers is what enables hermetic tests, deterministic simulation and record/replay.
