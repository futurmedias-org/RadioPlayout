use std::fmt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, RwLock};

use radio_audio::{AudioApi, AudioError};
use radio_contracts::text::{eq_ignore_case, is_blank, upper};

use crate::interop::{
    CONTEXT_NULL_BACKEND, ContextPtr, DeviceKind, LibraryError, RaDeviceInfo, RadioAudioNative, StreamHandle, fixed_utf8, lock,
};

/// Backend effectivement ouvert par un contexte miniaudio (`RA_BACKEND_*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(i32)]
pub enum NativeAudioBackend {
    Other = 0,
    /// Backend null de miniaudio : horloge logicielle, aucun peripherique (tests sans carte son).
    Null = 1,
    Wasapi = 2,
    CoreAudio = 3,
    PulseAudio = 4,
    Alsa = 5,
    Jack = 6,
}

impl NativeAudioBackend {
    fn from_code(code: i32) -> Self {
        match code {
            1 => NativeAudioBackend::Null,
            2 => NativeAudioBackend::Wasapi,
            3 => NativeAudioBackend::CoreAudio,
            4 => NativeAudioBackend::PulseAudio,
            5 => NativeAudioBackend::Alsa,
            6 => NativeAudioBackend::Jack,
            _ => NativeAudioBackend::Other,
        }
    }
}

/// Un peripherique vu par miniaudio. `id` : WASAPI = identifiant de point de terminaison MMDevice (le meme que NAudio, les reglages
/// existants restent valides) ; Core Audio = UID du peripherique. Canaux et frequence : format de mixage partage, 0 = inconnu ou non lu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeAudioDevice {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub channels: usize,
    pub sample_rate: u32,
}

/// Ouverture d'un contexte impossible. Le poste distingue les deux cas dans son journal, puis tourne sur l'horloge logicielle.
#[derive(Debug)]
pub enum NativeAudioError {
    /// Bibliotheque radioaudio absente, d'une autre architecture ou d'une autre version (`DllNotFoundException` du C#).
    LibraryNotLoaded(String),
    /// La bibliotheque est la, mais aucun pilote audio ne s'ouvre.
    Audio(AudioError),
}

impl fmt::Display for NativeAudioError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NativeAudioError::LibraryNotLoaded(m) => f.write_str(m),
            NativeAudioError::Audio(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for NativeAudioError {}

impl From<LibraryError> for NativeAudioError {
    fn from(LibraryError(message): LibraryError) -> Self {
        NativeAudioError::LibraryNotLoaded(message)
    }
}

impl From<AudioError> for NativeAudioError {
    fn from(error: AudioError) -> Self {
        NativeAudioError::Audio(error)
    }
}

impl From<NativeAudioError> for AudioError {
    fn from(error: NativeAudioError) -> Self {
        match error {
            NativeAudioError::LibraryNotLoaded(m) => AudioError::NotSupported(m),
            NativeAudioError::Audio(e) => e,
        }
    }
}

/// Chargement et version de la bibliotheque native radioaudio.
pub struct MiniaudioLibrary;

impl MiniaudioLibrary {
    /// Dossier ou chercher la bibliotheque avant celui de l'executable (tests, lancement depuis `cargo`). A appeler avant tout usage.
    pub fn search_in(directory: impl Into<PathBuf>) {
        crate::interop::search_in(directory.into());
    }

    /// Charge la bibliotheque native (a cote de l'executable) et verifie sa version d'interface. Echoue si elle manque pour ce systeme, si
    /// elle n'est pas de la bonne architecture ou si elle est d'une autre version.
    pub fn ensure_loaded() -> Result<(), NativeAudioError> {
        RadioAudioNative::get()?;
        Ok(())
    }

    /// Version de miniaudio compilee dans la bibliotheque (« 0.11.26 »).
    pub fn miniaudio_version() -> Result<String, NativeAudioError> {
        Ok(RadioAudioNative::get()?.miniaudio_version())
    }
}

/// Contexte miniaudio : le pilote du systeme (WASAPI sous Windows, Core Audio sous macOS, PulseAudio ou ALSA sous Linux), ou le backend null
/// pour les tests. Un contexte du systeme ne retombe jamais en silence sur le backend null : sans pilote, la construction echoue.
/// Enumeration et ouverture sont serialisees par la bibliotheque native ; jamais appelees depuis un thread audio.
///
/// Les sorties et entrees ouvertes le gardent en vie. Il se ferme avec la derniere, ou avant par [`dispose`](Self::dispose).
pub struct MiniaudioContext {
    native: &'static RadioAudioNative,
    /// `None` une fois ferme. Tenu en lecture pendant chaque appel a la bibliotheque.
    handle: RwLock<Option<ContextPtr>>,
    streams: Mutex<Vec<Arc<StreamHandle>>>,
    backend: NativeAudioBackend,
    backend_name: String,
}

impl MiniaudioContext {
    /// Contexte du pilote du systeme.
    pub fn new() -> Result<Arc<Self>, NativeAudioError> {
        Self::with_flags(0)
    }

    /// Backend null de miniaudio (tests sans carte son).
    pub fn null() -> Result<Arc<Self>, NativeAudioError> {
        Self::with_flags(CONTEXT_NULL_BACKEND)
    }

    /// Contexte de test : backend null, et toute ouverture en mode exclusif refusee (pour eprouver le repli en partage).
    #[cfg(test)]
    pub(crate) fn null_refusing_exclusive() -> Result<Arc<Self>, NativeAudioError> {
        Self::with_flags(CONTEXT_NULL_BACKEND | crate::interop::CONTEXT_DENY_EXCLUSIVE)
    }

    fn with_flags(flags: i32) -> Result<Arc<Self>, NativeAudioError> {
        let native = RadioAudioNative::get()?;
        keep_com_alive();
        let handle = native
            .context_create(flags)
            .map_err(|code| AudioError::InvalidOperation(format!("Aucun pilote audio utilisable : {}.", native.describe(code))))?;
        // SAFETY: le contexte vient d'etre cree, personne d'autre ne le connait.
        let (code, name) = unsafe { native.context_backend(handle) };
        let backend = NativeAudioBackend::from_code(code);
        Ok(Arc::new(MiniaudioContext {
            native,
            handle: RwLock::new(Some(handle)),
            streams: Mutex::default(),
            backend,
            backend_name: if backend == NativeAudioBackend::Null {
                "null".to_owned()
            } else {
                name
            },
        }))
    }

    pub fn backend(&self) -> NativeAudioBackend {
        self.backend
    }

    /// Nom du pilote selon miniaudio (« WASAPI », « Core Audio », « null »).
    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    /// Pilote d'un systeme reel (pas le backend null de test).
    pub fn is_system_driver(&self) -> bool {
        self.backend != NativeAudioBackend::Null
    }

    /// Valeur de [`AudioApi`] du mode partage de ce pilote (WASAPI partage, Core Audio ; `Null` pour les autres).
    pub fn shared_api(&self) -> AudioApi {
        match self.backend {
            NativeAudioBackend::Wasapi => AudioApi::WasapiShared,
            NativeAudioBackend::CoreAudio => AudioApi::CoreAudio,
            _ => AudioApi::Null,
        }
    }

    pub(crate) fn native(&self) -> &'static RadioAudioNative {
        self.native
    }

    /// Appelle `body` avec le contexte, garde ouvert pendant l'appel.
    pub(crate) fn with_handle<R>(&self, body: impl FnOnce(ContextPtr) -> R) -> Result<R, AudioError> {
        let handle = self.handle.read().unwrap_or_else(PoisonError::into_inner);
        handle.map(body).ok_or(AudioError::Disposed("MiniaudioContext"))
    }

    /// Peripheriques d'un sens ; `with_format` lit aussi le format de mixage de chacun (un peu plus long).
    pub fn devices(&self, capture: bool, with_format: bool) -> Result<Vec<NativeAudioDevice>, AudioError> {
        let mut capacity = 32;
        loop {
            let mut buffer = vec![RaDeviceInfo::EMPTY; capacity];
            let total = self
                // SAFETY: `with_handle` garde le contexte ouvert pendant l'appel.
                .with_handle(|handle| unsafe { self.native.enumerate(handle, DeviceKind::of(capture), with_format, &mut buffer) })?
                .map_err(|code| {
                    let what = if capture { "entrées" } else { "sorties" };
                    AudioError::InvalidOperation(format!("Énumération des {what} impossible : {}.", self.native.describe(code)))
                })?;
            if total <= capacity {
                return Ok(buffer[..total].iter().map(device).collect());
            }
            capacity = total; // la liste a grandi entre-temps : on relit avec un tableau assez grand
        }
    }

    /// Format de mixage partage d'un peripherique (`None` = celui par defaut), en canaux et frequence : WASAPI = GetMixFormat, Core Audio =
    /// frequence nominale. 0 = inconnu (backend null). Echoue si le peripherique est absent.
    pub fn mix_format(&self, capture: bool, device_id: Option<&str>) -> Result<(usize, u32), AudioError> {
        // SAFETY: `with_handle` garde le contexte ouvert pendant l'appel.
        let read = self.with_handle(|handle| unsafe { self.native.mix_format(handle, DeviceKind::of(capture), device_id) })?;
        let (channels, rate) = read.map_err(|code| {
            let which = match device_id {
                None if capture => "de l'entrée par défaut".to_owned(),
                None => "de la sortie par défaut".to_owned(),
                Some(id) => format!("de « {id} »"),
            };
            AudioError::InvalidOperation(format!("Format de mixage {which} illisible : {}.", self.native.describe(code)))
        })?;
        Ok((usize::try_from(channels).unwrap_or(0), u32::try_from(rate).unwrap_or(0)))
    }

    /// Identifiant a ouvrir : `None` = peripherique par defaut ; sinon l'identifiant exact, ou a defaut le premier peripherique dont le nom
    /// contient le texte (meme regle que NAudio) ; echoue s'il n'y en a aucun.
    pub fn resolve_id(&self, capture: bool, id_or_name: Option<&str>) -> Result<Option<String>, AudioError> {
        let Some(wanted) = id_or_name.filter(|t| !is_blank(Some(t))) else {
            return Ok(None);
        };
        match find_device(&self.devices(capture, false)?, wanted) {
            Some(device) => Ok(Some(device.id.clone())),
            None => Err(AudioError::InvalidArgument(if capture {
                format!("Périphérique d'entrée introuvable : « {wanted} ».")
            } else {
                format!("Périphérique de sortie introuvable : « {wanted} ».")
            })),
        }
    }

    /// Canaux du peripherique a ouvrir : ceux du mixage partage, ou a defaut (format muet) ceux annonces par l'enumeration ; 0 = inconnus.
    pub(crate) fn device_channels(&self, capture: bool, id: Option<&str>) -> Result<usize, AudioError> {
        let (channels, _) = self.mix_format(capture, id)?;
        if channels > 0 {
            return Ok(channels);
        }
        let devices = self.devices(capture, true)?;
        let device = devices.iter().find(|d| id.map_or(d.is_default, |id| d.id == id));
        Ok(device.map_or(0, |d| d.channels))
    }

    pub(crate) fn track(&self, stream: Arc<StreamHandle>) {
        lock(&self.streams).push(stream);
    }

    pub(crate) fn untrack(&self, stream: &Arc<StreamHandle>) {
        lock(&self.streams).retain(|s| !Arc::ptr_eq(s, stream));
    }

    /// Ferme les flux encore ouverts, puis le contexte. Deux fois : sans effet.
    pub fn dispose(&self) {
        let mut handle = self.handle.write().unwrap_or_else(PoisonError::into_inner);
        let Some(context) = handle.take() else { return };
        let open = std::mem::take(&mut *lock(&self.streams));
        for stream in open {
            stream.close(); // attend aussi une fermeture deja commencee ailleurs
        }
        // SAFETY: retire de `handle` sous le verrou d'ecriture, donc plus aucun appel en cours ni a venir ; tous ses flux sont fermes.
        unsafe { self.native.context_destroy(context) };
    }
}

impl Drop for MiniaudioContext {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn device(info: &RaDeviceInfo) -> NativeAudioDevice {
    NativeAudioDevice {
        id: fixed_utf8(&info.id),
        name: fixed_utf8(&info.name),
        is_default: info.is_default != 0,
        channels: usize::try_from(info.channels).unwrap_or(0),
        sample_rate: u32::try_from(info.sample_rate).unwrap_or(0),
    }
}

/// L'identifiant exact, sinon le premier nom qui contient le texte ; sans tenir compte de la casse.
pub(crate) fn find_device<'a>(devices: &'a [NativeAudioDevice], wanted: &str) -> Option<&'a NativeAudioDevice> {
    let part = upper(wanted);
    devices
        .iter()
        .find(|d| eq_ignore_case(&d.id, wanted))
        .or_else(|| devices.iter().find(|d| upper(&d.name).contains(&part)))
}

/// miniaudio enumere les peripheriques par COM depuis le thread appelant. En .NET tout thread y a droit d'office ; ici, il faut qu'un espace
/// multithread existe dans le processus, et qu'il y reste.
#[cfg(windows)]
fn keep_com_alive() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: sans argument ni condition. Le jeton n'est jamais rendu : l'espace vit autant que le processus.
        // Echec (Windows 7) : l'enumeration le dira, avec le code de miniaudio.
        let _ = unsafe { windows::Win32::System::Com::CoIncrementMTAUsage() };
    });
}

#[cfg(not(windows))]
fn keep_com_alive() {}
