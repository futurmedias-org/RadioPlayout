//! `program` : programmation musicale (jalon 6). Horloges, grille, exceptions, regles, generation, log, chargement.

mod campaigns;
mod clocks;
mod generation;
mod grid;
mod log;
mod rules;
mod sequences;
mod voices;

use radio_contracts::text::eq_ignore_case;
use radio_contracts::{ClockDto, MusicTemplateDto, TimeZone};
use radio_server_core::grid_time::find_time_zone;
use radio_server_core::scheduling::SchedulingService;
use radio_server_data::Station;

use super::{Cli, format, unknown};
use crate::error::{HostError, Result};

/// Une commande `program` : la station est deja connue.
struct Program<'a> {
    cli: &'a Cli<'a>,
    scheduling: SchedulingService,
    station: Station,
    zone: TimeZone,
}

/// `sequence set <station> <code>`, comme l'ecrit l'aide, ou `sequence <station> set <code>`, seul ordre que lisait la version C#.
const VERBS: [&str; 7] = ["set", "import", "add", "book", "unbook", "remove", "report"];

pub async fn run(cli: &Cli<'_>, command: &str, station: &str, args: &[&str]) -> Result<u8> {
    let mut args = args.to_vec();
    let mut station = station;
    if let ("sequence" | "campaign" | "list", Some(first)) = (command, args.first_mut())
        && VERBS.contains(&station)
        && !VERBS.contains(first)
    {
        std::mem::swap(&mut station, first);
    }
    let station = cli.station(station).await?;
    let zone = find_time_zone(Some(&station.time_zone));
    let scheduling = SchedulingService::new(cli.db()?.clone());
    let program = Program {
        cli,
        scheduling,
        station,
        zone,
    };
    match (command, &args[..]) {
        ("demo", _) => program.demo().await?,
        ("clocks", _) => program.print_clocks().await?,
        ("grid", [day, hours, clock, ..]) => program.set_grid(day, hours, clock).await?,
        ("exception", [date, hour, clock, ..]) => program.add_exception(date, hour, clock).await?,
        ("sequences", _) => program.print_sequences("").await?,
        ("sequence", ["set", code, ..]) => program.set_sequence(code).await?,
        ("sequence", ["import", file, ..]) => program.import_sequences(file).await?,
        ("campaigns", _) => program.print_campaigns().await?,
        ("campaign", ["add", name, ..]) => program.add_campaign(name).await?,
        ("campaign", ["book", name, day, hours, ..]) => program.book(name, day, hours, true).await?,
        ("campaign", ["unbook", name, day, hours, ..]) => program.book(name, day, hours, false).await?,
        ("campaign", ["remove", name, ..]) => program.remove_campaign(name).await?,
        ("campaign", ["report", name, ..]) => program.report_campaign(name).await?,
        ("campaign", ["import", file, ..]) => program.import_campaigns(file).await?,
        ("lists", _) => program.print_lists().await?,
        ("list", ["add", code, ..]) => program.add_list(code).await?,
        ("list", ["remove", code, ..]) => program.remove_list(code).await?,
        ("rules", _) => program.rules().await?,
        ("category-rules", _) => program.print_category_rules().await?,
        ("category-rule", [code] | [_, code, ..]) => program.set_category_rule(code).await?,
        ("generate", args) => return program.generate(args).await,
        ("preview", [date, rest @ ..]) => program.preview(date, rest.first().copied()).await?,
        ("vt", _) => program.print_voices().await?,
        ("log", [date, rest @ ..]) => program.print_log(date, rest.first().copied()).await?,
        ("export", [date, hour, ..]) => program.export_hour(date, hour).await?,
        ("import", [date, hour, file, ..]) => program.import_hour(date, hour, file).await?,
        ("replace", [entry, ..]) => program.replace(entry).await?,
        ("remove", [entry, ..]) => program.remove(entry).await?,
        ("move", [entry, position, ..]) => program.move_entry(entry, position).await?,
        ("load", _) => program.load().await?,
        _ => return Ok(unknown()),
    }
    Ok(0)
}

impl Program<'_> {
    /// Liste de log par code : 0 sans code ou `MAIN`, la principale.
    async fn list_id(&self, code: Option<&str>) -> Result<i32> {
        let Some(code) = format::wanted_list(code) else { return Ok(0) };
        let lists = self.scheduling.lists(self.station.id).await?;
        let found = lists.iter().find(|list| eq_ignore_case(&list.code, code));
        found
            .map(|list| list.id)
            .ok_or_else(|| HostError::argument(format!("Liste de log « {code} » inconnue (program lists <station>)")))
    }

    /// Celle de `--list`.
    async fn wanted_list(&self) -> Result<i32> {
        self.list_id(self.cli.options.get("list")).await
    }

    async fn clock(&self, code: &str) -> Result<ClockDto> {
        let clocks = self.scheduling.clocks(self.station.id).await?;
        let found = clocks.into_iter().find(|clock| eq_ignore_case(&clock.code, code));
        found.ok_or_else(|| HostError::argument(format!("Horloge inconnue : {code} (voir `program clocks`)")))
    }

    async fn sequence(&self, code: &str) -> Result<MusicTemplateDto> {
        let sequences = self.scheduling.templates(self.station.id).await?;
        let found = sequences.into_iter().find(|sequence| eq_ignore_case(&sequence.code, code));
        found.ok_or_else(|| HostError::argument(format!("Sequence musicale inconnue : {code} (voir « program sequences »)")))
    }
}
