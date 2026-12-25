use std::any::Any;
use std::ffi::c_void;
use std::sync::{Arc, PoisonError, RwLock, RwLockReadGuard};

use radio_audio::{AudioError, AudioFormat};

use super::radio_audio_native::{CaptureProc, RaStreamInfo, RadioAudioNative, RenderProc, StreamPtr, fixed_utf8};
use crate::miniaudio_context::MiniaudioContext;

/// Callback et format d'un flux a ouvrir.
#[derive(Clone, Copy)]
pub(crate) enum StreamRequest {
    Output { exclusive: bool, render: RenderProc },
    Input { capture: CaptureProc },
}

/// Un flux ouvert et l'objet que son callback retrouve par le pointeur `user`. Tenu a la fois par le [`NativeStream`] et par le contexte, qui
/// ferme ce qui reste ouvert avec lui.
pub(crate) struct StreamHandle {
    native: &'static RadioAudioNative,
    open: RwLock<Option<OpenStream>>,
}

struct OpenStream {
    stream: StreamPtr,
    /// Garde l'objet du callback en vie jusqu'a la fermeture.
    _target: Arc<dyn Any + Send + Sync>,
}

impl StreamHandle {
    fn read(&self) -> RwLockReadGuard<'_, Option<OpenStream>> {
        self.open.read().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ordre de fermeture : le flux d'abord (au retour de `ra_stream_close`, plus aucun callback), l'objet du callback ensuite.
    pub fn close(&self) {
        let mut open = self.open.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(closing) = open.take() {
            // SAFETY: retire de `open` sous le verrou d'ecriture : aucun autre thread ne s'en sert ni ne s'en servira. Ce n'est pas le
            // thread du callback, qui ne connait que `_target`.
            unsafe { self.native.stream_close(closing.stream) };
        }
    }
}

/// Un flux radioaudio ouvert (sortie ou entree), ferme par [`close`](Self::close) ou au `drop`.
pub(crate) struct NativeStream {
    context: Arc<MiniaudioContext>,
    handle: Arc<StreamHandle>,
    /// Taille fixe des blocs du callback (frames, frequence du client).
    pub period_frames: i32,
    /// Format interne du peripherique (miniaudio convertit depuis ou vers le format du client).
    pub device_format: AudioFormat,
    pub device_period_frames: i32,
    pub is_exclusive: bool,
    pub device_name: String,
}

impl NativeStream {
    /// Ouvre un flux ; `Err` : le code de miniaudio (rien ne reste ouvert). `target` est l'objet que le callback de `request` attend.
    ///
    /// # Safety
    /// Le callback de `request` lit son `user` comme un `&T`.
    pub unsafe fn try_open<T: Any + Send + Sync>(
        context: &Arc<MiniaudioContext>,
        target: Arc<T>,
        device_id: Option<&str>,
        request: StreamRequest,
        format: AudioFormat,
        period_ms: i32,
    ) -> Result<Result<NativeStream, i32>, AudioError> {
        let native = context.native();
        // Hors de l'int du C : trop grand pour etre un format, refuse par la bibliotheque comme tel.
        let rate = i32::try_from(format.sample_rate).unwrap_or(-1);
        let channels = i32::try_from(format.channels).unwrap_or(-1);
        let user: *mut c_void = Arc::as_ptr(&target).cast_mut().cast();

        let opened = context.with_handle(|handle| {
            // SAFETY: `with_handle` garde le contexte ouvert pendant l'appel. `user` vient de `target`, que `StreamHandle` garde jusqu'au
            // retour de `stream_close` ; si l'ouverture echoue, aucun callback n'a lieu.
            let stream = unsafe {
                match request {
                    StreamRequest::Output { exclusive, render } => {
                        native.output_open(handle, device_id, exclusive, rate, channels, period_ms, render, user)
                    }
                    StreamRequest::Input { capture } => native.input_open(handle, device_id, rate, channels, period_ms, capture, user),
                }
            }?;
            let shared = Arc::new(StreamHandle {
                native,
                open: RwLock::new(Some(OpenStream { stream, _target: target })),
            });
            context.track(shared.clone());
            // SAFETY: le flux vient de s'ouvrir, et le contexte, seul autre a pouvoir le fermer, est tenu ouvert par `with_handle`.
            Ok((shared, unsafe { native.stream_info(stream) }))
        })?;
        Ok(opened.map(|(handle, info)| Self::describe(context.clone(), handle, info)))
    }

    fn describe(context: Arc<MiniaudioContext>, handle: Arc<StreamHandle>, info: Option<RaStreamInfo>) -> Self {
        let device_format = info.as_ref().map_or(AudioFormat::new(0, 0), |i| {
            AudioFormat::new(
                u32::try_from(i.device_sample_rate).unwrap_or(0),
                usize::try_from(i.device_channels).unwrap_or(0),
            )
        });
        NativeStream {
            context,
            handle,
            period_frames: info.as_ref().map_or(0, |i| i.period_frames),
            device_format,
            device_period_frames: info.as_ref().map_or(0, |i| i.device_period_frames),
            is_exclusive: info.as_ref().is_some_and(|i| i.exclusive != 0),
            device_name: info.as_ref().map(|i| fixed_utf8(&i.device_name)).unwrap_or_default(),
        }
    }

    pub fn is_open(&self) -> bool {
        self.handle.read().is_some()
    }

    pub fn is_started(&self) -> bool {
        // SAFETY: le verrou de lecture empeche la fermeture pendant l'appel.
        let started = |open: &OpenStream| unsafe { self.handle.native.stream_is_started(open.stream) };
        self.handle.read().as_ref().is_some_and(started)
    }

    /// Demarre le flux ; l'erreur porte le message de miniaudio s'il refuse.
    pub fn start(&self) -> Result<(), AudioError> {
        let open = self.handle.read();
        let open = open.as_ref().ok_or(AudioError::Disposed("NativeStream"))?;
        // SAFETY: le verrou de lecture empeche la fermeture pendant l'appel ; un thread de controle, jamais le callback.
        match unsafe { self.handle.native.stream_start(open.stream) } {
            0 => Ok(()),
            code => Err(AudioError::InvalidOperation(self.handle.native.describe(code))),
        }
    }

    /// Arrete le flux (synchrone : au retour, le callback ne tourne plus).
    pub fn stop(&self) {
        if let Some(open) = self.handle.read().as_ref() {
            // Deja arrete ou peripherique perdu : comme en C#, rien a signaler, le flux ne tourne plus.
            // SAFETY: le verrou de lecture empeche la fermeture pendant l'appel ; un thread de controle, jamais le callback.
            let _ = unsafe { self.handle.native.stream_stop(open.stream) };
        }
    }

    pub fn close(&self) {
        self.handle.close();
        self.context.untrack(&self.handle);
    }
}

impl Drop for NativeStream {
    fn drop(&mut self) {
        self.close();
    }
}
