# Compiler output is byte-identical for identical inputs

The same sources, the same lockfile and the same togi version produce byte-identical `.js`, `.d.ts` and source maps on any machine and in any directory. Output contains no timestamps, absolute paths, host names or random identifiers; anything iterated while emitting is ordered deterministically (no hash-map iteration order); source maps use paths relative to the package. Inputs from other packages (their `.d.ts` and `@togi` tags, ADR-0028) are pinned by the lockfile, and tsrs is pinned to an exact version (ADR-0001), so its view of them cannot drift. Reproducible output is what makes CI gates, build caches keyed by content and diff-based review of generated code trustworthy for both people and agents.

## Consequences

- togi's own CI builds the fixture packages twice, in two different directories, and fails if any output byte differs.
