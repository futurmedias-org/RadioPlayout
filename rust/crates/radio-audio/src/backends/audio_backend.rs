use std::sync::Arc;

use crate::audio_format::{AudioApi, AudioDeviceInfo, AudioFormat, AudioOutputSettings};
use crate::error::AudioError;

/// Abstraction du pilote de sortie : pilotes du poste (WASAPI, Core Audio, ASIO) et `NullAudioBackend` (horloge logicielle).
/// Un autre pilote peut etre ajoute sans toucher au moteur ni au metier.
pub trait AudioBackend: Send + Sync {
    fn name(&self) -> &str;

    fn enumerate_output_devices(&self) -> Vec<AudioDeviceInfo>;

    /// Ouvre une sortie. Le callback sera appele depuis le thread du pilote :
    /// il doit respecter le contrat temps reel (voir la documentation du crate).
    fn open_output(
        &self,
        settings: &AudioOutputSettings,
        callback: Arc<dyn AudioRenderCallback>,
    ) -> Result<Arc<dyn AudioOutput>, AudioError>;
}

/// Une sortie physique ou logicielle ouverte.
pub trait AudioOutput: Send + Sync {
    /// Format reellement negocie avec le pilote (peut differer de la demande).
    fn format(&self) -> AudioFormat;

    /// Taille du tampon pilote en frames : borne de la latence de sortie.
    fn buffer_frames(&self) -> usize;

    /// API reellement utilisee (repli exclusif -> partage possible).
    fn effective_api(&self) -> AudioApi;

    fn device_name(&self) -> &str;

    fn start(&self) -> Result<(), AudioError>;

    fn stop(&self);

    /// Ferme la sortie pour de bon. Par defaut : l'arrete.
    fn dispose(&self) {
        self.stop();
    }

    /// Taille reelle des blocs demandes par le pilote, si la sortie la mesure (`IAudioOutputDiagnostics` de la version C#).
    fn observed_callback_frames(&self) -> Option<usize> {
        None
    }

    /// Vrai une fois quand le pilote demande a etre rouvert (ASIO : reglage change dans son panneau). Rouvrir du fil qui a ouvert la sortie.
    fn take_reset_request(&self) -> bool {
        false
    }
}

/// Contrat de rendu. Une seule methode, appelee sur le thread audio.
pub trait AudioRenderCallback: Send + Sync {
    /// Remplit `interleaved` (frames * channels echantillons) avec de l'audio.
    /// Doit TOUJOURS remplir la totalite du tampon (silence si rien a jouer).
    /// Interdit : allocation, verrou, I/O, panique sortante.
    fn render(&self, interleaved: &mut [f32], frames: usize);
}
