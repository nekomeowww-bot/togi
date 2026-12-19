module
prelude
public import Expected
import Init.Omega
import Anneal.InitLemmas
import Anneal.MirSymExec

namespace Proof

open Trusted.MirAst Trusted.MirSemantics Anneal.MirWp Anneal.MirSymExec Anneal.MirTotal Anneal.PureLift.BvLin Anneal.InitLemmas

private def symI64 (id : Nat) : SymScalar := .var id .i64 true
private def symU64 (id : Nat) : SymScalar := .var id .i64 false
private def symU32 (id : Nat) : SymScalar := .var id .i32 false

private def symOut0 : SymBool :=
  .bin .bitAnd
    (.cmp .ge (symI64 0) (.lit ⟨.i64, true, BitVec.ofNat 128 18437736874454810625⟩))
    (.cmp .le (symI64 0) (.lit ⟨.i64, true, BitVec.ofNat 128 9007199254740991⟩))

private def symOut1 : SymBool :=
  .cmp .le (symU64 0) (.lit ⟨.i64, false, BitVec.ofNat 128 9007199254740991⟩)

private def symOut2 : SymBool :=
  .bin .bitAnd
    (.bin .bitAnd
      (.bin .bitAnd
        (.cmp .lt (symU32 0) (symU32 1))
        (.cmp .lt (symU32 2) (symU32 3)))
      (.cmp .lt (symU32 0) (symU32 3)))
    (.cmp .lt (symU32 2) (symU32 1))

private theorem symRun0 :
    symRunSteps Captured.body_0 16 (symEntry Captured.body_0 [.scalar (symI64 0)]) =
      .ret (.bool symOut0) := rfl

private theorem symRun1 :
    symRunSteps Captured.body_1 16 (symEntry Captured.body_1 [.scalar (symU64 0)]) =
      .ret (.bool symOut1) := rfl

private theorem symRun2 :
    symRunSteps Captured.body_2 64
      (symEntry Captured.body_2
        [.scalar (symU32 0), .scalar (symU32 1), .scalar (symU32 2), .scalar (symU32 3)]) =
      .ret (.bool symOut2) := rfl

private theorem bv_eq_of_toNat {w : Nat} {a b : BitVec w} (h : a.toNat = b.toNat) : a = b := by
  cases a with
  | ofFin fa =>
    cases b with
    | ofFin fb =>
      cases fa; cases fb
      simp only [BitVec.toNat] at h
      subst h
      rfl

private theorem lt_pow128_of_lt_pow64 {n : Nat} (h : n < Nat.pow 2 64) : n < Nat.pow 2 128 := by
  change n < 2 ^ 64 at h
  change n < 2 ^ 128
  omega

private theorem lt_pow128_of_lt_pow32 {n : Nat} (h : n < Nat.pow 2 32) : n < Nat.pow 2 128 := by
  change n < 2 ^ 32 at h
  change n < 2 ^ 128
  omega

private theorem decode_u64 (m : BitVec 64) :
    decodeScalarComp ⟨.i64, false, BitVec.ofNat 128 m.toNat⟩ = (m.toNat : Int) := by
  have hm : m.toNat < Nat.pow 2 128 := lt_pow128_of_lt_pow64 m.isLt
  dsimp only [decodeScalarComp]
  rw [truncateBitsComp_bitVec_of_lt m (by decide)]
  simp only [bv_toNat_ofNat_of_lt hm]
  rfl

private theorem decode_u32 (x : BitVec 32) :
    decodeScalarComp ⟨.i32, false, BitVec.ofNat 128 x.toNat⟩ = (x.toNat : Int) := by
  have hx : x.toNat < Nat.pow 2 128 := lt_pow128_of_lt_pow32 x.isLt
  dsimp only [decodeScalarComp]
  rw [truncateBitsComp_bitVec_of_lt x (by decide)]
  simp only [bv_toNat_ofNat_of_lt hx]
  rfl

private theorem bvToInt_bvOfInt_small {M : Nat} (hM : 2 * (2 ^ 63) < M)
    (z : Int) (hLo : -(2 ^ 63 : Int) ≤ z) (hHi : z < (2 ^ 63 : Int))
    (hPow : Nat.pow 2 128 = M) :
    Trusted.MirSemantics.bvToInt (Trusted.MirSemantics.bvOfInt 128 z) = z := by
  unfold Trusted.MirSemantics.bvToInt Trusted.MirSemantics.bvOfInt intEmod
  rw [hPow]
  have hAbs : (Int.ofNat M).natAbs = M := rfl
  cases hZ : z with
  | ofNat n =>
    rw [hZ] at hHi
    have hn : n < 2 ^ 63 := by
      have : (n : Int) < (2 ^ 63 : Int) := hHi
      omega
    have hModN : n.mod (Int.ofNat M).natAbs = n := by
      rw [hAbs]; exact Nat.mod_eq_of_lt (by omega)
    have hn128 : n < Nat.pow 2 128 := by rw [hPow]; omega
    simp only [hModN]
    change (if 2 * (BitVec.ofNat 128 n).toNat < M
      then Int.ofNat (BitVec.ofNat 128 n).toNat
      else Int.ofNat (BitVec.ofNat 128 n).toNat - Int.ofNat M) = Int.ofNat n
    rw [bv_toNat_ofNat_of_lt hn128]
    have hLt : 2 * n < M := by omega
    simp only [hLt, ↓reduceIte]
  | negSucc n =>
    rw [hZ] at hLo
    have hn : n < 2 ^ 63 := by
      have : -(2 ^ 63 : Int) ≤ Int.negSucc n := hLo
      omega
    have hModN : n.mod (Int.ofNat M).natAbs = n := by
      rw [hAbs]; exact Nat.mod_eq_of_lt (by omega)
    have hSub : (Int.subNatNat (Int.ofNat M).natAbs (n.mod (Int.ofNat M).natAbs).succ).toNat =
        M - (n + 1) := by
      rw [hModN, hAbs]
      unfold Int.subNatNat
      have hZero : (n + 1) - M = 0 := by omega
      rw [hZero]; rfl
    have hLt128 : M - (n + 1) < Nat.pow 2 128 := by rw [hPow]; omega
    rw [hSub, bv_toNat_ofNat_of_lt hLt128]
    have hGe : ¬ (2 * (M - (n + 1)) < M) := by omega
    simp only [hGe, ↓reduceIte]
    change ((M - (n + 1) : Nat) : Int) - ((M : Nat) : Int) = Int.negSucc n
    omega

private theorem decode_i64 (v : BitVec 64) :
    decodeScalarComp ⟨.i64, true, BitVec.ofNat 128 v.toNat⟩ = v.toInt := by
  have hv64 : v.toNat < Nat.pow 2 64 := v.isLt
  have hv128 : v.toNat < Nat.pow 2 128 := lt_pow128_of_lt_pow64 hv64
  dsimp only [decodeScalarComp]
  rw [truncateBitsComp_bitVec_of_lt v (by decide)]
  dsimp only [signExtendBitsComp, bvSignExtendComp, bvExtractLsbComp, bvExtractLsb'Comp, bitWidthComp]
  have hExt : BitVec.ofNat 64 (Nat.shiftRight (BitVec.ofNat 128 v.toNat).toNat 0) = v := by
    apply bv_eq_of_toNat
    rw [bv_toNat_ofNat_of_lt hv128]
    have hShr : Nat.shiftRight v.toNat 0 = v.toNat := by simp [Nat.shiftRight]
    rw [hShr, bv_toNat_ofNat_of_lt hv64]
  change bvToIntComp (bvOfIntComp 128 (bvToIntComp (BitVec.ofNat 64 (Nat.shiftRight (BitVec.ofNat 128 v.toNat).toNat 0)))) = v.toInt
  rw [hExt, bvToIntComp_eq, bvOfIntComp_eq, bvToIntComp_eq]
  have hBvToInt : bvToInt v = v.toInt := by
    unfold bvToInt BitVec.toInt
    have hP64 : Nat.pow 2 64 = 2 ^ 64 := rfl
    rw [hP64]
    rfl
  rw [hBvToInt]
  have hRange : -(2 ^ 63 : Int) ≤ v.toInt ∧ v.toInt < (2 ^ 63 : Int) := by
    unfold BitVec.toInt
    split <;> omega
  exact bvToInt_bvOfInt_small (M := 2 ^ 128) (by omega) v.toInt hRange.1 hRange.2 rfl

private theorem env0_args (v : BitVec 64) :
    ([.scalar (symI64 0)] : List SymVal).map
      (SymVal.eval (fun _ => .scalar ⟨.i64, true, BitVec.ofNat 128 v.toNat⟩)) =
      [.scalar ⟨.i64, true, BitVec.ofNat 128 v.toNat⟩] := by
  have hTrunc :
      truncateBitsComp .i64 (BitVec.ofNat 128 v.toNat) = BitVec.ofNat 128 v.toNat :=
    truncateBitsComp_bitVec_of_lt v (by decide)
  dsimp only [List.map, SymVal.eval, SymScalar.eval, symI64]
  rw [hTrunc]

private theorem env1_args (m : BitVec 64) :
    ([.scalar (symU64 0)] : List SymVal).map
      (SymVal.eval (fun _ => .scalar ⟨.i64, false, BitVec.ofNat 128 m.toNat⟩)) =
      [.scalar ⟨.i64, false, BitVec.ofNat 128 m.toNat⟩] := by
  have hTrunc :
      truncateBitsComp .i64 (BitVec.ofNat 128 m.toNat) = BitVec.ofNat 128 m.toNat :=
    truncateBitsComp_bitVec_of_lt m (by decide)
  dsimp only [List.map, SymVal.eval, SymScalar.eval, symU64]
  rw [hTrunc]

private def env2 (a0 a1 b0 b1 : BitVec 32) : SymEnv
  | 0 => .scalar ⟨.i32, false, BitVec.ofNat 128 a0.toNat⟩
  | 1 => .scalar ⟨.i32, false, BitVec.ofNat 128 a1.toNat⟩
  | 2 => .scalar ⟨.i32, false, BitVec.ofNat 128 b0.toNat⟩
  | _ => .scalar ⟨.i32, false, BitVec.ofNat 128 b1.toNat⟩

private theorem env2_args (a0 a1 b0 b1 : BitVec 32) :
    ([.scalar (symU32 0), .scalar (symU32 1), .scalar (symU32 2), .scalar (symU32 3)] : List SymVal).map
      (SymVal.eval (env2 a0 a1 b0 b1)) =
      [ .scalar ⟨.i32, false, BitVec.ofNat 128 a0.toNat⟩
      , .scalar ⟨.i32, false, BitVec.ofNat 128 a1.toNat⟩
      , .scalar ⟨.i32, false, BitVec.ofNat 128 b0.toNat⟩
      , .scalar ⟨.i32, false, BitVec.ofNat 128 b1.toNat⟩
      ] := by
  have h0 : truncateBitsComp .i32 (BitVec.ofNat 128 a0.toNat) = BitVec.ofNat 128 a0.toNat :=
    truncateBitsComp_bitVec_of_lt a0 (by decide)
  have h1 : truncateBitsComp .i32 (BitVec.ofNat 128 a1.toNat) = BitVec.ofNat 128 a1.toNat :=
    truncateBitsComp_bitVec_of_lt a1 (by decide)
  have h2 : truncateBitsComp .i32 (BitVec.ofNat 128 b0.toNat) = BitVec.ofNat 128 b0.toNat :=
    truncateBitsComp_bitVec_of_lt b0 (by decide)
  have h3 : truncateBitsComp .i32 (BitVec.ofNat 128 b1.toNat) = BitVec.ofNat 128 b1.toNat :=
    truncateBitsComp_bitVec_of_lt b1 (by decide)
  dsimp only [List.map, SymVal.eval, SymScalar.eval, symU32]
  change
    [ Val.scalar { width := IntWidth.i32, signed := false, bits := truncateBitsComp IntWidth.i32 (BitVec.ofNat 128 a0.toNat) }
    , Val.scalar { width := IntWidth.i32, signed := false, bits := truncateBitsComp IntWidth.i32 (BitVec.ofNat 128 a1.toNat) }
    , Val.scalar { width := IntWidth.i32, signed := false, bits := truncateBitsComp IntWidth.i32 (BitVec.ofNat 128 b0.toNat) }
    , Val.scalar { width := IntWidth.i32, signed := false, bits := truncateBitsComp IntWidth.i32 (BitVec.ofNat 128 b1.toNat) }
    ] = _
  rw [h0, h1, h2, h3]

private theorem isSafeInt_correct : Spec.isSafeIntSpec Captured.program := by
  intro v
  let env : SymEnv := fun _ => .scalar ⟨.i64, true, BitVec.ofNat 128 v.toNat⟩
  have hArgs := env0_args v
  have hBits : (BitVec.ofNat 128 v.toNat).toNat < intWidthModulus .i64 := by
    rw [bv_toNat_ofNat_of_lt (lt_pow128_of_lt_pow64 v.isLt)]
    exact v.isLt
  have hValid : ValidEntryArgs Captured.body_0
      (([.scalar (symI64 0)] : List SymVal).map (SymVal.eval env)) := by
    rw [hArgs]
    exact checkArgsMatch_cons_iff.mpr ⟨_, [], rfl, checkVal_scalar_of_toNat_lt hBits, rfl⟩
  have hRun := symRunSteps_entry_behavior (p := Captured.program) (defId := 0)
    rfl rfl env hValid symRun0
  rw [hArgs] at hRun
  have hTrunc :
      truncateBitsComp .i64 (BitVec.ofNat 128 v.toNat) = BitVec.ofNat 128 v.toNat :=
    truncateBitsComp_bitVec_of_lt v (by decide)
  have hEval : symOut0.eval env =
      decide (-(Spec.maxSafeInt : Int) ≤ v.toInt ∧ v.toInt ≤ (Spec.maxSafeInt : Int)) := by
    have hMin :
        decodeScalarComp ⟨.i64, true, truncateBitsComp .i64 (BitVec.ofNat 128 18437736874454810625)⟩ =
          -(Spec.maxSafeInt : Int) := by decide
    have hMax :
        decodeScalarComp ⟨.i64, true, truncateBitsComp .i64 (BitVec.ofNat 128 9007199254740991)⟩ =
          (Spec.maxSafeInt : Int) := by decide
    dsimp only [symOut0, SymBool.eval, SymScalar.eval, symI64, env, evalBinOpComp,
      binOpIsShiftComp, intWidthBeqComp, boolBeqComp, Bool.and_true, Bool.not_true]
    rw [hTrunc, decode_i64, hMin, hMax]
    simp only [Bool.false_eq_true, ↓reduceIte, intBleComp_eq_dec]
    cases h1 : decide (-(Spec.maxSafeInt : Int) ≤ v.toInt) <;>
      cases h2 : decide (v.toInt ≤ (Spec.maxSafeInt : Int)) <;>
      simp_all
  have hOut : (SymVal.bool symOut0).eval env =
      .bool (decide (-(Spec.maxSafeInt : Int) ≤ v.toInt ∧ v.toInt ≤ (Spec.maxSafeInt : Int))) :=
    congrArg Val.bool hEval
  rw [hOut] at hRun
  exact ⟨hRun.2.2.2.2, hRun.2.2.2.1, hRun.2.2.1⟩

private theorem isSafeMagnitude_correct : Spec.isSafeMagnitudeSpec Captured.program := by
  intro m
  let env : SymEnv := fun _ => .scalar ⟨.i64, false, BitVec.ofNat 128 m.toNat⟩
  have hArgs := env1_args m
  have hBits : (BitVec.ofNat 128 m.toNat).toNat < intWidthModulus .i64 := by
    rw [bv_toNat_ofNat_of_lt (lt_pow128_of_lt_pow64 m.isLt)]
    exact m.isLt
  have hValid : ValidEntryArgs Captured.body_1
      (([.scalar (symU64 0)] : List SymVal).map (SymVal.eval env)) := by
    rw [hArgs]
    exact checkArgsMatch_cons_iff.mpr ⟨_, [], rfl, checkVal_scalar_of_toNat_lt hBits, rfl⟩
  have hRun := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
    rfl rfl env hValid symRun1
  rw [hArgs] at hRun
  have hTrunc :
      truncateBitsComp .i64 (BitVec.ofNat 128 m.toNat) = BitVec.ofNat 128 m.toNat :=
    truncateBitsComp_bitVec_of_lt m (by decide)
  have hEval : symOut1.eval env = decide (m.toNat ≤ Spec.maxSafeInt) := by
    have hMax :
        decodeScalarComp ⟨.i64, false, truncateBitsComp .i64 (BitVec.ofNat 128 9007199254740991)⟩ =
          (Spec.maxSafeInt : Int) := by decide
    dsimp only [symOut1, SymBool.eval, SymScalar.eval, symU64, env, evalBinOpComp,
      binOpIsShiftComp, intWidthBeqComp, boolBeqComp, Bool.and_true, Bool.not_true]
    rw [hTrunc, decode_u64, hMax]
    simp only [Bool.false_eq_true, ↓reduceIte, intBleComp_eq_dec]
    cases h : decide (m.toNat ≤ Spec.maxSafeInt) <;> simp_all
  have hOut : (SymVal.bool symOut1).eval env = .bool (decide (m.toNat ≤ Spec.maxSafeInt)) :=
    congrArg Val.bool hEval
  rw [hOut] at hRun
  exact ⟨hRun.2.2.2.2, hRun.2.2.2.1, hRun.2.2.1⟩

private theorem eval_u32_lt (env : SymEnv) (i j : Nat) (x y : BitVec 32)
    (hx : env i = .scalar ⟨.i32, false, BitVec.ofNat 128 x.toNat⟩)
    (hy : env j = .scalar ⟨.i32, false, BitVec.ofNat 128 y.toNat⟩) :
    SymBool.eval env (.cmp .lt (symU32 i) (symU32 j)) = decide (x.toNat < y.toNat) := by
  have hxt : truncateBitsComp .i32 (BitVec.ofNat 128 x.toNat) = BitVec.ofNat 128 x.toNat :=
    truncateBitsComp_bitVec_of_lt x (by decide)
  have hyt : truncateBitsComp .i32 (BitVec.ofNat 128 y.toNat) = BitVec.ofNat 128 y.toNat :=
    truncateBitsComp_bitVec_of_lt y (by decide)
  dsimp only [SymBool.eval, SymScalar.eval, symU32]
  rw [hx, hy]
  dsimp only [evalBinOpComp, binOpIsShiftComp, intWidthBeqComp, boolBeqComp, Bool.and_true, Bool.not_true]
  rw [hxt, hyt, decode_u32, decode_u32]
  simp only [Bool.false_eq_true, ↓reduceIte, intBltComp_eq_dec]
  cases h : decide (x.toNat < y.toNat) <;> simp_all

private theorem eval_bool_and (env : SymEnv) (l r : SymBool) :
    SymBool.eval env (.bin .bitAnd l r) = (l.eval env && r.eval env) := by
  dsimp only [SymBool.eval, evalBinOpComp]

private theorem rangesOverlap_correct : Spec.rangesOverlapSpec Captured.program := by
  intro a0 a1 b0 b1
  let env := env2 a0 a1 b0 b1
  have hArgs := env2_args a0 a1 b0 b1
  have hB0 : (BitVec.ofNat 128 a0.toNat).toNat < intWidthModulus .i32 := by
    rw [bv_toNat_ofNat_of_lt (lt_pow128_of_lt_pow32 a0.isLt)]; exact a0.isLt
  have hB1 : (BitVec.ofNat 128 a1.toNat).toNat < intWidthModulus .i32 := by
    rw [bv_toNat_ofNat_of_lt (lt_pow128_of_lt_pow32 a1.isLt)]; exact a1.isLt
  have hB2 : (BitVec.ofNat 128 b0.toNat).toNat < intWidthModulus .i32 := by
    rw [bv_toNat_ofNat_of_lt (lt_pow128_of_lt_pow32 b0.isLt)]; exact b0.isLt
  have hB3 : (BitVec.ofNat 128 b1.toNat).toNat < intWidthModulus .i32 := by
    rw [bv_toNat_ofNat_of_lt (lt_pow128_of_lt_pow32 b1.isLt)]; exact b1.isLt
  have hValid : ValidEntryArgs Captured.body_2
      (([.scalar (symU32 0), .scalar (symU32 1), .scalar (symU32 2), .scalar (symU32 3)] : List SymVal).map
        (SymVal.eval env)) := by
    rw [hArgs]
    refine checkArgsMatch_cons_iff.mpr ⟨_, _, rfl, checkVal_scalar_of_toNat_lt hB0, ?_⟩
    refine checkArgsMatch_cons_iff.mpr ⟨_, _, rfl, checkVal_scalar_of_toNat_lt hB1, ?_⟩
    refine checkArgsMatch_cons_iff.mpr ⟨_, _, rfl, checkVal_scalar_of_toNat_lt hB2, ?_⟩
    exact checkArgsMatch_cons_iff.mpr ⟨_, [], rfl, checkVal_scalar_of_toNat_lt hB3, rfl⟩
  have hRun := symRunSteps_entry_behavior (p := Captured.program) (defId := 2)
    rfl rfl env hValid symRun2
  rw [hArgs] at hRun
  refine ⟨symOut2.eval env, ?_, hRun.2.2.2.2, hRun.2.2.2.1, hRun.2.2.1⟩
  have hEq : symOut2.eval env = true ↔
      (a0.toNat < a1.toNat ∧ b0.toNat < b1.toNat ∧ a0.toNat < b1.toNat ∧ b0.toNat < a1.toNat) := by
    dsimp only [symOut2]
    rw [eval_bool_and, eval_bool_and, eval_bool_and]
    rw [eval_u32_lt env 0 1 a0 a1 rfl rfl]
    rw [eval_u32_lt env 2 3 b0 b1 rfl rfl]
    rw [eval_u32_lt env 0 3 a0 b1 rfl rfl]
    rw [eval_u32_lt env 2 1 b0 a1 rfl rfl]
    simp only [Bool.and_eq_true, decide_eq_true_eq]
    omega
  rw [hEq]
  constructor
  · intro ⟨ha, hb, hab, hba⟩
    refine ⟨if a0.toNat ≤ b0.toNat then b0.toNat else a0.toNat, ?_⟩
    split <;> omega
  · intro ⟨p, hp1, hp2, hp3, hp4⟩
    omega

private theorem scalar_extract {v : Val} {w : IntWidth} {s : Bool}
    (h : checkVal v (.int w s) = true) :
    ∃ bits : BitVec 128, v = .scalar ⟨w, s, bits⟩ ∧ truncateBitsComp w bits = bits := by
  cases v with
  | scalar sv =>
    cases sv with
    | mk w' s' bits =>
      cases hWf : ScalarVal.wf ⟨w', s', bits⟩ with
      | false => simp [checkVal, Val.ty?, hWf] at h
      | true =>
        have hTy : w' = w ∧ s' = s := by
          cases w <;> cases w' <;> cases s <;> cases s' <;>
            simp [checkVal, Val.ty?, hWf, MirTy.beq, IntWidth.beq] at h ⊢
        have ⟨hW, hS⟩ := hTy
        subst hW; subst hS
        have hComp : scalarWfComp ⟨w', s', bits⟩ = true := by
          rw [scalarWfComp_eq]; exact hWf
        unfold scalarWfComp at hComp
        rw [bv128BeqComp_eq_beq] at hComp
        exact ⟨bits, rfl, eq_of_beq hComp⟩
  | enumVal ety var =>
    cases hTy : Val.ty? (.enumVal ety var) with
    | none => simp [checkVal, hTy] at h
    | some ty =>
      have hEq : ty.beq (.int w s) = true := by simpa [checkVal, hTy] using h
      simp only [Val.ty?] at hTy
      split at hTy
      · cases hTy; simp [MirTy.beq] at hEq
      · cases hTy
  | tuple fields =>
    cases hTy : Val.ty? (.tuple fields) with
    | none => simp [checkVal, hTy] at h
    | some ty =>
      have hEq : ty.beq (.int w s) = true := by simpa [checkVal, hTy] using h
      cases fields with
      | nil => simp [Val.ty?] at hTy
      | cons a r1 =>
        cases r1 with
        | nil => simp [Val.ty?] at hTy
        | cons b r2 =>
          cases r2 with
          | cons _ _ => simp [Val.ty?] at hTy
          | nil =>
            cases a <;> cases b <;> simp [Val.ty?] at hTy
            split at hTy
            · cases hTy; simp [MirTy.beq] at hEq
            · cases hTy
  | _ => simp [checkVal, Val.ty?, MirTy.beq] at h

private theorem body0_verified :
    BodyVerified Captured.program 0 Captured.body_0
      (Spec.specs.safety Captured.body_0.identity) := by
  refine ⟨rfl, rfl, ?_⟩
  intro args hValid _
  have ⟨v0, rest, hEq, hV0, hRest⟩ := checkArgsMatch_cons_iff.mp hValid
  cases rest with
  | cons _ _ => cases hRest
  | nil =>
    subst hEq
    have ⟨bits, hV0Eq, hTrunc⟩ := scalar_extract hV0
    subst hV0Eq
    let env : SymEnv := fun _ => .scalar ⟨.i64, true, bits⟩
    have hArgs : ([.scalar (symI64 0)] : List SymVal).map (SymVal.eval env) =
        [.scalar ⟨.i64, true, bits⟩] := by
      dsimp only [List.map, SymVal.eval, SymScalar.eval, symI64, env]
      rw [hTrunc]
    have hValid' : ValidEntryArgs Captured.body_0
        (([.scalar (symI64 0)] : List SymVal).map (SymVal.eval env)) := by
      rw [hArgs]; exact hValid
    have hRun := symRunSteps_entry_behavior (p := Captured.program) (defId := 0)
      rfl rfl env hValid' symRun0
    rw [hArgs] at hRun
    exact hRun.2.2.2.2.1

private theorem body1_verified :
    BodyVerified Captured.program 1 Captured.body_1
      (Spec.specs.safety Captured.body_1.identity) := by
  refine ⟨rfl, rfl, ?_⟩
  intro args hValid _
  have ⟨v0, rest, hEq, hV0, hRest⟩ := checkArgsMatch_cons_iff.mp hValid
  cases rest with
  | cons _ _ => cases hRest
  | nil =>
    subst hEq
    have ⟨bits, hV0Eq, hTrunc⟩ := scalar_extract hV0
    subst hV0Eq
    let env : SymEnv := fun _ => .scalar ⟨.i64, false, bits⟩
    have hArgs : ([.scalar (symU64 0)] : List SymVal).map (SymVal.eval env) =
        [.scalar ⟨.i64, false, bits⟩] := by
      dsimp only [List.map, SymVal.eval, SymScalar.eval, symU64, env]
      rw [hTrunc]
    have hValid' : ValidEntryArgs Captured.body_1
        (([.scalar (symU64 0)] : List SymVal).map (SymVal.eval env)) := by
      rw [hArgs]; exact hValid
    have hRun := symRunSteps_entry_behavior (p := Captured.program) (defId := 1)
      rfl rfl env hValid' symRun1
    rw [hArgs] at hRun
    exact hRun.2.2.2.2.1

private theorem body2_verified :
    BodyVerified Captured.program 2 Captured.body_2
      (Spec.specs.safety Captured.body_2.identity) := by
  refine ⟨rfl, rfl, ?_⟩
  intro args hValid _
  have ⟨v0, r1, hEq0, hV0, hR1⟩ := checkArgsMatch_cons_iff.mp hValid
  have ⟨v1, r2, hEq1, hV1, hR2⟩ := checkArgsMatch_cons_iff.mp hR1
  have ⟨v2, r3, hEq2, hV2, hR3⟩ := checkArgsMatch_cons_iff.mp hR2
  have ⟨v3, r4, hEq3, hV3, hR4⟩ := checkArgsMatch_cons_iff.mp hR3
  cases r4 with
  | cons _ _ => cases hR4
  | nil =>
    subst hEq0; subst hEq1; subst hEq2; subst hEq3
    have ⟨b0, hV0Eq, hT0⟩ := scalar_extract hV0
    have ⟨b1, hV1Eq, hT1⟩ := scalar_extract hV1
    have ⟨b2, hV2Eq, hT2⟩ := scalar_extract hV2
    have ⟨b3, hV3Eq, hT3⟩ := scalar_extract hV3
    subst hV0Eq; subst hV1Eq; subst hV2Eq; subst hV3Eq
    let env : SymEnv
      | 0 => .scalar ⟨.i32, false, b0⟩
      | 1 => .scalar ⟨.i32, false, b1⟩
      | 2 => .scalar ⟨.i32, false, b2⟩
      | _ => .scalar ⟨.i32, false, b3⟩
    have hArgs :
        ([.scalar (symU32 0), .scalar (symU32 1), .scalar (symU32 2), .scalar (symU32 3)] : List SymVal).map
          (SymVal.eval env) =
        [.scalar ⟨.i32, false, b0⟩, .scalar ⟨.i32, false, b1⟩,
         .scalar ⟨.i32, false, b2⟩, .scalar ⟨.i32, false, b3⟩] := by
      dsimp only [List.map, SymVal.eval, SymScalar.eval, symU32]
      change
        [ Val.scalar ⟨.i32, false, truncateBitsComp .i32 b0⟩
        , Val.scalar ⟨.i32, false, truncateBitsComp .i32 b1⟩
        , Val.scalar ⟨.i32, false, truncateBitsComp .i32 b2⟩
        , Val.scalar ⟨.i32, false, truncateBitsComp .i32 b3⟩
        ] = _
      rw [hT0, hT1, hT2, hT3]
    have hValid' : ValidEntryArgs Captured.body_2
        (([.scalar (symU32 0), .scalar (symU32 1), .scalar (symU32 2), .scalar (symU32 3)] : List SymVal).map
          (SymVal.eval env)) := by
      rw [hArgs]; exact hValid
    have hRun := symRunSteps_entry_behavior (p := Captured.program) (defId := 2)
      rfl rfl env hValid' symRun2
    rw [hArgs] at hRun
    exact hRun.2.2.2.2.1

public theorem verify : Expected.claim := by
  refine ⟨rfl, rfl, rfl, rfl, rfl, rfl, ?_, ⟨isSafeInt_correct, isSafeMagnitude_correct, rangesOverlap_correct⟩⟩
  intro id body found
  match id with
  | 0 =>
      have hEq : Captured.body_0 = body := Option.some.inj found
      subst hEq
      exact body0_verified
  | 1 =>
      have hEq : Captured.body_1 = body := Option.some.inj found
      subst hEq
      exact body1_verified
  | 2 =>
      have hEq : Captured.body_2 = body := Option.some.inj found
      subst hEq
      exact body2_verified
  | n + 3 => cases found

end Proof
