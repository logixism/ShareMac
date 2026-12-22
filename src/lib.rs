//! ShareMac: screenshots, annotation, recording and uploads from the macOS menu bar.

pub mod annotation;
mod app;
pub mod core;
pub mod error;
pub mod overlay;
pub mod platform;
pub mod ui;
pub mod upload;

pub use app::run;
