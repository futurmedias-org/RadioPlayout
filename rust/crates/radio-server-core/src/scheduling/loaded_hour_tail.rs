//! Porte de `LoadedHourTail.cs` : « Régénérer la suite » d'une heure chargee, sans base ni playlist vivante.

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use chrono::TimeDelta;
use indexmap::{IndexMap, IndexSet};
use radio_audio::TimeSpan;
use radio_automation::{DateTimeSpans, EntryOrigin, EntryStatus, EntryTiming, PlaylistEntry, PlaylistRow, air_time};
use radio_contracts::{CuePointsDto, DateTime, ItemKind, VoiceDuckDto, VoiceOverlayDto, loaded_hour_regeneration as rules};
use radio_server_data::LogEntryRow;
use sha2::{Digest, Sha256};

use super::log_generator::ResumePoint;
use crate::support::hex;

/// Une heure fixe se precharge dans son player un peu avant son heure (`AutomationOptions::hard_preload`, 30 s) et ce player ne se rend a personne : une heure
/// fixe a moins de `HARD_GUARD` n'est jamais remplacee.
pub const HARD_GUARD: TimeDelta = TimeDelta::seconds(45);

/// Ecart tolere entre le depart de la suite a la lecture et au remplacement, quand une ligne est a l'antenne.
pub const MAX_SHIFT: TimeDelta = TimeDelta::seconds(2);

/// Fin de la suite tiree par rapport au depart prevu de la ligne d'arret : au plus `STOP_EARLY` avant (la ligne gardee part un peu plus tot) et [`STOP_LATE`]
/// apres (fenetre de fin d'un remplissage) ; au-dela, rien n'est remplace.
pub const STOP_EARLY: TimeDelta = TimeDelta::seconds(15);
pub const STOP_LATE: TimeDelta = TimeDelta::milliseconds(ResumePoint::STOP_LATE_MS as i64);

/// Debut de la note posee par le moteur au lancement du montage des extraits (`AutomationEngine::prepare_hook`).
const HOOK_NOTE: &str = "extraits : ";

/// Un element et son rang parmi les spots et infos de l'heure (le meme flash a :00 et a :30 : rangs 0 et 1).
pub type Occurrence = (i64, i32);

/// Ce que la playlist d'antenne contient d'une heure chargee, ligne par ligne, et ce qui peut etre remplace (complement ADR-0011 du 2026-11-08).
///
/// - **Jamais touches** : ce qui joue, ce qui est passe, ce qui est deja precharge dans un player, ce qui part dans moins de [`rules::IMMINENT_GUARD`], une heure
///   fixe a moins de [`HARD_GUARD`], ce que l'animateur a ajoute ou deplace, une ligne aux marqueurs retouches, une voix enregistree (ligne voice track, voix
///   posee) et ses voisines, un ecran pub commence ou incomplet, un ecran insere par son evenement, des « extraits à venir » en montage et les titres qu'ils
///   annoncent, une ligne que le log ne connait pas, les autres heures.
/// - **Remplacees** : les lignes a venir de l'heure, venues du log et non retouchees, qui se suivent a partir de la premiere. Des qu'une ligne de l'heure reste a
///   venir apres elles, la suite s'arrete a la premiere ligne a venir qui les suit, quelle que soit son heure (`stop_entry`, depart `until_utc`) : elle et tout ce
///   qui la suit gardent leur place et leur heure ; la suite tiree doit tomber juste avant elle ([`LoadedHourTail::stop_shift`]), sinon rien n'est remplace.
#[derive(Debug, Clone)]
pub struct LoadedHourTail {
    /// Debut de l'heure lue.
    pub hour_start_utc: DateTime,
    /// Lignes a venir de l'heure remplacees : elles se suivent dans la playlist, de `resume_utc` a `until_utc`.
    pub replaceable: Vec<PlaylistEntry>,
    /// Lignes a venir gardees telles quelles (de l'heure, et la ligne d'arret quand elle n'en est pas), avec leur raison, dans l'ordre.
    pub kept: Vec<(PlaylistEntry, &'static str)>,
    /// Lignes de l'heure deja passees (jouees, sautees) ou a l'antenne.
    pub done: usize,
    /// L'heure a commence a l'antenne (une de ses lignes est passee, joue, ou reste devant la suite) : la suite reprend au point de reprise.
    pub hour_started: bool,
    /// Depart prevu de la premiere ligne remplacee : la suite tiree commence la.
    pub resume_utc: DateTime,
    /// Premiere ligne a venir apres la suite, quelle que soit son heure, quand une ligne de l'heure reste a venir apres la suite ou qu'elle est de l'heure, d'une
    /// heure precedente ou ajoutee ; `None` quand la suite va jusqu'a l'heure suivante.
    pub stop_entry: Option<PlaylistEntry>,
    /// Depart prevu de `stop_entry` : la suite tiree s'arrete la ; `None` = la fin de l'heure.
    pub until_utc: Option<DateTime>,
    /// Lignes a venir de l'heure apres l'arret : elles ne changent pas.
    pub untouched: usize,
    /// Depart prevu de chaque ligne en attente (fin de ce qui joue, puis temps d'antenne, heures fixes et souples).
    pub starts: HashMap<i64, DateTime>,
    /// Ce qui passe juste avant la suite, et le dernier titre musical avant elle (separations, flux d'energie).
    pub previous_media_id: Option<i64>,
    pub previous_music_media_id: Option<i64>,
    /// Elements diffuses (joues, a l'antenne) et lignes qui restent dans la playlist, avec leur instant : dans l'historique du tirage.
    pub aired: Vec<(i64, DateTime)>,
    /// Ecrans de l'heure entierement dans la suite : recopies a leur creneau.
    pub integrable_screens: IndexSet<i32>,
    /// Spots et infos remplaces (hors ecrans), avec leur ligne : la suite doit les replacer, sinon rien n'est remplace.
    pub obligations: IndexMap<Occurrence, PlaylistEntry>,
    /// Les autres spots et infos du log de l'heure (diffuses, a l'antenne, sautes, gardes, retires) : jamais tires une seconde fois.
    pub elsewhere: HashSet<Occurrence>,
    /// Ligne de log de chaque ligne de playlist de l'heure (par identifiant de playlist).
    pub rows: HashMap<i64, LogEntryRow>,
    /// Ligne a l'antenne a la lecture (la derniere entree, pendant un enchainement) ; `None` sans ligne a l'antenne.
    pub playing_id: Option<i64>,
    /// Lignes en attente devant la suite a la lecture : rien ne doit s'y glisser avant le remplacement.
    pub before_ids: Vec<i64>,
    /// Empreinte de chaque ligne remplacee a la lecture : retouchee depuis, elle n'est pas remplacee.
    pub fingerprints: HashMap<i64, Fingerprint>,
    /// « Extraits à venir » dont le montage avait commence a la lecture : un montage lance depuis, devant la suite, annoncerait des titres remplaces.
    pub mounted_hooks: HashSet<i64>,
    /// Jeton de la lecture, « premiere ligne remplacee-empreinte » : l'empreinte couvre l'heure, la version du log, l'horloge et la sequence de la grille, la fin de
    /// la suite, la ligne d'arret et les lignes gardees par un geste ou une regle apres le debut de la suite ; le seul passage du temps (ligne a l'antenne, lignes
    /// prechargees ou imminentes) ne la change pas. L'apercu le donne, la confirmation le rend ([`LoadedHourTail::matches_preview`]).
    pub token: String,
}

/// Ce qui, change sur une ligne, en fait une ligne retouchee : marqueurs, fondu, voix posee, baisse, heure imposee, origine, heure de log, fichier ; et, pour des
/// « extraits à venir », la note que le moteur pose en lancant leur montage.
#[derive(Debug, Clone, PartialEq)]
pub struct Fingerprint {
    media_item_id: Option<i64>,
    file_path: String,
    cues: CuePointsDto,
    fade_out_ms: i32,
    overlay: Option<VoiceOverlayDto>,
    duck: Option<VoiceDuckDto>,
    timing: EntryTiming,
    fixed_time_utc: Option<DateTime>,
    origin: EntryOrigin,
    log_hour_utc: Option<DateTime>,
    hook_note: Option<String>,
}

pub fn fingerprint(e: &PlaylistEntry) -> Fingerprint {
    Fingerprint {
        media_item_id: e.media_item_id,
        file_path: e.file_path.clone(),
        cues: e.cues.clone(),
        fade_out_ms: e.fade_out_ms,
        overlay: e.overlay.clone(),
        duck: e.duck.clone(),
        timing: e.timing,
        fixed_time_utc: e.fixed_time_utc,
        origin: e.origin,
        log_hour_utc: e.log_hour_utc,
        hook_note: e.note.clone().filter(|_| e.kind == ItemKind::Hook),
    }
}

/// Les raisons de garder une ligne. Celles venues d'un geste ou d'une regle (ajout, deplacement, retouche, voix) ne dependent pas du prechargement : elles entrent
/// dans le jeton.
#[derive(Default)]
struct Reasons {
    all: HashMap<i64, &'static str>,
    gestures: HashMap<i64, &'static str>,
}

impl Reasons {
    fn gesture(&mut self, id: i64, why: &'static str) {
        self.gestures.entry(id).or_insert(why);
        self.keep(id, why);
    }

    /// Vrai si la ligne n'avait pas encore de raison.
    fn keep(&mut self, id: i64, why: &'static str) -> bool {
        let new = !self.has(id);
        self.all.entry(id).or_insert(why);
        new
    }

    fn has(&self, id: i64) -> bool {
        self.all.contains_key(&id)
    }
}

impl LoadedHourTail {
    /// Identifiants des lignes remplacees, dans l'ordre.
    pub fn region_ids(&self) -> Vec<i64> {
        self.replaceable.iter().map(|e| e.id).collect()
    }

    pub fn has_replaceable(&self) -> bool {
        !self.replaceable.is_empty()
    }

    /// La confirmation correspond-elle a l'apercu dont elle rend le jeton ? Meme empreinte (heure, log, horloge, fin de la suite, ligne d'arret, lignes gardees par
    /// un geste), et une suite relue qui ne commence pas avant la premiere ligne remplacee de l'apercu dans `playlist` (seul un glissement vers l'arriere, du au
    /// temps qui passe, est accepte).
    pub fn matches_preview(&self, preview_token: &str, playlist: &[PlaylistEntry]) -> bool {
        let Some((first, hash)) = preview_token.split_once('-') else {
            return false;
        };
        let Ok(preview_first) = first.trim().parse::<i64>() else {
            return false;
        };
        let mine = self.token.split_once('-').map_or("", |(_, hash)| hash);
        let Some(start) = self.replaceable.first() else { return false };
        if hash != mine {
            return false;
        }
        let place = |id: i64| playlist.iter().rposition(|e| e.id == id);
        place(preview_first).is_none_or(|was| place(start.id).is_some_and(|from| from >= was))
    }

    /// Lit la playlist (copie, dans l'ordre) pour l'heure `hour_start_utc` et ses lignes de log `rows` : ce qui est passe, garde, remplace, ou la suite part et ou
    /// elle s'arrete. `guard` : delai sous lequel une ligne qui va partir n'est plus remplacee. `hour_version` et `grid_stamp` (horloge et sequence de la grille) :
    /// dans l'empreinte de la lecture.
    pub fn classify(
        playlist: &[PlaylistEntry],
        hour_start_utc: DateTime,
        rows: &[LogEntryRow],
        now_utc: DateTime,
        guard: TimeDelta,
        hour_version: i32,
        grid_stamp: Option<&str>,
    ) -> Self {
        let mut row_of: HashMap<i64, &LogEntryRow> = HashMap::new();
        for r in rows {
            if let Some(id) = r.playlist_entry_id {
                row_of.entry(id).or_insert(r);
            }
        }
        let index = index_by_id(playlist);
        let starts = project_starts(playlist, now_utc);
        let mine = |e: &PlaylistEntry| e.log_hour_utc == Some(hour_start_utc);
        let to_come = |e: &PlaylistEntry| e.is_pending() && mine(e);
        let mut reasons = Reasons::default();

        // 1. Lignes a venir de l'heure : d'abord ce qui n'en vient pas, ce que le log ne connait pas, ce qui est deja dans un player, ce qui part bientot.
        let pending: Vec<&PlaylistEntry> = playlist.iter().filter(|e| to_come(e)).collect();
        for e in &pending {
            if e.origin != EntryOrigin::Log {
                reasons.gesture(e.id, rules::KEPT_MANUAL);
            } else if !row_of.contains_key(&e.id) {
                reasons.gesture(e.id, rules::KEPT_UNKNOWN);
            } else if e.status != EntryStatus::Queued || announced_titles(e) > 0 {
                reasons.all.insert(e.id, rules::KEPT_PRELOADED);
            } else if starts.get(&e.id).is_some_and(|at| *at < now_utc + guard) || hard_soon(e, now_utc) {
                reasons.all.insert(e.id, rules::KEPT_IMMINENT);
            }
        }

        // 2. Deplacees a la main : l'ordre du log est rompu (plus longue suite croissante des positions gardee, le reste a bouge). Une ligne d'une autre heure
        //    glissee au milieu n'a pas besoin d'etre reperee ici : elle arrete la suite (7).
        let logged: Vec<(&PlaylistEntry, &LogEntryRow)> = pending
            .iter()
            .filter(|e| e.origin == EntryOrigin::Log)
            .filter_map(|e| Some((*e, *row_of.get(&e.id)?)))
            .collect();
        let in_order = longest_increasing(&logged.iter().map(|(_, r)| r.position).collect::<Vec<_>>());
        for (i, (e, _)) in logged.iter().enumerate() {
            if !in_order.contains(&i) {
                reasons.gesture(e.id, rules::KEPT_MOVED);
            }
        }

        // 3. Retouchees : marqueurs changes depuis le log (editeur de mix, voice track pose apres elle), voix posee pendant la ligne, voix enregistree.
        for (e, r) in &logged {
            if e.overlay.is_some() || (r.kind == ItemKind::Voicetrack && r.media_item_id.is_some()) {
                reasons.gesture(e.id, rules::KEPT_VOICE);
            } else if cues_changed(e, r) {
                reasons.gesture(e.id, rules::KEPT_CUES);
            }
        }

        // 4. Voisines d'une voix (voice track a venir ou a l'antenne, du log ou pose a la main) : la voix est calee sur la fin de la precedente et le debut de la
        //    suivante.
        for (i, v) in playlist.iter().enumerate() {
            if v.kind != ItemKind::Voicetrack || !(v.is_pending() || v.status == EntryStatus::Playing) {
                continue;
            }
            let before = playlist[..i].iter().rev().find(|e| !e.is_command());
            let after = playlist[i + 1..].iter().find(|e| !e.is_command());
            for e in before.into_iter().chain(after).filter(|e| to_come(e)) {
                reasons.gesture(e.id, rules::KEPT_NEXT_TO_VOICE);
            }
        }

        // 4 bis. Titres annonces par des « extraits à venir » dont le moteur a lance le montage (en attente, a l'antenne ou deja passes) : ils passent tels quels,
        //        sinon l'annonce mentirait. Les titres annonces deja passes comptent dans le nombre annonce.
        for j in announced_lines(playlist, playlist.len()) {
            if to_come(&playlist[j]) {
                reasons.keep(playlist[j].id, rules::KEPT_ANNOUNCED);
            }
        }

        // 5. Ecrans pub de l'heure : remplacables (et recopies) seulement entierement a venir et sans ligne gardee.
        let mut screens: IndexMap<i32, Vec<Option<&PlaylistEntry>>> = IndexMap::new();
        for r in rows {
            if let Some(list) = r.screen_list_id {
                let line = r.playlist_entry_id.and_then(|id| index.get(&id)).map(|k| &playlist[*k]);
                screens.entry(list).or_default().push(line);
            }
        }
        for lines in screens.values() {
            let begun = lines.iter().any(|e| !e.is_some_and(to_come));
            if !begun && lines.iter().flatten().all(|e| !reasons.has(e.id)) {
                continue;
            }
            let why = if begun {
                rules::KEPT_SCREEN_STARTED
            } else {
                rules::KEPT_SCREEN_SPLIT
            };
            for e in lines.iter().flatten().filter(|e| to_come(e)) {
                reasons.keep(e.id, why);
            }
        }

        // 6. La suite : les lignes remplacables qui se suivent a partir de la premiere ; un ecran coupe par l'arret reste entier (et la suite s'arrete avant lui).
        let (region, region_ids) = loop {
            let take = |e: &&PlaylistEntry| to_come(e) && !reasons.has(e.id);
            let region: Vec<&PlaylistEntry> = playlist.iter().skip_while(|e| !take(e)).take_while(take).collect();
            let ids: HashSet<i64> = region.iter().map(|e| e.id).collect();
            let mut split = false;
            for lines in screens.values() {
                let inside = |e: &Option<&PlaylistEntry>| e.is_some_and(|e| ids.contains(&e.id));
                if !lines.iter().any(inside) || lines.iter().all(inside) {
                    continue;
                }
                for e in lines.iter().flatten().filter(|e| to_come(e)) {
                    split |= reasons.keep(e.id, rules::KEPT_SCREEN_SPLIT);
                }
            }
            if !split {
                break (region, ids);
            }
        };
        let bounds = region
            .first()
            .zip(region.last())
            .map(|(first, last)| (index[&first.id], index[&last.id]));

        // 7. L'arret : des qu'une ligne de l'heure reste a venir apres la suite, la premiere ligne A VENIR qui suit la suite, quelle que soit son heure et quoi
        //    qu'il y ait de deja passe entre les deux (commande executee a son heure, ligne sautee : sans temps d'antenne). Sans ligne de l'heure apres, une ligne
        //    ajoutee ou d'une heure precedente arrete aussi la suite ; une ligne d'une heure suivante la laisse aller a la fin de l'heure.
        let rest = bounds.map_or(&[][..], |(_, last)| &playlist[last + 1..]);
        let after: Vec<&PlaylistEntry> = rest.iter().filter(|e| to_come(e)).collect();
        let stop = rest
            .iter()
            .find(|e| e.is_pending())
            .filter(|next| !after.is_empty() || next.log_hour_utc.is_none_or(|h| h <= hour_start_utc));
        // Ligne de l'heure qui arrete la suite sans raison a elle : une ligne deja passee la separe de la suite.
        if let Some(stop) = stop.filter(|s| mine(s)) {
            reasons.keep(stop.id, rules::KEPT_AFTER_PASSED);
        }
        for e in &after {
            reasons.keep(e.id, rules::KEPT_AFTER_STOP);
        }

        // Gardees : celles de l'heure, puis la ligne d'arret quand elle n'est pas de l'heure.
        let mut kept: Vec<(&PlaylistEntry, &'static str)> = pending.iter().filter_map(|e| Some((*e, *reasons.all.get(&e.id)?))).collect();
        if let Some(stop) = stop.filter(|s| !mine(s)) {
            let why = match stop.origin {
                _ if stop.screen.is_some() => rules::KEPT_SCREEN_INSERTED,
                EntryOrigin::Manual => rules::KEPT_MANUAL,
                EntryOrigin::Filler => rules::KEPT_FILLER,
                _ => rules::KEPT_OTHER,
            };
            kept.push((stop, why));
        }
        kept.sort_by_key(|(e, _)| index[&e.id]);

        let done = playlist
            .iter()
            .filter(|e| mine(e) && (e.is_done() || e.status == EntryStatus::Playing))
            .count();
        let ahead = bounds.map_or(&[][..], |(first, _)| &playlist[..first]);
        // L'heure a commence a l'antenne (une de ses lignes est passee, joue, ou reste devant la suite) : la suite reprend la ou l'antenne en sera.
        let hour_started = done > 0 || ahead.iter().any(to_come);
        // Historique du tirage : ce qui a vraiment ete diffuse ou joue (jamais une ligne sautee), et ce qui reste dans la playlist de l'heure ou ajoute.
        let on_air = |e: &&PlaylistEntry| mine(e) && matches!(e.status, EntryStatus::Played | EntryStatus::Playing);
        let staying = |e: &&PlaylistEntry| e.is_pending() && !region_ids.contains(&e.id) && (mine(e) || e.log_hour_utc.is_none());
        let start_of = |id: i64| starts.get(&id).copied();
        let aired = playlist
            .iter()
            .filter(on_air)
            .filter_map(|e| Some((e.media_item_id?, e.started_at_utc.or(e.scheduled_at_utc).unwrap_or(now_utc))))
            .chain(
                playlist
                    .iter()
                    .filter(staying)
                    .filter_map(|e| Some((e.media_item_id?, start_of(e.id).unwrap_or(now_utc)))),
            )
            .collect();

        // Spots et infos (hors ecrans) : par element et rang de l'element dans le log de l'heure. Ceux de la suite sont a replacer ; les autres (deja diffuses, a
        // l'antenne, sautes, gardes, retires de la playlist) ne reviennent jamais. Les creneaux d'horloge ne servent pas : ils changent a chaque enregistrement
        // de l'horloge.
        let mut obligations = IndexMap::new();
        let mut elsewhere = HashSet::new();
        let mut ranks: HashMap<i64, i32> = HashMap::new();
        let mut ordered: Vec<&LogEntryRow> = rows.iter().collect();
        ordered.sort_by_key(|r| r.position);
        for r in ordered {
            let Some(media) = r
                .media_item_id
                .filter(|_| r.screen_list_id.is_none() && matches!(r.kind, ItemKind::Ad | ItemKind::News))
            else {
                continue;
            };
            let next = ranks.entry(media).or_default();
            let occurrence = (media, *next);
            *next += 1;
            match r.playlist_entry_id.filter(|id| region_ids.contains(id)) {
                Some(id) => {
                    obligations.insert(occurrence, playlist[index[&id]].clone());
                }
                None => {
                    elsewhere.insert(occurrence);
                }
            }
        }

        // Empreinte de ce que l'operateur a vu et decide : heure, log, horloge, fin de la suite et ligne d'arret, lignes de l'heure apres le debut de la suite
        // gardees par un geste ou une regle (leur raison « geste », meme une fois prechargees). Pas ce que le temps seul fait bouger (ligne a l'antenne, lignes
        // prechargees ou imminentes devant la suite, montage d'extraits, ecran commence) : a travers un enchainement, la suite a seulement glisse vers l'arriere.
        // Le jeton porte aussi la premiere ligne remplacee de l'apercu : une suite relue qui commence AVANT elle (ligne prechargee rendue par le moteur apres une
        // insertion devant la suite) est refusee (matches_preview).
        let id_text = |id: Option<i64>| id.map(|id| id.to_string()).unwrap_or_default();
        let gestures: Vec<String> = pending
            .iter()
            .filter(|e| bounds.is_some_and(|(first, _)| index[&e.id] > first))
            .filter_map(|e| Some(format!("{}:{}", e.id, reasons.gestures.get(&e.id)?)))
            .collect();
        let hash = short_hash(&format!(
            "{}|{hour_version}|{}|{}|{}|{}",
            hour_start_utc.ticks(),
            grid_stamp.unwrap_or_default(),
            id_text(region.last().map(|e| e.id)),
            id_text(stop.map(|e| e.id)),
            gestures.join(",")
        ));
        let all_inside = |lines: &Vec<Option<&PlaylistEntry>>| lines.iter().all(|e| e.is_some_and(|e| region_ids.contains(&e.id)));

        LoadedHourTail {
            hour_start_utc,
            token: format!("{}-{hash}", region.first().map_or(0, |e| e.id)),
            resume_utc: region.first().and_then(|e| start_of(e.id)).unwrap_or(now_utc),
            stop_entry: stop.cloned(),
            until_utc: stop.and_then(|e| start_of(e.id)),
            untouched: after.len(),
            previous_media_id: ahead.iter().rev().filter(|e| !e.is_command()).find_map(|e| e.media_item_id),
            previous_music_media_id: ahead
                .iter()
                .rev()
                .filter(|e| e.kind == ItemKind::Music)
                .find_map(|e| e.media_item_id),
            integrable_screens: screens.iter().filter(|(_, lines)| all_inside(lines)).map(|(id, _)| *id).collect(),
            rows: row_of.into_iter().map(|(id, r)| (id, r.clone())).collect(),
            playing_id: playing_id(playlist),
            before_ids: ahead.iter().filter(|e| e.is_pending()).map(|e| e.id).collect(),
            fingerprints: region.iter().map(|e| (e.id, fingerprint(e))).collect(),
            mounted_hooks: playlist.iter().filter(|e| announced_titles(e) > 0).map(|e| e.id).collect(),
            kept: kept.into_iter().map(|(e, why)| (e.clone(), why)).collect(),
            replaceable: region.into_iter().cloned().collect(),
            starts,
            done,
            hour_started,
            aired,
            obligations,
            elsewhere,
        }
    }

    /// Ecart entre la fin prevue de la suite tiree `fresh`, une fois mise a la place de la suite dans une copie de `playlist`, et le depart prevu de la ligne d'arret
    /// a la lecture : negatif, la ligne gardee partira plus tot ; positif, la suite la deborde. `None` sans ligne d'arret (ou si la copie a bouge).
    pub fn stop_shift(&self, playlist: &[PlaylistEntry], fresh: &[PlaylistEntry], now_utc: DateTime) -> Option<TimeDelta> {
        let until = self.until_utc.filter(|_| self.stop_entry.is_some())?;
        let last = fresh.last()?;
        let mut copy = playlist.to_vec();
        if !self.splice(&mut copy, fresh.to_vec(), now_utc) {
            return None;
        }
        let at = *project_starts(&copy, now_utc).get(&last.id)?;
        Some(at.plus(last.air_length()) - until)
    }

    /// Remplace la suite dans la playlist `list` (sous son verrou) par les lignes tirees, en une fois. Faux, sans rien toucher, si l'antenne a bouge depuis la
    /// lecture : suite deplacee, raccourcie ou allongee, ligne d'arret changee, ligne remplacee partie, prechargee ou retouchee (empreinte), autre ligne a
    /// l'antenne, ligne glissee devant la suite, ou depart de la suite decale de plus de [`MAX_SHIFT`].
    pub fn splice<E: PlaylistRow>(&self, list: &mut Vec<E>, fresh: Vec<E>, now_utc: DateTime) -> bool {
        let now = snapshot(list);
        let Some(at) = self.replaceable.first().and_then(|e| now.iter().position(|x| x.id == e.id)) else {
            return false;
        };
        let end = at + self.replaceable.len();
        if end > now.len() {
            return false;
        }
        let intact = |(e, was): (&PlaylistEntry, &PlaylistEntry)| {
            e.id == was.id && e.status == EntryStatus::Queued && self.fingerprints.get(&e.id) == Some(&fingerprint(e))
        };
        if !now[at..end].iter().zip(&self.replaceable).all(intact) {
            return false;
        }
        // L'arret : la meme premiere ligne a venir apres la suite ; sans arret, rien a venir de l'heure apres elle et la suivante est d'une heure suivante.
        let hour = self.hour_start_utc;
        let mut after = now[end..].iter().filter(|e| e.is_pending());
        let next = after.clone().next();
        let same_stop = match &self.stop_entry {
            Some(stop) => next.is_some_and(|n| n.id == stop.id),
            None => next.is_none_or(|n| n.log_hour_utc.is_some_and(|h| h > hour)) && !after.any(|e| e.log_hour_utc == Some(hour)),
        };
        let ahead = &now[..at];
        let before = ahead.iter().filter(|e| e.is_pending()).map(|e| e.id);
        // Montage d'extraits lance entre-temps devant la suite : il annoncerait des titres remplaces.
        let new_hook = ahead.iter().any(|e| announced_titles(e) > 0 && !self.mounted_hooks.contains(&e.id));
        if !same_stop || playing_id(&now) != self.playing_id || !before.eq(self.before_ids.iter().copied()) || new_hook {
            return false;
        }
        if self.playing_id.is_some() {
            let start = project_starts(&now, now_utc).get(&now[at].id).copied().unwrap_or_default();
            if (start - self.resume_utc).abs() > MAX_SHIFT {
                return false;
            }
        }
        list.splice(at..end, fresh);
        true
    }
}

/// Copies des lignes, partagees ou non.
pub(crate) fn snapshot<E: PlaylistRow>(list: &[E]) -> Vec<PlaylistEntry> {
    list.iter().map(|e| e.read(PlaylistEntry::clone)).collect()
}

/// Premiere place de chaque identifiant.
pub(crate) fn index_by_id(playlist: &[PlaylistEntry]) -> HashMap<i64, usize> {
    first_index(playlist.iter().map(|e| e.id))
}

fn first_index<K: Hash + Eq>(keys: impl Iterator<Item = K>) -> HashMap<K, usize> {
    let mut index = HashMap::new();
    for (i, key) in keys.enumerate() {
        index.entry(key).or_insert(i);
    }
    index
}

/// Ligne a l'antenne : la derniere entree, pendant un enchainement.
pub(crate) fn playing_id(playlist: &[PlaylistEntry]) -> Option<i64> {
    playlist.iter().rev().find(|e| e.status == EntryStatus::Playing).map(|e| e.id)
}

/// Heure fixe a moins de [`HARD_GUARD`].
pub(crate) fn hard_soon(e: &PlaylistEntry, now_utc: DateTime) -> bool {
    e.timing == EntryTiming::Hard && e.hard_start_utc().is_some_and(|h| h < now_utc + HARD_GUARD)
}

/// Instant ou la ligne a l'antenne laissera la place (depart du suivant) ; maintenant sans ligne a l'antenne.
pub fn handover_utc<E: PlaylistRow>(list: &[E], now_utc: DateTime) -> DateTime {
    let end =
        |e: &PlaylistEntry| (e.status == EntryStatus::Playing).then(|| Some(e.air_anchor_utc.or(e.started_at_utc)?.plus(e.air_length())));
    let playing = list.iter().rev().find_map(|e| e.read(end));
    playing.flatten().map_or(now_utc, |at| at.max(now_utc))
}

/// Depart prevu des lignes en attente : a la fin de ce qui joue (sa reprise ou son depart, plus son temps d'antenne ; maintenant sans ligne a l'antenne), puis chaque
/// ligne a la suite, une heure fixe a son heure (au plus tot maintenant), une heure souple pas avant son heure. Commandes : 0 ms.
pub fn project_starts<E: PlaylistRow>(list: &[E], now_utc: DateTime) -> HashMap<i64, DateTime> {
    let mut cursor = handover_utc(list, now_utc);
    let mut starts = HashMap::new();
    for e in list {
        e.read(|e| {
            if e.is_pending() {
                let at = start_at(e, cursor, now_utc);
                starts.insert(e.id, at);
                cursor = at.plus(e.air_length());
            }
        });
    }
    starts
}

/// Depart d'une ligne en attente quand la precedente laisse la place a `cursor`.
pub(crate) fn start_at(e: &PlaylistEntry, cursor: DateTime, now_utc: DateTime) -> DateTime {
    air_time::next_start_at(cursor, TimeSpan::ZERO, e.timing, e.imposed_start_utc()).max(now_utc)
}

/// Marqueurs de la ligne de playlist differents de ceux de sa ligne de log : retouches a la main (editeur de mix, voix posee apres elle).
pub fn cues_changed(e: &PlaylistEntry, r: &LogEntryRow) -> bool {
    let c = &e.cues;
    (
        c.cue_in_ms,
        c.cue_out_ms,
        c.segue_ms,
        c.intro_end_ms,
        c.outro_start_ms,
        e.fade_out_ms,
    ) != (
        r.cue_in_ms,
        r.cue_out_ms,
        r.segue_ms,
        r.intro_end_ms,
        r.outro_start_ms,
        r.fade_out_ms,
    )
}

/// Titres annonces par une ligne « extraits à venir » (ADR-0029) dont le moteur a commence le montage (note « extraits : A · B · C », puis chemin et marqueurs du
/// montage, puis prechargement) ; 0 tant qu'il n'y a pas touche : le montage prendra alors les titres qui suivront, regeneres ou non.
pub(crate) fn announced_titles(e: &PlaylistEntry) -> usize {
    if e.kind != ItemKind::Hook || matches!(e.status, EntryStatus::Skipped | EntryStatus::Error) {
        return 0; // saute : rien n'a ete annonce
    }
    if let Some(titles) = e.note.as_deref().and_then(|n| n.strip_prefix(HOOK_NOTE)) {
        return titles.split(" · ").count();
    }
    if e.status != EntryStatus::Queued || !e.is_hook_placeholder() {
        e.hook_count() as usize
    } else {
        0
    }
}

/// Titres que des « extraits à venir » montes annoncent, parmi les `within` premieres lignes : les titres a hook qui suivent chaque montage.
pub(crate) fn announced_lines(playlist: &[PlaylistEntry], within: usize) -> Vec<usize> {
    let has_hook = |x: &PlaylistEntry| {
        x.kind == ItemKind::Music
            && !x.is_hook_placeholder()
            && x.cues
                .hook_in_ms
                .zip(x.cues.hook_out_ms)
                .is_some_and(|(from, to)| i64::from(to) > i64::from(from) + 200)
    };
    let mut lines = Vec::new();
    for (i, e) in playlist.iter().enumerate().take(within) {
        lines.extend(
            (i + 1..playlist.len())
                .filter(|j| has_hook(&playlist[*j]))
                .take(announced_titles(e)),
        );
    }
    lines
}

/// Empreinte courte d'un jeton d'apercu.
pub(crate) fn short_hash(text: &str) -> String {
    hex(&Sha256::digest(text))[..24].to_lowercase()
}

/// Indices d'une plus longue sous-suite strictement croissante (les lignes restees dans l'ordre du log ; les autres ont ete deplacees).
pub fn longest_increasing(values: &[i32]) -> HashSet<usize> {
    let mut length = vec![1; values.len()];
    let mut previous: Vec<Option<usize>> = vec![None; values.len()];
    let mut best = 0;
    for i in 0..values.len() {
        for j in 0..i {
            if values[j] < values[i] && length[j] + 1 > length[i] {
                length[i] = length[j] + 1;
                previous[i] = Some(j);
            }
        }
        // A egalite, la suite qui finit le plus tard garde les premieres lignes en place : celle qu'on a deplacee est la seule a bouger.
        if length[i] >= length[best] {
            best = i;
        }
    }
    std::iter::successors((!values.is_empty()).then_some(best), |k| previous[*k]).collect()
}
