//! La connexion d'un poste, du mot de passe a l'antenne ouverte : second facteur, sessions gardees, reconnexion, hebergement, changement d'antenne et droits.
//! Un module par fichier de tests du C#, sous les memes noms.

#[path = "../../../radio-client-core/tests/client_core/fake_api.rs"]
#[allow(dead_code)]
mod fake_api;
#[path = "../post/harness.rs"]
mod harness;

mod antenna_switcher;
mod bench;
mod connect_second_factor;
mod connect_second_factor_screen;
mod connect_view_model;
mod hosting_server;
mod permission_screen;
mod reconnect_banner;
mod rig;
mod server_admin_link;
mod session_expiry;
mod session_stay;
mod site;
mod station_hosting_screen;
mod station_not_hosted;
