//! API du serveur : portage de `src/Server/Radio.Server.Api`, un module par fichier C#.
//!
//! Cette premiere partie couvre l'identite : comptes, connexion, double authentification, sessions des postes et de l'administration web, droits, connexion des
//! applications (OIDC), certificats, et le passage commun de chaque requete. Les routes d'antenne, le WebSocket, les metriques, les pages de l'administration et
//! l'hebergement des stations viennent s'y ajouter sans le changer.
//!
//! # Structure
//!
//! - [`api_server`] : [`ApiServer`] demarre et arrete ; [`ApiOptions`] est la configuration, [`ApiContext`] ce que le programme fournit, [`Services`] ce que les
//!   routes partagent.
//! - [`http`] : ecouteurs, passage commun ([`http::Pipeline`]), table des routes, corps, reponses. Aucune regle metier.
//! - [`security`] : comptes, sessions, codes, jetons, droits, audit, certificats. [`data_protection`] : le format des cookies d'ASP.NET Core.
//! - [`endpoints`] : les routes de `/api`, un module par domaine. [`oidc`] : celles des applications. [`admin`] : l'administration web.
//! - [`hosting`] : les stations a l'antenne ici, derriere le trait [`StationHosting`](hosting::StationHosting). [`metrics`] : le format de Prometheus.
//!
//! `tests/scenarios` et les reponses de `tests/golden`, ecrites par le projet C# (`rust/tools/reference-server-api`), verifient l'egalite.
//!
//! # Passage d'une requete
//!
//! Port des sondes, mandataires de confiance, compression, contrat, en-tetes de `/admin`, jeton porteur, choix de la route, **decision d'acces**, gestionnaire.
//! Un gestionnaire ne voit que des demandes permises par la decision de sa route ; il recoit un [`Ctx`](http::Ctx) et rend un [`Reply`](http::Reply).
//!
//! # Ajouter…
//!
//! - **une route** : dans un module d'[`endpoints`] (l'inscrire dans `endpoints::map`), `routes.get("/api/…/{code}", RouteDecision::OnStation(&[perm::…]), gestionnaire)`.
//!   La decision est obligatoire. Les services se lisent sur `ctx` (`ctx.users`, `ctx.context.db`…), `?` traduit les erreurs du metier
//!   ([`http::error_response`]) : 400, 403, 404, 409, et 500 sans texte pour une panne. Un droit a verifier dans le gestionnaire : [`security::AccessService::is_allowed`],
//!   puis [`security::refusal`]. `run_to_end()` : le travail va au bout meme si le client raccroche.
//! - **un service** : un champ de [`Services`], ou d'[`ApiContext`] si le programme le fournit.
//! - **le WebSocket** : une route `RouteDecision::OwnCredential` sur `/ws/stations/{code}` ; l'identite est deja dans `ctx.principal` (`?access_token=`), et `ctx.parts`
//!   garde ce qu'il faut pour l'ouvrir (`axum::extract::ws`, `hyper::upgrade`). Les droits se relisent par [`security::AccessService::for_principal`] ;
//!   [`security::AirHolders`] (`ctx.access.holders`) se met a jour a chaque battement du bail.
//! - **les metriques** : une variante de [`http::ListenerKind`] pour leur port, servie en tete de [`http::Pipeline::handle`], avec
//!   [`metrics::PrometheusExposition`].
//! - **une page de l'administration** : `RouteDecision::Page(PageDecision::Need(&[…]))`. La session et les droits sont lus avant elle (`ctx.principal`, `ctx.rights`),
//!   les en-tetes de securite et le refus en clair sont deja poses. [`admin::AdminAuth`] ouvre et ferme la session ; [`admin::AdminAuth::protector`] protege les jetons de
//!   formulaire et les messages ; [`admin::permission_form`] est le formulaire des droits. `/admin/login` et `/admin/refus`, vers ou menent les refus, en font partie.
//! - **le moteur d'antenne** : une mise en oeuvre de [`StationHosting`](hosting::StationHosting), donnee dans [`ApiContext`].
//!
//! # Regles
//!
//! - Refuse par defaut : aucune route sans decision, un test les enumere. Un droit ne se lit jamais dans un jeton ni un cookie, toujours par [`security::AccessService`].
//! - Ni mot de passe, ni jeton, ni code, ni secret dans un journal, une erreur ou l'audit. Un texte venu du client passe par `support::one_line` avant un journal.
//! - Un corps se lit avec une limite ([`http::body`]) ; les comparaisons de secrets se font a temps constant.
//! - `testing` (fonctionnalite Cargo) : les membres « internal » de la version C#, pour les tests seulement.

pub mod admin;
pub mod api_server;
pub mod data_protection;
pub mod endpoints;
mod error;
pub mod hosting;
pub mod http;
pub mod metrics;
pub mod oidc;
pub mod security;
mod support;

pub use api_server::{ApiContext, ApiOptions, ApiServer, Services};
pub use error::{ApiError, Result};
pub use support::{Clock, system_clock};
