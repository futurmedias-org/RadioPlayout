//! Audio de la session de voice tracking côté studio. Porte de `VoiceTrackAudio.cs`.

use std::path::Path;
use std::sync::{Arc, Mutex};

use radio_audio::recording::{
    AudioInputBackend, AudioInputSettings, VoiceProcessorSettings, VoiceRecorder, VoiceRecorderOptions, WavSampleFormat,
};
use radio_audio::{AudioEngine, AudioError, FadeCurve, MixBus, OverlayCue, Player, PlayerItem, PlayerState, TimeSpan};
use radio_automation::PlaylistEntry;
use radio_automation::voice_tracking::{RecordingResult, VoiceMonitorDuck, VoiceTrackAudio, VoiceTrackRecorder};
use radio_contracts::{VoiceOverlayDto, voice_overlay_rules};

use crate::cue_auditioner::{millis, position_ms};
use crate::error::Result;
use crate::files::lock;
use crate::voice_track_studio::{VoiceOverReplay, VoiceTrackLiveWave, VoiceTrackReplay, VoiceTrackReplayRequest};

type BeforeListen = Box<dyn Fn() + Send + Sync>;

/// Deux players dédiés (fin du précédent, début du suivant) sur le bus d'écoute fourni (PFL / casque, jamais l'antenne) et un enregistreur micro. Les positions sont exprimées en ms dans le
/// fichier, comme les marqueurs de la playlist. Capacités studio en plus du contrat de session : la crête réelle par tic pour l'onde en direct ([`VoiceTrackLiveWave`]) et la réécoute du
/// résultat ([`VoiceTrackReplay`], [`VoiceOverReplay`] : un troisième player créé à la demande pour la voix, les trois chaînés par le segue).
///
/// `VoiceTrackAudio` en C# ; ce nom est ici celui du contrat de `radio-automation`.
pub struct StudioVoiceTrackAudio {
    engine: Arc<AudioEngine>,
    cue_bus: Arc<MixBus>,
    previous: Arc<Player>,
    next: Arc<Player>,
    recorder: VoiceRecorderAdapter,
    before_listen: Option<BeforeListen>,
    state: Mutex<State>,
}

struct State {
    voice: Option<Arc<Player>>,
    previous_start_ms: i32,
    next_start_ms: i32,
    voice_start_ms: i32,
    stop_after_next_ms: i32,
    replay_active: bool,
    next_start_gain: f32,
    overlay_host_start_ms: i32,
    overlay_voice_start_ms: i32,
}

/// Réglages d'ouverture de [`StudioVoiceTrackAudio`].
pub struct VoiceTrackAudioOptions {
    /// Entrée à ouvrir ; `None` = l'entrée par défaut au format du moteur.
    pub input: Option<AudioInputSettings>,
    pub processing: VoiceProcessorSettings,
    pub sample_format: WavSampleFormat,
    /// Appelé avant chaque écoute lancée sur le bus : le voice track s'entend à 100 %, quel que soit le volume des autres écoutes.
    pub before_listen: Option<BeforeListen>,
}

impl Default for VoiceTrackAudioOptions {
    fn default() -> Self {
        VoiceTrackAudioOptions {
            input: None,
            processing: VoiceProcessorSettings::DEFAULT,
            sample_format: WavSampleFormat::Pcm24,
            before_listen: None,
        }
    }
}

impl StudioVoiceTrackAudio {
    /// - `audio` : moteur (fabrique des players) ;
    /// - `cue_bus` : bus d'écoute du studio ;
    /// - `input_backend` : pilote d'entrée du système, ou `NullAudioInputBackend` sans micro. Micro absent : erreur ici.
    pub fn new(
        audio: Arc<AudioEngine>,
        cue_bus: Arc<MixBus>,
        input_backend: &dyn AudioInputBackend,
        options: VoiceTrackAudioOptions,
    ) -> Result<Self> {
        let settings = options.input.unwrap_or_else(|| AudioInputSettings {
            format: audio.format(),
            ..AudioInputSettings::default()
        });
        let recorder = VoiceRecorder::new(
            input_backend,
            &settings,
            VoiceRecorderOptions {
                processing: options.processing,
                sample_format: options.sample_format,
                ..VoiceRecorderOptions::default()
            },
        )?;
        // Bus plein : ni le micro (rendu en sortant d'ici) ni le premier player ne restent derrière l'erreur.
        let previous = audio.create_player(&cue_bus)?;
        let next = audio
            .create_player(&cue_bus)
            .inspect_err(|_| release(&audio, &previous, &cue_bus))?;
        Ok(StudioVoiceTrackAudio {
            engine: audio,
            cue_bus,
            previous,
            next,
            recorder: VoiceRecorderAdapter::new(recorder),
            before_listen: options.before_listen,
            state: Mutex::new(State {
                voice: None,
                previous_start_ms: 0,
                next_start_ms: 0,
                voice_start_ms: 0,
                stop_after_next_ms: 0,
                replay_active: false,
                next_start_gain: 1.0,
                overlay_host_start_ms: 0,
                overlay_voice_start_ms: 0,
            }),
        })
    }

    /// Enregistreur concret (réglages, entrée, frames perdues).
    pub fn voice_recorder(&self) -> &VoiceRecorder {
        &self.recorder.inner
    }

    fn before_listen(&self) {
        if let Some(before) = &self.before_listen {
            before();
        }
    }

    fn voice(&self, state: &mut State) -> std::result::Result<Arc<Player>, AudioError> {
        Ok(match &state.voice {
            Some(voice) => Arc::clone(voice),
            None => Arc::clone(state.voice.insert(self.engine.create_player(&self.cue_bus)?)),
        })
    }

    fn halt(&self, state: &mut State, fade: TimeSpan) {
        state.replay_active = false;
        self.previous.arm_next(None);
        self.previous.arm_overlay(None); // une voix posée pas encore partie ne part plus pendant le fondu
        if let Some(voice) = &state.voice {
            voice.arm_next(None);
        }
        stop_one(&self.previous, fade);
        if let Some(voice) = &state.voice {
            stop_one(voice, fade);
        }
        stop_one(&self.next, fade);
    }

    /// Position dans le fichier pendant la réécoute : seulement quand il joue vraiment (un player armé n'a pas encore de tête de lecture).
    fn replay_position(&self, pick: impl FnOnce(&State) -> (Option<Arc<Player>>, i32)) -> Option<i32> {
        let state = lock(&self.state);
        let (player, start_ms) = pick(&state);
        player
            .as_deref()
            .filter(|p| state.replay_active && p.state() == PlayerState::Playing)
            .map(|p| start_ms.saturating_add(position_ms(p)))
    }

    /// La chaîne tourne tant qu'un des players lit ou ouvre son fichier (un player armé attend, prêt, pendant que le précédent joue).
    fn replaying(&self) -> bool {
        let state = lock(&self.state);
        let live = |p: &Arc<Player>| matches!(p.state(), PlayerState::Loading | PlayerState::Playing);
        state.replay_active && (live(&self.previous) || state.voice.as_ref().is_some_and(live) || live(&self.next))
    }

    fn cue(
        &self,
        voice: Option<Arc<Player>>,
        start_ms: i32,
        length_ms: i32,
        duck: Duck,
        release_to_silence: bool,
    ) -> Option<Arc<OverlayCue>> {
        Some(Arc::new(OverlayCue::from_times(
            self.engine.format(),
            voice,
            millis(start_ms.max(0)),
            millis(length_ms.max(0)),
            duck.db,
            millis(duck.down_ms),
            millis(duck.up_ms),
            release_to_silence,
        )))
    }
}

#[derive(Clone, Copy)]
struct Duck {
    db: f64,
    down_ms: i32,
    up_ms: i32,
}

fn release(engine: &AudioEngine, player: &Arc<Player>, bus: &Arc<MixBus>) {
    if let Err(e) = engine.release_player(player, bus) {
        tracing::debug!("Voice tracking : player non rendu : {e}");
    }
}

/// Fondu sur un player en lecture ; arrêt sur les autres (annule aussi un départ en attente).
fn stop_one(player: &Player, fade: TimeSpan) {
    let stopped = if fade > TimeSpan::ZERO && player.state() == PlayerState::Playing {
        player.fade_out(fade, FadeCurve::Logarithmic)
    } else {
        player.stop()
    };
    if let Err(e) = stopped {
        // File de commandes saturée = thread audio arrêté : plus rien ne sonne.
        tracing::debug!("Voice tracking : arrêt sans effet : {e}");
    }
}

fn play(player: &Player, entry: &PlaylistEntry, start_ms: i32, end_ms: i32) -> std::result::Result<(), AudioError> {
    player.load(PlayerItem {
        gain_db: entry.cues.gain_db,
        tag: entry.id,
        ..PlayerItem::new(
            &entry.file_path,
            millis(start_ms),
            Some(end_ms).filter(|end| *end > start_ms).map(millis),
            None,
            millis(entry.fade_out_ms.max(0)),
        )
    })?;
    player.play()
}

/// Position dans le fichier : départ + position lue ; le départ tant qu'il est en attente ; `None` arrêté ou terminé.
fn position_of(player: &Player, start_ms: i32) -> Option<i32> {
    match player.state() {
        PlayerState::Playing => Some(start_ms.saturating_add(position_ms(player))),
        PlayerState::Loading | PlayerState::Ready => Some(start_ms),
        _ => None,
    }
}

impl VoiceTrackAudio for StudioVoiceTrackAudio {
    fn play_previous(&self, previous: &PlaylistEntry, start_ms: i32) -> std::result::Result<(), AudioError> {
        self.before_listen();
        let mut state = lock(&self.state);
        state.replay_active = false;
        let end = previous.cue_out_ms();
        state.previous_start_ms = start_ms.clamp(0, end.max(0));
        self.previous.arm_overlay(None);
        self.previous.arm_duck(None);
        play(&self.previous, previous, state.previous_start_ms, end)
    }

    fn play_next(&self, next: &PlaylistEntry) -> std::result::Result<(), AudioError> {
        self.before_listen();
        let mut state = lock(&self.state);
        state.next_start_ms = next.cue_in_ms().max(0);
        // Suivant lancé sous la voix : il part au gain réglé (baissé sous la voix), jusqu'à l'arrêt de la prise.
        let gain = state.next_start_gain;
        self.next
            .arm_duck((gain < 1.0).then(|| Arc::new(OverlayCue::new(None, 0, i64::MAX / 4, gain, 0, 0, false))));
        play(&self.next, next, state.next_start_ms, next.cue_out_ms())
    }

    fn stop_all(&self, fade: TimeSpan) {
        self.halt(&mut lock(&self.state), fade);
    }

    fn previous_position_ms(&self) -> Option<i32> {
        position_of(&self.previous, lock(&self.state).previous_start_ms)
    }

    fn next_position_ms(&self) -> Option<i32> {
        position_of(&self.next, lock(&self.state).next_start_ms)
    }

    fn recorder(&self) -> &dyn VoiceTrackRecorder {
        &self.recorder
    }

    fn monitor_duck(&self) -> Option<&dyn VoiceMonitorDuck> {
        Some(self)
    }
}

/// Baisse à l'écoute pendant la prise (complément ADR-0014 du 2026-10-01).
impl VoiceMonitorDuck for StudioVoiceTrackAudio {
    fn duck_previous(&self, gain_linear: f32, ramp_ms: i32) {
        if let Err(e) = self.previous.ramp_gain(gain_linear, millis(ramp_ms.max(0))) {
            tracing::debug!("Voice tracking : baisse sans effet : {e}");
        }
    }

    fn set_next_start_gain(&self, gain_linear: f32) {
        lock(&self.state).next_start_gain = if gain_linear.is_finite() {
            gain_linear.clamp(0.0, 1.0)
        } else {
            1.0
        };
    }
}

impl VoiceTrackLiveWave for StudioVoiceTrackAudio {
    fn take_peak(&self) -> f32 {
        self.recorder.inner.take_peak()
    }
}

impl VoiceTrackReplay for StudioVoiceTrackAudio {
    fn is_replaying(&self) -> bool {
        self.replaying()
    }

    fn previous_position_ms(&self) -> Option<i32> {
        self.replay_position(|s| (Some(Arc::clone(&self.previous)), s.previous_start_ms))
    }

    fn voice_position_ms(&self) -> Option<i32> {
        self.replay_position(|s| (s.voice.clone(), s.voice_start_ms))
    }

    fn next_position_ms(&self) -> Option<i32> {
        let state = lock(&self.state);
        if !state.replay_active || self.next.state() != PlayerState::Playing {
            return None;
        }
        let position = position_ms(&self.next);
        if state.stop_after_next_ms > 0 && position >= state.stop_after_next_ms {
            stop_one(&self.next, TimeSpan::ZERO);
            return None;
        }
        Some(state.next_start_ms.saturating_add(position))
    }

    /// Rejoue le résultat comme l'automation le fera : A depuis `lead_in_ms` avant son enchaînement révisé (fondu compris), la voix armée sur ce segue, B armé sur le segue de la voix. Sans
    /// précédent la voix part tout de suite ; sans suivant elle joue jusqu'à sa fin.
    fn play_result(&self, request: &VoiceTrackReplayRequest) -> Result<()> {
        self.before_listen();
        let mut state = lock(&self.state);
        self.halt(&mut state, TimeSpan::ZERO);
        let voice = self.voice(&mut state)?;
        let vt = &request.voice_track;
        let (vt_cue_in, vt_cue_out) = (vt.cue_in_ms().max(0), vt.cue_out_ms());
        let vt_segue = vt.cues.segue_ms.unwrap_or(vt_cue_out).clamp(vt_cue_in, vt_cue_in.max(vt_cue_out));
        state.stop_after_next_ms = request.stop_after_next_ms.max(0);

        // Baisse de ce qui joue sous la voix (complément ADR-0014 du 2026-10-01) : la même mécanique que le moteur d'antenne.
        let duck = vt.duck.as_ref().filter(|d| d.is_active()).map(voice_overlay_rules::normalize_duck);
        self.previous.arm_overlay(None);
        self.previous.arm_duck(None);
        self.next.arm_duck(None);
        if let Some(previous) = &request.previous {
            let cues = request.previous_cues.as_ref().unwrap_or(&previous.cues);
            let (cue_in, cue_out) = (previous.cue_in_ms(), previous.cue_out_ms());
            let segue = cues.segue_ms.unwrap_or(cue_out).clamp(cue_in, cue_in.max(cue_out));
            let start = cue_in.max(segue - request.lead_in_ms.max(0));
            state.previous_start_ms = start;
            let fade = cues.fade_out_ms.unwrap_or(previous.fade_out_ms);
            self.previous.load(PlayerItem {
                gain_db: previous.cues.gain_db,
                tag: previous.id,
                ..PlayerItem::new(
                    &previous.file_path,
                    millis(start),
                    Some(cue_out).filter(|out| *out > start).map(millis),
                    Some(millis(start.max(segue))),
                    millis(fade.max(0)),
                )
            })?;
            if let Some(d) = &duck {
                let duck = Duck {
                    db: d.duck_db,
                    down_ms: d.down_ms,
                    up_ms: d.up_ms,
                };
                self.previous
                    .arm_duck(self.cue(None, segue - start, vt_segue - vt_cue_in, duck, true));
            }
        }

        state.voice_start_ms = vt_cue_in;
        // Le VT ne fond pas : au segue B démarre et la voix continue jusqu'à son cue-out (talk-over), comme à l'antenne.
        voice.load(PlayerItem {
            gain_db: vt.cues.gain_db,
            tag: vt.id,
            ..PlayerItem::new(
                &vt.file_path,
                millis(vt_cue_in),
                Some(vt_cue_out).filter(|out| *out > vt_cue_in).map(millis),
                request.next.as_ref().map(|_| millis(vt_segue)),
                TimeSpan::ZERO,
            )
        })?;

        if let Some(next) = &request.next {
            let start = next.cue_in_ms().max(0);
            state.next_start_ms = start;
            self.next.load(PlayerItem {
                gain_db: next.cues.gain_db,
                tag: next.id,
                ..PlayerItem::new(
                    &next.file_path,
                    millis(start),
                    Some(next.cue_out_ms()).filter(|out| *out > start).map(millis),
                    None,
                    TimeSpan::ZERO,
                )
            })?;
            if let Some(d) = duck.as_ref().filter(|_| vt_cue_out > vt_segue) {
                let duck = Duck {
                    db: d.duck_db,
                    down_ms: 0,
                    up_ms: d.up_ms,
                };
                self.next.arm_duck(self.cue(None, 0, vt_cue_out - vt_segue, duck, false));
            }
            voice.arm_next(Some(Arc::clone(&self.next)));
        }

        state.replay_active = true;
        if request.previous.is_some() {
            self.previous.arm_next(Some(voice));
            self.previous.play()?;
        } else {
            voice.play()?;
        }
        Ok(())
    }

    fn stop_replay(&self) {
        self.stop_all(TimeSpan::from_millis(150));
    }
}

impl VoiceOverReplay for StudioVoiceTrackAudio {
    fn is_replaying(&self) -> bool {
        self.replaying()
    }

    fn host_replay_position_ms(&self) -> Option<i32> {
        self.replay_position(|s| (Some(Arc::clone(&self.previous)), s.overlay_host_start_ms))
    }

    fn voice_replay_position_ms(&self) -> Option<i32> {
        self.replay_position(|s| (s.voice.clone(), s.overlay_voice_start_ms))
    }

    /// L'hôte depuis `lead_in_ms` avant la voix, la voix armée sur lui (descente, départ à l'échantillon près, remontée), exactement comme le moteur d'antenne la jouera ; le tout sur le bus
    /// d'écoute.
    fn play_overlay(&self, host: &PlaylistEntry, overlay: &VoiceOverlayDto, lead_in_ms: i32) -> Result<()> {
        self.before_listen();
        let mut state = lock(&self.state);
        self.halt(&mut state, TimeSpan::ZERO);
        let voice = self.voice(&mut state)?;
        let o = voice_overlay_rules::normalize(overlay);
        let (cue_in, cue_out) = (host.cue_in_ms(), host.cue_out_ms());
        let voice_at_file = cue_in.saturating_add(o.offset_ms);
        let host_start = (voice_at_file - lead_in_ms.max(0)).clamp(cue_in, cue_in.max(cue_out - 1));
        state.overlay_host_start_ms = host_start;
        state.overlay_voice_start_ms = o.cue_in_ms;
        self.previous.arm_duck(None);
        self.previous.arm_next(None);
        self.previous.load(PlayerItem {
            gain_db: host.cues.gain_db,
            tag: host.id,
            ..PlayerItem::new(
                &host.file_path,
                millis(host_start),
                Some(cue_out).filter(|out| *out > host_start).map(millis),
                None,
                TimeSpan::ZERO,
            )
        })?;
        voice.arm_next(None);
        voice.load(PlayerItem {
            gain_db: o.gain_db as f32,
            tag: host.id,
            ..PlayerItem::new(
                &o.file_path,
                millis(o.cue_in_ms),
                Some(o.cue_out_ms).filter(|out| *out > o.cue_in_ms).map(millis),
                None,
                TimeSpan::ZERO,
            )
        })?;
        let duck = Duck {
            db: o.duck_db,
            down_ms: o.duck_down_ms,
            up_ms: o.duck_up_ms,
        };
        self.previous
            .arm_overlay(self.cue(Some(voice), voice_at_file - host_start, o.voice_ms(), duck, false));
        state.replay_active = true;
        self.previous.play()?;
        Ok(())
    }

    fn stop_replay(&self) {
        self.stop_all(TimeSpan::from_millis(150));
    }
}

impl Drop for StudioVoiceTrackAudio {
    fn drop(&mut self) {
        let mut state = lock(&self.state);
        self.halt(&mut state, TimeSpan::ZERO);
        self.recorder.inner.dispose();
        for player in [Some(&self.previous), Some(&self.next), state.voice.as_ref()].into_iter().flatten() {
            release(&self.engine, player, &self.cue_bus);
        }
    }
}

/// Adapte [`VoiceRecorder`] (`radio-audio`) au contrat [`VoiceTrackRecorder`] (`radio-automation`) : le premier crate ne peut pas dépendre du second, l'adaptation vit donc côté client.
pub struct VoiceRecorderAdapter {
    inner: VoiceRecorder,
}

impl VoiceRecorderAdapter {
    pub fn new(inner: VoiceRecorder) -> Self {
        VoiceRecorderAdapter { inner }
    }

    pub fn inner(&self) -> &VoiceRecorder {
        &self.inner
    }
}

impl VoiceTrackRecorder for VoiceRecorderAdapter {
    fn is_recording(&self) -> bool {
        self.inner.is_recording()
    }
    fn elapsed(&self) -> TimeSpan {
        self.inner.elapsed()
    }
    fn input_peak_dbfs(&self) -> f64 {
        self.inner.input_peak_dbfs()
    }
    fn gain_reduction_db(&self) -> f64 {
        self.inner.gain_reduction_db()
    }
    fn gate_open(&self) -> bool {
        self.inner.gate_open()
    }
    fn start(&self, file_path: &Path) -> std::result::Result<(), AudioError> {
        self.inner.start(file_path)
    }
    fn stop(&self) -> std::result::Result<RecordingResult, AudioError> {
        let r = self.inner.stop()?;
        Ok(RecordingResult {
            file_path: r.file_path.to_string_lossy().into_owned(),
            duration_ms: r.duration_ms,
            leading_silence_ms: r.leading_silence_ms,
            trailing_silence_ms: r.trailing_silence_ms,
            peak_dbfs: r.peak_dbfs,
            format: r.format,
        })
    }
}
