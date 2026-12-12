mod advertisement;
mod client;
pub mod control;
pub mod descriptor;
pub mod hid;
pub mod peer;
pub(super) use client::trace_att_report;
pub use client::{Discovery, run};
