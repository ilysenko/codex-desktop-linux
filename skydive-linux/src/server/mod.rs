//! Everything that goes to the server and comes from it: the account's
//! credentials (`auth`), the HTTP side of a session (`transport`) and the
//! data channel's events (`wire`).
//!
//! A session asks the server through a [`Service`]: [`Backend`] is
//! chatgpt.com; the desktop test (`skydive-desktop-test`) answers
//! in-process.

pub mod auth;
pub mod transport;
pub mod wire;

use std::future::Future;
use std::pin::Pin;

use serde_json::Value;

use auth::{Credentials, Unavailable};
use transport::{Answer, Refusal, Usage};

/// An answer on its way.
pub type Asked<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// What a session asks of the server besides its call.
pub trait Service: Send + Sync {
    /// The account's credentials, renewed when `renew`.
    fn credentials(&self, renew: bool) -> Asked<Result<Credentials, Unavailable>>;
    /// The account's model (`dot_id`), if it has one.
    fn primary_dot(&self, credentials: Credentials) -> Asked<Option<String>>;
    fn usage(&self, credentials: Credentials) -> Asked<Option<Usage>>;
    /// The answer to the session's offer.
    fn exchange(&self, credentials: Credentials, body: Value) -> Asked<Result<Answer, Refusal>>;
}

/// chatgpt.com, with the account of the local codex app-server.
pub struct Backend;

impl Service for Backend {
    fn credentials(&self, renew: bool) -> Asked<Result<Credentials, Unavailable>> {
        Box::pin(auth::credentials(renew))
    }

    fn primary_dot(&self, credentials: Credentials) -> Asked<Option<String>> {
        Box::pin(async move { transport::primary_dot(&credentials).await })
    }

    fn usage(&self, credentials: Credentials) -> Asked<Option<Usage>> {
        Box::pin(async move { transport::usage(&credentials).await })
    }

    fn exchange(&self, credentials: Credentials, body: Value) -> Asked<Result<Answer, Refusal>> {
        Box::pin(async move { transport::exchange(&credentials, &body).await })
    }
}
