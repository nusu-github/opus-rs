//! Option R1 Q1 Verus-verified core codec modules (`0` raw pointers, 0-gap).
//!
//! Each submodule compiles identically under standard Cargo (`#![no_std]` + `alloc`),
//! standalone `verus --crate-type=lib`, and `verus --compile` from the exact same
//! executable function bodies.

#[cfg(not(verus_keep_ghost))]
#[allow(unused_macros)]
macro_rules! verus {
    ($($tt:tt)*) => {};
}

#[cfg(not(verus_keep_ghost))]
#[allow(unused_macros)]
macro_rules! proof {
    ($($tt:tt)*) => {};
}

#[cfg(not(verus_keep_ghost))]
#[allow(unused_macros)]
macro_rules! proof_decl {
    ($($tt:tt)*) => {};
}

#[cfg(not(verus_keep_ghost))]
#[allow(unused_macros)]
macro_rules! verus_while {
    (while ($cond:expr) spec [$($spec:tt)*] $body:block) => {
        while $cond $body
    };
}

#[cfg(not(verus_keep_ghost))]
#[allow(unused_macros)]
macro_rules! verus_loop {
    (loop spec [$($spec:tt)*] $body:block) => {
        loop $body
    };
}

pub mod cwrs;
pub mod extensions;
pub mod layout;
pub mod packet;
pub mod range_coder;
pub mod rate;
pub mod repacketizer;
pub mod silk;

#[cfg(all(test, not(verus_keep_ghost)))]
#[path = "../../tests/m2a_q1_parsers.rs"]
mod m2a_q1_parsers_tests;

#[cfg(all(test, not(verus_keep_ghost)))]
#[path = "../../tests/m2b_q1_entropy_silk.rs"]
mod m2b_q1_entropy_silk_tests;
