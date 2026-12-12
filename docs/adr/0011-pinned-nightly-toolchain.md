# Monthly pinned nightly Rust, provided through fenix

`rust-toolchain.toml` pins a dated nightly (the first of each month), and rustup, CI and the nix dev shell (through fenix) all read it. Nightly gives us rustfmt's unstable options. The pin must stay at or above the Rust version tsrs requires (1.100 at the time of writing); the workspace `rust-version` tracks that floor.
