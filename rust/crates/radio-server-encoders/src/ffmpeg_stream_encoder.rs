use std::io::{self, Read, Write};
use std::process::{ChildStdin, ChildStdout};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex, TryLockError, Weak};
use std::time::{Duration, Instant};

use radio_audio::AudioFormat;
use radio_contracts::{ArgumentError, StreamCodec, text};

use crate::support::{Event, ManagedProcess, Worker, io_message, lock, prepare, read_lines, split_arguments};

/// Recoit les octets encodes, sur le thread de lecture de FFmpeg ; le tampon est reutilise au retour.
pub type EncodedHandler = Arc<dyn Fn(&[u8]) + Send + Sync>;

/// Encodeur en sous-processus FFmpeg : PCM f32le entrelace sur stdin, flux encode sur stdout, journal d'erreurs sur stderr. MP3 / AAC / Opus au
/// debit du profil ; FLAC sans perte (Ogg, 24 bits, debit ignore) pour alimenter un traitement externe (ADR-0040). Optionnellement precede d'un
/// processeur externe (PCM in -> PCM out, ex. Stereo Tool en ligne de commande). Un processus par flux ; toute panne remonte par
/// [`on_exited`](Self::on_exited) et le pipeline redemarre.
///
/// Que des threads et des appels bloquants : a appeler hors d'une tache async.
pub struct FfmpegStreamEncoder {
    ffmpeg: String,
    format: AudioFormat,
    codec: StreamCodec,
    bitrate: i32,
    processor_command: Option<String>,
    extra_args: Option<String>,
    shared: Arc<Shared>,
    running_parts: Mutex<Parts>,
}

#[derive(Default)]
struct Parts {
    processor: Option<Arc<ManagedProcess>>,
    ffmpeg: Option<Arc<ManagedProcess>>,
    pump: Option<Worker>,
    reader: Option<Worker>,
}

struct Shared {
    on_encoded: EncodedHandler,
    exited: Event<str>,
    running: AtomicBool,
    /// Fin propre en cours (arret avec vidange) : les fils lisent jusqu'a la fin des sorties.
    draining: AtomicBool,
    bytes_in: AtomicI64,
    bytes_out: AtomicI64,
    last_stderr: Mutex<String>,
    /// Le FFmpeg lance est sorti (vrai aussi avant le lancement).
    ffmpeg_exited: AtomicBool,
    input: Mutex<Option<ChildStdin>>,
    /// L'arret veut fermer l'entree ; une ecriture en cours la ferme en finissant.
    closing: AtomicBool,
}

impl FfmpegStreamEncoder {
    pub fn new(
        ffmpeg_path: &str,
        format: AudioFormat,
        codec: StreamCodec,
        bitrate_kbps: i32,
        on_encoded: EncodedHandler,
        processor_command: Option<&str>,
        extra_args: Option<&str>,
    ) -> Self {
        FfmpegStreamEncoder {
            ffmpeg: ffmpeg_path.to_owned(),
            format,
            codec,
            bitrate: bitrate_kbps,
            processor_command: processor_command.filter(|c| !text::is_blank(Some(c))).map(str::to_owned),
            extra_args: extra_args.map(str::to_owned),
            shared: Arc::new(Shared {
                on_encoded,
                exited: Event::new(),
                running: AtomicBool::new(false),
                draining: AtomicBool::new(false),
                bytes_in: AtomicI64::new(0),
                bytes_out: AtomicI64::new(0),
                last_stderr: Mutex::new(String::new()),
                ffmpeg_exited: AtomicBool::new(true),
                input: Mutex::new(None),
                closing: AtomicBool::new(false),
            }),
            running_parts: Mutex::new(Parts::default()),
        }
    }

    /// FFmpeg ou le processeur s'est arrete de lui-meme (la raison) ; jamais apres un arret demande.
    pub fn on_exited(&self, handler: impl Fn(&str) + Send + Sync + 'static) {
        self.shared.exited.subscribe(handler);
    }

    pub fn bytes_in(&self) -> i64 {
        self.shared.bytes_in.load(Ordering::Acquire)
    }

    pub fn bytes_out(&self) -> i64 {
        self.shared.bytes_out.load(Ordering::Acquire)
    }

    pub fn last_stderr(&self) -> String {
        lock(&self.shared.last_stderr).clone()
    }

    pub fn is_running(&self) -> bool {
        self.shared.running.load(Ordering::Acquire) && !self.shared.ffmpeg_exited.load(Ordering::Acquire)
    }

    pub fn content_type(codec: StreamCodec) -> &'static str {
        match codec {
            StreamCodec::Aac => "audio/aac",
            StreamCodec::Opus | StreamCodec::Flac => "audio/ogg",
            _ => "audio/mpeg",
        }
    }

    /// Vrai pour un codec sans perte (FLAC) : le debit du profil est ignore.
    pub fn is_lossless(codec: StreamCodec) -> bool {
        codec == StreamCodec::Flac
    }

    /// Description lisible : « MP3 128 kb/s », « FLAC sans perte » (aucun debit affiche).
    pub fn describe(codec: StreamCodec, bitrate: i32) -> String {
        if Self::is_lossless(codec) {
            "FLAC sans perte".to_owned()
        } else {
            format!("{} {bitrate} kb/s", codec.to_string().to_ascii_uppercase())
        }
    }

    /// Debit servant a dimensionner files et tampons : celui du profil, ou le pire cas d'un codec sans perte (48 kHz stereo 24 bits = 2 304 kb/s ;
    /// la musique en FLAC tourne autour de 1 a 1,5 Mb/s).
    pub fn nominal_bitrate_kbps(codec: StreamCodec, bitrate_kbps: i32) -> i32 {
        if Self::is_lossless(codec) { 2304 } else { bitrate_kbps }
    }

    /// Arguments FFmpeg (publics pour les tests et le diagnostic). FLAC : pas de -b:a (sans perte), -sample_fmt s32 = 24 bits par echantillon dans
    /// le flux FLAC de FFmpeg (ce qu'il choisit de lui-meme pour du f32le, fige ici), conteneur Ogg comme Opus. -probesize 32 : l'entree brute est
    /// entierement decrite par -f/-ar/-ac, rien a sonder ; sans lui, le FFmpeg 5.1 de Debian retient environ 1 s de PCM avant sa premiere trame
    /// (mesure du 2026-10-30 : premiers octets a 1 040 ms, 107 ms avec l'option).
    pub fn build_arguments(
        format: AudioFormat,
        codec: StreamCodec,
        bitrate_kbps: i32,
        extra_args: Option<&str>,
    ) -> Result<String, ArgumentError> {
        let input = format!(
            "-hide_banner -loglevel error -nostdin -probesize 32 -f f32le -ar {} -ac {} -i pipe:0 -vn",
            format.sample_rate, format.channels
        );
        let output = match codec {
            StreamCodec::Mp3 => format!("-c:a libmp3lame -b:a {bitrate_kbps}k -f mp3 -write_xing 0 -id3v2_version 0"),
            StreamCodec::Aac => format!("-c:a aac -b:a {bitrate_kbps}k -f adts"),
            StreamCodec::Opus => format!("-c:a libopus -b:a {bitrate_kbps}k -vbr on -application audio -f ogg"),
            StreamCodec::Flac => "-c:a flac -sample_fmt s32 -f ogg".to_owned(),
            StreamCodec::Unknown(_) => {
                return Err(ArgumentError(
                    "Specified argument was out of the range of valid values. (Parameter 'codec')".to_owned(),
                ));
            }
        };
        let parts = [&input, &output, extra_args.unwrap_or_default(), "-flush_packets 1 pipe:1"];
        Ok(parts.into_iter().filter(|p| !text::is_blank(Some(p))).collect::<Vec<_>>().join(" "))
    }

    /// Lance FFmpeg (et le processeur) ; sans effet s'il tourne deja. En cas d'erreur, rien n'est a arreter mais l'encodeur ne se relance pas : il
    /// faut en creer un autre.
    pub fn start(&self) -> io::Result<()> {
        if self.shared.running.swap(true, Ordering::AcqRel) {
            return Ok(());
        }
        let arguments =
            Self::build_arguments(self.format, self.codec, self.bitrate, self.extra_args.as_deref()).map_err(|e| io::Error::other(e.0))?;
        let mut parts = lock(&self.running_parts);
        self.shared.ffmpeg_exited.store(false, Ordering::Release);
        let (ffmpeg, pipes) = self.launch(&self.ffmpeg, &split_arguments(&arguments), "", |shared, code, stderr| {
            shared.ffmpeg_exited.store(true, Ordering::Release);
            format!("ffmpeg terminé (code {code}) {stderr}").trim().to_owned()
        })?;
        parts.ffmpeg = Some(ffmpeg);

        if let Some(command) = &self.processor_command {
            let (program, arguments) = split_command(command);
            let (processor, own) = self.launch(&program, &split_arguments(&arguments), "[processeur] ", |_, code, _| {
                format!("processeur externe terminé (code {code})")
            })?;
            parts.processor = Some(processor);
            *lock(&self.shared.input) = Some(own.stdin);
            // processeur stdout -> ffmpeg stdin
            let shared = Arc::clone(&self.shared);
            parts.pump = Some(Worker::spawn("enc-proc-pump", move || {
                shared.copy(own.stdout, pipes.stdin, "processeur -> ffmpeg")
            })?);
        } else {
            *lock(&self.shared.input) = Some(pipes.stdin);
        }

        let shared = Arc::clone(&self.shared);
        parts.reader = Some(Worker::spawn("enc-ffmpeg-read", move || shared.read_encoded(pipes.stdout))?);
        Ok(())
    }

    /// Un processus, son journal d'erreurs suivi, et sa fin annoncee par `describe` (code, derniere ligne d'erreur).
    fn launch(
        &self,
        program: &str,
        arguments: &[String],
        stderr_prefix: &'static str,
        describe: fn(&Shared, i32, &str) -> String,
    ) -> io::Result<(Arc<ManagedProcess>, LaunchedPipes)> {
        let mut command = prepare(program);
        command.args(arguments);
        let stderr_done: Arc<Mutex<Option<Worker>>> = Arc::default();
        let (watched, last_lines) = (Arc::downgrade(&self.shared), Arc::clone(&stderr_done));
        let (process, pipes) = ManagedProcess::spawn(program, command, move |code| {
            let Some(shared) = Weak::upgrade(&watched) else { return };
            // Les dernieres lignes d'erreur arrivent juste avant la fin : le temps de les lire.
            if let Some(reader) = lock(&last_lines).as_mut() {
                reader.join(Duration::from_millis(200));
            }
            let stderr = lock(&shared.last_stderr).clone();
            let reason = describe(&shared, code, &stderr);
            if shared.running.load(Ordering::Acquire) {
                shared.exited.raise(&reason);
            }
        })?;
        let shared = Arc::clone(&self.shared);
        *lock(&stderr_done) = Some(Worker::spawn("enc-stderr", move || {
            read_lines(pipes.stderr, |line| {
                if !text::is_blank(Some(&line)) {
                    *lock(&shared.last_stderr) = format!("{stderr_prefix}{line}");
                }
            });
        })?);
        Ok((
            process,
            LaunchedPipes {
                stdin: pipes.stdin,
                stdout: pipes.stdout,
            },
        ))
    }

    /// Ecrit un bloc PCM (thread du pipeline, jamais le thread audio).
    pub fn write_pcm(&self, pcm: &[u8]) -> io::Result<()> {
        let mut input = lock(&self.shared.input);
        let Some(pipe) = input.as_mut() else {
            return Err(io::Error::other("encodeur non démarré"));
        };
        let written = pipe.write_all(pcm);
        if self.shared.closing.load(Ordering::Acquire) {
            *input = None;
        }
        written?;
        self.shared.bytes_in.fetch_add(pcm.len() as i64, Ordering::AcqRel);
        Ok(())
    }

    /// Arret immediat : ce que FFmpeg tient encore (fin de l'encodage) est jete. Voir [`stop_after`](Self::stop_after).
    pub fn stop(&self) {
        self.stop_after(Duration::ZERO);
    }

    /// Arrete l'encodeur. `drain` > 0 : fin propre (rotation du logger d'antenne) ; l'entree est fermee, FFmpeg encode et rend ce qu'il tient encore
    /// (son tampon d'entree, les trames en cours) et tout est livre au destinataire avant le retour, chaque fil attendu au plus `drain`. Sans
    /// vidange, la fin de l'encodage est jetee : un FFmpeg 5.1 qui n'a encore rien rendu laissait ainsi un fichier vide, et les octets lus pendant
    /// l'arret finissaient dans le fichier suivant.
    pub fn stop_after(&self, drain: Duration) {
        let draining = !drain.is_zero();
        self.shared.draining.store(draining, Ordering::Release); // avant `running` : un fil de lecture ne voit jamais les deux faux pendant une fin propre
        self.shared.running.store(false, Ordering::Release);
        self.shared.closing.store(true, Ordering::Release);
        let mut parts = std::mem::take(&mut *lock(&self.running_parts));
        self.close_input_and_wait(parts.processor.as_deref().or(parts.ffmpeg.as_deref()));
        if draining && let Some(pump) = parts.pump.as_mut() {
            pump.join(drain); // la fin du traitement passe dans FFmpeg, puis son entree est fermee
        }
        self.close_input_and_wait(parts.ffmpeg.as_deref());
        if draining && let Some(reader) = parts.reader.as_mut() {
            reader.join(drain); // FFmpeg est sorti : le lecteur arrive a la fin de sa sortie
        }
        self.shared.draining.store(false, Ordering::Release);
    }

    /// Ferme l'entree puis attend la fin du processus 1,5 s ; au-dela, il est tue. L'entree peut etre tenue par une ecriture coincee (processus qui
    /// ne lit plus) : on la redemande jusqu'au bout, et c'est la mort du processus qui debloque l'ecriture.
    fn close_input_and_wait(&self, process: Option<&ManagedProcess>) {
        let limit = Instant::now() + Duration::from_millis(1500);
        let mut closed = false;
        loop {
            closed = closed
                || match self.shared.input.try_lock() {
                    Ok(mut input) => {
                        *input = None;
                        true
                    }
                    Err(TryLockError::Poisoned(e)) => {
                        *e.into_inner() = None;
                        true
                    }
                    Err(TryLockError::WouldBlock) => false,
                };
            let Some(process) = process else { return };
            let left = limit.saturating_duration_since(Instant::now());
            if process.wait_for_exit(if closed { left } else { left.min(Duration::from_millis(5)) }) {
                return;
            }
            if left.is_zero() {
                process.kill();
                return;
            }
        }
    }
}

struct LaunchedPipes {
    stdin: ChildStdin,
    stdout: ChildStdout,
}

impl Shared {
    fn active(&self) -> bool {
        self.running.load(Ordering::Acquire) || self.draining.load(Ordering::Acquire)
    }

    fn read_encoded(&self, mut stdout: ChildStdout) {
        let mut buf = vec![0u8; 16 * 1024];
        while self.active() {
            match stdout.read(&mut buf) {
                Ok(n) if n > 0 => {
                    self.bytes_out.fetch_add(n as i64, Ordering::AcqRel);
                    (self.on_encoded)(&buf[..n]);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
    }

    /// L'entree de FFmpeg se ferme au retour : fin propre, FFmpeg recoit la fin du traitement, puis la fin de son entree.
    fn copy(&self, mut from: ChildStdout, mut to: ChildStdin, what: &str) {
        let mut buf = vec![0u8; 32 * 1024];
        while self.active() {
            let copied = match from.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => to.write_all(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(()),
                Err(e) => Err(e),
            };
            if let Err(error) = copied {
                if self.running.load(Ordering::Acquire) {
                    self.exited.raise(&format!("{what} : {}", io_message(&error)));
                }
                break;
            }
        }
        // Le processeur s'est tu sans qu'on l'arrete : FFmpeg garde son entree ouverte, c'est la sortie du processeur qui est annoncee.
        while self.running.load(Ordering::Acquire) && !self.ffmpeg_exited.load(Ordering::Acquire) {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for FfmpegStreamEncoder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Programme et arguments d'une ligne de commande : un programme entre guillemets peut contenir des espaces.
pub(crate) fn split_command(command: &str) -> (String, String) {
    let command = command.trim();
    if let Some(quoted) = command.strip_prefix('"') {
        return match quoted.find('"') {
            Some(end) => (quoted[..end].to_owned(), quoted[end + 1..].trim().to_owned()),
            None => (command.trim_matches('"').to_owned(), String::new()),
        };
    }
    match command.split_once(' ') {
        Some((program, arguments)) => (program.to_owned(), arguments.trim().to_owned()),
        None => (command.to_owned(), String::new()),
    }
}
