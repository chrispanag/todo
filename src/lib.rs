pub mod cloudkit;
mod commands;
#[cfg(any(feature = "ios", test))]
mod ios;
pub mod model;
pub mod pairing;
pub mod storage;
pub use storage::sync;

pub const POLL_SECONDS: u64 = 2;
pub const CREDITS: &[(&str, &str)] = &[
    ("Storage", "SQLite, rusqlite"),
    ("Pairing", "RustCrypto, zeroize"),
    ("Dates and search", "Chrono, regex"),
    ("Core", "Rust, Serde, UUID, anyhow"),
];
