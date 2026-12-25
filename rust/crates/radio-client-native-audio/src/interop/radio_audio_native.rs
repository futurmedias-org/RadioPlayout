//! Fonctions de la bibliotheque C radioaudio (`native/radioaudio/radioaudio.h`), resolues au chargement. Les chaines entrent en UTF-8 et
//! sortent par des tampons fixes ([`RaDeviceInfo`], [`RaStreamInfo`]) ou des `const char*` statiques, lus sans liberation.

use std::error::Error;
use std::ffi::{CStr, CString, c_char, c_void};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use libloading::Library;

use super::lock;

/// Version de l'interface binaire attendue (`RA_ABI_VERSION`).
const ABI_VERSION: i32 = 1;

pub(crate) const CONTEXT_NULL_BACKEND: i32 = 1;
#[cfg(test)]
pub(crate) const CONTEXT_DENY_EXCLUSIVE: i32 = 2;

const ID_MAX: usize = 512;
const NAME_MAX: usize = 256;

/// `MA_NO_DEVICE` : peripherique absent.
pub(crate) const NO_DEVICE: i32 = -204;

/// Sens d'un peripherique (`RA_KIND_*`).
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub(crate) enum DeviceKind {
    Playback = 0,
    Capture = 1,
}

impl DeviceKind {
    pub fn of(capture: bool) -> Self {
        if capture { DeviceKind::Capture } else { DeviceKind::Playback }
    }
}

/// `ra_render_proc` : remplir `output` (`frames * channels` echantillons), toujours en entier.
pub(crate) type RenderProc = unsafe extern "C" fn(user: *mut c_void, output: *mut f32, frames: u32, channels: u32);
/// `ra_capture_proc` : `input` contient `frames * channels` echantillons.
pub(crate) type CaptureProc = unsafe extern "C" fn(user: *mut c_void, input: *const f32, frames: u32, channels: u32);

/// `ra_device_info` : identifiant et nom en UTF-8, format de mixage partage (0 = inconnu).
#[repr(C)]
#[derive(Clone)]
pub(crate) struct RaDeviceInfo {
    pub id: [u8; ID_MAX],
    pub name: [u8; NAME_MAX],
    pub is_default: i32,
    pub channels: i32,
    pub sample_rate: i32,
}

impl RaDeviceInfo {
    pub const EMPTY: RaDeviceInfo = RaDeviceInfo {
        id: [0; ID_MAX],
        name: [0; NAME_MAX],
        is_default: 0,
        channels: 0,
        sample_rate: 0,
    };
}

/// `ra_stream_info` : format cote callback et cote peripherique.
#[repr(C)]
pub(crate) struct RaStreamInfo {
    pub sample_rate: i32,
    pub channels: i32,
    pub period_frames: i32,
    pub device_sample_rate: i32,
    pub device_channels: i32,
    pub device_period_frames: i32,
    pub device_periods: i32,
    pub exclusive: i32,
    pub device_name: [u8; NAME_MAX],
}

impl RaStreamInfo {
    const EMPTY: RaStreamInfo = RaStreamInfo {
        sample_rate: 0,
        channels: 0,
        period_frames: 0,
        device_sample_rate: 0,
        device_channels: 0,
        device_period_frames: 0,
        device_periods: 0,
        exclusive: 0,
        device_name: [0; NAME_MAX],
    };
}

// Memes tailles que les structures du C : une erreur de disposition corromprait la memoire en silence.
const _: () = assert!(size_of::<RaDeviceInfo>() == ID_MAX + NAME_MAX + 3 * 4);
const _: () = assert!(size_of::<RaStreamInfo>() == 8 * 4 + NAME_MAX);

/// Texte d'un tampon fixe termine par zero.
pub(crate) fn fixed_utf8(buffer: &[u8]) -> String {
    let end = buffer.iter().position(|&b| b == 0).unwrap_or(buffer.len());
    String::from_utf8_lossy(&buffer[..end]).into_owned()
}

/// Contexte ouvert par `ra_context_create`. Une simple adresse : qui la tient garantit qu'il n'est pas detruit (verrou de `MiniaudioContext`).
#[derive(Clone, Copy)]
pub(crate) struct ContextPtr(*mut c_void);

// SAFETY: le contexte n'est attache a aucun thread ; la bibliotheque serialise l'enumeration et l'ouverture.
unsafe impl Send for ContextPtr {}
// SAFETY: voir ci-dessus, tous les appels qui le prennent sont serialises ou ne font que lire des champs fixes.
unsafe impl Sync for ContextPtr {}

/// Flux ouvert par `ra_output_open` ou `ra_input_open`. Une simple adresse, valable jusqu'a `stream_close`.
#[derive(Clone, Copy)]
pub(crate) struct StreamPtr(*mut c_void);

// SAFETY: miniaudio autorise le depart, l'arret et la lecture de l'etat depuis n'importe quel thread, sauf celui du callback.
unsafe impl Send for StreamPtr {}
// SAFETY: depart et arret sont serialises par miniaudio, l'etat est atomique ; la fermeture est seule, sous le verrou de `StreamHandle`.
unsafe impl Sync for StreamPtr {}

macro_rules! native_functions {
    ($($field:ident = $symbol:literal : fn($($arg:ty),*) $(-> $ret:ty)?;)*) => {
        struct Functions { $($field: unsafe extern "C" fn($($arg),*) $(-> $ret)?),* }

        impl Functions {
            fn resolve(library: &Library) -> Result<Self, libloading::Error> {
                Ok(Functions {
                    // SAFETY: chaque signature est celle de radioaudio.h ; `RadioAudioNative` garde la bibliotheque chargee tant que ces
                    // pointeurs existent, et la version d'interface est verifiee avant tout autre appel.
                    $($field: unsafe { *library.get(concat!($symbol, "\0").as_bytes())? }),*
                })
            }
        }
    };
}

native_functions! {
    abi_version = "ra_abi_version": fn() -> i32;
    miniaudio_version = "ra_miniaudio_version": fn() -> *const c_char;
    result_description = "ra_result_description": fn(i32) -> *const c_char;
    context_create = "ra_context_create": fn(i32, *mut *mut c_void) -> i32;
    context_destroy = "ra_context_destroy": fn(*mut c_void);
    context_backend = "ra_context_backend": fn(*mut c_void) -> i32;
    context_backend_name = "ra_context_backend_name": fn(*mut c_void) -> *const c_char;
    enumerate = "ra_enumerate": fn(*mut c_void, i32, i32, *mut RaDeviceInfo, i32, *mut i32) -> i32;
    mix_format = "ra_mix_format": fn(*mut c_void, i32, *const c_char, *mut i32, *mut i32) -> i32;
    output_open = "ra_output_open": fn(*mut c_void, *const c_char, i32, i32, i32, i32, RenderProc, *mut c_void, *mut *mut c_void) -> i32;
    input_open = "ra_input_open": fn(*mut c_void, *const c_char, i32, i32, i32, CaptureProc, *mut c_void, *mut *mut c_void) -> i32;
    stream_start = "ra_stream_start": fn(*mut c_void) -> i32;
    stream_stop = "ra_stream_stop": fn(*mut c_void) -> i32;
    stream_is_started = "ra_stream_is_started": fn(*mut c_void) -> i32;
    stream_info_get = "ra_stream_info_get": fn(*mut c_void, *mut RaStreamInfo) -> i32;
    stream_close = "ra_stream_close": fn(*mut c_void);
}

/// Bibliotheque chargee. Elle le reste jusqu'a la fin du processus.
pub(crate) struct RadioAudioNative {
    functions: Functions,
    _library: Library,
}

/// Bibliotheque absente, d'une autre architecture ou d'une autre version : le texte dit laquelle (`DllNotFoundException` du C#).
#[derive(Clone, Debug)]
pub(crate) struct LibraryError(pub String);

static LOADED: Mutex<Option<&'static RadioAudioNative>> = Mutex::new(None);
static SEARCH_DIRECTORY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Dossier essaye avant celui de l'executable. Sans effet une fois la bibliotheque chargee.
pub(crate) fn search_in(directory: PathBuf) {
    *lock(&SEARCH_DIRECTORY) = Some(directory);
}

/// Texte statique de la bibliotheque ; vide si nul.
///
/// # Safety
/// `text` est nul ou pointe un texte termine par zero qui reste valable pendant l'appel.
unsafe fn static_utf8(text: *const c_char) -> String {
    if text.is_null() {
        return String::new();
    }
    // SAFETY: contrat de la fonction.
    unsafe { CStr::from_ptr(text) }.to_string_lossy().into_owned()
}

/// Identifiant pour le C : l'original s'arrete lui aussi au premier zero.
fn c_text(text: &str) -> CString {
    let end = text.find('\0').unwrap_or(text.len());
    CString::new(&text.as_bytes()[..end]).unwrap_or_default()
}

fn pointer(text: Option<&CString>) -> *const c_char {
    text.map_or(std::ptr::null(), |t| t.as_ptr())
}

/// Le fichier existe mais n'est pas pour cette architecture (Windows : `ERROR_BAD_EXE_FORMAT`).
fn is_other_architecture(error: &libloading::Error) -> bool {
    error
        .source()
        .and_then(|e| e.downcast_ref::<io::Error>())
        .and_then(io::Error::raw_os_error)
        == Some(193)
        && cfg!(windows)
}

impl RadioAudioNative {
    /// Bibliotheque du processus, chargee au premier appel. Un echec n'est pas retenu : l'appel suivant reessaie.
    pub fn get() -> Result<&'static RadioAudioNative, LibraryError> {
        let mut loaded = lock(&LOADED);
        if let Some(native) = *loaded {
            return Ok(native);
        }
        let native = Self::load()?;
        // `Library` dechargee pendant qu'un flux tourne serait un plantage : la bibliotheque vit autant que le processus.
        Ok(*loaded.insert(Box::leak(Box::new(native))))
    }

    fn load() -> Result<Self, LibraryError> {
        let file = libloading::library_filename("radioaudio");
        let executable_dir = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_owned));
        let directories: Vec<PathBuf> = lock(&SEARCH_DIRECTORY).clone().into_iter().chain(executable_dir).collect();
        let Some(path) = directories.iter().map(|d| d.join(&file)).find(|p| p.is_file()) else {
            return Err(LibraryError(format!(
                "Bibliothèque radioaudio introuvable : {} absente du dossier du programme.",
                file.to_string_lossy()
            )));
        };

        // SAFETY: c'est la bibliotheque du projet, livree a cote de l'executable ; son initialisation (CRT) n'a pas de condition.
        let library = unsafe { Library::new(&path) }.map_err(|e| {
            LibraryError(if is_other_architecture(&e) {
                format!("Bibliothèque radioaudio d'une autre architecture : {e}")
            } else {
                format!("Bibliothèque radioaudio impossible à charger : {e}")
            })
        })?;
        let functions = Functions::resolve(&library).map_err(|e| LibraryError(format!("Bibliothèque radioaudio incomplète : {e}")))?;
        // SAFETY: fonction sans argument ni etat, presente dans toutes les versions de l'interface.
        let abi = unsafe { (functions.abi_version)() };
        if abi != ABI_VERSION {
            return Err(LibraryError(format!(
                "Bibliothèque radioaudio de version d'interface {abi}, {ABI_VERSION} attendue : reconstruire native/radioaudio."
            )));
        }
        Ok(RadioAudioNative {
            functions,
            _library: library,
        })
    }

    pub fn miniaudio_version(&self) -> String {
        // SAFETY: rend un texte constant de la bibliotheque.
        unsafe { static_utf8((self.functions.miniaudio_version)()) }
    }

    /// Message d'un code de retour : « description (code) ».
    pub fn describe(&self, result: i32) -> String {
        // SAFETY: rend un texte constant de la bibliotheque, quel que soit le code.
        let description = unsafe { static_utf8((self.functions.result_description)(result)) };
        format!("{description} ({result})")
    }

    pub fn context_create(&self, flags: i32) -> Result<ContextPtr, i32> {
        let mut context = std::ptr::null_mut();
        // SAFETY: `context` est une adresse valable pour l'ecriture du resultat.
        let result = unsafe { (self.functions.context_create)(flags, &mut context) };
        if result == 0 { Ok(ContextPtr(context)) } else { Err(result) }
    }

    /// # Safety
    /// `context` vient de `context_create`, n'a pas ete detruit, n'est plus utilise ailleurs, et tous ses flux sont fermes.
    pub unsafe fn context_destroy(&self, context: ContextPtr) {
        // SAFETY: contrat de la fonction.
        unsafe { (self.functions.context_destroy)(context.0) }
    }

    /// # Safety
    /// `context` vient de `context_create` et n'est pas detruit pendant l'appel.
    pub unsafe fn context_backend(&self, context: ContextPtr) -> (i32, String) {
        // SAFETY: contrat de la fonction ; le nom est un texte constant.
        unsafe {
            (
                (self.functions.context_backend)(context.0),
                static_utf8((self.functions.context_backend_name)(context.0)),
            )
        }
    }

    /// Remplit `devices` et rend le nombre total de peripheriques, qui peut le depasser.
    ///
    /// # Safety
    /// `context` vient de `context_create` et n'est pas detruit pendant l'appel.
    pub unsafe fn enumerate(
        &self,
        context: ContextPtr,
        kind: DeviceKind,
        with_format: bool,
        devices: &mut [RaDeviceInfo],
    ) -> Result<usize, i32> {
        let capacity = i32::try_from(devices.len()).unwrap_or(i32::MAX);
        let mut total = 0;
        // SAFETY: contrat de la fonction ; la bibliotheque n'ecrit que `capacity` elements au plus.
        let result = unsafe {
            (self.functions.enumerate)(
                context.0,
                kind as i32,
                with_format.into(),
                devices.as_mut_ptr(),
                capacity,
                &mut total,
            )
        };
        if result == 0 {
            Ok(usize::try_from(total).unwrap_or(0))
        } else {
            Err(result)
        }
    }

    /// Canaux et frequence du mixage partage ; 0 = inconnu.
    ///
    /// # Safety
    /// `context` vient de `context_create` et n'est pas detruit pendant l'appel.
    pub unsafe fn mix_format(&self, context: ContextPtr, kind: DeviceKind, device_id: Option<&str>) -> Result<(i32, i32), i32> {
        let id = device_id.map(c_text);
        let (mut channels, mut rate) = (0, 0);
        // SAFETY: contrat de la fonction ; `id` vit jusqu'a la fin de l'appel, les deux sorties sont des adresses valables.
        let result = unsafe { (self.functions.mix_format)(context.0, kind as i32, pointer(id.as_ref()), &mut channels, &mut rate) };
        if result == 0 { Ok((channels, rate)) } else { Err(result) }
    }

    /// Ouvre une sortie sans la demarrer ; `Err` : le code de miniaudio, rien ne reste ouvert.
    ///
    /// # Safety
    /// `context` vient de `context_create` et n'est pas detruit pendant l'appel. `user` est ce que `render` attend, et reste valable jusqu'au
    /// retour de `stream_close`.
    #[allow(clippy::too_many_arguments)] // ceux de ra_output_open
    pub unsafe fn output_open(
        &self,
        context: ContextPtr,
        device_id: Option<&str>,
        exclusive: bool,
        sample_rate: i32,
        channels: i32,
        period_ms: i32,
        render: RenderProc,
        user: *mut c_void,
    ) -> Result<StreamPtr, i32> {
        let id = device_id.map(c_text);
        let mut stream = std::ptr::null_mut();
        // SAFETY: contrat de la fonction ; `id` vit jusqu'a la fin de l'appel (la bibliotheque le recopie).
        let result = unsafe {
            (self.functions.output_open)(
                context.0,
                pointer(id.as_ref()),
                exclusive.into(),
                sample_rate,
                channels,
                period_ms,
                render,
                user,
                &mut stream,
            )
        };
        opened(result, stream)
    }

    /// Ouvre une entree sans la demarrer ; `Err` : le code de miniaudio, rien ne reste ouvert.
    ///
    /// # Safety
    /// Comme `output_open`, avec `capture`.
    #[allow(clippy::too_many_arguments)] // ceux de ra_input_open
    pub unsafe fn input_open(
        &self,
        context: ContextPtr,
        device_id: Option<&str>,
        sample_rate: i32,
        channels: i32,
        period_ms: i32,
        capture: CaptureProc,
        user: *mut c_void,
    ) -> Result<StreamPtr, i32> {
        let id = device_id.map(c_text);
        let mut stream = std::ptr::null_mut();
        // SAFETY: contrat de la fonction ; `id` vit jusqu'a la fin de l'appel (la bibliotheque le recopie).
        let result = unsafe {
            (self.functions.input_open)(
                context.0,
                pointer(id.as_ref()),
                sample_rate,
                channels,
                period_ms,
                capture,
                user,
                &mut stream,
            )
        };
        opened(result, stream)
    }

    /// # Safety
    /// `stream` est ouvert et ne se ferme pas pendant l'appel ; jamais depuis le callback.
    pub unsafe fn stream_start(&self, stream: StreamPtr) -> i32 {
        // SAFETY: contrat de la fonction.
        unsafe { (self.functions.stream_start)(stream.0) }
    }

    /// # Safety
    /// Comme `stream_start`.
    pub unsafe fn stream_stop(&self, stream: StreamPtr) -> i32 {
        // SAFETY: contrat de la fonction.
        unsafe { (self.functions.stream_stop)(stream.0) }
    }

    /// # Safety
    /// Comme `stream_start`.
    pub unsafe fn stream_is_started(&self, stream: StreamPtr) -> bool {
        // SAFETY: contrat de la fonction.
        unsafe { (self.functions.stream_is_started)(stream.0) != 0 }
    }

    /// # Safety
    /// Comme `stream_start`.
    pub unsafe fn stream_info(&self, stream: StreamPtr) -> Option<RaStreamInfo> {
        let mut info = RaStreamInfo::EMPTY;
        // SAFETY: contrat de la fonction ; `info` a la disposition de ra_stream_info.
        let result = unsafe { (self.functions.stream_info_get)(stream.0, &mut info) };
        (result == 0).then_some(info)
    }

    /// Arrete et ferme : au retour, plus aucun callback ne sera appele.
    ///
    /// # Safety
    /// `stream` est ouvert, n'est utilise par aucun autre thread et ne le sera plus ; jamais depuis le callback.
    pub unsafe fn stream_close(&self, stream: StreamPtr) {
        // SAFETY: contrat de la fonction.
        unsafe { (self.functions.stream_close)(stream.0) }
    }
}

fn opened(result: i32, stream: *mut c_void) -> Result<StreamPtr, i32> {
    match result {
        0 if stream.is_null() => Err(-1),
        0 => Ok(StreamPtr(stream)),
        code => Err(code),
    }
}
