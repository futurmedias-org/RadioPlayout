//! Commandes de la ligne de commande, un module par domaine. L'aide (`usage.txt`) decrit chacune.

mod accounts;
mod encoders;
mod events;
mod format;
mod library;
mod mairlist;
mod playlist;
mod program;
mod reports;
mod stations;
mod stereo_tool;
mod voice_tracks;

use std::time::{Duration, Instant};

use radio_server_api::security::AuditService;
use radio_server_data::{RadioDb, Station, iam_accounts, migrations, params};
use tracing::instrument::WithSubscriber;
use tracing::subscriber::NoSubscriber;

use crate::configuration::Settings;
use crate::error::{HostError, Result};
use crate::journal::Journal;
use crate::options::{self, Options};

/// La commande n'existe pas, ou il lui manque un argument.
const UNKNOWN: u8 = 2;

/// Auteur des modifications, dans l'audit.
const COMMAND_LINE: &str = "ligne de commande";

/// Un essai de connexion ne retient pas l'attente de la base : la reserve de connexions insiste d'elle-meme bien plus longtemps.
const ATTEMPT: Duration = Duration::from_secs(5);

/// Une commande tapee : ses arguments, ses options, les reglages du programme.
pub struct Cli<'a> {
    pub settings: &'a Settings,
    pub options: &'a Options,
}

impl<'a> Cli<'a> {
    pub fn db(&self) -> Result<&'a RadioDb> {
        Ok(self.settings.db()?)
    }

    pub async fn station(&self, code: &str) -> Result<Station> {
        station(self.db()?, code).await
    }
}

pub async fn run(args: &[String], settings: &Settings, journal: &Journal) -> Result<u8> {
    let (options, positional) = options::parse(args);
    let positional: Vec<&str> = positional.iter().map(String::as_str).collect();
    let cli = Cli {
        settings,
        options: &options,
    };
    match positional[..] {
        ["migrate", ..] => migrate(&cli).await,
        ["station", "list", ..] => stations::list(&cli).await,
        ["station", "set", code, ..] => stations::set(&cli, code).await,
        ["station", "show", code, ..] => stations::show(&cli, code).await,
        ["station", "add", code, ref name @ ..] if !name.is_empty() => stations::add(&cli, code, &name.join(" ")).await,
        ["category", "add", station, code, ref name @ ..] if !name.is_empty() => {
            stations::add_category(&cli, station, code, &name.join(" ")).await
        }
        ["root", "add", station, path, ..] => stations::add_root(&cli, station, path).await,
        ["scan", station, ref rest @ ..] => library::scan(&cli, station, rest.first().copied()).await,
        ["analyze", path, ..] => library::analyze(&cli, path),
        ["search", station, ref words @ ..] if !words.is_empty() => library::search(&cli, station, &words.join(" ")).await,
        ["stream", "add", station, name, url, ..] => library::add_stream(&cli, station, name, url).await,
        ["command", "add", station, name, ..] => library::add_command(&cli, station, name).await,
        ["mask", "import", station, file, ..] => library::import_masks(&cli, station, file).await,
        ["mask", station, id, ..] => library::mask(&cli, station, id).await,
        ["stats", station, ..] => library::stats(&cli, station).await,
        ["media", "delete", station, ref ids @ ..] if !ids.is_empty() => library::delete(&cli, station, ids).await,
        ["media", "restore", station, id, ..] => library::restore(&cli, station, id).await,
        ["media", "trash", ..] => Ok(library::trash()),
        ["migrate-mairlist", station, ..] => mairlist::migrate(&cli, station).await,
        ["clock", "screens", station, ..] => mairlist::screens(&cli, station).await,
        ["playlist", "fill", station, ..] => playlist::fill(&cli, station).await,
        ["playlist", "show", station, ..] => playlist::show(&cli, station).await,
        ["program", command, station, ref args @ ..] => program::run(&cli, command, station, args).await,
        [family @ ("event" | "binding" | "actionlist"), command, station, ref args @ ..] => {
            events::run(&cli, family, command, station, args).await
        }
        ["encoder", "listen", ..] => encoders::listen(&cli).await,
        ["encoder", command, station, ref args @ ..] => encoders::run(&cli, command, station, args).await,
        ["nowplaying", station, ..] => encoders::now_playing(&cli, station).await,
        ["stereotool", command, station, ref args @ ..] => stereo_tool::run(&cli, command, station, args).await,
        ["tls", command, ..] => accounts::tls(&cli, command),
        ["user", ref args @ ..] => accounts::run(&cli, args).await,
        ["report", command, station, first, end, ..] => reports::run(&cli, command, station, first, end).await,
        ["vt", command, station, ref args @ ..] => voice_tracks::run(&cli, command, station, args).await,
        ["secours", ..] => {
            journal.detach();
            crate::secours::run(settings, &options).await
        }
        ["run", ref rest @ ..] => {
            journal.detach();
            crate::run::run(settings, &options, rest.first().copied()).await
        }
        _ => Ok(unknown()),
    }
}

/// Une ligne d'audit, sans la repeter dans le journal : la commande dit deja ce qu'elle a fait.
async fn audit(cli: &Cli<'_>, user: &str, action: &str, station_id: Option<i32>, details: &str) -> Result<()> {
    let audit = AuditService::new(cli.db()?);
    audit
        .log(user, action, station_id, Some(details), None)
        .with_subscriber(NoSubscriber::default())
        .await;
    Ok(())
}

/// Affiche l'aide.
fn unknown() -> u8 {
    crate::output::write(include_str!("../usage.txt"));
    UNKNOWN
}

async fn migrate(cli: &Cli<'_>) -> Result<u8> {
    wait_for_database(cli.settings).await;
    let db = cli.db()?;
    tracing::info!("Fournisseur {:?}, base {}", cli.settings.provider, cli.settings.masked_connection());
    db.initialize_schema().await?;
    // SQLite se cree d'un coup, sans historique de migrations.
    let pending = if db.is_mysql() {
        migrations::pending_migrations(db).await?.len()
    } else {
        0
    };
    tracing::info!("Schema pret ({pending} migration(s) en attente)");
    // Droits par compte (ADR-0059) : les comptes d'avant recoivent des regles qui donnent exactement leurs droits ; rien n'est efface.
    iam_accounts::migrate(db).await?;
    Ok(0)
}

pub async fn station(db: &RadioDb, code: &str) -> Result<Station> {
    let found = db.context().query::<Station>().filter("`Code` = ?", params![code]).first().await?;
    found.ok_or_else(|| HostError::argument(format!("Station inconnue : {code}")))
}

/// Attend que la base reponde, au plus RADIO_DB_WAIT secondes (ADR-0042) ; au-dela, la suite echoue avec l'erreur d'origine. SQLite (fichier local, absent avant
/// `migrate`) n'est jamais attendu.
pub async fn wait_for_database(settings: &Settings) {
    let Ok(db) = settings.db() else { return };
    let Some(limit) = u64::try_from(settings.db_wait_seconds)
        .ok()
        .filter(|seconds| *seconds > 0 && db.is_mysql())
    else {
        return;
    };
    let deadline = Instant::now() + Duration::from_secs(limit);
    let mut delay = 1;
    loop {
        match tokio::time::timeout(ATTEMPT, db.context().scalar::<i64>("SELECT 1", &[])).await {
            Ok(Ok(_)) => return,
            Ok(Err(error)) => tracing::debug!("Base pas encore joignable : {error}"),
            Err(_) => tracing::debug!("Base pas encore joignable : aucune reponse en {} s", ATTEMPT.as_secs()),
        }
        if Instant::now() >= deadline {
            tracing::warn!("Base injoignable apres {limit} s d'attente ({})", settings.masked_connection());
            return;
        }
        tracing::info!(
            "En attente de la base ({}), nouvel essai dans {delay} s",
            settings.masked_connection()
        );
        tokio::time::sleep(Duration::from_secs(delay)).await;
        delay = (delay * 2).min(10);
    }
}
