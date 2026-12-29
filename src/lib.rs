//! WiSAK: platform scan backends plus platform-independent analysis, and
//! the state that the window and the terminal program share.

rust_i18n::i18n!("locales", fallback = "en");

pub mod advice;
pub mod channel;
pub mod demo;
pub mod i18n;
pub mod ie;
pub mod model;
pub mod motion;
pub mod scan;
pub mod session;
pub mod vendor;
pub mod worker;
