//! Skydive for Linux: the helper behind `codex-skydive-linux`.
//!
//! Four owners, and channels between them:
//!
//! - the **surfaces** (`ui`, the main thread, GPUI) draw the snapshots the
//!   core publishes and send back what the user did;
//! - the **core** (`core`, one thread, a single-threaded runtime) owns the
//!   state, the settings, the session, the bus connection and both sockets;
//! - the **hands** (`hands`, one thread per session) own the input devices,
//!   the pointer's place and the judgement of whose input was seen;
//! - GStreamer's threads carry the media and post what happens to the core.
//!
//! Nothing is shared between them but what goes through those channels.

pub mod clock;
pub mod config;
pub mod core;
pub mod desktop;
pub mod hands;
pub mod ink;
pub mod input;
pub mod issue;
pub mod media;
pub mod memory;
pub mod picture;
pub mod server;
pub mod session;
pub mod sockets;
pub mod state;
pub mod takeover;
pub mod ui;
pub mod x11;
