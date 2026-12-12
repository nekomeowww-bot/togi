# Compile to JavaScript and `.d.ts`, consume library types from `.d.ts`

togi compiles to plain `.js` plus `.d.ts`, so its packages are ordinary npm packages and TypeScript users consume them without knowing togi exists. In the other direction, togi reads library types straight from their `.d.ts` instead of asking users to write bindings: ReScript-style hand-written bindings are the main reason earlier compile-to-JS languages stayed niche.

## Consequences

- The `.d.ts` reader is load-bearing. It uses tsrs (the Rust port of the TypeScript 7 checker) in-process, pinned to an exact version, because no simpler TypeScript type resolver handles real libraries. A spike against react, three, zod, hono, date-fns and `node:*` found 81 to 100% of each library's exports usable (fully or partially).
- Types that togi cannot represent are projected as opaque: they can be passed around but not inspected. In the spike nearly all of them were conditional types, intersections with non-object members, template literal types and indexed access types.
