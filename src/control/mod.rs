//! GPU control: fan curves, power limits and overclocking, applied by a root daemon.

pub mod cli;
pub mod client;
pub mod daemon;
pub mod fan;
pub mod gpu;
pub mod proto;
pub mod settings;
