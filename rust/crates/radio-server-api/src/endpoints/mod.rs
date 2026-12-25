//! Les routes de l'API (`Endpoints.Map` du C#), un module par domaine. Chaque route dit sa decision d'acces en se declarant.

mod auth;
mod public;
mod stations;
mod users;

use crate::http::Routes;

pub use stations::{stations_for, stream_urls};

pub(crate) fn map(routes: &mut Routes) {
    public::map(routes);
    auth::map(routes);
    stations::map(routes);
    users::map(routes);
}
