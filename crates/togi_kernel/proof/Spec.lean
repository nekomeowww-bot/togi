module
prelude
public import Init.Data.BitVec.Basic
public import Trusted.MirSemantics

@[expose] public section

namespace Spec

open Trusted.MirAst Trusted.MirSemantics

/-- Maximum IEEE-754 safe integer magnitude (`2^53 - 1`). -/
def maxSafeInt : Nat := 9007199254740991

/-- Mathematical specification for `is_safe_int`:
for every 64-bit signed integer `v`, `is_safe_int(v)` terminates cleanly and
returns `true` iff `v`'s signed mathematical value lies in
`[-9007199254740991, 9007199254740991]`. -/
noncomputable def isSafeIntSpec (program : Program) : Prop :=
  ∀ v : BitVec 64,
    let expected : Bool :=
      decide (-(maxSafeInt : Int) ≤ v.toInt ∧ v.toInt ≤ (maxSafeInt : Int))
    let entry := entryProgForBody program 0
    let call : Query :=
      { args := [.scalar ⟨.i64, true, BitVec.ofNat 128 v.toNat⟩] }
    let outcome : TerminalOut := .returned ⟨.bool expected, ⟨[]⟩⟩
    SatisfiesPost entry call (fun out => out = outcome) ∧
      (¬ Diverges entry call) ∧
      Behavior entry call outcome

/-- Mathematical specification for `is_safe_magnitude`:
for every 64-bit unsigned integer `m`, `is_safe_magnitude(m)` terminates
cleanly and returns `true` iff `m ≤ 9007199254740991`. -/
noncomputable def isSafeMagnitudeSpec (program : Program) : Prop :=
  ∀ m : BitVec 64,
    let expected : Bool := decide (m.toNat ≤ maxSafeInt)
    let entry := entryProgForBody program 1
    let call : Query :=
      { args := [.scalar ⟨.i64, false, BitVec.ofNat 128 m.toNat⟩] }
    let outcome : TerminalOut := .returned ⟨.bool expected, ⟨[]⟩⟩
    SatisfiesPost entry call (fun out => out = outcome) ∧
      (¬ Diverges entry call) ∧
      Behavior entry call outcome

/-- Two half-open byte intervals `[a0, a1)` and `[b0, b1)` overlap iff there
exists a witness byte offset `p` belonging to both intervals. -/
def intervalHasCommonOffset (a0 a1 b0 b1 : Nat) : Prop :=
  ∃ p : Nat, a0 ≤ p ∧ p < a1 ∧ b0 ≤ p ∧ p < b1

/-- Mathematical specification for `ranges_overlap`:
for every quadruple of 32-bit offsets `(a0, a1, b0, b1)`, `ranges_overlap`
terminates cleanly and returns a `Bool` that is `true` iff `[a0, a1)` and
`[b0, b1)` share at least one witness offset `p`. -/
noncomputable def rangesOverlapSpec (program : Program) : Prop :=
  ∀ a0 a1 b0 b1 : BitVec 32,
    let entry := entryProgForBody program 2
    let call : Query :=
      { args :=
          [ .scalar ⟨.i32, false, BitVec.ofNat 128 a0.toNat⟩
          , .scalar ⟨.i32, false, BitVec.ofNat 128 a1.toNat⟩
          , .scalar ⟨.i32, false, BitVec.ofNat 128 b0.toNat⟩
          , .scalar ⟨.i32, false, BitVec.ofNat 128 b1.toNat⟩
          ] }
    ∃ b : Bool,
      (b = true ↔ intervalHasCommonOffset a0.toNat a1.toNat b0.toNat b1.toNat) ∧
      let outcome : TerminalOut := .returned ⟨.bool b, ⟨[]⟩⟩
      SatisfiesPost entry call (fun out => out = outcome) ∧
        (¬ Diverges entry call) ∧
        Behavior entry call outcome

/-- Whole-crate specification for `togi_kernel`. -/
noncomputable def specs : Specs where
  safety := fun _ _ => True
  property := fun program =>
    isSafeIntSpec program ∧
    isSafeMagnitudeSpec program ∧
    rangesOverlapSpec program

end Spec

end
