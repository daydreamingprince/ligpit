//! Phone Snap: the small local server that receives a photo from a phone.

pub mod addresses;
pub mod commands;
pub mod crypto;
mod finish;
pub mod handlers;
pub mod http;
pub mod image;
pub mod protocol;
pub mod server;
pub mod session;
pub mod types;

pub use session::Session;
pub use types::{
    Clock, InboxImporter, Limits, PhotoImporter, SessionOptions, SnapError, SystemClock,
    UploadedSnap,
};

/// What the desktop asks about the running session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapState {
    pub uploads: u32,
    pub active: bool,
    pub paired: bool,
}
