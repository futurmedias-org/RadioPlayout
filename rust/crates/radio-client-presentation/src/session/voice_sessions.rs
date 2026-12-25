//! Prises de voix ouvertes pour les editeurs.

use std::{fmt, sync::Arc};

use radio_audio::AudioError;
use radio_automation::{
    PlaylistEntry,
    voice_tracking::{VoiceMonitorDuck, VoiceOver, VoiceTrack, VoiceTrackAudio},
};
use radio_client_core::voice_track_studio::{VoiceOverReplay, VoiceTrackLiveWave, VoiceTrackReplay};

use crate::{
    abstractions::{Answer, Worker},
    services::{demo_voice_over_session::DemoVoiceOverSession, demo_voice_track_session::DemoVoiceTrackSession},
};

/// Une prise entre deux elements, et ce que son audio sait faire de plus.
#[derive(Clone)]
pub struct VoiceTrackTake {
    pub session: Arc<dyn VoiceTrack>,
    /// Crete reelle du micro pour l'onde en direct.
    pub live_wave: Option<Arc<dyn VoiceTrackLiveWave>>,
    pub replay: Option<Arc<dyn VoiceTrackReplay>>,
    /// Audio du studio, qui baisse la musique au casque.
    pub audio: Option<Arc<dyn VoiceTrackAudio>>,
}

/// Une prise posee pendant un element.
#[derive(Clone)]
pub struct VoiceOverTake {
    pub session: Arc<dyn VoiceOver>,
    pub live_wave: Option<Arc<dyn VoiceTrackLiveWave>>,
    pub replay: Option<Arc<dyn VoiceOverReplay>>,
}

impl VoiceTrackTake {
    /// Session sans reecoute ni onde reelle.
    pub fn plain(session: Arc<dyn VoiceTrack>) -> Self {
        Self {
            session,
            live_wave: None,
            replay: None,
            audio: None,
        }
    }

    /// Session qui sait tout faire elle-meme.
    pub fn complete<S: VoiceTrack + VoiceTrackLiveWave + VoiceTrackReplay + 'static>(session: Arc<S>) -> Self {
        Self {
            live_wave: Some(session.clone()),
            replay: Some(session.clone()),
            session,
            audio: None,
        }
    }

    pub fn monitor(&self) -> Option<&dyn VoiceMonitorDuck> {
        self.audio.as_ref()?.monitor_duck()
    }
}

impl VoiceOverTake {
    pub fn complete<S: VoiceOver + VoiceTrackLiveWave + VoiceOverReplay + 'static>(session: Arc<S>) -> Self {
        Self {
            live_wave: Some(session.clone()),
            replay: Some(session.clone()),
            session,
        }
    }
}

impl fmt::Debug for VoiceTrackTake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceTrackTake({:?})", self.session.state())
    }
}

impl fmt::Debug for VoiceOverTake {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceOverTake({:?})", self.session.state())
    }
}

/// Ouverture d'une voix entre deux elements, ou d'un seul.
pub type VoiceTrackFactory = Arc<dyn Fn(Option<PlaylistEntry>, Option<PlaylistEntry>) -> Result<VoiceTrackTake, AudioError> + Send + Sync>;
/// Ouverture d'une voix posee pendant un element.
pub type VoiceOverFactory = Arc<dyn Fn(PlaylistEntry) -> Result<VoiceOverTake, AudioError> + Send + Sync>;

/// Ouvre les prises, et fait leurs ordres sur le meme fil : ouvrir un micro, arreter un enregistrement ou lire son fichier peut attendre, et la fin d'une prise precede
/// toujours l'ouverture de la suivante.
#[derive(Clone)]
pub struct VoiceSessions {
    worker: Worker,
    tracks: VoiceTrackFactory,
    overs: VoiceOverFactory,
}

impl fmt::Debug for VoiceSessions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("VoiceSessions")
    }
}

impl VoiceSessions {
    pub fn new(tracks: VoiceTrackFactory, overs: VoiceOverFactory) -> Self {
        Self {
            worker: Worker::new("prises"),
            tracks,
            overs,
        }
    }

    /// Prises simulees, pour un poste sans audio.
    pub fn demo() -> Self {
        Self::new(Arc::new(demo_voice_track), Arc::new(|host| Ok(demo_voice_over(host))))
    }

    pub fn track(&self, previous: Option<PlaylistEntry>, next: Option<PlaylistEntry>) -> Answer<Result<VoiceTrackTake, AudioError>> {
        let open = self.tracks.clone();
        self.open(move || open(previous, next))
    }

    pub fn over(&self, host: PlaylistEntry) -> Answer<Result<VoiceOverTake, AudioError>> {
        let open = self.overs.clone();
        self.open(move || open(host))
    }

    fn open<T: Send + 'static>(&self, open: impl FnOnce() -> Result<T, AudioError> + Send + 'static) -> Answer<Result<T, AudioError>> {
        let answer = self.run(open);
        Box::pin(async move {
            let interrupted = || Err(AudioError::InvalidOperation("Ouverture de la prise interrompue.".to_owned()));
            answer.await.unwrap_or_else(interrupted)
        })
    }

    /// Un ordre a une prise, apres ceux deja donnes. La reponse s'attend, ou se lache.
    pub fn run<T: Send + 'static>(&self, order: impl FnOnce() -> T + Send + 'static) -> Answer<Option<T>> {
        self.worker.run(order)
    }
}

pub(super) fn demo_voice_track(previous: Option<PlaylistEntry>, next: Option<PlaylistEntry>) -> Result<VoiceTrackTake, AudioError> {
    Ok(VoiceTrackTake::complete(Arc::new(DemoVoiceTrackSession::new(
        previous, next, None,
    )?)))
}

pub(super) fn demo_voice_over(host: PlaylistEntry) -> VoiceOverTake {
    VoiceOverTake::complete(Arc::new(DemoVoiceOverSession::new(host, None)))
}
