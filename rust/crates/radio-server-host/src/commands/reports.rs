//! `report` : journal de diffusion, resume et exports (CSV, XML, SACEM, SABAM, SUISA). Dates : jours locaux de la station, fin exclue.

use std::path::Path;

use radio_contracts::AsRunExportFormat;
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::reporting::ReportService;

use super::format::{date, days_hms, full_path, station_midnight};
use super::{Cli, unknown};
use crate::error::Result;

const TOP_TITLES: usize = 10;

pub async fn run(cli: &Cli<'_>, command: &str, station: &str, first: &str, end: &str) -> Result<u8> {
    let station = cli.station(station).await?;
    let zone = find_time_zone(Some(&station.time_zone));
    let (from, to) = (station_midnight(date(first)?, 0, zone)?, station_midnight(date(end)?, 0, zone)?);
    let reports = ReportService::new(cli.db()?);
    match command {
        "summary" => {
            let s = reports.summary(station.id, from, to).await?;
            let (music, total) = (days_hms(s.music_ms), days_hms(s.total_ms));
            let counts = format!("{} elements, {} titres musicaux", s.entries, s.music_entries);
            say!(
                "{} du {first} au {end} (exclu) : {counts}, musique {music} sur {total}",
                station.code
            );
            let mut kinds: Vec<_> = s.by_kind.iter().collect();
            kinds.sort_by_key(|(_, count)| std::cmp::Reverse(**count));
            for (kind, count) in kinds {
                say!("  {kind:<10} {count:>6}");
            }
            say!("  Titres sans auteur / compositeur / ISRC : {}", s.missing_rights_data);
            say!("  Titres les plus diffuses :");
            for top in s.top_titles.iter().take(TOP_TITLES) {
                say!("    {:>4}  {} - {}", top.plays, top.artist, top.title);
            }
        }
        "export" => {
            let format = cli
                .options
                .get("format")
                .and_then(AsRunExportFormat::parse)
                .unwrap_or(AsRunExportFormat::Csv);
            let content = reports.export(station.id, from, to, format, &station.code).await?;
            let name = ReportService::file_name_for(&station.code, format, from.in_zone(zone), to.in_zone(zone));
            let file = full_path(&Path::new(cli.options.get("out").unwrap_or(".")).join(name).to_string_lossy());
            if let Some(directory) = Path::new(&file).parent() {
                std::fs::create_dir_all(directory)?;
            }
            std::fs::write(&file, &content)?;
            // Sans la ligne des titres de colonnes.
            let lines = content.matches('\n').count() as i64 - i64::from(format != AsRunExportFormat::Xml);
            tracing::info!("Export {format} : {file} ({lines} ligne(s))");
        }
        _ => return Ok(unknown()),
    }
    Ok(0)
}
