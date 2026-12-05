import FloatLib.Floats.Formats.BinaryInterchange.Model.Fields.Proof
import FloatLib.Floats.Formats.BinaryInterchange.Model.RealSemantics
import FloatLib.Floats.Formats.IEEE754.Native.Model
import Mathlib.Tactic.NormNum

/-!
# M1a Option R1 Smoke Proof (`OpusProofs.Smoke`)

Uses ONLY narrow `FloatLib` BinaryInterchange/IEEE754 imports (44 transitive `FloatLib` modules,
12,270 LOC — NEVER the 1,694-module `import FloatLib` umbrella).

Verifies an actual IEEE 754 binary32 Opus CELT FFT/MDCT twiddle constant:
  `cos(π / 4) = √2 / 2 ≈ f32::from_bits(0x3f3504f3_u32)`
  sign = 0 (`false`), biased exponent = `126`, fraction = `0x3504f3` (`3474675`),
  exact rational value = `11863283 / 16777216 = 0.707106769084930419921875`.

Zero `sorry`, zero `native_decide`; all theorems stay strictly within standard Lean axioms
`[propext, Classical.choice, Quot.sound]` (no `Lean.ofReduceBool` or `Lean.trustCompiler`).
-/

namespace OpusProofs.Smoke

open FloatLib.Floats.Formats.BinaryInterchange

/-- IEEE 754 binary32 model for `cos(π/4)` (`0x3f3504f3`), built from explicit IEEE fields. -/
def twiddleCosPi4 : Model FloatFormat.binary32 :=
  Model.ofFields FloatFormat.binary32 false 126 0x3504f3

/-- Packing `(false, 126, 0x3504f3)` yields the exact Rust `f32::from_bits(0x3f3504f3)` word. -/
theorem twiddleCosPi4_bits :
    twiddleCosPi4.toNatBits = 0x3f3504f3 := by
  decide +kernel

/-- The `0x3f3504f3` twiddle constant is a finite IEEE 754 binary32 value. -/
theorem twiddleCosPi4_isFinite :
    Model.isFinite twiddleCosPi4 = true :=
  Model.isFinite_ofFields_ieee
    FloatFormat.binary32 FloatFormat.isIEEE_binary32 false 126 0x3504f3 (by decide)

/-- Exact real value of `twiddleCosPi4` via `Model.toRat?` and `Model.Algebraic.toReal_of_toRat?_eq_some`. -/
theorem twiddleCosPi4_toReal :
    Model.toReal twiddleCosPi4 = (11863283 : ℝ) / 16777216 := by
  have hrat : Model.toRat? twiddleCosPi4 = some (11863283 / 16777216) := by
    decide +kernel
  rw [Model.Algebraic.toReal_of_toRat?_eq_some hrat]
  norm_num

/-- Squared residual `|twiddleCosPi4² - 1/2| < 2⁻²⁵` (quantization witness for `√2/2`). -/
theorem twiddleCosPi4_sq_error :
    |Model.toReal twiddleCosPi4 ^ 2 - (1 : ℝ) / 2| < (2 : ℝ) ^ (-25 : ℤ) := by
  rw [twiddleCosPi4_toReal]
  norm_num

/-- Universal lossless round-trip between Lean 4's `Float32.Model` and FloatLib's `Model binary32`. -/
theorem native_float32_model_roundtrip (m : Float32.Model) :
    Model.toFloat32Model (Model.ofFloat32Model m) = m :=
  Model.toFloat32Model_ofFloat32Model m

/-- Concrete Lean 4 `Float32` bit-pattern round-trip for `0x3f3504f3` (kernel-checked, no `native_decide`). -/
theorem native_float32_twiddle_bits :
    (Float32.ofBits 0x3f3504f3).toBits = 0x3f3504f3 := by
  decide +kernel

/-- Concrete Lean 4 `Float32.isFinite` check for `0x3f3504f3` (kernel-checked, no `native_decide`). -/
theorem native_float32_twiddle_isFinite :
    (Float32.ofBits 0x3f3504f3).isFinite = true := by
  decide +kernel

end OpusProofs.Smoke

#print axioms OpusProofs.Smoke.twiddleCosPi4_bits
#print axioms OpusProofs.Smoke.twiddleCosPi4_isFinite
#print axioms OpusProofs.Smoke.twiddleCosPi4_toReal
#print axioms OpusProofs.Smoke.twiddleCosPi4_sq_error
#print axioms OpusProofs.Smoke.native_float32_model_roundtrip
#print axioms OpusProofs.Smoke.native_float32_twiddle_bits
#print axioms OpusProofs.Smoke.native_float32_twiddle_isFinite
