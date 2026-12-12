//! `togi_syntax_codegen [--check]`: regenerates `togi_syntax`'s generated code, or
//! checks that it is up to date.

use togi_syntax_codegen::{Mode, run};

fn main() -> anyhow::Result<()> {
  let mode = if std::env::args().any(|arg| arg == "--check") {
    Mode::Check
  } else {
    Mode::Write
  };
  run(mode)
}
