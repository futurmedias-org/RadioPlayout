//! Voix posees pendant une ligne et baisses sous un voice track voisin (complement ADR-0014 du 2026-10-01).

use std::path::Path;
use std::sync::Arc;

use radio_audio::{AudioError, AudioEvent, AudioEventKind, MixBus, OverlayCue, PlayerItem, PlayerState, TimeSpan};
use radio_contracts::text::is_blank;
use radio_contracts::{ItemKind, VoiceOverlayDto, voice_overlay_rules};

use super::core::{Brain, Core, ms, started_at};
use super::events::{EntryEventKind, OverlayEvent};
use super::slots::{DuckKey, OVERLAY_CUT_FADE, OverlayVoice, Slot, VoiceLine};
use crate::playlist_model::{EntryRef, PlaylistEntry};
use crate::sync::lock;

impl Core {
    /// Voir [`AutomationEngine::update_overlay`](super::AutomationEngine::update_overlay).
    pub fn update_overlay(self: &Arc<Self>, entry_id: i64, overlay: Option<&VoiceOverlayDto>) -> Result<(), String> {
        const GONE: &str = "Élément introuvable ou déjà joué.";
        let refused = |why: &str| Err(why.to_owned());
        let entry = self
            .playlist
            .with(|list| list.iter().find(|e| e.id() == entry_id).map(EntryRef::snapshot));
        let Some(entry) = entry.filter(|e| !e.is_done()) else {
            return refused(GONE);
        };
        if let Some(overlay) = overlay {
            if !voice_overlay_rules::can_host(entry.kind, Some(&entry.file_path)) {
                return refused("Cet élément ne peut pas porter de voix (commande ou voice track).");
            }
            let o = voice_overlay_rules::normalize(overlay);
            let errors = voice_overlay_rules::validate(Some(&o), entry.air_length().total_milliseconds() as i32);
            if !errors.is_empty() {
                return Err(errors.join(" "));
            }
            // Lecture benigne de l'etat des slots (comme update_cues) : la decision finale est prise sur la boucle.
            if let Some(slot) = self.slot_of(entry_id).filter(|s| s.started()) {
                if slot.read(|s| s.overlay.clone()).is_some_and(|v| v.started_at_utc().is_some()) {
                    return refused("La voix est déjà à l'antenne : elle ne peut plus être déplacée, seulement retirée.");
                }
                if slot.position() + ms(o.duck_down_ms + 200) >= ms(o.offset_ms) {
                    return refused("Trop tard : l'élément a déjà passé ce moment.");
                }
            }
        }
        if !self.playlist.set_overlay(entry_id, overlay) {
            return refused(GONE);
        }
        self.enqueue(move |core, brain| core.rearm_overlay(brain, entry_id));
        Ok(())
    }

    fn rearm_overlay(&self, brain: &mut Brain, entry_id: i64) -> Result<(), AudioError> {
        let Some(slot) = self.slot_of(entry_id) else { return Ok(()) }; // pas encore prechargee : la voix partira avec elle
        let Some(entry) = slot.entry() else { return Ok(()) };
        let voice = slot.read(|s| s.overlay.clone());
        if entry.overlay().is_some() && voice.as_ref().is_some_and(|v| v.started_at_utc().is_some()) {
            return Ok(()); // voix deja partie : un deplacement n'a plus de sens
        }
        slot.drop_overlay()?;
        if voice.is_some() && slot.read(|s| s.started && !s.cut_requested) {
            slot.player.ramp_gain(1.0, OVERLAY_CUT_FADE)?; // la baisse deja entamee se defait
        }
        self.prepare_overlay(brain, &slot, &entry)
    }

    /// Prepare la voix posee de la ligne qu'on vient de charger dans le slot : son fichier dans un player de voix du meme bus (rendu dans le meme bloc que l'hote, depart a
    /// l'echantillon pres), sa cue armee sur le player de l'hote. Fichier manquant, reserve vide ou decalage deja depasse (reprise en cours d'element) : l'element passe sans
    /// elle, avec un incident.
    pub fn prepare_overlay(&self, brain: &mut Brain, slot: &Arc<Slot>, entry: &EntryRef) -> Result<(), AudioError> {
        let Some(raw) = entry.overlay().filter(|_| slot.read(|s| s.overlay.is_none())) else {
            return Ok(());
        };
        let o = voice_overlay_rules::normalize(&raw);
        if o.voice_ms() <= 0 || is_blank(Some(&o.file_path)) {
            return Ok(());
        }
        let (id, title) = entry.with(|e| (e.id, e.title.clone()));
        if self.options.check_files_exist && !PlaylistEntry::is_url_path(Some(&o.file_path)) && !Path::new(&o.file_path).is_file() {
            if brain.reported_missing_overlay.insert(id) {
                let message = format!(
                    "Voix pendant « {title} » : fichier manquant ({}) ; l'élément passe sans elle.",
                    o.file_path
                );
                self.raise_incident("fichier", message, Some(id));
            }
            return Ok(());
        }
        let start = ms(o.offset_ms) - slot.read(|s| s.start_offset);
        if start < TimeSpan::ZERO {
            self.raise_incident(
                "reprise",
                format!("Voix pendant « {title} » dépassée à la reprise : elle ne passera pas."),
                Some(id),
            );
            return Ok(());
        }
        let Some(voice) = self.acquire_voice(&slot.bus)? else {
            self.raise_incident(
                "audio",
                format!("Voix pendant « {title} » : aucun lecteur de voix libre, l'élément passe sans elle."),
                Some(id),
            );
            return Ok(());
        };
        brain.voices_loaded += 1;
        let tag = brain.voices_loaded;
        voice.player.load(PlayerItem {
            gain_db: o.gain_db as f32,
            tag,
            ..PlayerItem::new(o.file_path.clone(), ms(o.cue_in_ms), Some(ms(o.cue_out_ms)), None, TimeSpan::ZERO)
        })?;
        let cue = Arc::new(OverlayCue::from_times(
            self.audio.format(),
            Some(voice.player.clone()),
            start,
            ms(o.voice_ms()),
            o.duck_db,
            ms(o.duck_down_ms),
            ms(o.duck_up_ms),
            false,
        ));
        tracing::debug!("Voix pendant {entry} prechargee : a +{} ms, baisse {} dB", o.offset_ms, o.duck_db);
        let line = VoiceLine {
            entry: entry.clone(),
            overlay: Arc::new(o),
            cue: cue.clone(),
            tag,
        };
        voice.write(|v| {
            v.host = Some(slot.clone());
            v.line = Some(line);
            v.cut_requested = false;
            v.started_at_utc = None;
        });
        slot.write(|s| s.overlay = Some(voice));
        slot.player.arm_overlay(Some(cue));
        Ok(())
    }

    /// Un player de voix libre sur ce bus (cree a la demande : au plus un par player d'antenne, plus un pour une voix qui finit seule).
    fn acquire_voice(&self, bus: &Arc<MixBus>) -> Result<Option<Arc<OverlayVoice>>, AudioError> {
        let mut voices = lock(&self.voices);
        let mut on_bus = voices.iter().filter(|v| Arc::ptr_eq(&v.bus, bus));
        if let Some(free) = on_bus.clone().find(|v| !v.in_use() && v.player.state() != PlayerState::Playing) {
            return Ok(Some(free.clone()));
        }
        if on_bus.nth(self.options.player_count).is_some() {
            return Ok(None);
        }
        match self.audio.create_player(bus) {
            Ok(player) => {
                let voice = Arc::new(OverlayVoice::new(player, bus.clone()));
                voices.push(voice.clone());
                Ok(Some(voice))
            }
            Err(AudioError::InvalidOperation(why)) => {
                tracing::warn!("Voix posee : player impossible a creer ({why})");
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }

    /// Fin naturelle de l'hote : une voix qui parle encore continue seule jusqu'a sa fin (le suivant n'est pas baisse) ; pas encore partie, elle est liberee.
    pub fn detach_overlay(&self, slot: &Slot) -> Result<(), AudioError> {
        slot.player.arm_overlay(None);
        let Some(voice) = slot.write(|s| s.overlay.take()) else {
            return Ok(());
        };
        let (line, started) = voice.write(|v| {
            v.host = None;
            (v.line.clone(), v.started_at_utc.is_some())
        });
        if voice.player.state() == PlayerState::Playing {
            if let Some(line) = line {
                tracing::info!("Voix pendant {} : continue seule apres la fin de l'element", line.entry);
            }
            return Ok(());
        }
        // L'element a passe le depart de la voix sans qu'elle parte : pas prete a temps (fichier trop lent a charger), le thread audio l'a abandonnee sans rien baisser. Une voix
        // illisible a deja ete signalee et liberee par DecodeError.
        if let Some(line) = line.filter(|l| !started && slot.player.position_frames() >= l.cue.voice_start_frame()) {
            let (id, title) = line.entry.with(|e| (e.id, e.title.clone()));
            let message = format!(
                "Voix pendant « {title} » pas prête à son départ ({}) : l'élément est passé sans elle.",
                line.overlay.file_path
            );
            self.raise_incident("fichier", message, Some(id));
        }
        voice.player.stop()?;
        voice.free();
        Ok(())
    }

    pub fn handle_overlay_event(&self, voice: &OverlayVoice, event: &AudioEvent) -> Result<(), AudioError> {
        let now = self.clock.utc_now();
        let line = voice.read(|v| v.line.clone());
        let raise = |line: &VoiceLine, kind, at_utc, started_at_utc, played| {
            self.overlay_event.raise(&OverlayEvent {
                kind,
                host: line.entry.snapshot(),
                overlay: line.overlay.as_ref().clone(),
                at_utc,
                started_at_utc,
                played,
            });
        };
        // La ligne hote remonte et sa cue est desarmee ; sans effet si la voix finit seule.
        let release_host = |up: TimeSpan| -> Result<(), AudioError> {
            let Some(host) = voice.read(|v| v.host.clone()) else {
                return Ok(());
            };
            if !host.read(|s| s.overlay.as_ref().is_some_and(|o| std::ptr::eq(o.as_ref(), voice))) {
                return Ok(());
            }
            host.player.arm_overlay(None);
            if host.read(|s| s.started && !s.cut_requested) {
                host.player.ramp_gain(1.0, up)?;
            }
            host.write(|s| s.overlay = None);
            Ok(())
        };
        match event.kind {
            AudioEventKind::PlayerStarted => {
                let Some(line) = line else { return voice.player.stop() }; // liberee au meme instant (hote coupe) : rien ne doit sortir
                if voice.started_at_utc().is_none() {
                    let at = started_at(event, now);
                    voice.write(|v| v.started_at_utc = Some(at));
                    tracing::info!("ON AIR voix pendant {}", line.entry);
                    raise(&line, EntryEventKind::Started, at, Some(at), TimeSpan::ZERO);
                }
            }
            AudioEventKind::PlayerEnded | AudioEventKind::FadeCompleted | AudioEventKind::PlayerStopped => {
                let Some(line) = line else { return Ok(()) };
                if let Some(started) = voice.started_at_utc() {
                    let cut = voice.read(|v| v.cut_requested) || event.kind == AudioEventKind::PlayerStopped;
                    let kind = if cut { EntryEventKind::Cut } else { EntryEventKind::Ended };
                    raise(&line, kind, now, Some(started), voice.player.position());
                }
                // Voix finie avant la fin prevue (fichier plus court que ses marqueurs) : l'hote remonte.
                release_host(ms(line.overlay.duck_up_ms))?;
                voice.free();
            }
            AudioEventKind::DecodeError => {
                // Erreur d'une voix precedente du meme player, en route pendant le rechargement : elle ne concerne plus personne.
                let Some(line) = line.filter(|l| l.tag == event.data) else {
                    return Ok(());
                };
                let (id, title) = line.entry.with(|e| (e.id, e.title.clone()));
                let message = format!(
                    "Voix pendant « {title} » illisible ({}) : l'élément passe sans elle.",
                    line.overlay.file_path
                );
                self.raise_incident("fichier", message, Some(id));
                if let Some(started) = voice.started_at_utc() {
                    raise(&line, EntryEventKind::Cut, now, Some(started), voice.player.position());
                }
                release_host(OVERLAY_CUT_FADE)?; // une baisse deja entamee se defait
                voice.free();
            }
            _ => {}
        }
        Ok(())
    }

    /// Baisse sous un voice track pose avant / apres un element, recalculee a chaque tour en AUTO, sans allocation tant que rien ne change :
    ///  - l'element a l'antenne arme sur un VT qui baisse descend juste avant la voix (son segue moins la descente), ne fond plus a son segue, reste baisse sous la voix et
    ///    s'eteint en `up_ms` au depart du suivant du VT (a la fin de la voix sans suivant lance dessous) ;
    ///  - l'element arme sur le segue d'un VT a l'antenne qui baisse part baisse et remonte en `up_ms` a la fin de la voix.
    ///
    /// Hors de ces cas, une baisse armee sur un element pas encore parti (ou avant son segue) est retiree et son fondu de segue retabli.
    pub fn update_voice_ducks(
        &self,
        slots: &[Arc<Slot>],
        on_air: Option<(&Arc<Slot>, &EntryRef)>,
        armed: Option<&Arc<Slot>>,
    ) -> Result<(), AudioError> {
        if let Some((host, entry)) = on_air {
            let next = armed
                .and_then(|a| a.entry())
                .and_then(|vt| ducking_voice_track(&vt))
                .filter(|_| !host.cut_requested());
            let before_segue = host.remaining_to_segue(entry) > TimeSpan::ZERO;
            let current = host.read(|s| s.duck.as_ref().map(|(cue, _)| cue.clone()));
            // L'element a l'antenne peut porter encore la baisse de son propre debut (lance sous un VT) : on attend qu'elle soit remontee.
            let lead_active = current
                .as_ref()
                .is_some_and(|c| !c.release_to_silence() && host.player.position_frames() < c.duck_end_frame() + i64::from(c.up_frames()));
            match next {
                Some(vt) if before_segue && !lead_active => {
                    let (next_start, cue_in) = entry.with(|e| (e.next_start_ms(), e.cue_in_ms()));
                    let start_offset = host.read(|s| s.start_offset);
                    let key = DuckKey {
                        host_next_start_ms: next_start,
                        start_offset,
                        ..vt
                    };
                    if host.read(|s| s.duck.as_ref().is_none_or(|(_, k)| *k != key)) {
                        // Une baisse qui s'eteint remplace le fondu de segue dans le player : l'element reste sous la voix (Player::arm_duck).
                        let hold = ms((key.vt_next_start_ms - key.vt_cue_in_ms).max(0));
                        self.arm_duck(host, key, ms(next_start - cue_in) - start_offset, hold, true);
                    }
                }
                None if before_segue && current.is_some_and(|c| c.release_to_silence()) => host.clear_duck(true)?,
                _ => {}
            }
        }

        for slot in slots {
            if slot.read(|s| s.started || s.entry.is_none()) {
                continue;
            }
            let under = on_air
                .filter(|_| armed.is_some_and(|a| Arc::ptr_eq(a, slot)))
                .and_then(|(_, vt)| ducking_voice_track(vt))
                .filter(|vt| vt.vt_cue_out_ms > vt.vt_next_start_ms);
            match under {
                Some(key) => {
                    if slot.read(|s| s.duck.as_ref().is_none_or(|(_, k)| *k != key)) {
                        let hold = ms(key.vt_cue_out_ms - key.vt_next_start_ms);
                        self.arm_duck(slot, key, TimeSpan::ZERO, hold, false);
                    }
                }
                None => slot.clear_duck(false)?,
            }
        }
        Ok(())
    }

    /// Baisse avant la voix (`outgoing` : descente, puis extinction apres la voix), ou des le depart (remontee apres la voix).
    fn arm_duck(&self, slot: &Slot, key: DuckKey, start: TimeSpan, hold: TimeSpan, outgoing: bool) {
        let down = if outgoing { ms(key.duck.down_ms) } else { TimeSpan::ZERO };
        let cue = OverlayCue::from_times(
            self.audio.format(),
            None,
            start,
            hold,
            key.duck.duck_db,
            down,
            ms(key.duck.up_ms),
            outgoing,
        );
        let cue = Arc::new(cue);
        slot.write(|s| s.duck = Some((cue.clone(), key)));
        slot.player.arm_duck(Some(cue));
    }
}

/// Un voice track qui baisse ses voisins : de quoi construire la baisse, cote suivant.
fn ducking_voice_track(entry: &EntryRef) -> Option<DuckKey> {
    entry.with(|e| {
        let duck = e.duck.as_ref().filter(|d| e.kind == ItemKind::Voicetrack && d.is_active())?;
        Some(DuckKey {
            voice_track_id: e.id,
            host_next_start_ms: -1,
            start_offset: TimeSpan::ZERO,
            vt_cue_in_ms: e.cue_in_ms(),
            vt_next_start_ms: e.next_start_ms(),
            vt_cue_out_ms: e.cue_out_ms(),
            duck: duck.clone(),
        })
    })
}
