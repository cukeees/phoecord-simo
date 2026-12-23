//! The key of `examples/test_sign.rs`, for packages of the "Flow" workflow. Its secret half is
//! public, so only a build with the feature `test-key` accepts it.

/// `minisign.pub` of the seed [`SEED`].
pub const PUBLIC: &str = include_str!("../test-key.pub");
pub const SEED: u8 = 7;
