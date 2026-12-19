# build all Rust crates and JS packages
build:
  cargo build --workspace
  pnpm build

# run the togi compiler (args example: just togi --help)
togi *args:
  cargo run -p togi_cli -- {{args}}

# run the sumu tooling CLI (args example: just sumu --help)
sumu *args:
  cargo run -p sumu_cli -- {{args}}

# regenerate togi_syntax's kinds, typed AST and factory from togi.ungram
codegen:
  cargo run -p togi_syntax_codegen

# format Rust and JS/TS sources
fmt:
  cargo fmt --all
  pnpm exec eslint . --fix

# lint Rust and JS/TS code (args example: just lint --fix for JS, clippy args for Rust)
lint *args:
  cargo clippy --workspace --all-targets {{args}} -- -D warnings
  pnpm lint

# test Rust and JS/TS code
test:
  cargo test --workspace
  pnpm test

# typecheck JS/TS packages
typecheck:
  pnpm typecheck

# formally verify togi_kernel with Anneal + Lean 4
verify-anneal:
  cargo anneal verify --request crates/togi_kernel/proof/request.json
