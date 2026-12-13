//! Native camera capture workers and `LiveKit` publishing.
pub mod capture;
pub mod cli;
pub mod config;
mod diagnostics;
pub mod error;
pub mod publisher;
#[cfg(feature = "self-update")]
mod update;
#[cfg(feature = "usb-discovery")]
pub mod usb_camera;
