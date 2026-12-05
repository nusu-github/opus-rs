import Lake
open Lake DSL

package opusProofs where
  allowNonModules := true
  leanOptions := #[
    ⟨`pp.unicode.fun, true⟩,
    ⟨`autoImplicit, false⟩,
    ⟨`relaxedAutoImplicit, false⟩
  ]

require mathlib from git
  "https://github.com/leanprover-community/mathlib4" @ "v4.36.0"

require floatlib from git
  "https://github.com/lean-dojo/FloatLib.git" @ "v4.3.0"

@[default_target]
lean_lib OpusProofs where
  roots := #[`OpusProofs]
