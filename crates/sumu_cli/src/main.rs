//! The `sumu` tooling CLI. Stub binary: prints the tool name and version.

fn main() {
  println!(
    "sumu {} (fmt: {}, lint: {}, db: {})",
    env!("CARGO_PKG_VERSION"),
    sumu_fmt::name(),
    sumu_lint::name(),
    togi_db::name()
  );
}

#[cfg(test)]
mod tests {
  #[test]
  fn runs() {
    super::main();
  }
}
