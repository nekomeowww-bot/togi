# Vendored crates

Unmodified copies of Biome crates that are not published to crates.io, used only by `togi_syntax_codegen` at development time (ADR-0026). Only their `Cargo.toml` files were rewritten to drop Biome's workspace inheritance; `examples/` was removed.

| Crate | Source | License |
|---|---|---|
| `biome_syntax_codegen` | `crates/biome_syntax_codegen` | MIT OR Apache-2.0 |
| `biome_ungrammar` | `crates/biome_ungrammar` (Biome's fork of rust-analyzer's ungrammar) | MIT OR Apache-2.0 |

Source: https://github.com/biomejs/biome at commit `522d2c6b2754ca231033724e250a231de2c1bd87` (workspace version 0.7.3, matching the pinned `biome_rowan`).

To update, copy both crate directories from the new commit, reapply the `Cargo.toml` rewrite, bump the commit above, and run `just codegen`.
