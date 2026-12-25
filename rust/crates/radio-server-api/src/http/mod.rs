//! Le serveur HTTP : ecouteurs, passage commun de chaque requete, routes, corps et reponses.

pub mod body;
mod compression;
mod context;
mod cookies;
pub mod files;
mod forwarded;
mod listener;
mod pipeline;
mod reply;
pub mod routing;
pub mod url;

pub use context::{Ctx, Origin};
pub use cookies::{Cookie, SameSite};
pub use forwarded::TrustedProxies;
pub use listener::{Listener, ListenerKind, Listeners};
pub use pipeline::Pipeline;
pub use reply::{
    Failure, Reply, Response, empty, error, error_response, html_reply, json_reply, ok, redirect, set_static, text_reply, with_type,
};
pub use routing::{Found, Handler, Route, RouteValues, Routes};
pub use url::Fields;

pub(crate) use crate::api_server::Services;
