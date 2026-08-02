//! Versioned transport contracts shared by Legionix clients and servers.
//!
//! These data-transfer objects describe the application API on the wire. They
//! deliberately do not expose or alias `legionix-core` domain types: each
//! adapter maps between its own layer and this stable transport vocabulary.

pub mod gpu;
pub mod profile;
