//! `#[requires(...)]` / `#[ensures(...)]` type checking (ADR-0029):
//! clauses must be pure `Bool` expressions in the parameter scope,
//! with `result` bound in `ensures`.

use togi_db::{Database, Diagnostic, Package, SourceFile};
use togi_syntax::FileKind;

fn diagnostics(source: &str) -> Vec<Diagnostic> {
  let db = Database::default();
  let file = SourceFile::new(&db, "main.tg".to_owned(), source.to_owned(), FileKind::Tg);
  let package = Package::new(&db, String::new(), vec![file]);
  togi_types::module_diagnostics(&db, package, file)
    .into_iter()
    .filter(|diagnostic| !diagnostic.is_warning())
    .collect()
}

fn rendered(source: &str) -> String {
  diagnostics(source)
    .iter()
    .map(|diagnostic| diagnostic.render("main.tg", source))
    .collect()
}

#[test]
fn named_and_unnamed_contracts_type_check() {
  let named = "#[requires(valid: x > 0)]\n\
               #[ensures(hit: result > x)]\n\
               fn bump(x: Int) -> Int = x + 1\n";
  assert!(diagnostics(named).is_empty(), "{}", rendered(named));

  let unnamed = "#[requires(x > 0)]\n\
                 #[ensures(result > 0)]\n\
                 fn positive(x: Int) -> Int = x\n";
  assert!(diagnostics(unnamed).is_empty(), "{}", rendered(unnamed));
}

#[test]
fn non_bool_contract_is_a_type_error() {
  let source = "#[requires(x)]\nfn f(x: Int) -> Int = x\n";
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == "togi/type-mismatch"),
    "expected a type mismatch, got:\n{}",
    rendered(source)
  );
}

#[test]
fn effectful_contract_is_rejected() {
  let source = "fn fetch(x: Int) -> Bool with Async = true\n\
                #[requires(fetch(x))]\n\
                fn f(x: Int) -> Int = x\n";
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == "togi/contract-effect"),
    "expected a contract-effect diagnostic, got:\n{}",
    rendered(source)
  );
}

#[test]
fn undefined_name_in_contract_is_unresolved() {
  let source = "#[requires(y > 0)]\nfn f(x: Int) -> Int = x\n";
  let found = diagnostics(source);
  assert!(
    found.iter().any(|d| d.code() == "togi/unresolved-name"),
    "expected an unresolved-name diagnostic, got:\n{}",
    rendered(source)
  );
}

#[test]
fn result_shadows_a_parameter_named_result_in_ensures() {
  // `result` in `ensures` is the return value even when a parameter
  // shares the name; the body still sees the parameter.
  let source = "#[ensures(result > 0)]\nfn f(result: Int) -> Int = result + 1\n";
  assert!(diagnostics(source).is_empty(), "{}", rendered(source));
}

#[test]
fn refinement_predicates_type_check_with_self_bound_to_the_base_type() {
  let direct = "fn f(x: Int where 0 <= self) -> Int where 0 <= self = x\n";
  assert!(diagnostics(direct).is_empty(), "{}", rendered(direct));

  let alias = "type Count = Int where 0 <= self\nfn f(c: Count) -> Count = c\n";
  assert!(diagnostics(alias).is_empty(), "{}", rendered(alias));
}

#[test]
fn non_bool_refinement_predicate_is_rejected() {
  let direct = "fn f(x: Int where self) -> Int = x\n";
  assert!(
    diagnostics(direct)
      .iter()
      .any(|d| d.code() == "togi/invalid-refinement"),
    "expected an invalid-refinement diagnostic, got:\n{}",
    rendered(direct)
  );

  let alias = "type Bad = Int where self\nfn f(x: Bad) -> Int = x\n";
  assert!(
    diagnostics(alias)
      .iter()
      .any(|d| d.code() == "togi/invalid-refinement"),
    "expected an invalid-refinement diagnostic, got:\n{}",
    rendered(alias)
  );

  let impure = "fn g(x: Int) -> Bool with Async = true\n\
                fn f(x: Int where g(self)) -> Int = x\n";
  assert!(
    diagnostics(impure)
      .iter()
      .any(|d| d.code() == "togi/invalid-refinement"),
    "expected an invalid-refinement diagnostic, got:\n{}",
    rendered(impure)
  );
}

#[test]
fn decreases_rejects_a_recursive_call_that_does_not_decrease() {
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n + 1) } }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("decreases")),
    "expected a termination diagnostic, got:\n{}",
    rendered(bad)
  );

  let unchanged = "#[decreases(n)]\n\
                   export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n) } }\n";
  assert!(
    diagnostics(unchanged)
      .iter()
      .any(|d| d.code() == "togi/termination"),
    "expected a termination diagnostic for f(n), got:\n{}",
    rendered(unchanged)
  );

  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - 1) } }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn total_recursive_call_without_decreases_is_rejected() {
  let spin = "#[total]\nexport fn spin(n: Int) -> Int = spin(n)\n";
  assert!(
    diagnostics(spin)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("total")),
    "expected a termination diagnostic, got:\n{}",
    rendered(spin)
  );

  let plain = "#[total]\nexport fn inc(n: Int) -> Int = n + 1\n";
  assert!(diagnostics(plain).is_empty(), "{}", rendered(plain));
}

#[test]
fn decreases_must_name_a_parameter() {
  let source = "#[decreases(m)]\n\
                export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - 1) } }\n";
  assert!(
    diagnostics(source)
      .iter()
      .any(|d| d.code() == "togi/termination"),
    "expected a termination diagnostic, got:\n{}",
    rendered(source)
  );
}

#[test]
fn pipe_into_self_counts_as_a_recursive_call() {
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn f(n: Int) -> Int { if n <= 0 { 0 } else { n |> f } }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("decreases")),
    "expected a termination diagnostic for `n |> f`, got:\n{}",
    rendered(bad)
  );

  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int { if n <= 0 { 0 } else { (n - 1) |> f } }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));

  // The piped value becomes the first argument of a written call:
  // `k |> f(n)` is `f(k, n)`, which does not decrease `n`, while
  // `k |> f(n - 1)` does.
  let bad_call = "#[decreases(n)]\n\
                  export fn f(k: Int, n: Int) -> Int \
                  { if n <= 0 { 0 } else { k |> f(n) } }\n";
  assert!(
    diagnostics(bad_call)
      .iter()
      .any(|d| d.code() == "togi/termination"),
    "expected a termination diagnostic for `k |> f(n)`, got:\n{}",
    rendered(bad_call)
  );

  let good_call = "#[decreases(n)]\n\
                   export fn f(k: Int, n: Int) -> Int \
                   { if n <= 0 { 0 } else { k |> f(n - 1) } }\n";
  assert!(diagnostics(good_call).is_empty(), "{}", rendered(good_call));

  let spin = "#[total]\nexport fn spin(n: Int) -> Int = n |> spin\n";
  assert!(
    diagnostics(spin)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("total")),
    "expected a termination diagnostic, got:\n{}",
    rendered(spin)
  );
}

#[test]
fn recursive_call_inside_a_closure_body_must_decrease() {
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn f(n: Int) -> Int {\n\
               if n <= 0 { 0 } else {\n\
                 let g = () => f(n)\n\
                 g()\n\
               }\n\
             }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("decreases")),
    "expected a termination diagnostic for the closure body, got:\n{}",
    rendered(bad)
  );

  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int {\n\
                if n <= 0 { 0 } else {\n\
                  let g = () => f(n - 1)\n\
                  g()\n\
                }\n\
              }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn decreases_rejects_a_shadowed_measure_from_a_let_binding() {
  // The `n` in `f(n - 1)` is the `let` binding (`n + 10`), not the
  // parameter, so it does not decrease the parameter.
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn f(n: Int) -> Int {\n\
               let n = n + 10\n\
               if n <= 0 { 0 } else { f(n - 1) }\n\
             }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("decreases")),
    "expected a termination diagnostic for the shadowed `n`, got:\n{}",
    rendered(bad)
  );

  // Conservative by design: even `let n = n - 1` rejects, because
  // the proof only accepts the parameter itself at the call site.
  let shadowed_decrease = "#[total]\n#[decreases(n)]\n\
                           export fn f(n: Int) -> Int {\n\
                             let n = n - 1\n\
                             if n <= 0 { 0 } else { f(n - 1) }\n\
                           }\n";
  assert!(
    diagnostics(shadowed_decrease)
      .iter()
      .any(|d| d.code() == "togi/termination"),
    "expected a termination diagnostic for `let n = n - 1`, got:\n{}",
    rendered(shadowed_decrease)
  );

  // A shadowing binding confined to an inner block does not poison
  // a later decrease of the parameter outside that block.
  let scoped = "#[total]\n#[decreases(n)]\n\
                export fn f(n: Int) -> Int {\n\
                  if n <= 0 { 0 } else {\n\
                    let k = (() => { let n = n + 10\n n })()\n\
                    f(n - 1)\n\
                  }\n\
                }\n";
  assert!(diagnostics(scoped).is_empty(), "{}", rendered(scoped));
}

#[test]
fn decreases_rejects_a_measure_shadowed_by_a_closure_parameter() {
  // The `n` in `f(n - 1)` is the closure parameter, invoked with a
  // large literal below — not the enclosing function's parameter.
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn f(n: Int) -> Int {\n\
               if n <= 0 { 0 } else {\n\
                 let g = (n) => f(n - 1)\n\
                 g(1000000)\n\
               }\n\
             }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("decreases")),
    "expected a termination diagnostic for the closure-shadowed `n`, got:\n{}",
    rendered(bad)
  );

  // A closure parameter with a different name does not shadow the
  // measure, so capturing the parameter still decreases it.
  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int {\n\
                if n <= 0 { 0 } else {\n\
                  let g = (k) => f(n - 1)\n\
                  g(0)\n\
                }\n\
              }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn decreases_rejects_a_negative_or_zero_constant_subtrahend() {
  // `n - (0 - 1)` is `n + 1`: a constant-folded non-positive
  // subtrahend does not decrease `n`.
  for bad_call in ["f(n - (0 - 1))", "f(n - (1 - 1))", "f(n - -1)"] {
    let bad = format!(
      "#[decreases(n)]\n\
       export fn f(n: Int) -> Int {{ if n <= 0 {{ 0 }} else {{ {bad_call} }} }}\n"
    );
    assert!(
      diagnostics(&bad)
        .iter()
        .any(|d| d.code() == "togi/termination"),
      "expected a termination diagnostic for `{bad_call}`, got:\n{}",
      rendered(&bad)
    );
  }

  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - (2 - 1)) } }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn decreases_rejects_a_zero_literal_subtrahend() {
  // A bare (or unary-`+`) zero literal does not decrease `n`, however
  // it is written: `0`, `0n`, `+0`.
  for bad_call in ["f(n - 0)", "f(n - 0n)", "f(n - +0)"] {
    let bad = format!(
      "#[total]\n#[decreases(n)]\n\
       export fn f(n: Int) -> Int {{ if n <= 0 {{ 0 }} else {{ {bad_call} }} }}\n"
    );
    assert!(
      diagnostics(&bad)
        .iter()
        .any(|d| d.code() == "togi/termination"),
      "expected a termination diagnostic for `{bad_call}`, got:\n{}",
      rendered(&bad)
    );
  }

  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int { if n <= 0 { 0 } else { f(n - +1) } }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn decreases_rejects_an_if_subtrahend_even_when_it_is_concretely_zero() {
  // An `if` subtrahend is a composite form, never an acceptable
  // decrease — however it evaluates, parenthesized or not.
  for bad_call in [
    "f(n - (if true { 0 } else { 0 }))",
    "f(n - if true { 0 } else { 0 })",
  ] {
    let bad = format!(
      "#[total]\n#[decreases(n)]\n\
       export fn f(n: Int) -> Int {{ if n <= 0 {{ 0 }} else {{ {bad_call} }} }}\n"
    );
    assert!(
      diagnostics(&bad)
        .iter()
        .any(|d| d.code() == "togi/termination"),
      "expected a termination diagnostic for `{bad_call}`, got:\n{}",
      rendered(&bad)
    );
  }

  // The unknown-sign shapes stay accepted (the pre-existing
  // choice): a name and a call still decrease `n`.
  let named = "#[total]\n#[decreases(n)]\n\
               export fn f(n: Int, k: Int) -> Int \
               { if n <= 0 { 0 } else { f(n - k, k) } }\n";
  assert!(diagnostics(named).is_empty(), "{}", rendered(named));

  let called = "fn step(k: Int) -> Int = k\n\
                #[total]\n#[decreases(n)]\n\
                export fn f(n: Int) -> Int \
                { if n <= 0 { 0 } else { f(n - step(1)) } }\n";
  assert!(diagnostics(called).is_empty(), "{}", rendered(called));
}

#[test]
fn decreases_rejects_a_recursive_call_without_a_base_case() {
  // `down(n - 1)` is reached on every invocation: no conditional
  // exit stops the recursion.
  let bad = "#[total]\n#[decreases(n)]\n\
             export fn down(n: Int) -> Int = down(n - 1)\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("base case")),
    "expected a termination diagnostic naming the missing base case, got:\n{}",
    rendered(bad)
  );

  // An early-exit base case guards the call that follows it.
  let early_exit = "#[total]\n#[decreases(n)]\n\
                    export fn f(n: Int) -> Int {\n\
                      if n <= 0 { return 0 }\n\
                      f(n - 1)\n\
                    }\n";
  assert!(
    diagnostics(early_exit).is_empty(),
    "{}",
    rendered(early_exit)
  );
}

#[test]
fn total_rejects_while_true_without_a_break() {
  let bad = "#[total]\nexport fn spin(n: Int) -> Int {\n\
               let mut i = 0\n\
               while true { i = i + 1 }\n\
               i\n\
             }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("while true")),
    "expected a termination diagnostic for `while true`, got:\n{}",
    rendered(bad)
  );

  let good = "#[total]\nexport fn f(n: Int) -> Int {\n\
                let mut i = 0\n\
                while true {\n\
                  if i >= n { break }\n\
                  i = i + 1\n\
                }\n\
                i\n\
              }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn total_rejects_mutual_recursion_without_decreases() {
  let bad = "#[total]\nexport fn ping(n: Int) -> Int = pong(n)\n\
             #[total]\nexport fn pong(n: Int) -> Int = ping(n)\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("total")),
    "expected a termination diagnostic for the mutual cycle, got:\n{}",
    rendered(bad)
  );

  // A mutual pair that decreases its measure behind a base case
  // still passes.
  let good = "#[total]\n#[decreases(n)]\n\
              export fn ping(n: Int) -> Int { if n <= 0 { 0 } else { pong(n - 1) } }\n\
              #[total]\n#[decreases(n)]\n\
              export fn pong(n: Int) -> Int { if n <= 0 { 0 } else { ping(n - 1) } }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn total_rejects_alias_hidden_recursion() {
  let bad = "#[total]\nexport fn viaAlias(n: Int) -> Int {\n\
               let g = viaAlias\n\
               g(n)\n\
             }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("total")),
    "expected a termination diagnostic for the aliased call, got:\n{}",
    rendered(bad)
  );

  // The same alias, decreasing behind a base case, passes.
  let good = "#[total]\n#[decreases(n)]\n\
              export fn f(n: Int) -> Int {\n\
                let g = f\n\
                if n <= 0 { 0 } else { g(n - 1) }\n\
              }\n";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn decreases_rejects_a_number_measure() {
  // A `Number` measure never reaches a base case by subtracting 1.
  let bad = "#[total]\n#[decreases(x)]\n\
             export fn frac(x: Number) -> Number = if x == 0 { 0 } else { frac(x - 1) }\n";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/termination" && d.message().contains("Number")),
    "expected a termination diagnostic for the `Number` measure, got:\n{}",
    rendered(bad)
  );
}

#[test]
fn loop_invariants_are_type_checked_like_contracts() {
  let bad = r"export fn f(n: Int) -> Int {
  let mut i = 0
  let mut s = 0
  #[invariant(1)]
  while i < n {
    i = i + 1
    s = s + i
  }
  s
}
";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/type-mismatch"),
    "expected a type mismatch for `#[invariant(1)]`, got:\n{}",
    rendered(bad)
  );

  let good = r"export fn f(n: Int) -> Int {
  let mut i = 0
  let mut s = 0
  #[invariant(i <= n)]
  while i < n {
    i = i + 1
    s = s + i
  }
  s
}
";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn loop_invariants_use_the_scope_at_the_loop_statement() {
  // At the loop, `p` is the `Int` parameter: `#[invariant(p)]` is not
  // a `Bool`, even though a later `let p = true` shadows it.
  let bad = r"export fn f(p: Int) -> Int {
  let mut i = 0
  #[invariant(p)]
  while i < 1 {
    i = i + 1
  }
  let p = true
  i
}
";
  assert!(
    diagnostics(bad)
      .iter()
      .any(|d| d.code() == "togi/type-mismatch"),
    "expected a type mismatch for the loop-scope `p`, got:\n{}",
    rendered(bad)
  );

  // Conversely, at the loop `p` is the `Bool` parameter, so the
  // invariant holds even though a later `let p = 1` shadows it with
  // an `Int`.
  let good = r"export fn f(p: Bool) -> Int {
  let mut i = 0
  #[invariant(p)]
  while i < 1 {
    i = i + 1
  }
  let p = 1
  i
}
";
  assert!(diagnostics(good).is_empty(), "{}", rendered(good));
}

#[test]
fn loop_invariant_scope_unresolved_when_the_loop_is_too_deep_to_locate() {
  // The loop sits under a 300-term `+` chain, past the scope walk's
  // depth guard, so its scope cannot be reconstructed. The
  // invariant must be reported unresolved — never type-checked
  // against the end-of-body scope, where the later `let p = true`
  // would silently rescue `#[invariant(p)]` for the `Int`
  // parameter `p`.
  let mut source = String::from(
    "export fn f(p: Int) -> Int {\n  let mut i = 0\n  (if true {\n    #[invariant(p)]\n    while i < 1 {\n      i = i + 1\n    }\n    0\n  } else {\n    0\n  })",
  );
  source.push_str(&" + 1".repeat(300));
  source.push_str("\nlet p = true\ni\n}\n");
  let found = diagnostics(&source);
  assert!(
    found.iter().any(|d| d.code() == "togi/invalid-contract"
      && d.message().contains("invariant")
      && d.message().contains("scope unresolved")),
    "expected an unresolved-scope diagnostic for the invariant, got:\n{}",
    rendered(&source)
  );
}

#[test]
fn empty_and_multi_argument_contracts_are_diagnosed_not_panicked() {
  let empty = "#[requires()]\nfn f(x: Int) -> Int = x\n";
  assert!(
    diagnostics(empty)
      .iter()
      .any(|d| d.code() == "togi/invalid-contract"),
    "expected an invalid-contract diagnostic, got:\n{}",
    rendered(empty)
  );
  let multi = "#[requires(x > 0, x < 10)]\nfn f(x: Int) -> Int = x\n";
  assert!(
    diagnostics(multi)
      .iter()
      .any(|d| d.code() == "togi/invalid-contract"),
    "expected an invalid-contract diagnostic, got:\n{}",
    rendered(multi)
  );
}
