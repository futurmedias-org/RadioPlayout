//! `radio-server` : serveur d'antenne Radio Playout. Portage de `src/Server/Radio.Server.Host/Program.cs`.
//!
//! - Ligne de commande (base, stations, mediatheque, programmation, encodeurs, comptes, rapports) : [`commands`], un module par domaine.
//! - Service `run` (antenne, API REST et WebSocket des postes) : [`run`]. Flux de secours, processus a part : [`secours`].
//! - [`configuration`] : variables `RADIO_*`. [`options`] : `--cle valeur`. [`journal`] : console et fichiers.
//!
//! Aide complete : `radio-server` sans argument (`usage.txt`).
//!
//! # Sortie
//!
//! Le resultat d'une commande va sur la sortie standard, comme le journal. Code 0 : fait ; 1 : refus (une ligne d'avertissement) ou panne ;
//! 2 : commande inconnue, l'aide s'affiche.
//!
//! # Arret
//!
//! SIGINT et SIGTERM arretent proprement `run` : la ligne a l'antenne garde sa position, et le serveur la reprend au demarrage suivant.

#[macro_use]
mod output;
mod commands;
mod configuration;
mod error;
mod journal;
mod options;
mod run;
mod secours;
mod secret;
mod signals;

use std::process::ExitCode;
use std::time::Duration;

use radio_server_core::health::{current_label, is_stacked};

use crate::configuration::{Configuration, Settings};
use crate::error::Detailed;
use crate::journal::{Journal, JournalOptions};

/// Un travail bloquant encore en cours ne retient pas la sortie du programme.
const RUNTIME_STOP: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args_os().skip(1).map(|arg| arg.to_string_lossy().into_owned()).collect();
    let config = Configuration::from_environment();
    let journal = match Journal::install(JournalOptions::read(&config)) {
        Ok(journal) => journal,
        Err(error) => {
            eprintln!("Dossier du journal inutilisable (RADIO_Logging__Directory) : {error}");
            return ExitCode::FAILURE;
        }
    };
    warn_about_confinement();
    let code = match start(&args, config, &journal) {
        Ok(code) => code,
        Err(error) => {
            tracing::error!(fatal = true, exception = %error, "Commande en echec");
            1
        }
    };
    journal.flush();
    ExitCode::from(code)
}

fn start(args: &[String], config: Configuration, journal: &Journal) -> Result<u8, Box<dyn std::error::Error>> {
    let settings = Settings::read(config)?;
    let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    let code = runtime.block_on(async {
        let result = commands::run(args, &settings, journal).await;
        if let Some(db) = settings.opened_db() {
            db.close().await;
        }
        match result {
            Ok(code) => code,
            // Le refus d'une commande de compte se lit en une ligne.
            Err(error) if args.first().is_some_and(|command| command == "user") && error.is_refusal() => {
                tracing::warn!("{error}");
                1
            }
            Err(error) => {
                tracing::error!(fatal = true, exception = %Detailed(&error), "Commande en echec");
                1
            }
        }
    });
    runtime.shutdown_timeout(RUNTIME_STOP);
    Ok(code)
}

/// `kubectl exec` sur un hote dont containerd empile les profils AppArmor.
fn warn_about_confinement() {
    let Some(label) = current_label().filter(|label| is_stacked(Some(label))) else {
        return;
    };
    tracing::warn!(
        "Profil AppArmor empile ({label}), typique de kubectl exec : les signaux entre threads sont refuses et le ramasse-miettes peut arreter la commande sans \
         message (code 139). Lancer migrate-mairlist, scan ou analyze dans un pod ponctuel, ou poser podSecurityContext.appArmorProfile.type: Unconfined \
         (docs/kubernetes.fr.md, « Precautions et limites »)"
    );
}
