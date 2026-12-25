//! API du serveur : portage de `src/Server/Radio.Server.Api`, un module par fichier C#.
//!
//! Toutes les routes de la version C# y sont, avec la meme decision d'acces (`tests/routes.rs` compare les deux tables). Le programme qui l'heberge est
//! `radio-server-host`.
//!
//! # Structure
//!
//! - [`api_server`] : [`ApiServer`] demarre et arrete ; [`ApiOptions`] est la configuration, [`ApiContext`] ce que le programme fournit, [`Services`] ce que les
//!   routes partagent.
//! - [`http`] : ecouteurs, passage commun ([`http::Pipeline`]), table des routes, corps, reponses. Aucune regle metier.
//! - [`security`] : comptes, sessions, codes, jetons, droits, audit, certificats. [`data_protection`] : le format des cookies d'ASP.NET Core.
//! - [`endpoints`] : les routes de `/api`, un module par domaine. [`oidc`] : celles des applications. [`admin`] : l'administration web.
//! - [`hosting`] : les stations a l'antenne ici (moteur, encodeurs, piges, alertes), derriere le trait [`StationHosting`](hosting::StationHosting).
//! - [`ws_hub`] : le WebSocket de chaque station ; file bornee par poste, un poste trop lent est coupe. [`sync_broadcaster`] : les versions des domaines modifies.
//! - [`generation_jobs`] : les generations longues. [`stereo_tool_ui_proxy`] : l'interface de Stereo Tool. [`metrics`] : Prometheus.
//!
//! `tests/scenarios` et les reponses de `tests/golden`, ecrites par le projet C# (`rust/tools/reference-server-api`), verifient l'egalite : statut, en-tetes,
//! corps, messages du WebSocket, audit et tables.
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
//! - **un message du WebSocket** : [`ws_hub`] ; l'identite vient de `ctx.principal` (`?access_token=`), les droits se relisent pendant la connexion.
//! - **une metrique** : une section de `metrics/metrics_exporter.rs`.
//! - **une page de l'administration** : un module de `admin/pages`, inscrit dans `pages/mod.rs`. Il declare une `Page` (adresse, `PageDecision`, gestionnaires
//!   avec leur droit, `.of_station()` si elle porte sur une station) et rend un modele askama de `templates/admin`, ou tout texte est echappe ; `ui::Html` n'est
//!   construit que par `admin/ui.rs`. Session, jeton du formulaire, droits et station sont verifies avant elle (`admin/page_access.rs`), et relus par les tests de
//!   `tests/admin_web.rs` pour toutes les pages inscrites. `tests/admin_pages.rs` compare son HTML a celui du serveur C#.
//! - **le moteur d'antenne** : une mise en oeuvre de [`StationHosting`](hosting::StationHosting), donnee dans [`ApiContext`].
//!
//! # Regles
//!
//! - Refuse par defaut : aucune route sans decision, un test les enumere. Un droit ne se lit jamais dans un jeton ni un cookie, toujours par [`security::AccessService`].
//! - Ni mot de passe, ni jeton, ni code, ni secret dans un journal, une erreur ou l'audit. Un texte venu du client passe par `support::one_line` avant un journal.
//! - Un corps se lit avec une limite ([`http::body`]) ; les comparaisons de secrets se font a temps constant.
//! - `testing` (fonctionnalite Cargo) : les membres « internal » de la version C#, pour les tests seulement.

pub mod admin;
/// Operations communes aux routes de l'API et aux pages de l'administration.
pub mod admin_operations;
pub mod api_server;
pub mod data_protection;
pub mod endpoints;
mod error;
pub mod generation_jobs;
pub mod hosting;
pub mod http;
pub mod metrics;
pub mod oidc;
pub mod security;
pub mod stereo_tool_ui_proxy;
mod support;
pub mod sync_broadcaster;
pub mod ws_hub;

pub use api_server::{ApiContext, ApiOptions, ApiServer, Services};
pub use error::{ApiError, Result};
pub use support::{Clock, system_clock};
