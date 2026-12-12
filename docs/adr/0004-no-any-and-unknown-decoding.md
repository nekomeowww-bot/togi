# No `any`; untrusted values are `Unknown` and must be decoded

togi has no `any`, and `as` is only allowed inside `unsafe` and `extern`. `any` in a library's `.d.ts` is projected as `Unknown`. Values of type `Unknown` can only be used after decoding, either by structural pattern matching (the compiler generates the runtime checks) or through `#[derive(Decode)]`. The goal is that the correct way is also the shortest way: language models write hand-rolled guards such as `isRecord` because narrowing `unknown` in TypeScript is painful, and banning casts alone would only move that code elsewhere.
