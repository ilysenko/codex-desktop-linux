//! The desktop Skydive runs on: what it offers (`survey`), which of its
//! monitors a session shares (`outputs`), the portal session that shares it
//! (`portal`), what the model is told about it (`describe`), Skydive's
//! global shortcuts on it (`shortcuts`), whether it is locked or about to
//! sleep (`lock`), and keeping Skydive's surfaces out of captures
//! (`exclude`).

pub mod describe;
pub mod exclude;
pub mod lock;
pub mod outputs;
pub mod portal;
pub mod shortcuts;
pub mod survey;

pub use outputs::{Output, Rect, SharedOutput, Transform};
pub use portal::{Bus, Refused, ScreenShare, Stream};
pub use survey::{Plan, Route, Surfaces, Survey, Unsupported, survey};
