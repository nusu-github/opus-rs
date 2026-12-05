//! Option R1 Q3 minimal floating-point SIMD TCB placeholder (`Vec8F32`).
//!
//! **Milestone Ownership:** M3 (`F12`).
//!
//! In M3 this module will house the strictly isolated 9-10-operation explicit-FMA
//! `Vec8F32` floating-point SIMD trusted computing base (`splat`, `add`, `sub`,
//! `mul`, `neg`, `fmadd`, `fmsub`, `fnmadd`, `loadu`, `storeu`). In M1b this
//! module is intentionally empty with zero `unsafe` code.
