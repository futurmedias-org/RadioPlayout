//! Lecture d'une base mAirList : les memes lignes que la version C#, sur la meme base (`mairlist_src.sql`).

use std::fmt::Display;

use futures_util::TryStreamExt;
use radio_contracts::DateTime;
use radio_server_core::migration::{MairListSource, MySqlMairListSource};

use crate::common::{assert_golden, golden, maria, sql};

fn date(value: Option<DateTime>) -> String {
    show(value.map(|d| d.naive().format("%Y-%m-%d %H:%M:%S")))
}

fn show(value: Option<impl Display>) -> String {
    value.map(|v| v.to_string()).unwrap_or_default()
}

fn or_null(value: &Option<String>) -> &str {
    value.as_deref().unwrap_or("(null)")
}

#[derive(Default)]
struct Lines(Vec<(String, Option<String>)>);

impl Lines {
    fn add(&mut self, table: &str, rows: impl IntoIterator<Item = String>) {
        let rows = rows.into_iter().enumerate();
        self.0.extend(rows.map(|(i, row)| (format!("{table} {}", i + 1), Some(row))));
    }
}

#[tokio::test]
async fn a_mairlist_database_is_read_like_the_reference() {
    let Some(maria) = maria().await else { return };
    for statement in include_str!("mairlist_src.sql").split(";\n").filter(|s| !s.trim().is_empty()) {
        sql(&maria.db, statement).await;
    }
    let source = MySqlMairListSource::new(&maria.connection_string).unwrap();
    let s = source.load().await.unwrap();
    let mut lines = Lines::default();
    lines.add(
        "dossier",
        s.folders.iter().map(|f| format!("{}|{}|{}", f.idx, show(f.parent), f.name)),
    );
    lines.add(
        "stockage",
        s.storages.iter().map(|f| format!("{}|{}|{}", f.idx, f.name, f.default_location)),
    );
    let item = |f: &radio_server_core::migration::MlItem| {
        let numbers = [f.duration, f.total_duration, f.amplification].map(show).join("|");
        let (comment, filename, xml) = (or_null(&f.comment), or_null(&f.filename), or_null(&f.xml_data));
        let (storage, created) = (show(f.storage), date(f.created));
        format!(
            "{}|{}|{}|{}|{numbers}|{comment}|{storage}|{filename}|{xml}|{created}",
            f.idx, f.title, f.artist, f.kind
        )
    };
    lines.add("element", s.items.iter().map(item));
    lines.add("rangement", s.item_folders.iter().map(|f| format!("{}|{}", f.item, f.folder)));
    lines.add("repere", s.cues.iter().map(|f| format!("{}|{}|{}", f.item, f.kind, f.value)));
    lines.add(
        "attribut",
        s.attributes.iter().map(|f| format!("{}|{}|{}", f.item, f.name, f.value)),
    );
    let restriction =
        |f: &radio_server_core::migration::MlRestriction| format!("{}|{}|{}|{}", f.item, f.hours, date(f.not_before), date(f.not_after));
    lines.add("restriction", s.restrictions.iter().map(restriction));
    lines.add("reglage", s.config.iter().map(|f| format!("{}|{}", f.name, f.value)));
    lines.add(
        "reglage-dossier",
        s.folder_config.iter().map(|f| format!("{}|{}|{}", f.folder, f.name, f.value)),
    );
    lines.add(
        "ecran",
        s.subplaylists
            .iter()
            .map(|f| format!("{}|{}|{}", f.idx, f.name, f.target_duration_sec)),
    );
    let templates = s.templates.iter().chain(&s.music_templates);
    lines.add("modele", templates.map(|f| format!("{}|{}|{}", f.idx, f.name, f.xml)));
    let assigned = s.template_assignments.iter().chain(&s.music_template_assignments);
    lines.add(
        "affectation",
        assigned.map(|f| format!("{}|{}|{}|{}|{}", f.subplaylist, f.condition, f.weekday, f.hour, f.template)),
    );
    let campaign = |f: &radio_server_core::migration::MlCampaign| {
        let (from, to) = (date(f.not_before), date(f.not_after));
        format!(
            "{}|{}|{}|{}|{from}|{to}|{}",
            f.item,
            f.campaign,
            or_null(&f.description),
            f.priority,
            f.enabled
        )
    };
    lines.add("campagne", s.campaigns.iter().map(campaign));
    let entries = s.campaign_entries.iter();
    lines.add(
        "passage",
        entries.map(|f| format!("{}|{}|{}|{}|{}", f.item, f.campaign, f.weekday, f.hour, f.block)),
    );
    for (label, from) in [("diffuse", None), ("diffuse-depuis", Some(DateTime::local(2020, 1, 5, 8, 0, 1)))] {
        let rows: Vec<_> = source.play_log(from).try_collect().await.unwrap();
        let line = |l: &radio_server_core::migration::MlPlayLog| {
            let (at, studio, item, id) = (date(Some(l.start_local)), or_null(&l.studio), show(l.item), or_null(&l.unique_id));
            let (duration, start, stop) = (show(l.duration), show(l.listeners_start), show(l.listeners_stop));
            format!("{at}|{studio}|{item}|{id}|{duration}|{start}|{stop}")
        };
        lines.add(label, rows.iter().map(line));
    }
    assert_golden(&golden("mairlist-source.txt"), &lines.0);
    maria.drop().await;
}
