//! Reprise d'une base mAirList (ADR-0032, docs/migration-mairlist.md) : `migrate-mairlist`, `clock screens`.

use chrono::NaiveTime;
use radio_contracts::{DateTime, DateTimeKind};
use radio_server_core::migration::{
    MairListImportOptions, MairListImporter, MairListMapping, MairListSource, MySqlMairListSource, ScreenSlotConverter,
};
use radio_server_core::scheduling::SchedulingService;

use super::Cli;
use super::format;
use crate::error::{HostError, Result};

/// Fichier `--mapping`, sinon les regles par nom integrees ; `--screen-prefix` l'emporte.
fn mapping(cli: &Cli<'_>) -> Result<MairListMapping> {
    let mut mapping = match cli.options.get("mapping") {
        Some(file) => MairListMapping::load(file)?,
        None => MairListMapping::default(),
    };
    if let Some(prefix) = cli.options.get("screen-prefix") {
        mapping.screen_code_prefix = prefix.trim().to_owned();
        mapping.validate()?;
    }
    Ok(mapping)
}

pub async fn migrate(cli: &Cli<'_>, station: &str) -> Result<u8> {
    let options = cli.options;
    let source = options
        .get("source")
        .ok_or_else(|| HostError::argument("--source <chaine de connexion MySQL de la base mAirList> obligatoire"))?;
    let mapping = mapping(cli)?;
    let source = MySqlMairListSource::new(source)?;
    if options.has("print-mapping") {
        // Correspondance deduite de la base (JSON commente), a corriger puis a passer a --mapping ; rien n'est ecrit en base.
        crate::output::write(&mapping.describe(&source.load().await?));
        return Ok(0);
    }
    let station = cli.station(station).await?;
    let root = options
        .get("root")
        .ok_or_else(|| HostError::argument("--root <racine locale des medias> obligatoire (ex. /srv/audio)"))?;
    let as_run_from = options.get("asrun-from").map(format::date).transpose()?;
    let import = MairListImportOptions {
        source_prefix: options.owned("prefix"),
        dry_run: options.has("dry-run"),
        import_as_run: !options.has("no-asrun"),
        as_run_from_local: as_run_from.map(|day| DateTime::new(day.and_time(NaiveTime::MIN), DateTimeKind::Unspecified)),
        check_files: !options.has("no-check-files"),
        mapping: Some(mapping),
        ..MairListImportOptions::new(station.id, root)
    };
    let report = MairListImporter::new(cli.db()?).import(&source, &import).await?;
    say!("{report}");
    if report.dry_run {
        say!("Correspondance appliquee :");
        report.mapping.iter().for_each(|line| say!("  {line}"));
    }
    if report.dry_run || !report.warnings.is_empty() {
        let name = format!("migrate-mairlist-{}.txt", DateTime::utc_now().naive().format("%Y%m%d-%H%M%S"));
        let path = std::env::temp_dir().join(name);
        let mut text = format!("{report}\n\nCorrespondance appliquee :\n");
        report.mapping.iter().for_each(|line| text += &format!("  {line}\n"));
        text.push('\n');
        report.warnings.iter().for_each(|line| text += &format!("{line}\n"));
        std::fs::write(&path, text)?;
        say!(
            "{} avertissement(s), rapport complet dans {}",
            report.warnings.len(),
            path.display()
        );
        report.warnings.iter().take(15).for_each(|line| say!("  {line}"));
    }
    Ok(0)
}

/// Ecrans dans l'heure (complement ADR-0011) : ecrans pub d'une liste principale sans campagne → creneaux Ecran vers la liste inseree a la meme minute ; avec
/// `--from-mairlist`, creneaux Ecran aux positions d'origine.
pub async fn screens(cli: &Cli<'_>, station: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let db = cli.db()?;
    let source = match cli.options.has("from-mairlist") {
        true => {
            let source = cli.options.get("source").ok_or_else(|| {
                HostError::argument(
                    "--from-mairlist demande --source <chaine de connexion MySQL de la base mAirList d'origine> (ex. Database=mairlist_src)",
                )
            })?;
            Some(MySqlMairListSource::new(source)?)
        }
        false => None,
    };
    let source = source.as_ref().map(|source| source as &dyn MairListSource);
    let clocks = SchedulingService::new(db.clone());
    let converter = ScreenSlotConverter::new(db, &clocks);
    let report = converter
        .run(station.id, source, cli.options.has("dry-run"), &mapping(cli)?)
        .await?;
    let simulated = if report.dry_run { " (simulation)" } else { "" };
    say!("Créneaux Écran — station {}{simulated}", station.code);
    say!("{report}");
    Ok(0)
}
