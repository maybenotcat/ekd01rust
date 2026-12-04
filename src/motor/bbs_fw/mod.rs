//! bbs-fw support is separate from stock Bafang UART and its V32 poll table.
mod client;
pub mod codec;
pub mod range;
pub mod settings;
pub mod state;
pub mod transport;
pub use client::BbsFwClient;
