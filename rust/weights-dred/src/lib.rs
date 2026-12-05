#![doc = include_str!("../README.md")]
#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "embed")]
#[allow(clippy::all)]
pub mod dred_rdovae_dec_data {
    include!(concat!(env!("OUT_DIR"), "/dred_rdovae_dec_data.rs"));
}

#[cfg(feature = "embed")]
#[allow(clippy::all)]
pub mod dred_rdovae_enc_data {
    include!(concat!(env!("OUT_DIR"), "/dred_rdovae_enc_data.rs"));
}

#[cfg(feature = "embed")]
#[allow(clippy::all)]
pub mod dred_stats_data {
    include!(concat!(env!("OUT_DIR"), "/dred_rdovae_stats_data.rs"));
}

#[cfg(feature = "embed")]
#[allow(clippy::all)]
pub mod pitchdnn_data {
    include!(concat!(env!("OUT_DIR"), "/pitchdnn_data.rs"));
}
