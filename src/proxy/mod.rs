//! Proxy contracts — the definition of a device *class*.
//!
//! The contracts themselves live in `driver-sdk`, which is public, and this is a re-export of
//! them. That is the point: a driver author has to be able to read the contract they are
//! bending to fit, and check their manifest against it, without access to this repository.
//! While these types lived here, "anyone can write a driver" was true only up to the moment
//! somebody wanted to validate one.
//!
//! What stays is [`docgen`] — rendering contracts into the docs site is this controller's
//! publishing job, not part of the contract.

pub mod docgen;

pub use driver_sdk::proxy::*;
