//! Couche d'acces typee, sans equivalent C# : ce que le portage utilisait d'EF Core, et rien de plus. Voir la documentation de la crate.

pub(crate) mod connection;
pub(crate) mod connection_string;
#[macro_use]
pub(crate) mod entity;
pub(crate) mod migrations;
pub(crate) mod query;
pub(crate) mod save;
pub(crate) mod value;

use std::pin::Pin;

pub(crate) type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;
