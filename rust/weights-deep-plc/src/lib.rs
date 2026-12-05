#![no_std]
#![forbid(unsafe_code)]

#[cfg(feature = "embed")]
pub const DNN_BLOB: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/weights_blob.bin"));
