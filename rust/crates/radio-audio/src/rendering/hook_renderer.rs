use std::fmt::Write as _;
use std::fs;
use std::hash::{BuildHasher, RandomState};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::cancellation::CancellationToken;
use crate::decoding::{format_seconds, hide_window};
use crate::error::AudioError;
use crate::sync::lock;
use crate::time_span::TimeSpan;

/// Un extrait a monter : fichier, bornes (HookIn / HookOut) et libelle pour la trace.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookSource {
    pub file_path: String,
    pub hook_in: TimeSpan,
    pub hook_out: TimeSpan,
    pub title: String,
    pub artist: String,
}

impl HookSource {
    fn length(&self) -> TimeSpan {
        self.hook_out - self.hook_in
    }
}

/// Montage rendu : fichier lisible par le decodeur et duree reelle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HookRender {
    pub file_path: String,
    pub duration: TimeSpan,
}

/// Monte les hooks des prochains titres en un seul fichier (element « extraits à venir », ADR-0029). Appele par l'automation au
/// prechargement de l'element, hors thread audio ; `None` = rien a rendre (aucun fichier lisible), jamais d'erreur vers l'appelant.
///
/// L'appel est bloquant (le temps du rendu) : depuis tokio, passer par `spawn_blocking`.
pub trait HookRenderer: Send + Sync {
    fn render(&self, sources: &[HookSource], crossfade: TimeSpan, cancel: &CancellationToken) -> Option<HookRender>;
}

/// Rendu par sous-processus FFmpeg (comme le decodage, ADR-0003) : chaque extrait est decoupe a l'entree (-ss / -t), les extraits
/// s'enchainent par acrossfade, sortie WAV 48 kHz stereo 16 bits dans un dossier de travail purge des fichiers de plus d'un jour.
pub struct FfmpegHookRenderer {
    ffmpeg: PathBuf,
    dir: PathBuf,
    timeout: Duration,
    last_error: Mutex<Option<String>>,
}

impl FfmpegHookRenderer {
    pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20);

    /// Dossier de travail par defaut : `radio-hooks` dans le dossier temporaire du systeme.
    pub fn new(ffmpeg_path: impl Into<PathBuf>) -> Result<Self, AudioError> {
        Self::with_options(ffmpeg_path, std::env::temp_dir().join("radio-hooks"), Self::DEFAULT_TIMEOUT)
    }

    pub fn with_options(ffmpeg_path: impl Into<PathBuf>, output_dir: impl Into<PathBuf>, timeout: Duration) -> Result<Self, AudioError> {
        let dir = output_dir.into();
        fs::create_dir_all(&dir).map_err(|e| AudioError::io(format!("Création du dossier « {} » impossible", dir.display()), e))?;
        let renderer = FfmpegHookRenderer {
            ffmpeg: ffmpeg_path.into(),
            dir,
            timeout,
            last_error: Mutex::new(None),
        };
        renderer.cleanup();
        Ok(renderer)
    }

    /// Derniere sortie d'erreur de FFmpeg (diagnostic).
    pub fn last_error(&self) -> Option<String> {
        lock(&self.last_error).clone()
    }

    fn set_last_error(&self, message: impl Into<String>) {
        *lock(&self.last_error) = Some(message.into());
    }

    /// Supprime les rendus de plus d'un jour ; dossier de travail : un echec est sans consequence.
    fn cleanup(&self) {
        let Ok(entries) = fs::read_dir(&self.dir) else { return };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let old = || {
                let modified = entry.metadata().and_then(|m| m.modified()).ok()?;
                Some(modified.elapsed().ok()? > Duration::from_secs(86_400))
            };
            if name.starts_with("hook-") && name.ends_with(".wav") && old() == Some(true) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }

    fn command(&self, sources: &[&HookSource], crossfade: TimeSpan, output: &Path) -> Command {
        let mut command = Command::new(&self.ffmpeg);
        command.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
        for source in sources {
            command.args(["-ss", &format_seconds(source.hook_in), "-t", &format_seconds(source.length())]);
            command.args(["-i", &source.file_path]);
        }
        command.args(["-filter_complex", &filter_graph(sources.len(), crossfade), "-map", "[out]"]);
        command.args(["-fflags", "+bitexact", "-flags:a", "+bitexact"]);
        command.args(["-ar", "48000", "-ac", "2", "-c:a", "pcm_s16le"]);
        command.arg(output);
        command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
        hide_window(&mut command);
        command
    }

    fn wait(&self, child: &mut Child, cancel: &CancellationToken) -> Option<ExitStatus> {
        let limit = Instant::now() + self.timeout;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return Some(status),
                Ok(None) if !cancel.is_canceled() && Instant::now() < limit => std::thread::sleep(Duration::from_millis(5)),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }
}

fn filter_graph(count: usize, crossfade: TimeSpan) -> String {
    let mut filter = String::new();
    for i in 0..count {
        let _ = write!(
            filter,
            "[{i}:a]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[s{i}];"
        );
    }
    if count == 1 {
        filter.push_str("[s0]anull[out]");
        return filter;
    }
    let mut last = "[s0]".to_owned();
    for i in 1..count {
        let name = if i == count - 1 { "[out]".to_owned() } else { format!("[x{i}]") };
        let _ = write!(
            filter,
            "{last}[s{i}]acrossfade=d={}:c1=tri:c2=tri{name};",
            format_seconds(crossfade)
        );
        last = name;
    }
    filter.pop(); // dernier ';'
    filter
}

impl HookRenderer for FfmpegHookRenderer {
    fn render(&self, sources: &[HookSource], crossfade: TimeSpan, cancel: &CancellationToken) -> Option<HookRender> {
        let crossfade = crossfade.max(TimeSpan::ZERO);
        let mut usable: Vec<&HookSource> = sources
            .iter()
            .filter(|s| s.hook_out > s.hook_in && Path::new(&s.file_path).is_file())
            .collect();
        // acrossfade exige des extraits plus longs que le fondu : les trop courts sont ecartes quand il y a un enchainement.
        if usable.len() > 1 {
            usable.retain(|s| s.length() > crossfade + TimeSpan::from_millis(200));
        }
        if usable.is_empty() {
            return None;
        }

        let output = self.dir.join(format!("hook-{}-{}.wav", utc_stamp(SystemTime::now()), unique_id()));
        let mut child = match self.command(&usable, crossfade, &output).spawn() {
            Ok(child) => child,
            Err(e) => {
                self.set_last_error(e.to_string());
                return None;
            }
        };
        let mut stderr = child.stderr.take();
        let reader = std::thread::spawn(move || {
            let mut text = Vec::new();
            if let Some(stderr) = &mut stderr {
                let _ = stderr.read_to_end(&mut text);
            }
            String::from_utf8_lossy(&text).trim().to_owned()
        });
        let Some(status) = self.wait(&mut child, cancel) else {
            self.set_last_error("FFmpeg : délai de rendu dépassé");
            let _ = fs::remove_file(&output);
            return None;
        };
        self.set_last_error(reader.join().unwrap_or_default());
        let length = fs::metadata(&output).ok().filter(|_| status.success()).map(|m| m.len());
        let Some(length) = length else {
            let _ = fs::remove_file(&output);
            return None;
        };

        let mut duration = usable.iter().map(|s| s.length()).sum::<TimeSpan>() - crossfade * (usable.len() as i64 - 1);
        let bytes = length as i64 - 44; // en-tete WAV canonique (bitexact)
        if bytes > 0 {
            duration = TimeSpan::from_secs_f64(bytes as f64 / (48000.0 * 2.0 * 2.0));
        }
        Some(HookRender {
            file_path: output.to_string_lossy().into_owned(),
            duration,
        })
    }
}

/// 128 bits au hasard en hexadecimal : le role du `Guid` de la version C#, sans dependance (graine du systeme prise par `RandomState`).
fn unique_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let half = || RandomState::new().hash_one((n, std::process::id()));
    format!("{:016x}{:016x}", half(), half())
}

/// `yyyyMMdd-HHmmss` en UTC.
fn utc_stamp(now: SystemTime) -> String {
    let seconds = now.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (year, month, day) = civil_from_days(seconds / 86_400);
    let time = seconds % 86_400;
    format!(
        "{year:04}{month:02}{day:02}-{:02}{:02}{:02}",
        time / 3600,
        time / 60 % 60,
        time % 60
    )
}

/// Date gregorienne d'un nombre de jours depuis 1970 (annee commencant en mars : le jour bissextile tombe en dernier).
fn civil_from_days(days: u64) -> (u64, u64, u64) {
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + u64::from(month <= 2), month, day)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamp_is_a_utc_date() {
        let at = |s| utc_stamp(UNIX_EPOCH + Duration::from_secs(s));
        assert_eq!(at(0), "19700101-000000");
        assert_eq!(at(951_825_599), "20000229-115959");
        assert_eq!(at(1_767_225_599), "20251231-235959");
    }

    #[test]
    fn filter_graph_chains_the_crossfades() {
        assert_eq!(
            filter_graph(1, TimeSpan::ZERO),
            "[0:a]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[s0];[s0]anull[out]"
        );
        let three = filter_graph(3, TimeSpan::from_millis(300));
        assert!(three.ends_with("[s0][s1]acrossfade=d=0.300:c1=tri:c2=tri[x1];[x1][s2]acrossfade=d=0.300:c1=tri:c2=tri[out]"));
    }
}
