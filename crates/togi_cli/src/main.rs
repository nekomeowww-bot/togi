//! The `togi` compiler CLI. Stub binary: prints the tool name and version.

fn main() {
  println!(
    "togi {} (db: {})",
    env!("CARGO_PKG_VERSION"),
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
