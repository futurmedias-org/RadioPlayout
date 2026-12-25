//! Faux Windows : peripheriques WASAPI scriptes, et un pilote ASIO en memoire appele par sa vraie table de fonctions.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicPtr, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use radio_audio::recording::AudioCaptureCallback;
use radio_audio::{AudioApi, AudioError, AudioFormat, AudioOutputSettings, AudioRenderCallback};

use super::alloc_counter::{HeapCalls, heap_total};
use crate::backends::AsioDrivers;
use crate::lock;
use crate::naudio::asio::{AsioDriver, BufferInfo, Callbacks, ChannelInfo, VTable};
use crate::naudio::core_audio::{AudioClient, DataFlow, DeviceEnumerator, DeviceError, Endpoint, Packet, ShareMode};
use crate::naudio::wave_format::WaveFormat;

/// `AUDCLNT_E_DEVICE_INVALIDATED` : la carte a ete debranchee.
pub(super) const DEVICE_INVALIDATED: i32 = 0x8889_0004_u32 as i32;

#[track_caller]
pub(super) fn wait_until(what: &str, condition: impl Fn() -> bool) {
    let limit = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < limit, "trop long : {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

pub(super) fn settings(api: AudioApi, device: Option<&str>) -> AudioOutputSettings {
    AudioOutputSettings {
        api,
        device_id: device.map(str::to_owned),
        format: AudioFormat::new(48000, 2),
        latency_ms: 20,
        channel_offset: 0,
    }
}

// ---------------------------------------------------------------- WASAPI

/// Reglages et journal d'un peripherique, communs a tous ses clients.
pub(super) struct FakeCard {
    pub id: String,
    pub name: String,
    pub mix: WaveFormat,
    pub accepts: fn(ShareMode, &WaveFormat) -> bool,
    pub buffer_frames: usize,
    pub stream_latency: i64,
    pub log: Mutex<Vec<String>>,
    /// Codes d'erreur a rendre, par fonction ; chacun sert une fois.
    pub failures: Mutex<HashMap<&'static str, VecDeque<i32>>>,
    pub lost: AtomicBool,
    pub padding: AtomicUsize,
    pub writes: AtomicUsize,
    pub last_write: AtomicUsize,
    pub last_byte: AtomicUsize,
    pub waits: AtomicUsize,
    pub last_timeout: AtomicUsize,
    /// Blocs a capturer : octets (`None` : silence) et frames.
    pub packets: Mutex<VecDeque<(Option<Vec<u8>>, usize)>>,
}

impl FakeCard {
    pub fn new(id: &str, name: &str) -> Self {
        FakeCard {
            id: id.to_owned(),
            name: name.to_owned(),
            mix: WaveFormat::extensible(48000, 32, 2),
            accepts: |_, _| true,
            buffer_frames: 960,
            stream_latency: 0,
            log: Mutex::default(),
            failures: Mutex::default(),
            lost: AtomicBool::new(false),
            padding: AtomicUsize::new(480),
            writes: AtomicUsize::new(0),
            last_write: AtomicUsize::new(0),
            last_byte: AtomicUsize::new(0),
            waits: AtomicUsize::new(0),
            last_timeout: AtomicUsize::new(0),
            packets: Mutex::default(),
        }
    }

    pub fn fail(&self, function: &'static str, code: i32) {
        lock(&self.failures).entry(function).or_default().push_back(code);
    }

    fn note(&self, text: String) {
        lock(&self.log).push(text);
    }

    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.log))
    }

    fn check(&self, function: &'static str) -> Result<(), DeviceError> {
        let scripted = lock(&self.failures).get_mut(function).and_then(VecDeque::pop_front);
        match scripted.or_else(|| self.lost.load(SeqCst).then_some(DEVICE_INVALIDATED)) {
            Some(code) => Err(DeviceError::from_code(code, "")),
            None => Ok(()),
        }
    }
}

#[derive(Default)]
pub(super) struct FakeDevices {
    pub cards: Vec<Arc<FakeCard>>,
    pub default: Option<usize>,
}

impl FakeDevices {
    pub fn one(card: FakeCard) -> (Arc<FakeCard>, Arc<FakeDevices>) {
        let card = Arc::new(card);
        let devices = FakeDevices {
            cards: vec![card.clone()],
            default: Some(0),
        };
        (card, Arc::new(devices))
    }
}

impl DeviceEnumerator for FakeDevices {
    fn default_endpoint(&self, _flow: DataFlow) -> Result<Arc<dyn Endpoint>, DeviceError> {
        let index = self
            .default
            .ok_or_else(|| DeviceError::from_code(0x8007_0490_u32 as i32, "Élément introuvable."))?;
        Ok(Arc::new(FakeEndpoint(self.cards[index].clone())))
    }

    fn active_endpoints(&self, _flow: DataFlow) -> Result<Vec<Arc<dyn Endpoint>>, DeviceError> {
        let endpoint = |card: &Arc<FakeCard>| Arc::new(FakeEndpoint(card.clone())) as Arc<dyn Endpoint>;
        Ok(self.cards.iter().map(endpoint).collect())
    }
}

struct FakeEndpoint(Arc<FakeCard>);

impl Endpoint for FakeEndpoint {
    fn id(&self) -> Result<String, DeviceError> {
        Ok(self.0.id.clone())
    }

    fn friendly_name(&self) -> Result<String, DeviceError> {
        Ok(self.0.name.clone())
    }

    fn audio_client(&self) -> Result<Arc<dyn AudioClient>, DeviceError> {
        self.0.check("activate")?;
        self.0.note("activate".to_owned());
        Ok(Arc::new(FakeClient(self.0.clone())))
    }
}

struct FakeClient(Arc<FakeCard>);

impl Drop for FakeClient {
    fn drop(&mut self) {
        self.0.note("release".to_owned());
    }
}

/// Les appels des threads audio ne notent rien : le journal alloue.
impl AudioClient for FakeClient {
    fn mix_format(&self) -> Result<WaveFormat, DeviceError> {
        self.0.check("mix_format")?;
        Ok(self.0.mix.clone())
    }

    fn is_format_supported(&self, mode: ShareMode, format: &WaveFormat) -> Result<bool, DeviceError> {
        self.0.check("is_format_supported")?;
        Ok((self.0.accepts)(mode, format))
    }

    fn initialize(&self, mode: ShareMode, flags: u32, duration: i64, period: i64, format: &WaveFormat) -> Result<(), DeviceError> {
        let (tag, bits) = (format.encoding_name(), format.bits_per_sample);
        self.0
            .note(format!("initialize {mode:?} {flags:08X} {duration} {period} {tag}{bits}"));
        self.0.check("initialize")
    }

    fn set_event(&self) -> Result<(), DeviceError> {
        self.0.note("set_event".to_owned());
        self.0.check("set_event")
    }

    fn wait_event(&self, timeout_ms: u32) {
        self.0.waits.fetch_add(1, SeqCst);
        self.0.last_timeout.store(timeout_ms as usize, SeqCst);
        std::thread::sleep(Duration::from_millis(1));
    }

    fn buffer_size(&self) -> Result<usize, DeviceError> {
        self.0.check("buffer_size")?;
        Ok(self.0.buffer_frames)
    }

    fn stream_latency(&self) -> Result<i64, DeviceError> {
        Ok(self.0.stream_latency)
    }

    fn current_padding(&self) -> Result<usize, DeviceError> {
        self.0.check("current_padding")?;
        Ok(self.0.padding.load(SeqCst))
    }

    fn start(&self) -> Result<(), DeviceError> {
        self.0.note("start".to_owned());
        self.0.check("start")
    }

    fn stop(&self) -> Result<(), DeviceError> {
        self.0.note("stop".to_owned());
        self.0.check("stop")
    }

    fn reset(&self) -> Result<(), DeviceError> {
        self.0.note("reset".to_owned());
        Ok(())
    }

    fn open_render(&self) -> Result<(), DeviceError> {
        self.0.note("open_render".to_owned());
        Ok(())
    }

    fn write(&self, frames: usize, data: &[u8]) -> Result<(), DeviceError> {
        self.0.check("write")?;
        self.0.last_byte.store(data[data.len() - 1].into(), SeqCst);
        self.0.last_write.store(frames, SeqCst);
        self.0.writes.fetch_add(1, SeqCst);
        Ok(())
    }

    fn open_capture(&self) -> Result<(), DeviceError> {
        self.0.note("open_capture".to_owned());
        Ok(())
    }

    fn next_packet_size(&self) -> Result<usize, DeviceError> {
        self.0.check("next_packet_size")?;
        Ok(lock(&self.0.packets).front().map_or(0, |(_, frames)| *frames))
    }

    fn read_packet(&self, consume: &mut dyn FnMut(Packet<'_>) -> Result<(), DeviceError>) -> Result<(), DeviceError> {
        let packet = lock(&self.0.packets).pop_front();
        let (data, frames) = packet.unwrap_or_default();
        let result = consume(Packet {
            frames,
            data: data.as_deref(),
        });
        // Libere sur le thread de capture : pas une allocation de la crate.
        std::mem::forget(data);
        result
    }
}

// ---------------------------------------------------------------- callbacks du moteur

thread_local! {
    /// Blocs vus par ce thread (deux au plus) et l'etat de son compteur au dernier d'entre eux.
    static THREAD: Cell<(u8, HeapCalls)> = const { Cell::new((0, HeapCalls { allocations: 0, frees: 0 })) };
}

/// Rend ou recoit des blocs, et note ce que le thread audio a fait du tas entre deux appels.
#[derive(Default)]
pub(super) struct Probe {
    pub calls: AtomicUsize,
    pub last_frames: AtomicUsize,
    /// Appels au tas d'un thread audio depuis son deuxieme bloc.
    pub heap_calls: AtomicUsize,
    pub panics: AtomicBool,
    pub captured: Mutex<Vec<f32>>,
    pub keep: AtomicBool,
}

impl Probe {
    pub fn count(&self) -> usize {
        self.calls.load(SeqCst)
    }

    fn call(&self, frames: usize) {
        // Le premier bloc d'un thread suit l'allocation du tampon de lecture ; le deuxieme sert de point de depart.
        let now = heap_total();
        match THREAD.get() {
            (0, _) => THREAD.set((1, now)),
            (1, _) => THREAD.set((2, now)),
            (_, first) => {
                let since = now.allocations - first.allocations + now.frees - first.frees;
                self.heap_calls.fetch_max(since as usize, SeqCst);
            }
        }
        self.last_frames.store(frames, SeqCst);
        self.calls.fetch_add(1, SeqCst);
        assert!(!self.panics.load(SeqCst), "panne voulue");
    }
}

impl AudioRenderCallback for Probe {
    fn render(&self, interleaved: &mut [f32], frames: usize) {
        interleaved.fill(0.5);
        self.call(frames);
    }
}

impl AudioCaptureCallback for Probe {
    fn capture(&self, interleaved: &[f32], frames: usize) {
        if self.keep.load(SeqCst) {
            lock(&self.captured).extend(interleaved);
        }
        self.call(frames);
    }
}

// ---------------------------------------------------------------- ASIO

/// Le pilote ASIO vu du test.
pub(super) struct FakeAsio {
    pub log: Mutex<Vec<String>>,
    pub inputs: i32,
    pub outputs: i32,
    pub sample_type: i32,
    pub sample_rate: AtomicI32,
    pub supports: fn(f64) -> bool,
    pub frames: i32,
    pub latency: i32,
    pub knows_output_ready: bool,
    pub ready: AtomicUsize,
    pub init_fails: bool,
    pub start_code: AtomicI32,
    pub callbacks: AtomicPtr<Callbacks>,
    /// Tampons de sortie : canal, moitie, octets.
    pub buffers: Mutex<Vec<[Vec<u8>; 2]>>,
}

impl Default for FakeAsio {
    fn default() -> Self {
        FakeAsio {
            log: Mutex::default(),
            inputs: 2,
            outputs: 8,
            sample_type: 18,
            sample_rate: AtomicI32::new(48000),
            supports: |_| true,
            frames: 256,
            latency: 512,
            knows_output_ready: true,
            ready: AtomicUsize::new(0),
            init_fails: false,
            start_code: AtomicI32::new(0),
            callbacks: AtomicPtr::default(),
            buffers: Mutex::default(),
        }
    }
}

#[repr(C)]
struct AsioObject {
    vtable: *const VTable,
    driver: Arc<FakeAsio>,
}

thread_local! {
    static INSTALLED: RefCell<Option<Arc<FakeAsio>>> = const { RefCell::new(None) };
}

impl FakeAsio {
    /// Le pilote « Carte », seul installe pour ce thread de test.
    pub fn install(self) -> (Arc<FakeAsio>, AsioDrivers) {
        let driver = Arc::new(self);
        INSTALLED.set(Some(driver.clone()));
        let drivers = AsioDrivers {
            names: || Ok(vec!["Carte".to_owned(), "Autre".to_owned()]),
            open: |name| {
                if name != "Carte" {
                    return Err(AudioError::InvalidArgument(format!("Driver Name {name} doesn't exist")));
                }
                let driver = INSTALLED.with_borrow(|d| d.clone().unwrap());
                driver.note("open");
                let object = Box::into_raw(Box::new(AsioObject { vtable: &VTABLE, driver }));
                // SAFETY: objet neuf, dont la premiere valeur est l'adresse d'une table complete ; `release` le reprend.
                Ok(unsafe { AsioDriver::from_raw(object.cast()) })
            },
        };
        (driver, drivers)
    }

    fn note(&self, text: impl Into<String>) {
        lock(&self.log).push(text.into());
    }

    pub fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.log))
    }

    fn callbacks(&self) -> Option<&Callbacks> {
        // SAFETY: adresse donnee par `createBuffers`, d'une table statique.
        unsafe { self.callbacks.load(SeqCst).as_ref() }
    }

    /// Le pilote demande la moitie `half` du double tampon.
    pub fn switch(&self, half: i32) {
        // SAFETY: fonction donnee par `createBuffers`.
        unsafe { (self.callbacks().unwrap().buffer_switch)(half, 1) };
    }

    pub fn message(&self, selector: i32, value: i32) -> i32 {
        // SAFETY: idem.
        unsafe { (self.callbacks().unwrap().message)(selector, value, std::ptr::null_mut(), std::ptr::null_mut()) }
    }

    pub fn buffer(&self, channel: usize, half: usize) -> Vec<u8> {
        lock(&self.buffers)[channel][half].clone()
    }
}

/// L'objet derriere `this`.
///
/// # Safety
/// `this` vient de `install`, et `release` n'est pas encore passe.
unsafe fn driver<'a>(this: *mut c_void) -> &'a FakeAsio {
    // SAFETY: contrat de la fonction.
    unsafe { &(*this.cast::<AsioObject>()).driver }
}

unsafe extern "system" fn query_interface(_: *mut c_void, _: *const c_void, _: *mut *mut c_void) -> i32 {
    -1
}
unsafe extern "system" fn count(_: *mut c_void) -> u32 {
    1
}
unsafe extern "system" fn release(this: *mut c_void) -> u32 {
    // SAFETY: l'unique reference est rendue ici.
    let object = unsafe { Box::from_raw(this.cast::<AsioObject>()) };
    object.driver.note("release");
    0
}
unsafe extern "system" fn init(this: *mut c_void, _: *mut c_void) -> i32 {
    // SAFETY: appele par la crate sur un pilote ouvert (de meme pour toutes les fonctions suivantes).
    i32::from(!unsafe { driver(this) }.init_fails)
}
unsafe extern "system" fn text(_: *mut c_void, target: *mut c_char) {
    for (i, b) in b"carte absente\0".iter().enumerate() {
        // SAFETY: les textes d'ASIO ont au moins 32 octets.
        unsafe { target.add(i).write(*b as c_char) };
    }
}
unsafe extern "system" fn version(_: *mut c_void) -> i32 {
    1
}
unsafe extern "system" fn start(this: *mut c_void) -> i32 {
    // SAFETY: voir `init`.
    let driver = unsafe { driver(this) };
    driver.note("start");
    driver.start_code.load(SeqCst)
}
unsafe extern "system" fn stop(this: *mut c_void) -> i32 {
    // SAFETY: voir `init`.
    unsafe { driver(this) }.note("stop");
    0
}
unsafe extern "system" fn get_channels(this: *mut c_void, inputs: *mut i32, outputs: *mut i32) -> i32 {
    // SAFETY: voir `init` ; adresses valables pendant l'appel (de meme plus bas).
    unsafe {
        *inputs = driver(this).inputs;
        *outputs = driver(this).outputs;
    }
    0
}
unsafe extern "system" fn get_latencies(this: *mut c_void, input: *mut i32, output: *mut i32) -> i32 {
    // SAFETY: voir `get_channels`.
    unsafe {
        *input = 0;
        *output = driver(this).latency;
    }
    0
}
unsafe extern "system" fn get_buffer_size(this: *mut c_void, min: *mut i32, max: *mut i32, preferred: *mut i32, step: *mut i32) -> i32 {
    // SAFETY: voir `get_channels`.
    unsafe {
        *min = 64;
        *max = 2048;
        *preferred = driver(this).frames;
        *step = -1;
    }
    0
}
unsafe extern "system" fn can_sample_rate(this: *mut c_void, rate: f64) -> i32 {
    // SAFETY: voir `init`.
    if (unsafe { driver(this) }.supports)(rate) { 0 } else { -995 }
}
unsafe extern "system" fn get_sample_rate(this: *mut c_void, rate: *mut f64) -> i32 {
    // SAFETY: voir `get_channels`.
    unsafe { *rate = driver(this).sample_rate.load(SeqCst).into() };
    0
}
unsafe extern "system" fn set_sample_rate(this: *mut c_void, rate: f64) -> i32 {
    // SAFETY: voir `init`.
    let driver = unsafe { driver(this) };
    driver.note(format!("rate {rate}"));
    driver.sample_rate.store(rate as i32, SeqCst);
    0
}
unsafe extern "system" fn clock_sources(_: *mut c_void, _: *mut c_void, _: *mut i32) -> i32 {
    -1000
}
unsafe extern "system" fn number(_: *mut c_void, _: i32) -> i32 {
    -1000
}
unsafe extern "system" fn position(_: *mut c_void, _: *mut c_void, _: *mut c_void) -> i32 {
    -1000
}
unsafe extern "system" fn channel_info(this: *mut c_void, info: *mut ChannelInfo) -> i32 {
    // SAFETY: voir `get_channels` ; la structure n'est pas alignee.
    unsafe { (&raw mut (*info).sample_type).write_unaligned(driver(this).sample_type) };
    0
}
unsafe extern "system" fn create_buffers(
    this: *mut c_void,
    infos: *mut BufferInfo,
    count: i32,
    frames: i32,
    callbacks: *const Callbacks,
) -> i32 {
    // SAFETY: voir `init`.
    let driver = unsafe { driver(this) };
    driver.note(format!("create {count} x {frames}"));
    driver.callbacks.store(callbacks.cast_mut(), SeqCst);
    let mut buffers = lock(&driver.buffers);
    for i in 0..count as usize {
        // SAFETY: tableau de `count` structures, sans alignement.
        let mut info = unsafe { infos.add(i).read_unaligned() };
        let mut pair = [vec![0u8; frames as usize * 4], vec![0u8; frames as usize * 4]];
        info.buffers = [pair[0].as_mut_ptr().cast(), pair[1].as_mut_ptr().cast()];
        // SAFETY: idem.
        unsafe { infos.add(i).write_unaligned(info) };
        if info.is_input == 0 {
            buffers.push(pair);
        } else {
            // Comme un vrai pilote : la place des entrees existe, personne n'y ecrit.
            std::mem::forget(pair);
        }
    }
    0
}
unsafe extern "system" fn dispose_buffers(this: *mut c_void) -> i32 {
    // SAFETY: voir `init`.
    unsafe { driver(this) }.note("dispose");
    0
}
unsafe extern "system" fn control_panel(_: *mut c_void) -> i32 {
    0
}
unsafe extern "system" fn future(_: *mut c_void, _: i32, _: *mut c_void) -> i32 {
    -1000
}
unsafe extern "system" fn output_ready(this: *mut c_void) -> i32 {
    // SAFETY: voir `init`.
    let driver = unsafe { driver(this) };
    driver.ready.fetch_add(1, SeqCst);
    if driver.knows_output_ready { 0 } else { -1000 }
}

static VTABLE: VTable = VTable {
    query_interface,
    add_ref: count,
    release,
    init,
    get_driver_name: text,
    get_driver_version: version,
    get_error_message: text,
    start,
    stop,
    get_channels,
    get_latencies,
    get_buffer_size,
    can_sample_rate,
    get_sample_rate,
    set_sample_rate,
    get_clock_sources: clock_sources,
    set_clock_source: number,
    get_sample_position: position,
    get_channel_info: channel_info,
    create_buffers,
    dispose_buffers,
    control_panel,
    future,
    output_ready,
};
