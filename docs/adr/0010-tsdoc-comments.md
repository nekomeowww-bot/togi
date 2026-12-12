# TSDoc is the only documentation comment syntax

Documentation comments are TSDoc `/** ... */`; there is no `///`. They pass through unchanged into the emitted `.d.ts`, so TypeScript users see them on hover, and library JSDoc read from `.d.ts` is shown by sumu's LSP. sumu checks them: tags carry no types (`@param {string}` is an error; types live in the signature), `@param` must match the parameters exactly, `@example` code blocks are compiled and run as doc tests, and `@deprecated` with a replacement feeds `sumu migrate`.
