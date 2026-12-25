//! Lecture WASAPI pilotee par evenement (`WasapiOut` de NAudio).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use radio_audio::AudioError;

use super::core_audio::{
    AUTO_CONVERT, AudioClient, BUFFER_SIZE_NOT_ALIGNED, DeviceError, EVENT_CALLBACK, Endpoint, REFTIMES_PER_MS, ShareMode,
};
use super::wave_format::WaveFormat;
use crate::lock;

/// Source des octets d'un flux, appelee sur le thread de lecture.
pub(crate) trait WaveProvider: Send {
    fn wave_format(&self) -> &WaveFormat;
    /// Remplit tout le tampon.
    fn read(&mut self, buffer: &mut [u8]);
}

pub(crate) struct WasapiOut {
    client: Arc<dyn AudioClient>,
    mode: ShareMode,
    wait_ms: u32,
    /// Vrai de `play` a `stop`, ou a la panne du pilote : `play` relance alors un thread. (NAudio restait « en lecture » jusqu'a `stop`.)
    playing: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
    provider: Arc<Mutex<dyn WaveProvider>>,
}

/// Duree alignee sur la taille de tampon que le pilote accepte.
pub(crate) fn aligned_duration(sample_rate: u32, buffer_frames: usize) -> i64 {
    (10_000_000.0 / f64::from(sample_rate) * buffer_frames as f64 + 0.5) as i64
}

impl WasapiOut {
    /// Ouvre un flux au format du fournisseur, deja accepte par le peripherique, sans le demarrer.
    pub fn open(
        device: &dyn Endpoint,
        mode: ShareMode,
        latency_ms: u32,
        provider: Arc<Mutex<dyn WaveProvider>>,
    ) -> Result<WasapiOut, AudioError> {
        let mut client = device.audio_client()?;
        let format = lock(&provider).wave_format().clone();
        let duration = i64::from(latency_ms) * REFTIMES_PER_MS;
        let mut wait_latency_ms = latency_ms;
        match mode {
            ShareMode::Shared => {
                client.initialize(mode, EVENT_CALLBACK | AUTO_CONVERT, duration, 0, &format)?;
                // Windows 10 rend 0 : on garde alors la latence demandee, sans quoi l'attente du thread tournerait a vide. De meme sous 1 ms, que
                // NAudio arrondissait a 0.
                match u32::try_from(client.stream_latency()? / REFTIMES_PER_MS) {
                    Ok(0) | Err(_) => {}
                    Ok(latency) => wait_latency_ms = latency,
                }
            }
            ShareMode::Exclusive => {
                if !client.is_format_supported(mode, &format)? {
                    // NAudio insererait ici un reechantillonneur ; l'appelant vient de faire accepter ce format, le cas ne se produit pas.
                    return Err(AudioError::NotSupported(
                        "Le périphérique n'accepte plus le format négocié.".to_owned(),
                    ));
                }
                // En exclusif par evenement, la duree et la periode doivent etre egales.
                match client.initialize(mode, EVENT_CALLBACK, duration, duration, &format) {
                    // Depuis Windows 7, le pilote peut exiger une taille alignee : il la donne, on recommence avec un client neuf.
                    Err(e) if e.code == Some(BUFFER_SIZE_NOT_ALIGNED) => {
                        let aligned = aligned_duration(format.sample_rate, client.buffer_size()?);
                        drop(client);
                        client = device.audio_client()?;
                        client.initialize(mode, EVENT_CALLBACK, aligned, aligned, &format)?;
                    }
                    result => result?,
                }
            }
        }
        client.set_event()?;
        client.open_render()?;
        Ok(WasapiOut {
            client,
            mode,
            wait_ms: wait_latency_ms.saturating_mul(3).max(1),
            playing: Arc::new(AtomicBool::new(false)),
            thread: Mutex::new(None),
            provider,
        })
    }

    pub fn play(&self) -> Result<(), AudioError> {
        let mut thread = lock(&self.thread);
        if self.playing.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        if let Some(ended) = thread.take() {
            // Fini sur une panne du pilote ; elle ne se dit pas ici.
            let _ = ended.join();
        }
        let (client, provider, playing) = (self.client.clone(), self.provider.clone(), self.playing.clone());
        let (mode, wait_ms) = (self.mode, self.wait_ms);
        let spawned = std::thread::Builder::new().name("wasapi-out".to_owned()).spawn(move || {
            // Peripherique perdu : la lecture s'arrete la, sans le dire (l'evenement de NAudio n'est ecoute par personne dans le poste).
            if play_loop(&*client, mode, wait_ms, &mut *lock(&provider), &playing).is_err() {
                // Un flux reste demarre refuserait de repartir ; l'echec n'apprend rien de plus.
                let _ = client.stop();
                playing.store(false, Ordering::SeqCst);
            }
        });
        match spawned {
            Ok(handle) => {
                *thread = Some(handle);
                Ok(())
            }
            Err(e) => {
                self.playing.store(false, Ordering::SeqCst);
                Err(e.into())
            }
        }
    }

    /// Arrete et attend la fin du thread : au retour, le fournisseur n'est plus appele.
    pub fn stop(&self) {
        let mut thread = lock(&self.thread);
        self.playing.store(false, Ordering::SeqCst);
        if let Some(handle) = thread.take() {
            // Une panique du thread de lecture a deja mis fin au flux.
            let _ = handle.join();
        }
    }
}

impl Drop for WasapiOut {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Corps du thread de lecture. N'alloue que son tampon, avant le premier bloc.
fn play_loop(
    client: &dyn AudioClient,
    mode: ShareMode,
    wait_ms: u32,
    provider: &mut dyn WaveProvider,
    playing: &AtomicBool,
) -> Result<(), DeviceError> {
    let buffer_frames = client.buffer_size()?;
    let bytes_per_frame = provider.wave_format().bytes_per_frame();
    let mut buffer = vec![0u8; buffer_frames * bytes_per_frame];
    let mut fill = |frames: usize| {
        let block = &mut buffer[..frames * bytes_per_frame];
        provider.read(block);
        client.write(frames, block)
    };

    // Un tampon plein avant le depart.
    fill(buffer_frames)?;
    client.start()?;
    while playing.load(Ordering::SeqCst) {
        client.wait_event(wait_ms);
        if playing.load(Ordering::SeqCst) {
            // En exclusif, toujours le tampon entier.
            let padding = if mode == ShareMode::Shared { client.current_padding()? } else { 0 };
            let available = buffer_frames.saturating_sub(padding);
            if available > 10 {
                fill(available)?;
            }
        }
    }
    client.stop()?;
    client.reset()
}
