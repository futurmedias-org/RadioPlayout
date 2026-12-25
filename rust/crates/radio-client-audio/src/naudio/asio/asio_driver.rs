//! Appels a un pilote ASIO, par sa table de fonctions.

use std::ffi::{c_char, c_void};
use std::fmt;

use radio_audio::AudioError;

pub(crate) const OK: i32 = 0;
const SUCCESS: i32 = 0x3f48_47a0;
const NOT_PRESENT: i32 = -1000;
const NO_CLOCK: i32 = -995;

/// `ASIOBufferInfo`. Le pilote remplit les deux adresses du double tampon.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct BufferInfo {
    pub is_input: i32,
    pub channel: i32,
    pub buffers: [*mut c_void; 2],
}

/// `ASIOChannelInfo`.
#[repr(C, packed(4))]
#[derive(Clone, Copy)]
pub(crate) struct ChannelInfo {
    pub channel: i32,
    pub is_input: i32,
    pub is_active: i32,
    pub group: i32,
    pub sample_type: i32,
    pub name: [c_char; 32],
}

/// `ASIOCallbacks` : fonctions appelees par le pilote, sans contexte.
#[repr(C)]
pub(crate) struct Callbacks {
    pub buffer_switch: unsafe extern "C" fn(index: i32, direct: i32),
    pub sample_rate_did_change: unsafe extern "C" fn(rate: f64),
    pub message: unsafe extern "C" fn(selector: i32, value: i32, message: *mut c_void, opt: *mut f64) -> i32,
    pub buffer_switch_time_info: unsafe extern "C" fn(time: *mut c_void, index: i32, direct: i32) -> *mut c_void,
}

// Memes tailles que les structures du pilote : une erreur de disposition corromprait la memoire en silence.
const _: () = assert!(size_of::<BufferInfo>() == 8 + 2 * size_of::<usize>());
const _: () = assert!(size_of::<ChannelInfo>() == 5 * 4 + 32);

/// Les methodes C++ d'un pilote 32 bits ont une autre convention d'appel ; le poste n'existe qu'en 64 bits, ou il n'y en a qu'une.
#[cfg(all(windows, target_pointer_width = "32"))]
compile_error!("ASIO : Windows 64 bits seulement");

type This = *mut c_void;

/// Table de fonctions du pilote : les trois d'`IUnknown`, puis celles d'ASIO dans leur ordre.
#[repr(C)]
pub(crate) struct VTable {
    pub query_interface: unsafe extern "system" fn(This, *const c_void, *mut *mut c_void) -> i32,
    pub add_ref: unsafe extern "system" fn(This) -> u32,
    pub release: unsafe extern "system" fn(This) -> u32,
    pub init: unsafe extern "system" fn(This, *mut c_void) -> i32,
    pub get_driver_name: unsafe extern "system" fn(This, *mut c_char),
    pub get_driver_version: unsafe extern "system" fn(This) -> i32,
    pub get_error_message: unsafe extern "system" fn(This, *mut c_char),
    pub start: unsafe extern "system" fn(This) -> i32,
    pub stop: unsafe extern "system" fn(This) -> i32,
    pub get_channels: unsafe extern "system" fn(This, *mut i32, *mut i32) -> i32,
    pub get_latencies: unsafe extern "system" fn(This, *mut i32, *mut i32) -> i32,
    pub get_buffer_size: unsafe extern "system" fn(This, *mut i32, *mut i32, *mut i32, *mut i32) -> i32,
    pub can_sample_rate: unsafe extern "system" fn(This, f64) -> i32,
    pub get_sample_rate: unsafe extern "system" fn(This, *mut f64) -> i32,
    pub set_sample_rate: unsafe extern "system" fn(This, f64) -> i32,
    pub get_clock_sources: unsafe extern "system" fn(This, *mut c_void, *mut i32) -> i32,
    pub set_clock_source: unsafe extern "system" fn(This, i32) -> i32,
    pub get_sample_position: unsafe extern "system" fn(This, *mut c_void, *mut c_void) -> i32,
    pub get_channel_info: unsafe extern "system" fn(This, *mut ChannelInfo) -> i32,
    pub create_buffers: unsafe extern "system" fn(This, *mut BufferInfo, i32, i32, *const Callbacks) -> i32,
    pub dispose_buffers: unsafe extern "system" fn(This) -> i32,
    pub control_panel: unsafe extern "system" fn(This) -> i32,
    pub future: unsafe extern "system" fn(This, i32, *mut c_void) -> i32,
    pub output_ready: unsafe extern "system" fn(This) -> i32,
}

/// Capacites du pilote, relues apres un changement de frequence.
#[derive(Clone, Debug)]
pub(crate) struct Capabilities {
    pub inputs: i32,
    pub outputs: i32,
    /// Codage de chaque canal de sortie.
    pub output_types: Vec<i32>,
    pub sample_rate: f64,
    pub preferred_buffer_size: i32,
}

/// Un pilote ouvert. Rend ses tampons et se libere au `drop`.
pub(crate) struct AsioDriver {
    object: *mut *const VTable,
}

// SAFETY: une adresse d'objet. NAudio appelle lui aussi le pilote directement, sans passer par COM, depuis le thread de l'interface et depuis
// celui du pilote ; `AsioOut` serialise les appels des threads de controle, et `outputReady` est fait pour le thread du pilote.
unsafe impl Send for AsioDriver {}
// SAFETY: voir ci-dessus.
unsafe impl Sync for AsioDriver {}

fn error_name(code: i32) -> &'static str {
    match code {
        NOT_PRESENT => "ASE_NotPresent",
        -999 => "ASE_HWMalfunction",
        -998 => "ASE_InvalidParameter",
        -997 => "ASE_InvalidMode",
        -996 => "ASE_SPNotAdvancing",
        NO_CLOCK => "ASE_NoClock",
        -994 => "ASE_NoMemory",
        _ => "",
    }
}

/// Texte rendu par le pilote dans un tampon fixe, en ANSI ; un octet hors ASCII est remplace.
fn driver_text(buffer: &[c_char]) -> String {
    let bytes: Vec<u8> = buffer.iter().map(|&c| c as u8).take_while(|&b| b != 0).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

macro_rules! call {
    ($driver:expr, $method:ident $(, $arg:expr)*) => {{
        let object = $driver.object;
        // SAFETY: `from_raw` garantit un pilote vivant et sa table ; les adresses passees sont valables pendant l'appel.
        unsafe { ((**object).$method)(object.cast() $(, $arg)*) }
    }};
}

impl AsioDriver {
    #[cfg(any(windows, test))]
    /// Prend possession d'une reference sur le pilote.
    ///
    /// # Safety
    /// `object` est un pilote ASIO vivant (sa premiere valeur est l'adresse de sa [`VTable`]), dont l'appelant cede une reference.
    pub unsafe fn from_raw(object: *mut c_void) -> Self {
        AsioDriver { object: object.cast() }
    }

    pub fn init(&self) -> bool {
        call!(self, init, std::ptr::null_mut()) == 1
    }

    pub fn error_message(&self) -> String {
        let mut text = [0; 256];
        call!(self, get_error_message, text.as_mut_ptr());
        driver_text(&text)
    }

    fn check(&self, code: i32, method: &str) -> Result<(), AudioError> {
        if code == OK || code == SUCCESS {
            return Ok(());
        }
        Err(AudioError::InvalidOperation(format!(
            "Error code [{}] while calling ASIO method <{method}>, {}",
            error_name(code),
            self.error_message()
        )))
    }

    pub fn start(&self) -> Result<(), AudioError> {
        self.check(call!(self, start), "start")
    }

    /// Le code de retour ne change rien : NAudio l'ignore aussi.
    pub fn stop(&self) {
        call!(self, stop);
    }

    pub fn capabilities(&self) -> Result<Capabilities, AudioError> {
        let (mut inputs, mut outputs) = (0, 0);
        self.check(call!(self, get_channels, &mut inputs, &mut outputs), "getChannels")?;
        // Les entrees sont lues aussi, comme NAudio : un pilote qui les refuse est refuse.
        for channel in 0..inputs {
            self.channel_type(channel, true)?;
        }
        let output_types = (0..outputs).map(|c| self.channel_type(c, false)).collect::<Result<_, _>>()?;
        let mut sample_rate = 0.0;
        self.check(call!(self, get_sample_rate, &mut sample_rate), "getSampleRate")?;
        let (code, _) = self.latencies();
        // Certaines cartes (Focusrite Scarlett 2i4) repondent ASE_NotPresent ici.
        if code != OK && code != NOT_PRESENT {
            return Err(AudioError::InvalidOperation("ASIOgetLatencies".to_owned()));
        }
        let (mut min, mut max, mut preferred, mut granularity) = (0, 0, 0, 0);
        let code = call!(self, get_buffer_size, &mut min, &mut max, &mut preferred, &mut granularity);
        self.check(code, "getBufferSize")?;
        Ok(Capabilities {
            inputs,
            outputs,
            output_types,
            sample_rate,
            preferred_buffer_size: preferred,
        })
    }

    fn channel_type(&self, channel: i32, input: bool) -> Result<i32, AudioError> {
        let mut info = ChannelInfo {
            channel,
            is_input: input.into(),
            is_active: 0,
            group: 0,
            sample_type: 0,
            name: [0; 32],
        };
        self.check(call!(self, get_channel_info, &mut info), "getChannelInfo")?;
        Ok(info.sample_type)
    }

    /// Code de retour et latence de sortie, en frames.
    pub fn latencies(&self) -> (i32, i32) {
        let (mut input, mut output) = (0, 0);
        let code = call!(self, get_latencies, &mut input, &mut output);
        (code, output)
    }

    pub fn can_sample_rate(&self, rate: f64) -> Result<bool, AudioError> {
        match call!(self, can_sample_rate, rate) {
            OK => Ok(true),
            NO_CLOCK => Ok(false),
            code => self.check(code, "canSampleRate").map(|()| false),
        }
    }

    pub fn set_sample_rate(&self, rate: f64) -> Result<(), AudioError> {
        self.check(call!(self, set_sample_rate, rate), "setSampleRate")
    }

    /// # Safety
    /// `callbacks` et ses fonctions restent valables jusqu'au `drop` du pilote.
    pub unsafe fn create_buffers(&self, infos: &mut [BufferInfo], frames: i32, callbacks: *const Callbacks) -> Result<(), AudioError> {
        let count = i32::try_from(infos.len()).unwrap_or(i32::MAX);
        self.check(
            call!(self, create_buffers, infos.as_mut_ptr(), count, frames, callbacks),
            "createBuffers",
        )
    }

    /// Dit au pilote que la sortie est ecrite ; vrai s'il connait cette fonction.
    pub fn output_ready(&self) -> bool {
        call!(self, output_ready) == OK
    }
}

impl Drop for AsioDriver {
    /// NAudio rend les tampons avant de liberer le pilote, meme s'ils n'ont pas ete crees, et ignore la reponse.
    fn drop(&mut self) {
        call!(self, dispose_buffers);
        call!(self, release);
    }
}

impl fmt::Debug for AsioDriver {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AsioDriver({:p})", self.object)
    }
}
