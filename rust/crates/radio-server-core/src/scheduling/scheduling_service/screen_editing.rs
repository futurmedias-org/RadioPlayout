//! Ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17) et heure libre.

use chrono::TimeDelta;
use radio_audio::TimeSpan;
use radio_automation::EntryTiming;
use radio_contracts::{DateTime, LogHourDto, ScreenMovePreviewDto, ScreenMoveTiming, TimeZone, media_delete_rules, screen_blocks};
use radio_server_data::{LogEntryRow, LogHourRow, LogList, RadioDbContext, Station, params};

use super::SchedulingService;
use super::log_editing::{
    Author, Edit, EditRequest, EditTarget, Mutation, lines, manual_note, remove_line, strip_free_hour_times, tolerance,
};
use super::screens::{MAIN, SCREEN_LINE_NOTE_DETAIL, SCREEN_REMOVED_NOTE_DETAIL, load_screens, station_rules};
use super::stored_hour::StoredHour;
use crate::error::CoreError;
use crate::grid_time::{find_time_zone, floor_hour};
use crate::scheduling::dotnet::{dm, fmt_ms, hm, hms};
use crate::scheduling::error::{Result, SchedulingError};
use crate::scheduling::log_generator::{HourTiming, PlannedEntry};
use crate::scheduling::scheduling_mapping as mapping;
use crate::scheduling::screen_reservation::{ScreenBreak, screen_integration};

/// Ce que « Retirer l'écran de cette heure » a fait.
#[derive(Debug, Clone)]
pub struct ScreenRemoval {
    /// L'heure principale a jour.
    pub hour: LogHourDto,
    pub screen_name: String,
    /// Les lignes retirees (« Artiste - Titre »).
    pub removed: Vec<String>,
}

/// Ce que « Retirer de l'écran » a fait.
#[derive(Debug, Clone)]
pub struct ScreenLineRemoval {
    /// L'heure principale a jour.
    pub hour: LogHourDto,
    pub screen_name: String,
    /// La ligne retiree (« Artiste - Titre »).
    pub removed: String,
    pub campaign: Option<String>,
    /// L'ecran est vide ensuite.
    pub screen_emptied: bool,
}

/// Une heure principale et la liste d'un de ses ecrans.
struct ScreenInHour {
    hour: DateTime,
    name: String,
    /// « 13 h »
    label: String,
}

const ONE_HOUR: &str = "`StationId` = ? AND `LogListId` = ? AND `HourStartUtc` = ?";

fn is_over(hour: DateTime, now_utc: DateTime) -> bool {
    hour + TimeDelta::hours(1) <= now_utc
}

async fn time_zone(db: &mut RadioDbContext, station_id: i32) -> Result<TimeZone> {
    let zone = db
        .query::<Station>()
        .filter("`Id` = ?", params![station_id])
        .column::<String>("`TimeZone`")
        .await?;
    Ok(find_time_zone(zone.as_deref()))
}

/// « 13 h »
fn hour_label(hour: DateTime, tz: TimeZone) -> String {
    format!("{} h", hour.in_zone(tz).naive().format("%H"))
}

/// Campagne d'une ligne placee par une reservation (libelle de source « PUB · {campagne} », `log_generator`), sinon `None`.
pub(crate) fn campaign_of(source_label: Option<&str>) -> Option<&str> {
    source_label?.strip_prefix("PUB · ").filter(|c| !c.is_empty())
}

/// Note d'information dans l'heure d'un ecran vide par un geste de retrait ; lue par le recalcul de l'heure principale.
fn add_screen_removed_note(edit: &mut Edit<'_>, by: &str) {
    let at = edit.now_utc.in_zone(edit.ctx.time_zone());
    let message = format!(
        "Écran retiré de l'heure à la main le {} à {} par {by} : il ne passera pas à cette heure.",
        dm(at),
        hm(at)
    );
    let hour = edit.hour.hour_start_utc;
    add_note(edit.hour, hour, message, format!("{SCREEN_REMOVED_NOTE_DETAIL} · {by}"));
}

/// `at` : l'heure de la note, telle qu'elle est ecrite dans le JSON (`Z` ou non, selon d'ou elle vient, comme le C#).
fn add_note(hour: &mut LogHourRow, at: DateTime, message: String, detail: String) {
    let mut notes = mapping::conflicts_from_json(&hour.conflicts_json);
    notes.push(manual_note(at, message, detail));
    hour.conflicts_json = mapping::conflicts_to_json(&notes);
}

/// Retrait d'une ligne d'un ecran integre, designee par sa copie dans l'heure principale.
struct RemoveScreenLine<'a> {
    station_id: i32,
    list_id: i32,
    /// La copie, dans l'heure principale.
    entry_id: i64,
    screen: &'a ScreenInHour,
    by: &'a str,
    removed: String,
    campaign: Option<String>,
    emptied: bool,
}

impl Mutation for RemoveScreenLine<'_> {
    type Error = SchedulingError;

    async fn apply(&mut self, edit: &mut Edit<'_>) -> Result<(), SchedulingError> {
        let ScreenInHour { hour, name, label } = self.screen;
        // Lu dans la transaction, apres la prise des deux heures : ce que le chargeur verrait.
        let copies = "`StationId` = ? AND `ScreenListId` = ? AND `LogHourId` IN (SELECT `Id` FROM `LogHours` WHERE `StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ?)";
        let copies = edit
            .db
            .query::<LogEntryRow>()
            .filter(copies, params![self.station_id, self.list_id, self.station_id, *hour])
            .order_by("`Position`")
            .to_list()
            .await?;
        let k = copies.iter().position(|e| e.id == self.entry_id);
        let k = k.ok_or_else(|| {
            CoreError::NotFound(format!(
                "Cette ligne n'est plus dans l'écran « {name} » de {label} : relisez l'heure."
            ))
        })?;
        let copies: Vec<PlannedEntry> = copies.iter().map(|r| PlannedEntry::from_row(r, None)).collect();
        if !screen_integration::same_content(copies.iter(), edit.list) {
            return Err(CoreError::invalid(format!(
                "L'écran « {name} » de {label} a changé depuis la dernière mise à jour de l'heure : relisez l'heure, puis recommencez."
            ))
            .into());
        }
        let gone = remove_line(edit.list, k);
        self.removed = media_delete_rules::label(Some(&gone.artist), Some(&gone.title));
        self.campaign = campaign_of(gone.source_label.as_deref()).map(str::to_owned);
        self.emptied = edit.list.is_empty();
        if self.emptied {
            add_screen_removed_note(edit, self.by); // dernier spot : comme « Retirer l'écran de cette heure »
        }
        // Note gardee dans l'heure de l'ecran (audit lisible au poste) : la reservation reste, ce passage ne sera pas diffuse.
        let at = edit.now_utc.in_zone(edit.ctx.time_zone());
        let (campaign, outcome) = match &self.campaign {
            Some(c) => (
                format!(" (campagne « {c} »)"),
                "la réservation de la campagne reste, ce passage ne sera pas diffusé.",
            ),
            None => (String::new(), "il ne sera pas diffusé."),
        };
        let message = format!(
            "« {} »{campaign} retiré de l'écran depuis l'heure le {} à {} par {} : {outcome}",
            self.removed,
            dm(at),
            hm(at),
            self.by
        );
        let item = gone.media_item_id.map_or_else(|| "-".to_owned(), |id| id.to_string());
        add_note(
            edit.hour,
            *hour,
            message,
            format!("{SCREEN_LINE_NOTE_DETAIL} · rang {} · élément n° {item}", k + 1),
        );
        Ok(())
    }
}

/// La coupure que l'heure fixe d'un ecran deplace ferait dans la ligne d'avant.
struct Cut {
    title: String,
    ms: i32,
    text: String,
}

/// Ce que deplacer un ecran fait de son heure fixe.
struct ScreenMove {
    fixed_time_utc: Option<DateTime>,
    /// Rang de la ligne qui en herite.
    heir: Option<usize>,
    cut: Option<Cut>,
}

/// Deplace le bloc de l'ecran dans `list` (heure fixe passee a la ligne qui prend sa place, ou retiree) et mesure, a blanc, la coupure que ce repere ferait :
/// depart naturel de la ligne heritiere (lignes enchainees, sans son repere) moins l'instant du repere, au-dela de la tolerance de l'heure. Seule une heure fixe
/// coupe ; une heure souple attend.
fn plan_screen_move(
    list: &mut Vec<PlannedEntry>,
    list_id: i32,
    position: i32,
    screen: &ScreenInHour,
    tolerance: TimeSpan,
    tz: TimeZone,
) -> Result<ScreenMove> {
    let ScreenInHour { hour, name, label } = screen;
    let of_screen = |e: &PlannedEntry| e.screen_list_id;
    let at = screen_blocks::lines(list, list_id, of_screen);
    let Some(&start) = at.first() else {
        return Err(CoreError::NotFound(format!(
            "L'écran « {name} » n'est plus dans l'heure de {label} : relisez l'heure."
        )));
    };
    if !screen_blocks::is_contiguous(list, list_id, of_screen) {
        return Err(CoreError::invalid(format!(
            "Les lignes de l'écran « {name} » ne se suivent plus dans l'heure de {label} : relisez l'heure."
        )));
    }
    let mut block: Vec<PlannedEntry> = list.drain(start..start + at.len()).collect();
    let position = position.max(0) as usize;
    let dest = screen_blocks::snap(list, position, of_screen, position <= start);
    let (timing, fixed) = (block[0].timing, block[0].fixed_time_utc);
    let mut heir = None;
    if dest != start && timing != EntryTiming::Normal {
        if super::log_editing::hand_time_over(list, start, timing, fixed) {
            heir = Some(if dest < start { start + block.len() } else { start });
        }
        block[0].timing = EntryTiming::Normal;
        block[0].fixed_time_utc = None;
    }
    list.splice(dest..dest, block);
    let mut plan = ScreenMove {
        fixed_time_utc: fixed.filter(|_| timing != EntryTiming::Normal),
        heir,
        cut: None,
    };
    let (Some(i), Some(fixed)) = (heir.filter(|i| *i > 0 && timing == EntryTiming::Hard), fixed) else {
        return Ok(plan);
    };
    // A blanc : la ligne heritiere sans son repere, toutes enchainees ; ou partirait-elle ?
    let mut dry = list.clone();
    dry[i].timing = EntryTiming::Normal;
    dry[i].fixed_time_utc = None;
    HourTiming::new(*hour, tolerance).tz(tz).apply(&mut dry, &mut Vec::new());
    let cut = (dry[i].scheduled_at_utc - fixed).num_milliseconds();
    if cut <= tolerance.ticks() / TimeSpan::TICKS_PER_MILLISECOND {
        return Ok(plan);
    }
    let label = |e: &PlannedEntry| media_delete_rules::label(Some(&e.artist), Some(&e.title));
    let (title, heir) = (label(&list[i - 1]), label(&list[i]));
    let text = format!(
        "L'écran « {name} » déplacé, son heure fixe de {} reste au même instant sur « {heir} » : elle couperait « {title} » de {}. Choisissez de garder l'heure fixe (coupure) ou de la rendre souple (pas de coupure).",
        hms(fixed.in_zone(tz)),
        fmt_ms(cut)
    );
    plan.cut = Some(Cut {
        title,
        ms: cut.min(i32::MAX.into()) as i32,
        text,
    });
    Ok(plan)
}

impl SchedulingService {
    /// Heure libre (contrat 1.29, complement ADR-0011 du 2026-11-16) : l'heure principale planifiee passera en entier. Marquee, ses heures fixes et souples
    /// internes sont retirees (sa premiere ligne garde son top) ; demarquee, elle redevient une heure ordinaire, les heures retirees ne reviennent pas. Son conflit de
    /// duree devient une information. Edition auditee comme les autres (version, auteur, poste). Refus : heure chargee dans la playlist d'antenne
    /// ([`SchedulingError::LoadedHourFree`]), ou passee ; heure pas encore generee. Deja dans l'etat demande : rien n'est ecrit.
    pub async fn set_hour_free(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        is_free: bool,
        now_utc: DateTime,
        author: Author<'_>,
    ) -> Result<LogHourDto, SchedulingError> {
        let h = floor_hour(hour_start_utc);
        let mut db = self.db.context();
        let row = db
            .query::<LogHourRow>()
            .filter(ONE_HOUR, params![station_id, MAIN, h])
            .include()
            .first()
            .await?;
        let row = row.ok_or_else(|| CoreError::argument("Cette heure n'est pas encore générée : générez la programmation d'abord."))?;
        let label = hour_label(h, time_zone(&mut db, station_id).await?);
        let verb = if is_free { "marquée" } else { "démarquée" };
        // Chargee : la station qui tient la playlist s'en charge (`LogLoader::set_loaded_hour_free`, contrat 1.31) ; sans elle, le refus d'avant.
        if row.state == 1 {
            return Err(SchedulingError::LoadedHourFree(format!(
                "L'heure de {label} est déjà chargée dans la playlist d'antenne : elle ne peut plus être {verb} heure libre."
            )));
        }
        if is_over(h, now_utc) {
            return Err(CoreError::invalid(format!(
                "L'heure de {label} est passée : elle ne peut plus être {verb} heure libre."
            ))
            .into());
        }
        if row.is_free == is_free {
            return Ok(mapping::log_hour_dto(&row));
        }
        // L'heure suivante deja chargee (« Charger une heure » en avance) : son chargement n'a pas pu tenir compte de l'heure libre. Refus plutot qu'un recalage d'une
        // heure que l'operateur a placee lui-meme.
        let next = "`StationId` = ? AND `LogListId` = 0 AND `HourStartUtc` = ? AND `State` = 1";
        if is_free
            && db
                .query::<LogHourRow>()
                .filter(next, params![station_id, h + TimeDelta::hours(1)])
                .any()
                .await?
        {
            return Err(CoreError::invalid(format!(
                "L'heure qui suit celle de {label} est déjà chargée dans la playlist d'antenne : {label} ne peut plus être marquée heure libre. Retirez d'abord l'heure suivante de la playlist (elle reviendra à son heure), puis marquez celle-ci."
            ))
            .into());
        }
        drop(db);
        // L'edition retire ensuite les heures fixes internes d'une heure libre et recalcule sa duree.
        let mut mark = lines(|edit| {
            edit.hour.is_free = is_free;
            Ok(())
        });
        self.edit(station_id, EditRequest::new(main_hour(h), author), &mut mark).await
    }

    /// « Retirer l'écran de cette heure » (toute heure planifiee, libre ou non) : l'heure de l'ecran `list_id` est videe dans sa liste (edition « modifiée à la
    /// main », comme l'editeur de l'ecran) ; le reste suit par le chemin habituel : les copies de l'ecran quittent l'heure principale, son heure n'est plus integree, son
    /// evenement InsertList n'insere plus rien et le temps qui lui etait reserve est rendu. Vider seulement les copies de l'heure principale ne suffirait pas :
    /// l'ecran serait rendu a son evenement et reviendrait. Les autres heures de l'ecran et les campagnes ne changent pas (la reservation d'un spot retire reste, le
    /// releve compte un passage de moins). Refus : heure principale chargee ou passee, ecran deja passe a l'antenne. Ecran deja vide : rien n'est ecrit.
    pub async fn remove_screen_from_hour(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        now_utc: DateTime,
        author: Author<'_>,
    ) -> Result<ScreenRemoval, SchedulingError> {
        let h = floor_hour(hour_start_utc);
        let mut db = self.db.context();
        let name = screen_name(&mut db, station_id, list_id).await?;
        let label = hour_label(h, time_zone(&mut db, station_id).await?);
        let main = db
            .query::<LogHourRow>()
            .filter(ONE_HOUR, params![station_id, MAIN, h])
            .column::<i32>("`State`")
            .await?;
        let main = main.ok_or_else(|| CoreError::argument(format!("L'heure de {label} n'est pas encore générée.")))?;
        if is_over(h, now_utc) {
            return Err(CoreError::invalid(format!("L'heure de {label} est passée.")).into());
        }
        let screen = StoredHour::first(db.query::<LogHourRow>().filter(ONE_HOUR, params![station_id, list_id, h])).await?;
        let state = screen.as_ref().map(|s| s.hour.state);
        if main == 1 {
            let rest = if state == Some(screen_integration::INTEGRATED_STATE) {
                format!("les lignes de l'écran « {name} » y sont déjà, retirez-les de la playlist d'antenne.")
            } else {
                format!(
                    "l'écran « {name} » ne se retire plus d'ici. S'il y est déjà inséré par son événement, retirez ses lignes de la playlist d'antenne."
                )
            };
            return Err(CoreError::invalid(format!("L'heure de {label} est déjà chargée dans la playlist d'antenne : {rest}")).into());
        }
        if state == Some(1) {
            return Err(CoreError::invalid(format!(
                "L'écran « {name} » de {label} est déjà passé à l'antenne (inséré par son événement) : il ne peut plus être retiré de l'heure."
            ))
            .into());
        }
        drop(db);
        let lines_of = |s: &StoredHour| {
            s.lines
                .iter()
                .map(|e| media_delete_rules::label(Some(&e.artist), Some(&e.title)))
                .collect::<Vec<_>>()
        };
        let removed = screen.as_ref().map(lines_of).unwrap_or_default();
        // Ecran et heure principale ecrits d'un seul tenant : le chargeur ne peut plus charger l'heure entre les deux.
        if !removed.is_empty() {
            let mut clear = lines(|edit| {
                edit.list.clear();
                add_screen_removed_note(edit, author.name());
                Ok(())
            });
            self.edit(station_id, from_main(h, list_id, author), &mut clear).await?;
        }
        let hour = self.main_hour(station_id, h).await?;
        tracing::info!(
            "Écran {name} retiré de l'heure {} UTC par {} : {} ligne(s)",
            hm(h),
            author.name(),
            removed.len()
        );
        Ok(ScreenRemoval {
            hour,
            screen_name: name,
            removed,
        })
    }

    /// Retire une ligne (un spot) d'un ecran integre depuis l'heure principale, sans passer par la liste de l'ecran. `entry_id` est la copie dans l'heure principale ;
    /// la ligne retiree dans l'heure de l'ecran est celle du MEME RANG (jamais une recherche par element : un spot peut figurer deux fois), apres verification que les
    /// copies sont a jour : l'ordre des copies et de l'heure d'ecran reste identique, le rapprochement du chargeur (copie k = ligne k, facturation) reste juste.
    /// Ecran et heure principale sont ecrits d'un seul tenant ; les deux passent « modifiées à la main ». Une heure fixe portee par la ligne passe a la suivante. La
    /// reservation de la campagne reste (le releve compte un passage de moins) ; une note est posee dans l'heure de l'ecran. Refus : 400 heure principale absente ;
    /// 404 copie absente ou d'un autre ecran ; 409 heure passee ou chargee, ecran deja passe a l'antenne, copies differentes de l'ecran.
    pub async fn remove_screen_line_from_hour(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        entry_id: i64,
        now_utc: DateTime,
        author: Author<'_>,
    ) -> Result<ScreenLineRemoval, SchedulingError> {
        let screen = self.screen_in_hour(station_id, hour_start_utc, list_id, now_utc, "retiré").await?;
        let mut remove = RemoveScreenLine {
            station_id,
            list_id,
            entry_id,
            screen: &screen,
            by: author.name(),
            removed: String::new(),
            campaign: None,
            emptied: false,
        };
        self.edit(station_id, from_main(screen.hour, list_id, author), &mut remove).await?;
        let RemoveScreenLine {
            removed,
            campaign,
            emptied,
            ..
        } = remove;
        let hour = self.main_hour(station_id, screen.hour).await?;
        tracing::info!(
            "Ligne « {removed} » retirée de l'écran {} depuis l'heure {} UTC par {}",
            screen.name,
            hm(screen.hour),
            author.name()
        );
        Ok(ScreenLineRemoval {
            hour,
            screen_name: screen.name,
            removed,
            campaign,
            screen_emptied: emptied,
        })
    }

    /// Deplace un ecran integre entier dans son heure principale, habillage compris : son bloc (lignes consecutives de l'ecran, `screen_blocks`) va a `position`
    /// (indice dans les lignes sans le bloc), ramene au bord d'un autre ecran s'il tombe au milieu (avant lui en remontant, apres en descendant : un ecran ne se
    /// coupe pas). L'heure de l'ecran ne change pas (meme ordre de ses lignes : rapprochement du chargeur intact). L'heure fixe ou souple de l'ecran reste au meme
    /// instant : la ligne ordinaire qui prend sa place en herite, comme pour une ligne deplacee ; sans elle, l'heure est retiree (jamais un repere au mauvais
    /// endroit). Si cette heure fixe heritee couperait la ligne d'avant, `timing` decide : [`ScreenMoveTiming::Ask`] refuse ([`SchedulingError::ScreenMoveCut`],
    /// rien n'est ecrit), [`ScreenMoveTiming::KeepFixed`] garde la coupure, [`ScreenMoveTiming::MakeSoft`] rend l'heure souple (pas de coupure).
    /// `expected_version` : version de l'heure lue par le poste (409 si elle a change). Refus : 400 heure absente, 404 ecran plus dans l'heure, 409 heure passee ou
    /// chargee, lignes de l'ecran separees.
    #[allow(clippy::too_many_arguments)]
    pub async fn move_screen_in_hour(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
        expected_version: Option<i32>,
        now_utc: DateTime,
        author: Author<'_>,
        timing: ScreenMoveTiming,
    ) -> Result<LogHourDto, SchedulingError> {
        let screen = self.screen_in_hour(station_id, hour_start_utc, list_id, now_utc, "déplacé").await?;
        let request = EditRequest {
            expected_version,
            ..EditRequest::new(main_hour(screen.hour), author)
        };
        let mut shift = lines(|edit| {
            let tolerance = edit.ctx.generation.tolerance();
            let tz = edit.ctx.time_zone();
            let plan = plan_screen_move(edit.list, list_id, position, &screen, tolerance, tz)?;
            let Some((cut, heir)) = plan.cut.zip(plan.heir) else {
                return Ok(());
            };
            match timing {
                ScreenMoveTiming::Ask => return Err(SchedulingError::ScreenMoveCut(cut.text)),
                ScreenMoveTiming::MakeSoft => edit.list[heir].timing = EntryTiming::Soft,
                ScreenMoveTiming::KeepFixed | ScreenMoveTiming::Unknown(_) => {}
            }
            Ok(())
        });
        self.edit(station_id, request, &mut shift).await
    }

    /// Apercu d'un deplacement d'ecran, sans rien ecrire : place finale, heure fixe de l'ecran, ligne qui en heriterait et la coupure qu'elle ferait (meme calcul
    /// que [`move_screen_in_hour`](Self::move_screen_in_hour)). Memes refus que lui (sauf la version, non verifiee ici).
    pub async fn preview_screen_move(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        position: i32,
        now_utc: DateTime,
    ) -> Result<ScreenMovePreviewDto> {
        let screen = self.screen_in_hour(station_id, hour_start_utc, list_id, now_utc, "déplacé").await?;
        let mut db = self.db.context();
        let row = StoredHour::first(db.query::<LogHourRow>().filter(ONE_HOUR, params![station_id, MAIN, screen.hour])).await?;
        let row = row.ok_or_else(|| CoreError::argument(format!("L'heure de {} n'est pas encore générée.", screen.label)))?;
        let tz = time_zone(&mut db, station_id).await?;
        let rules = station_rules(&mut db, station_id).await?;
        let mut list = row.planned(None);
        if row.hour.is_free {
            strip_free_hour_times(&mut list);
        }
        let plan = plan_screen_move(&mut list, list_id, position, &screen, tolerance(rules.hour_tolerance_sec), tz)?;
        let (cut_title, cut_ms) = plan.cut.map_or((None, 0), |c| (Some(c.title), c.ms));
        Ok(ScreenMovePreviewDto {
            position: list.iter().position(|e| e.screen_list_id == Some(list_id)).map_or(-1, |i| i as i32),
            fixed_time_utc: plan.fixed_time_utc,
            heir: plan
                .heir
                .map(|i| media_delete_rules::label(Some(&list[i].artist), Some(&list[i].title))),
            cut_title,
            cut_ms,
        })
    }

    /// Ecrans pub que leur evenement inserera encore dans l'heure principale `hour_start_utc` (heure libre) : ni integres a l'heure (creneau Ecran), ni deja inseres
    /// (heure d'ecran chargee), tir a venir apres `now_utc`. Meme planification que la duree de l'heure (`screen_planner`) : la fin projetee d'une heure libre les
    /// compte comme l'antenne les jouera.
    pub async fn screens_to_come(&self, station_id: i32, hour_start_utc: DateTime, now_utc: DateTime) -> Result<Vec<ScreenBreak>> {
        let h = floor_hour(hour_start_utc);
        let mut db = self.db.context();
        if !db.query::<LogList>().filter("`StationId` = ?", params![station_id]).any().await? {
            return Ok(Vec::new());
        }
        let tz = time_zone(&mut db, station_id).await?;
        let screens = load_screens(&mut db, station_id, tz, &[h]).await?;
        let copies = "SELECT DISTINCT e.`ScreenListId` FROM `LogEntries` e JOIN `LogHours` h ON h.`Id` = e.`LogHourId` WHERE e.`StationId` = ? AND e.`ScreenListId` IS NOT NULL AND h.`LogListId` = 0 AND h.`HourStartUtc` = ?";
        let mut placed = db.rows::<i32>(copies, &params![station_id, h]).await?;
        let inserted = "`StationId` = ? AND `LogListId` <> 0 AND `HourStartUtc` = ? AND `State` = 1";
        placed.extend(
            db.query::<LogHourRow>()
                .filter(inserted, params![station_id, h])
                .columns::<i32>("`LogListId`")
                .await?,
        );
        let mut screens = screens.for_hour(h, &placed);
        screens.retain(|b| h.add_ms(b.offset_ms.into()) > now_utc);
        Ok(screens)
    }

    /// Gardes communes des gestes sur un ecran depuis l'heure principale : heure, nom de l'ecran, libelle de l'heure.
    async fn screen_in_hour(
        &self,
        station_id: i32,
        hour_start_utc: DateTime,
        list_id: i32,
        now_utc: DateTime,
        verb: &str,
    ) -> Result<ScreenInHour> {
        let hour = floor_hour(hour_start_utc);
        let mut db = self.db.context();
        let name = screen_name(&mut db, station_id, list_id).await?;
        let label = hour_label(hour, time_zone(&mut db, station_id).await?);
        let main = db
            .query::<LogHourRow>()
            .filter(ONE_HOUR, params![station_id, MAIN, hour])
            .column::<i32>("`State`")
            .await?;
        let main = main.ok_or_else(|| CoreError::argument(format!("L'heure de {label} n'est pas encore générée.")))?;
        if is_over(hour, now_utc) {
            return Err(CoreError::invalid(format!(
                "L'heure de {label} est passée : l'écran « {name} » ne peut plus y être {verb}."
            )));
        }
        if main == 1 {
            return Err(CoreError::invalid(format!(
                "L'heure de {label} est déjà chargée dans la playlist d'antenne : l'écran « {name} » s'y modifie dans la playlist (écran Antenne)."
            )));
        }
        let state = db
            .query::<LogHourRow>()
            .filter(ONE_HOUR, params![station_id, list_id, hour])
            .column::<i32>("`State`")
            .await?;
        match state {
            None => Err(CoreError::NotFound(format!(
                "L'écran « {name} » n'a pas d'heure à {label} : relisez l'heure."
            ))),
            Some(1) => Err(CoreError::invalid(format!(
                "L'écran « {name} » de {label} est déjà passé à l'antenne (inséré par son événement) : il ne peut plus être {verb}."
            ))),
            Some(_) => Ok(ScreenInHour { hour, name, label }),
        }
    }

    async fn main_hour(&self, station_id: i32, hour: DateTime) -> Result<LogHourDto> {
        self.hour(station_id, hour, MAIN)
            .await?
            .ok_or_else(|| CoreError::argument("Heure principale introuvable."))
    }
}

fn main_hour(hour_start_utc: DateTime) -> EditTarget {
    EditTarget::Hour {
        hour_start_utc,
        log_list_id: MAIN,
    }
}

/// Geste fait depuis l'heure principale sur l'heure de son ecran.
fn from_main(hour_start_utc: DateTime, log_list_id: i32, author: Author<'_>) -> EditRequest<'_> {
    let target = EditTarget::Hour {
        hour_start_utc,
        log_list_id,
    };
    EditRequest {
        from_main_hour: true,
        ..EditRequest::new(target, author)
    }
}

async fn screen_name(db: &mut RadioDbContext, station_id: i32, list_id: i32) -> Result<String> {
    if list_id == MAIN {
        return Err(CoreError::argument("La liste principale n'est pas un écran."));
    }
    let name = db
        .query::<LogList>()
        .filter("`StationId` = ? AND `Id` = ?", params![station_id, list_id])
        .column::<String>("`Name`")
        .await?;
    name.ok_or_else(|| CoreError::argument(format!("Écran n° {list_id} inconnu.")))
}
