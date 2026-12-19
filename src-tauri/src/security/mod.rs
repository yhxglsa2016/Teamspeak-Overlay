mod dpapi;
pub(crate) mod lyrics;

#[cfg(test)]
mod tests;

pub(crate) use dpapi::unprotect_bridge_secret_for_repair;
pub use dpapi::{
    generate_bridge_secret, protect_bridge_secret, protect_bytes, unprotect_bridge_secret,
    unprotect_bytes, BridgeSecret, SecurityError, Ts6ApiKeyStore, BRIDGE_SECRET_BYTES,
    TS6_API_KEY_FILE,
};
