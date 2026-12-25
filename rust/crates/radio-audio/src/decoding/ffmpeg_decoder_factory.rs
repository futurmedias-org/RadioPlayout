use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{AudioDecoder, AudioDecoderFactory};
use crate::audio_format::AudioFormat;
use crate::error::AudioError;
use crate::sync::{ThreadPriority, join_timeout, lock, spawn};
use crate::time_span::TimeSpan;

const EXTENSIONS: [&str; 16] = [
    "wav", "aiff", "aif", "mp3", "mp2", "m4a", "aac", "mp4", "wma", "flac", "ogg", "oga", "opus", "wv", "ape", "mka",
];
const URL_SCHEMES: [&str; 7] = ["http://", "https://", "icecast://", "srt://", "rtmp://", "rtsp://", "udp://"];
const BYTES_PER_SAMPLE: usize = size_of::<f32>();

/// Decodeur universel par sous-processus FFmpeg (voir ADR-0003). Cross-platform, tous formats
/// (MP3, FLAC, OGG, Opus, AAC/M4A, WMA, WAV...). Un crash de FFmpeg ne touche pas le process de playout.
/// Sortie brute f32le au format du moteur, resamplee par FFmpeg si necessaire.
#[derive(Clone, Debug)]
pub struct FfmpegDecoderFactory {
    ffmpeg_path: PathBuf,
}

impl FfmpegDecoderFactory {
    pub fn new(ffmpeg_path: impl Into<PathBuf>) -> Self {
        FfmpegDecoderFactory {
            ffmpeg_path: ffmpeg_path.into(),
        }
    }

    pub fn ffmpeg_path(&self) -> &Path {
        &self.ffmpeg_path
    }

    /// Cherche ffmpeg : variable RADIO_FFMPEG, dossier de l'application, tools/ du depot, puis PATH.
    pub fn locate() -> Option<PathBuf> {
        let exe = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        let mut candidates: Vec<PathBuf> = Vec::new();
        if let Some(env) = std::env::var_os("RADIO_FFMPEG").filter(|v| !v.is_empty()) {
            candidates.push(env.into());
        }
        let arch = if cfg!(target_arch = "aarch64") { "arm64" } else { "x64" };
        let rid = if cfg!(windows) {
            "win-x64".to_owned()
        } else if cfg!(target_os = "macos") {
            format!("osx-{arch}")
        } else {
            format!("linux-{arch}")
        };
        let program = std::env::current_exe().ok();
        if let Some(base) = program.as_deref().and_then(Path::parent) {
            candidates.push(base.join(exe));
            candidates.push(base.join("ffmpeg").join(exe));
            candidates.extend(
                base.ancestors()
                    .take(8)
                    .map(|dir| dir.join("tools").join("ffmpeg").join(&rid).join(exe)),
            );
        }
        if let Some(found) = candidates.into_iter().find(|c| c.is_file()) {
            return Some(std::path::absolute(&found).unwrap_or(found));
        }
        let path: OsString = std::env::var_os("PATH")?;
        std::env::split_paths(&path)
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(|dir| dir.join(exe))
            .find(|full| full.is_file())
    }

    /// URL de flux (element « Flux », ADR-0030) : http(s), icecast, srt, rtmp, rtsp, udp.
    pub fn is_url(path: &str) -> bool {
        URL_SCHEMES
            .iter()
            .any(|scheme| path.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme)))
    }

    /// Duree d'un fichier via ffprobe (usage : scan de mediatheque, outils). Jamais sur le chemin de lecture.
    pub fn probe_duration(ffprobe_path: impl AsRef<Path>, path: &str) -> Result<Option<TimeSpan>, AudioError> {
        let mut command = Command::new(ffprobe_path.as_ref());
        command
            .args([
                "-v",
                "error",
                "-show_entries",
                "format=duration",
                "-of",
                "default=noprint_wrappers=1:nokey=1",
            ])
            .arg(path)
            .stdin(Stdio::null())
            .stderr(Stdio::null());
        hide_window(&mut command);
        let output = command.output().map_err(|e| AudioError::io("ffprobe n'a pas démarré", e))?;
        let text = String::from_utf8_lossy(&output.stdout);
        Ok(text
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|s| s.is_finite())
            .map(TimeSpan::from_secs_f64))
    }
}

impl AudioDecoderFactory for FfmpegDecoderFactory {
    fn supports(&self, path: &str) -> bool {
        Self::is_url(path)
            || Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|ext| EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(ext)))
    }

    fn open(&self, path: &str, target: AudioFormat) -> Result<Box<dyn AudioDecoder>, AudioError> {
        if !Self::is_url(path) && !Path::new(path).is_file() {
            return Err(AudioError::FileNotFound {
                message: "Fichier audio introuvable.".to_owned(),
                path: path.to_owned(),
            });
        }
        Ok(Box::new(FfmpegDecoder {
            ffmpeg: self.ffmpeg_path.clone(),
            path: path.to_owned(),
            format: target,
            process: None,
            start: TimeSpan::ZERO,
            eof: false,
            bytes: Vec::new(),
        }))
    }
}

struct FfmpegDecoder {
    ffmpeg: PathBuf,
    path: String,
    format: AudioFormat,
    process: Option<FfmpegProcess>,
    start: TimeSpan,
    eof: bool,
    bytes: Vec<u8>,
}

struct FfmpegProcess {
    child: Child,
    stdout: ChildStdout,
    last_error: Arc<Mutex<String>>,
    stderr_reader: Option<JoinHandle<()>>,
}

impl FfmpegDecoder {
    fn start_process(&self) -> Result<FfmpegProcess, AudioError> {
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-threads", "1"]);
        if FfmpegDecoderFactory::is_url(&self.path) {
            // Flux reseau : reconnexion automatique (coupure courte), delai de lecture borne ; pas de seek dans un direct.
            command.args(["-reconnect", "1", "-reconnect_streamed", "1", "-reconnect_delay_max", "5"]);
            command.args(["-rw_timeout", "15000000"]);
        } else if self.start > TimeSpan::ZERO {
            command.arg("-ss").arg(format_seconds(self.start));
        }
        command.arg("-i").arg(&self.path);
        command.args(["-vn", "-sn", "-dn", "-f", "f32le", "-acodec", "pcm_f32le"]);
        command.arg("-ar").arg(self.format.sample_rate.to_string());
        command.arg("-ac").arg(self.format.channels.to_string());
        command.arg("-");
        command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        above_normal_priority(&mut command);

        let mut child = command.spawn().map_err(|e| AudioError::io("FFmpeg n'a pas démarré", e))?;
        raise_priority(&child);
        let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
            let _ = child.kill();
            let _ = child.wait();
            return Err(AudioError::InvalidOperation("FFmpeg n'a pas démarré.".to_owned()));
        };
        // stderr consomme a part pour ne jamais bloquer ffmpeg sur un pipe plein.
        let last_error = Arc::new(Mutex::new(String::new()));
        let sink = last_error.clone();
        let stderr_reader = spawn("ffmpeg-stderr", ThreadPriority::Normal, move || {
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                *lock(&sink) = String::from_utf8_lossy(&line).trim_end().to_owned();
            }
        })
        .ok();
        Ok(FfmpegProcess {
            child,
            stdout,
            last_error,
            stderr_reader,
        })
    }
}

impl AudioDecoder for FfmpegDecoder {
    fn format(&self) -> AudioFormat {
        self.format
    }

    /// Inconnue par construction : la duree vient de la base (scan). Le player lit jusqu'a EOF.
    fn total_duration(&self) -> Option<TimeSpan> {
        None
    }

    fn seek(&mut self, position: TimeSpan) -> Result<(), AudioError> {
        self.start = position.max(TimeSpan::ZERO);
        self.process = None;
        self.eof = false;
        Ok(())
    }

    fn read(&mut self, interleaved: &mut [f32], frames: usize) -> Result<usize, AudioError> {
        if self.eof {
            return Ok(0);
        }
        if self.process.is_none() {
            self.process = Some(self.start_process()?);
        }
        let Some(process) = self.process.as_mut() else { return Ok(0) };
        let wanted = frames * self.format.channels * BYTES_PER_SAMPLE;
        if self.bytes.len() < wanted {
            self.bytes.resize(wanted, 0);
        }
        let mut total = 0;
        while total < wanted {
            match process.stdout.read(&mut self.bytes[total..wanted]) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(n) => total += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(AudioError::io(format!("Lecture de FFmpeg interrompue sur '{}'", self.path), e)),
            }
        }
        if self.eof {
            let code = process.wait_exit_code(Duration::from_secs(5))?;
            if code != 0 && total == 0 {
                let last_error = process.last_error();
                return Err(AudioError::InvalidData(format!(
                    "FFmpeg a échoué sur '{}' (code {code}) : {last_error}",
                    self.path
                )));
            }
        }
        let samples = total / BYTES_PER_SAMPLE;
        for (sample, bytes) in interleaved[..samples].iter_mut().zip(self.bytes.as_chunks::<BYTES_PER_SAMPLE>().0) {
            *sample = f32::from_le_bytes(*bytes);
        }
        Ok(samples / self.format.channels)
    }
}

impl FfmpegProcess {
    /// Code de sortie (termine par un signal : -1). Erreur s'il tourne encore apres `timeout`.
    fn wait_exit_code(&mut self, timeout: Duration) -> Result<i32, AudioError> {
        let limit = Instant::now() + timeout;
        loop {
            if let Some(status) = self.child.try_wait()? {
                return Ok(status.code().unwrap_or(-1));
            }
            if Instant::now() >= limit {
                return Err(AudioError::InvalidOperation(
                    "FFmpeg ne s'est pas arrêté à la fin du fichier.".to_owned(),
                ));
            }
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// Derniere ligne d'erreur, une fois stderr lu jusqu'au bout.
    fn last_error(&mut self) -> String {
        if let Some(reader) = self.stderr_reader.take() {
            let _ = join_timeout(reader, Duration::from_secs(1));
        }
        lock(&self.last_error).clone()
    }
}

impl Drop for FfmpegProcess {
    fn drop(&mut self) {
        let _ = self.child.kill(); // deja termine : sans effet
        let _ = self.child.wait(); // pas de zombie
    }
}

/// Secondes a trois decimales pour FFmpeg : le « F3 » de .NET (depuis .NET Core 3.0, la moitie exacte va au chiffre pair, comme ici).
pub(crate) fn format_seconds(time: TimeSpan) -> String {
    format!("{:.3}", time.total_seconds())
}

/// Sous Windows, un programme de console lance par une application graphique ouvrirait une fenetre.
pub(crate) fn hide_window(command: &mut Command) {
    creation_flags(command, 0);
}

fn above_normal_priority(command: &mut Command) {
    const ABOVE_NORMAL_PRIORITY_CLASS: u32 = 0x0000_8000;
    creation_flags(command, ABOVE_NORMAL_PRIORITY_CLASS);
}

#[cfg(windows)]
fn creation_flags(command: &mut Command, extra: u32) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW | extra);
}

#[cfg(not(windows))]
fn creation_flags(_command: &mut Command, _extra: u32) {}

/// Priorite « superieure a la normale » de .NET hors de Windows : nice -6. Droits insuffisants : sans importance.
#[cfg(unix)]
fn raise_priority(child: &Child) {
    unsafe extern "C" {
        fn setpriority(which: std::ffi::c_int, who: std::ffi::c_uint, priority: std::ffi::c_int) -> std::ffi::c_int;
    }
    const PRIO_PROCESS: std::ffi::c_int = 0;
    // SAFETY: appel systeme par valeur ; le processus fils n'a pas encore ete attendu, son numero designe donc bien lui.
    unsafe { setpriority(PRIO_PROCESS, child.id(), -6) };
}

#[cfg(not(unix))]
fn raise_priority(_child: &Child) {}

#[cfg(test)]
mod tests {
    use super::*;

    /// Contre des valeurs ecrites par la version C# (voir `tests/golden.rs`).
    #[test]
    fn seconds_are_written_like_dotnet_f3() {
        let reference = include_str!("../../tests/golden/conversions.txt");
        for line in reference.lines() {
            let fields: Vec<&str> = line.split(' ').collect();
            let time = TimeSpan::from_ticks(fields[3].parse().unwrap());
            assert_eq!(format_seconds(time), fields[5], "{line}");
        }
        assert_eq!(
            format_seconds(TimeSpan::from_ticks(625_000)),
            "0.062",
            "0,0625 : la moitie exacte va au chiffre pair"
        );
    }

    #[test]
    fn supports_known_extensions_and_stream_urls() {
        let factory = FfmpegDecoderFactory::new("ffmpeg");
        for path in [
            "/a/b.MP3",
            "x.flac",
            "HTTP://radio/flux",
            "srt://1.2.3.4:9000",
            "dossier.v2/titre.wav",
        ] {
            assert!(factory.supports(path), "{path}");
        }
        for path in ["/a/b.txt", "sans_extension", "ftp://x/y", "é"] {
            assert!(!factory.supports(path), "{path}");
        }
    }
}
