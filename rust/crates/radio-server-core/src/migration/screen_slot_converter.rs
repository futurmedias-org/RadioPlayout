//! Porte de `Migration/ScreenSlotConverter.cs`.

use std::collections::HashMap;
use std::fmt;

use radio_contracts::text::{eq_ignore_case, is_blank, upper};
use radio_contracts::{ClockDto, ClockSlotDto, ClockSlotKind, DateTime, LogListDto};
use radio_server_data::{AdCampaign, RadioDb, Station, params};
use radio_server_encoders::BoxFuture;

use super::{MairListMapping, MairListSnapshot, MairListSource, MlSubplaylist, MlTemplate, parse_long, parse_xml, slug};
use crate::error::{CoreError, Result};
use crate::grid_time::find_time_zone;

/// Ce que cette conversion demande a la programmation : les methodes du meme nom de `SchedulingService`.
pub trait ScreenClocks: Send + Sync {
    /// Listes de log de la station, la principale comprise.
    fn lists(&self, station_id: i32) -> BoxFuture<'_, Result<Vec<LogListDto>>>;
    fn clocks(&self, station_id: i32) -> BoxFuture<'_, Result<Vec<ClockDto>>>;
    fn save_clock<'a>(&'a self, clock: &'a ClockDto) -> BoxFuture<'a, Result<()>>;
}

/// Ce que la mise en place des creneaux Ecran a fait (ou ferait, en simulation) : une ligne par creneau touche, par horloge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScreenSlotReport {
    pub dry_run: bool,
    pub main_clocks: usize,
    pub converted: usize,
    pub added: usize,
    pub clocks_changed: usize,
    pub already_equipped: usize,
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

impl ScreenSlotReport {
    pub fn summary(&self) -> String {
        let s = |n: usize| if n > 1 { "s" } else { "" };
        let x = |n: usize| if n > 1 { "x" } else { "" };
        let (main, changed, converted, added, equipped) = (
            self.main_clocks,
            self.clocks_changed,
            self.converted,
            self.added,
            self.already_equipped,
        );
        format!(
            "{main} horloge{} principale{} · {changed} modifiée{} · {converted} écran{} pub converti{} en créneau Écran · {added} créneau{} Écran \
             ajouté{} depuis mAirList · {equipped} déjà dotée{}{}",
            s(main),
            s(main),
            s(changed),
            s(converted),
            s(converted),
            x(added),
            s(added),
            s(equipped),
            if self.dry_run { " (simulation : rien n'est écrit)" } else { "" }
        )
    }
}

impl fmt::Display for ScreenSlotReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for line in &self.lines {
            writeln!(f, "{line}")?;
        }
        for warning in &self.warnings {
            writeln!(f, "  ! {warning}")?;
        }
        f.write_str(&self.summary())
    }
}

/// Creneaux Ecran dans les horloges principales (complement ADR-0011 du 2026-09-30, ecrans dans l'heure ; ADR-0032) :
/// 1. un creneau « Écran pub » (AdBreak) de la liste principale, sans aucune campagne qui reserve la liste principale, devient un creneau Ecran vers la
///    liste separee dont la minute correspond (liste inseree a H+15, sinon code ECRAN15 ; prefixe reglable par la correspondance), en gardant son heure
///    (`offset_ms`) et son timing ;
/// 2. avec la base mAirList d'origine : une horloge importee de mAirList (code = nom du modele d'heure) sans aucun creneau Ecran recoit un creneau Ecran
///    a la place de chacun de ses AllFromSubPlaylist d'origine, apres le creneau issu de l'element qui le precedait (enchaine, comme dans mAirList).
///
/// Les autres creneaux ne changent pas ; une horloge deja dotee d'un creneau Ecran n'est pas touchee (ni conversion, ni ajout). Tout est ecrit dans le
/// rapport.
pub struct ScreenSlotConverter<'a> {
    db: &'a RadioDb,
    clocks: &'a dyn ScreenClocks,
}

impl<'a> ScreenSlotConverter<'a> {
    pub fn new(db: &'a RadioDb, clocks: &'a dyn ScreenClocks) -> Self {
        ScreenSlotConverter { db, clocks }
    }

    /// `source` : base mAirList d'origine (`None` : conversion des AdBreak seulement). `mapping` : correspondance mAirList (listes d'ecran imposees,
    /// prefixe des codes).
    pub async fn run(
        &self,
        station_id: i32,
        source: Option<&dyn MairListSource>,
        dry_run: bool,
        mapping: &MairListMapping,
    ) -> Result<ScreenSlotReport> {
        let mut report = ScreenSlotReport {
            dry_run,
            ..Default::default()
        };
        let mut lists = self.clocks.lists(station_id).await?;
        lists.retain(|l| !l.is_main());
        let mut clocks = self.clocks.clocks(station_id).await?;
        clocks.retain(|c| c.log_list_id == LogListDto::MAIN_ID);
        report.main_clocks = clocks.len();
        let main_bookings = self.has_main_list_bookings(station_id).await?;
        if main_bookings {
            report.warnings.push(
                "des campagnes en cours réservent la liste principale : ses créneaux Écran pub (AdBreak) sont gardés tels quels".to_owned(),
            );
        }
        let snapshot = match source {
            Some(source) => Some(source.load().await?),
            None => None,
        };
        let templates = snapshot.as_ref().map(|s| {
            // Le premier de deux modeles de meme code l'emporte.
            let by_code = s.templates.iter().rev().map(|t| (slug(&t.name, 32), t));
            (s, by_code.collect::<HashMap<_, _>>())
        });

        for mut clock in clocks {
            let title = format!("{} « {} »", clock.code, clock.name);
            clock.slots.sort_by_key(|s| s.position);
            // Horloge deja dotee d'un creneau Ecran (a la main, ou par un passage precedent) : on n'y touche pas du tout.
            if clock.slots.iter().any(|s| s.kind == ClockSlotKind::ListInsert) {
                report.already_equipped += 1;
                report.lines.push(title);
                report.lines.push("  = déjà dotée d'un créneau Écran : inchangée".to_owned());
                continue;
            }
            let mut lines = Vec::new();
            let converted = convert_ad_breaks(&mut clock.slots, &lists, main_bookings, mapping, &mut lines);
            let mut added = 0;

            // Positions des AllFromSubPlaylist d'origine (horloge importee de mAirList, sans creneau Ecran).
            if let Some((snapshot, by_code)) = &templates {
                match by_code.get(&upper(&clock.code)) {
                    Some(_) if converted > 0 => {
                        lines.push("  = créneaux Écran en place après conversion : positions mAirList non ajoutées".to_owned());
                    }
                    Some(template) => {
                        let positions = screen_positions(template, snapshot);
                        added = add_screens(&mut clock, &positions, &lists, mapping, &mut lines, &mut report.warnings);
                    }
                    None if converted == 0 => lines.push("  = horloge sans modèle mAirList du même nom : inchangée".to_owned()),
                    None => {}
                }
            }
            if converted + added > 0 {
                report.clocks_changed += 1;
                report.converted += converted;
                report.added += added;
                if !dry_run {
                    for (i, slot) in clock.slots.iter_mut().enumerate() {
                        slot.position = i as i32;
                    }
                    self.clocks.save_clock(&clock).await?;
                }
            }
            if !lines.is_empty() {
                report.lines.push(title);
                report.lines.append(&mut lines);
            }
        }
        tracing::info!("Créneaux Écran station {station_id} : {}", report.summary());
        Ok(report)
    }

    /// Une campagne active et pas terminee reserve-t-elle la liste principale (ecran 0) ?
    async fn has_main_list_bookings(&self, station_id: i32) -> Result<bool> {
        let mut db = self.db.context();
        let station = db.query::<Station>().filter("`Id` = ?", params![station_id]).first().await?;
        let station = station.ok_or_else(|| CoreError::argument(format!("Station #{station_id} inconnue")))?;
        let today = DateTime::utc_now().in_zone(find_time_zone(Some(&station.time_zone))).date();
        let booked = db
            .query::<AdCampaign>()
            .filter(
                "`StationId` = ? AND `IsActive` AND `EndDate` >= ? AND EXISTS (SELECT 1 FROM `AdCampaignSlots` AS `s` \
                 WHERE `s`.`AdCampaignId` = `AdCampaigns`.`Id` AND `s`.`LogListId` = ?)",
                params![station_id, today, LogListDto::MAIN_ID],
            )
            .any()
            .await?;
        Ok(booked)
    }
}

/// Ecran pub de liste principale sans campagne → creneau Ecran vers la liste de sa minute. Rend le nombre de creneaux changes.
fn convert_ad_breaks(
    slots: &mut [ClockSlotDto],
    lists: &[LogListDto],
    main_bookings: bool,
    mapping: &MairListMapping,
    lines: &mut Vec<String>,
) -> usize {
    let mut converted = 0;
    for i in 0..slots.len() {
        let slot = &slots[i];
        if slot.kind != ClockSlotKind::AdBreak {
            continue;
        }
        let at = if slot.timing != 0 {
            format!("{} {}", timing_text(slot.timing), clock_text(slot.offset_ms))
        } else {
            "enchaîné".to_owned()
        };
        let was = format!(
            "créneau {} « {} » (écran pub, {at})",
            i + 1,
            slot.label.as_deref().unwrap_or("Écran pub")
        );
        if main_bookings {
            lines.push(format!("  = {was} : gardé, des campagnes réservent la liste principale"));
            continue;
        }
        if slot.timing == 0 && slot.offset_ms == 0 {
            lines.push(format!("  ? {was} : sans heure, liste d'écran indéterminée : gardé tel quel"));
            continue;
        }
        let minute = slot.offset_ms / 60_000;
        let code = format!("{}{minute:02}", mapping.screen_code_prefix);
        let by_minute = lists.iter().find(|l| l.insert_offset_min == Some(minute));
        let Some(list) = by_minute.or_else(|| lists.iter().find(|l| eq_ignore_case(&l.code, &code))) else {
            lines.push(format!("  ? {was} : aucune liste d'écran à la minute {minute} : gardé tel quel"));
            continue;
        };
        if slots
            .iter()
            .any(|s| s.kind == ClockSlotKind::ListInsert && s.log_list_id == Some(list.id))
        {
            lines.push(format!(
                "  ? {was} : l'écran « {} » est déjà placé dans l'horloge : gardé tel quel",
                list.name
            ));
            continue;
        }
        let slot = &mut slots[i];
        slot.kind = ClockSlotKind::ListInsert;
        slot.log_list_id = Some(list.id);
        if is_blank(slot.label.as_deref()) || slot.label.as_deref() == Some("Écran") {
            slot.label = Some(list.name.clone());
        }
        slot.max_items = None;
        slot.media_item_id = None;
        slot.music_template_id = None;
        lines.push(format!("  ~ {was} → Écran « {} » ({}), {at}", list.name, list.code));
        converted += 1;
    }
    converted
}

/// Un creneau Ecran a chaque position d'origine. Rend le nombre de creneaux ajoutes.
fn add_screens(
    clock: &mut ClockDto,
    positions: &[ScreenPosition],
    lists: &[LogListDto],
    mapping: &MairListMapping,
    lines: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> usize {
    let mut added = 0;
    let slots = &mut clock.slots;
    for position in positions {
        let name = &position.subplaylist.name;
        let Some(list) = list_for_subplaylist(&position.subplaylist, lists, mapping) else {
            warnings.push(format!(
                "{} : sous-playlist « {name} » sans liste d'écran importée, créneau non ajouté",
                clock.code
            ));
            continue;
        };
        let Some(at) = find_anchor(slots, position) else {
            warnings.push(format!(
                "{} : position de l'écran « {} » introuvable (créneaux modifiés depuis l'import), créneau non ajouté",
                clock.code, list.name
            ));
            continue;
        };
        slots.insert(
            at,
            ClockSlotDto {
                position: at as i32,
                kind: ClockSlotKind::ListInsert,
                label: Some(name.trim().to_owned()),
                log_list_id: Some(list.id),
                ..Default::default()
            },
        );
        let after = match at.checked_sub(1).map(|before| &slots[before]) {
            Some(before) => format!(
                "après le créneau {at} « {} »",
                before.label.clone().unwrap_or_else(|| before.kind.to_string())
            ),
            None => "en tête d'horloge".to_owned(),
        };
        lines.push(format!(
            "  + Écran « {} » ({}) {after}, enchaîné (comme l'AllFromSubPlaylist de mAirList)",
            list.name, list.code
        ));
        added += 1;
    }
    added
}

fn timing_text(timing: i32) -> &'static str {
    if timing == 1 { "heure fixe" } else { "heure souple" }
}

fn clock_text(ms: i32) -> String {
    format!("{:02}:{:02}", ms / 60_000, ms / 1000 % 60)
}

/// Liste d'ecran creee par l'import pour une sous-playlist : celle du code donne par la correspondance (imposee, ou prefixe + minute lue dans le nom :
/// « Ecran pub H15 » → ECRAN15), sinon celle de meme nom, sinon la seule liste inseree a cette minute.
fn list_for_subplaylist<'l>(subplaylist: &MlSubplaylist, lists: &'l [LogListDto], mapping: &MairListMapping) -> Option<&'l LogListDto> {
    let (code, minute, _) = mapping.screen_for(subplaylist);
    let by_code = lists.iter().find(|l| eq_ignore_case(&l.code, &code));
    let by_name = || lists.iter().find(|l| eq_ignore_case(l.name.trim(), subplaylist.name.trim()));
    let by_minute = || {
        let mut at_minute = lists.iter().filter(|l| minute.is_some() && l.insert_offset_min == minute);
        at_minute.next().filter(|_| at_minute.next().is_none())
    };
    by_code.or_else(by_name).or_else(by_minute)
}

/// Signature d'un creneau issu de l'import mAirList : nature et libelle, tels que l'importateur les ecrit.
#[derive(Debug, Clone, PartialEq)]
pub struct SlotKey {
    pub kind: ClockSlotKind,
    pub label: Option<String>,
}

/// Un AllFromSubPlaylist du modele : la sous-playlist et les creneaux importes juste avant et juste apres lui (`None` en bord), chacun avec son rang
/// parmi les creneaux de meme signature.
#[derive(Debug, Clone, PartialEq)]
pub struct ScreenPosition {
    pub subplaylist: MlSubplaylist,
    pub before: Option<(SlotKey, usize)>,
    pub after: Option<(SlotKey, usize)>,
}

/// Rejoue la structure du modele d'heure comme l'importateur (ADR-0032) pour situer chaque AllFromSubPlaylist entre deux creneaux importes, designes par
/// leur nature, leur libelle et leur rang parmi les creneaux de meme signature.
pub fn screen_positions(template: &MlTemplate, snapshot: &MairListSnapshot) -> Vec<ScreenPosition> {
    let Some(doc) = parse_xml(&template.xml) else { return Vec::new() };
    let mut keys: Vec<SlotKey> = Vec::new();
    let mut pending = Vec::new();
    for e in doc.root_element().children().filter(|e| e.has_tag_name("DBTemplateItem")) {
        let class = e.attribute("Class").unwrap_or_default();
        let block = || parse_long(e.attribute("Block")).unwrap_or(1);
        let key = |kind, label: Option<String>| Some(SlotKey { kind, label });
        let key = match class {
            "StartOfHour" | "EndOfHour" => key(ClockSlotKind::Marker, e.attribute("ItemTitle").map(str::to_owned)),
            "Random" => {
                let folder = parse_long(e.attribute("Folder"));
                let folder = snapshot.folders.iter().find(|f| Some(f.idx) == folder);
                let duration: f64 = e.attribute("Duration").and_then(|d| d.trim().parse().ok()).unwrap_or(0.0);
                let kind = if duration > 0.0 { ClockSlotKind::Fill } else { ClockSlotKind::Pick };
                folder.and_then(|f| key(kind, Some(f.name.trim().to_owned())))
            }
            "Specific" => {
                let item = parse_long(e.attribute("Item"));
                let item = snapshot.items.iter().find(|i| Some(i.idx) == item);
                item.and_then(|i| key(ClockSlotKind::Item, Some(i.title.clone())))
            }
            "MusicBlock" => key(ClockSlotKind::Fill, Some(format!("Bloc {}", block()))),
            "MusicFill" => key(ClockSlotKind::Fill, Some(format!("Bloc {} (fin d'heure)", block()))),
            "Advertising" => key(ClockSlotKind::AdBreak, Some("Écran".to_owned())),
            "External" => key(ClockSlotKind::AutoHook, None),
            "AllFromSubPlaylist" | "SubPlaylistContainer" => {
                let idx = parse_long(e.attribute("SubPlaylist")).unwrap_or(0);
                if let Some(subplaylist) = snapshot.subplaylists.iter().find(|p| p.idx == idx) {
                    pending.push((subplaylist, keys.len()));
                }
                None
            }
            _ => None,
        };
        keys.extend(key);
    }
    let ranked = |at: usize| {
        let key = keys.get(at)?;
        Some((key.clone(), keys[..at].iter().filter(|k| same(k, key)).count()))
    };
    let positions = pending.into_iter().map(|(subplaylist, index)| ScreenPosition {
        subplaylist: subplaylist.clone(),
        before: index.checked_sub(1).and_then(ranked),
        after: ranked(index),
    });
    positions.collect()
}

fn same_label(a: Option<&str>, b: Option<&str>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => eq_ignore_case(a.trim(), b.trim()),
        (a, b) => a == b,
    }
}

fn same(a: &SlotKey, b: &SlotKey) -> bool {
    a.kind == b.kind && same_label(a.label.as_deref(), b.label.as_deref())
}

/// Indice d'insertion : juste apres le creneau importe qui precedait l'ecran, sinon juste avant celui qui le suivait ; `None` si aucun n'est retrouve.
pub fn find_anchor(slots: &[ClockSlotDto], position: &ScreenPosition) -> Option<usize> {
    let place = |(key, rank): &(SlotKey, usize)| {
        let matches =
            |s: &ClockSlotDto| s.kind == key.kind && (key.label.is_none() || same_label(s.label.as_deref(), key.label.as_deref()));
        let mut hits = slots.iter().enumerate().filter(|(_, s)| matches(s)).map(|(i, _)| i);
        hits.nth(*rank)
    };
    if position.before.is_none() && position.after.is_none() {
        return Some(0);
    }
    let after_previous = position.before.as_ref().and_then(place).map(|i| i + 1);
    after_previous.or_else(|| position.after.as_ref().and_then(place))
}
