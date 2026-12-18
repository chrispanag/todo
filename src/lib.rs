mod commands;
#[cfg(any(feature = "ios", test))]
mod ios;
pub mod model;
pub mod storage;

pub const POLL_SECONDS: u64 = 2;
pub const CREDITS: &[(&str, &str)] = &[
    ("Storage", "SQLite, rusqlite"),
    ("Dates and search", "Chrono, regex"),
    ("Core", "Rust, Serde, UUID, anyhow"),
];
