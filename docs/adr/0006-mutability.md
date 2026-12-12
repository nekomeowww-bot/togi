# Only `let mut`, with value semantics and no ownership

Bindings are immutable unless declared `let mut`. All togi values have value semantics: after `let b = a`, mutating `a` never changes `b`. The compiler mutates in place when it can show the value is unaliased (the common build-then-return case) and copies otherwise, with a pedantic lint pointing at each copy. A `let mut` binding cannot be captured mutably by a closure. JavaScript objects from libraries (DOM nodes, three.js scenes) are reference types; writing to them performs the inferred native `Js` effect (ADR-0016).

## Considered Options

- **Rust-style ownership and borrowing**: rejected. The target has a garbage collector, so ownership would buy aliasing control at a large cost in learnability. Value semantics gives the same guarantee for togi values.
