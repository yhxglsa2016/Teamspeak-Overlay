mod dpapi;

#[cfg(test)]
mod tests;

pub use dpapi::{protect_bytes, unprotect_bytes, SecurityError, Ts6ApiKeyStore, TS6_API_KEY_FILE};
