//! Commandes d'antenne appliquees a l'automation du serveur (`AirCommands` de `ApiServer.cs`), et la pose des voix dans sa playlist.

use indexmap::IndexSet;
use radio_automation::{
    EntryOrigin, EntryStatus, PlaylistEntry, PlayoutMode, auto_transport_lock,
    playlist_edit_rules::{self, PlaylistEdit},
};
use radio_contracts::{
    AirCommandDto, AirCommandResultDto, CuePointsDto, DateTime, DateTimeKind, InsertPosition, ItemKind, LockHolderKind, VoiceDuckDto,
    VoiceTrackDto, voice_overlay_rules,
};
use radio_server_core::{CoreError, Result};

use crate::hosting::StationRuntime;

/// Ce qui reste permis quand un studio tient l'antenne : retoucher la playlist de ce serveur.
const ALLOWED_WITH_STUDIO: &[&str] = &[
    "MakeNext",
    "Remove",
    "Move",
    "Insert",
    "Recycle",
    "SetCues",
    "ClearPlayed",
    "ClearPending",
    "RemoveHour",
    "SetOverlay",
    "ClearOverlay",
];

const NO_AUTOLOAD: &str = "chargement automatique désactivé sur ce serveur (--no-autoload)";

/// Un refus, ou le message de ce qui est fait.
type Outcome = std::result::Result<Option<String>, String>;

pub(super) fn answer(r: &StationRuntime, outcome: Outcome) -> AirCommandResultDto {
    let (accepted, message) = match outcome {
        Ok(message) => (true, message),
        Err(refusal) => (false, Some(refusal)),
    };
    AirCommandResultDto {
        accepted,
        message,
        state: Some(r.service.get_state()),
    }
}

pub(super) async fn apply(r: &StationRuntime, cmd: &AirCommandDto) -> Result<AirCommandResultDto> {
    // Verrou relu en base (l'arbitre ne le rafraichit qu'une fois par seconde) : un studio qui tient l'antenne garde la main.
    let lock = r.service.locks().get(r.station_id()).await?;
    if lock.is_held_at(DateTime::utc_now())
        && lock.holder_kind == LockHolderKind::Client
        && !ALLOWED_WITH_STUDIO.contains(&cmd.kind.as_str())
    {
        let refusal = format!(
            "L'antenne est tenue par le studio « {} » : commandes d'antenne refusées depuis la télécommande.",
            lock.holder_name.unwrap_or_default()
        );
        return Ok(answer(r, Err(refusal)));
    }
    // En AUTO, l'automation tient l'antenne seule : aucun geste de transport d'un poste ni d'un appel direct a l'API ne l'interrompt. La securite d'antenne, les
    // heures fixes et les listes d'actions appellent le moteur directement, sans passer par ici.
    if auto_transport_lock::blocks(r.service.engine().mode(), Some(&cmd.kind)) {
        return Ok(answer(r, Err(auto_transport_lock::REFUSAL.to_owned())));
    }
    match run(r, cmd).await {
        Ok(outcome) => Ok(answer(r, outcome)),
        Err(CoreError::Argument(text) | CoreError::InvalidOperation(text)) => Ok(answer(r, Err(text))),
        Err(error) => Err(error),
    }
}

async fn run(r: &StationRuntime, cmd: &AirCommandDto) -> Result<Outcome> {
    let engine = r.service.engine();
    let playlist = r.service.store().playlist();
    let refused = |text: &str| Ok(Err(text.to_owned()));
    let mut message = None;
    match cmd.kind.as_str() {
        "LoadNextHour" => {
            let Some(log) = &r.log else { return refused(NO_AUTOLOAD) };
            let (ok, text) = log.load_next_hour().await?;
            return Ok(if ok { Ok(Some(text)) } else { Err(text) });
        }
        "LoadHour" => {
            let Some(hour) = cmd.hour_utc else {
                return refused("heure manquante");
            };
            let Some(log) = &r.log else { return refused(NO_AUTOLOAD) };
            let (ok, text) = log
                .load_hour(hour.with_kind(DateTimeKind::Utc), cmd.at_current_time == Some(true))
                .await?;
            return Ok(if ok { Ok(Some(text)) } else { Err(text) });
        }
        // Nettoyage de l'historique affiche ; jamais la ligne a l'antenne ni ce qui reste a venir.
        "ClearPlayed" => {
            message = Some(match playlist.remove_played(|_| true) {
                0 => "aucun élément joué à retirer".to_owned(),
                n => format!("{n} élément(s) joué(s) retiré(s)"),
            });
        }
        // Une heure entiere quitte la playlist (contrat 1.17), la ligne a l'antenne va au bout. L'heure reste marquee chargee : elle ne revient pas seule.
        "RemoveHour" => {
            let Some(hour) = cmd.hour_utc else {
                return refused("heure manquante");
            };
            let hour = Some(hour.with_kind(DateTimeKind::Utc));
            match playlist.remove_pending(|e| e.log_hour_utc() == hour) {
                0 => return refused("aucune ligne à venir pour cette heure"),
                n => {
                    message = Some(format!(
                        "{n} élément(s) de cette heure retiré(s) ; elle ne reviendra pas d'elle-même"
                    ))
                }
            }
        }
        // Vide tout ce qui reste a venir ; l'element en cours finit. Les heures a venir retirees reviennent a leur heure (H:45).
        "ClearPending" => {
            let hours: IndexSet<DateTime> =
                playlist.with(|list| list.iter().filter(|e| e.is_pending()).filter_map(|e| e.log_hour_utc()).collect());
            let removed = playlist.clear_pending();
            let released = match &r.log {
                Some(log) if !hours.is_empty() => log.release_hours(hours).await?,
                _ => 0,
            };
            let back = match released {
                0 => String::new(),
                1 => " ; l'heure suivante reviendra à leur heure".to_owned(),
                n => format!(" ; les {n} heures suivantes reviendront à leur heure"),
            };
            message = Some(match removed {
                0 => "la playlist ne contenait plus rien à venir".to_owned(),
                n if engine.mode() == PlayoutMode::Auto => {
                    format!("{n} élément(s) retiré(s) — playlist vide : la catégorie de secours prendra le relais{back}")
                }
                n => format!("{n} élément(s) retiré(s) — playlist vide{back}"),
            });
        }
        "PlayNext" => engine.play_next(),
        "Fade" => engine.fade_current(None),
        "Stop" => engine.stop_all(),
        // Bouton STOP ou FADE d'un deck en telecommande : cette ligne seulement, et seulement si elle est a l'antenne.
        "StopEntry" | "FadeEntry" => {
            let id = cmd.entry_id.unwrap_or(-1);
            if !playlist.with(|list| list.iter().any(|e| e.id() == id && e.status() == EntryStatus::Playing)) {
                return refused("cet élément n'est pas à l'antenne");
            }
            if cmd.kind == "StopEntry" {
                engine.stop_entry(id);
            } else {
                engine.fade_entry(id, None);
            }
        }
        "Pause" => engine.pause(),
        "Unpause" => engine.resume_paused(),
        // Sauter le suivant, c'est le retirer de l'antenne : meme garde que le retrait.
        "SkipNext" => {
            let next = playlist.with(|list| list.iter().find(|e| e.is_pending()).map(|e| e.id()));
            if let Some(next) = next {
                let context = engine.edit_context();
                if let Some(refusal) = playlist_edit_rules::refusal(&playlist.snapshot(), next, PlaylistEdit::Skip, &context, 0) {
                    return Ok(Err(refusal));
                }
            }
            engine.skip_next();
        }
        "Resume" => engine.resume_at_current_time(None, false),
        "SetMode" => {
            let Some(mode) = cmd.mode else { return refused("mode manquant") };
            engine.set_mode(PlayoutMode::from_value(mode));
        }
        // Gardes du direct, jugees et appliquees sous le verrou de la playlist : rien ne passe devant une ligne qui part, ni au milieu d'un ecran.
        "MakeNext" => {
            let Some(id) = cmd.entry_id else {
                return refused(playlist_edit_rules::GONE);
            };
            let verdict = playlist_edit_rules::apply(playlist, id, PlaylistEdit::MakeNext, &engine.edit_context(), 0);
            if verdict.refusal.is_some() {
                return Ok(Err(verdict.refusal.unwrap_or_default()));
            }
            message = verdict
                .snapped
                .map(|screen| format!("placé après l'écran « {screen} » : un écran ne se coupe pas"));
        }
        "PlayNow" => {
            if !cmd.entry_id.is_some_and(|id| playlist.make_next(id)) {
                return refused("élément introuvable ou déjà joué");
            }
            engine.play_next();
        }
        // Copie remise en suivant : insertion d'un operateur au premier rang a venir, avec les memes gardes et le meme recalage que Insert.
        "Recycle" => {
            let Some(copy) = cmd.entry_id.and_then(|id| playlist.recycled_copy_of(id)) else {
                return refused("seul un élément déjà joué peut être recyclé");
            };
            message = playlist_edit_rules::apply_insert(playlist, copy, |_| 0, &engine.edit_context())
                .0
                .moved;
        }
        "Remove" => {
            let Some(id) = cmd.entry_id else {
                return refused(playlist_edit_rules::GONE);
            };
            let verdict = playlist_edit_rules::apply(playlist, id, PlaylistEdit::Remove, &engine.edit_context(), 0);
            if let Some(refusal) = verdict.refusal {
                return Ok(Err(refusal));
            }
        }
        "Move" => {
            let (Some(id), Some(index)) = (cmd.entry_id, cmd.index) else {
                return refused("déplacement refusé");
            };
            let verdict = playlist_edit_rules::apply(playlist, id, PlaylistEdit::Move, &engine.edit_context(), index);
            match verdict.refusal {
                Some(refusal) if refusal == playlist_edit_rules::GONE => return refused("déplacement refusé"),
                Some(refusal) => return Ok(Err(refusal)),
                None => {
                    message = verdict
                        .snapped
                        .map(|screen| format!("ramené au bord de l'écran « {screen} » : un écran ne se coupe pas"));
                }
            }
        }
        // L'index est recale sous le verrou de la playlist, et le message le dit. Contexte lu juste avant l'insertion, apres la lecture en base.
        "Insert" => {
            let position = InsertPosition::from_value(cmd.position.unwrap_or(1));
            let inserted = r
                .action_host
                .insert_by_operator(cmd.media_item_id, cmd.file_path.as_deref(), cmd.index, position, || {
                    engine.edit_context()
                })
                .await?;
            message = inserted.moved;
        }
        "SetCues" => {
            let (Some(id), Some(cues)) = (cmd.entry_id, &cmd.cues) else {
                return refused("ligne ou marqueurs manquants");
            };
            if let Err(refusal) = engine.update_cues(id, cues, cues.fade_out_ms) {
                return Ok(Err(refusal));
            }
        }
        // Voix posee pendant une ligne (contrat 1.6) : l'appelant a trouve le fichier dans la mediatheque du serveur.
        "SetOverlay" | "ClearOverlay" => {
            let Some(id) = cmd.entry_id else {
                return refused("ligne manquante");
            };
            let set = cmd.kind == "SetOverlay";
            if set && cmd.overlay.is_none() {
                return refused("voix manquante");
            }
            if let Err(refusal) = engine.update_overlay(id, cmd.overlay.as_ref().filter(|_| set)) {
                return Ok(Err(refusal));
            }
            message = Some(if set { "voix posée" } else { "voix retirée" }.to_owned());
        }
        kind => return Ok(Err(format!("commande inconnue : {kind}"))),
    }
    Ok(Ok(message))
}

fn voice_entry(vt: &VoiceTrackDto, duck: Option<&VoiceDuckDto>) -> PlaylistEntry {
    PlaylistEntry {
        media_item_id: Some(vt.media_item_id),
        kind: ItemKind::Voicetrack,
        title: vt.title.clone(),
        artist: "Voice track".to_owned(),
        file_path: vt.file_path.clone(),
        duration_ms: vt.duration_ms,
        cues: vt.cues.clone(),
        fade_out_ms: vt.cues.fade_out_ms.unwrap_or(300),
        note: Some("voice track".to_owned()),
        origin: EntryOrigin::Manual,
        duck: duck.map(voice_overlay_rules::normalize_duck),
        ..PlaylistEntry::default()
    }
}

/// Voix « avant B » (contrat 1.6) : inseree juste avant la ligne encore en attente. Ligne inconnue ou deja partie : la voix reste en mediatheque. Liee a B, elle
/// n'est pas recalee : refusee devant une ligne qui part, au milieu d'un ecran ou juste devant une heure fixe imminente. Rend la raison du refus.
pub(super) fn insert_before(r: &StationRuntime, next: i64, vt: &VoiceTrackDto, duck: Option<&VoiceDuckDto>) -> Option<String> {
    let mut refusal = None;
    // Lu juste avant le verrou de la playlist, jamais sous lui.
    let context = r.service.engine().edit_context();
    r.service.store().playlist().insert_at(voice_entry(vt, duck), |list| {
        let index = list.iter().position(|e| e.id() == next).filter(|i| list[*i].is_pending())?;
        refusal = playlist_edit_rules::bound_insert_refusal(list, i32::try_from(index).ok()?, &context);
        refusal.is_none().then_some(index)
    });
    refusal
}

/// Pre-jugement d'une voix apres `previous` ou avant `next`, avant l'enregistrement du WAV ; la pose rejuge sous le verrou.
pub(super) fn voice_track_refusal(r: &StationRuntime, previous: Option<i64>, next: Option<i64>) -> Option<String> {
    let list = r.service.store().playlist().snapshot();
    let target = previous.or(next)?;
    let index = list.iter().position(|e| e.id == target)?;
    // Avant une ligne deja partie : la voix est seulement enregistree.
    if previous.is_none() && !list[index].is_pending() {
        return None;
    }
    let at = index + usize::from(previous.is_some());
    playlist_edit_rules::bound_insert_refusal(&list, i32::try_from(at).ok()?, &r.service.engine().edit_context())
}

/// Insere une voix juste apres une ligne et revise les marqueurs de celle-ci si elle attend encore ; jugee et posee sous le verrou, sans rien entre les deux.
pub(super) fn insert_after(
    r: &StationRuntime,
    previous: i64,
    vt: &VoiceTrackDto,
    previous_cues: Option<&CuePointsDto>,
    duck: Option<&VoiceDuckDto>,
) -> Option<String> {
    let playlist = r.service.store().playlist();
    let context = r.service.engine().edit_context();
    let mut refusal = None;
    playlist.insert_at(voice_entry(vt, duck), |list| {
        let index = list.iter().position(|e| e.id() == previous);
        let at = index.map_or(list.len(), |i| i + 1);
        refusal = playlist_edit_rules::bound_insert_refusal(list, i32::try_from(at).ok()?, &context);
        if refusal.is_some() {
            return None;
        }
        if let (Some(index), Some(cues)) = (index, previous_cues) {
            list[index].update(|e| {
                if e.status != EntryStatus::Queued {
                    return;
                }
                let intro = e.cues.intro_end_ms;
                e.cues.intro_end_ms = match (intro, cues.segue_ms) {
                    (Some(intro), Some(segue)) if intro > segue => Some(segue),
                    _ => intro,
                };
                e.cues.segue_ms = cues.segue_ms.or(e.cues.segue_ms);
                e.cues.fade_out_ms = cues.fade_out_ms.or(e.cues.fade_out_ms);
                e.fade_out_ms = cues.fade_out_ms.unwrap_or(e.fade_out_ms);
            });
        }
        Some(at)
    });
    refusal
}
