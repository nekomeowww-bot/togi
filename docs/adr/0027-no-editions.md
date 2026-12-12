# No editions: breaking changes ship with a codemod and the old form is deleted

togi has one language version, the version of the compiler (and of sumu, which ships in lockstep). There are no editions and no feature flags. Rust must keep every edition alive because crates are compiled from source by whatever compiler the user has; togi packages are published as compiled `.js` and `.d.ts` (ADR-0001), so a dependency never needs a newer compiler to understand its source, and source compatibility only matters for the user's own code, which a codemod can rewrite. A breaking change may therefore land in any release before 1.0 and in any major release after it, on one condition: it ships with a `sumu migrate` codemod. The compiler then drops the old form instead of keeping it behind a flag; meeting it is a compile error whose machine-applicable fix (or a pointer to the codemod) produces the new form. Old patterns disappear from codebases, so agents have nothing outdated to copy.

## Considered Options

- **Rust-style editions**: rejected; every edition stays in the compiler forever, which is exactly the compatibility baggage a new language can still avoid, and the reason Rust needs them (compiling old dependencies from source) does not apply.

## Consequences

- The one compatibility surface is the togi interface carried in published `.d.ts` files (ADR-0028), which has its own rule.
