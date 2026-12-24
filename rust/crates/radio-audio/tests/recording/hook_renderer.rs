//! Rendu FFmpeg des « extraits à venir » (ADR-0029) sur de vrais fichiers WAV. Sans ffmpeg sur le poste, le test ne verifie rien.

use std::f64::consts::PI;
use std::path::Path;
use std::time::Duration;

use radio_audio::rendering::{FfmpegHookRenderer, HookRenderer, HookSource};
use radio_audio::{CancellationToken, FfmpegDecoderFactory, TimeSpan};

use crate::common::{TempDir, write_wav};

fn tone(path: &Path, freq: f64) {
    write_wav(
        path,
        48000,
        (0..48000 * 3).map(|n| (0.3 * (2.0 * PI * freq * n as f64 / 48000.0).sin()) as f32),
    );
}

fn source(path: &Path, hook_in: f64, hook_out: f64) -> HookSource {
    HookSource {
        file_path: path.to_string_lossy().into_owned(),
        hook_in: TimeSpan::from_secs_f64(hook_in),
        hook_out: TimeSpan::from_secs_f64(hook_out),
        title: "A".to_owned(),
        artist: "x".to_owned(),
    }
}

#[test]
fn ffmpeg_renders_the_hooks_with_a_crossfade_and_never_throws() {
    let Some(ffmpeg) = FfmpegDecoderFactory::locate() else { return };
    let dir = TempDir::new("radio-hook-tests");
    let (a, b) = (dir.file("a.wav"), dir.file("b.wav"));
    tone(&a, 440.0);
    tone(&b, 660.0);
    let renderer = FfmpegHookRenderer::with_options(&ffmpeg, dir.file("out"), FfmpegHookRenderer::DEFAULT_TIMEOUT).unwrap();
    let crossfade = TimeSpan::from_secs(1);
    let cancel = CancellationToken::new();
    let render = |sources: &[HookSource]| renderer.render(sources, crossfade, &cancel);
    let seconds = |sources: &[HookSource]| {
        let hook = render(sources).unwrap_or_else(|| panic!("rendu refuse : {:?}", renderer.last_error()));
        assert!(Path::new(&hook.file_path).exists());
        (hook.duration.total_seconds(), hook.file_path)
    };

    let (two, path) = seconds(&[source(&a, 0.5, 2.5), source(&b, 0.0, 2.0)]);
    assert_close!(two, 3.0, 0.15, "2 s + 2 s - 1 s de fondu enchaine");
    let ffprobe = ffmpeg.with_file_name(ffmpeg.file_name().unwrap().to_string_lossy().replace("ffmpeg", "ffprobe"));
    if ffprobe.exists() {
        let probed = FfmpegDecoderFactory::probe_duration(&ffprobe, &path).unwrap().expect("une duree");
        assert_close!(probed.total_seconds(), 3.0, 0.15);
    }

    let (one, _) = seconds(&[source(&a, 1.0, 2.0)]);
    assert_close!(one, 1.0, 0.1, "un seul extrait : pas de fondu");

    // Extrait trop court pour le fondu quand il y a un enchainement : ecarte, l'autre reste
    let (mixed, _) = seconds(&[source(&a, 0.0, 0.5), source(&b, 0.0, 2.0)]);
    assert_close!(mixed, 2.0, 0.1);

    // Fichier absent : rien, pas d'erreur
    assert_eq!(render(&[source(&dir.file("nope.wav"), 0.0, 1.0)]), None);

    // Demande annulee, ou programme introuvable : rien non plus, avec la raison.
    let canceled = CancellationToken::new();
    canceled.cancel();
    assert_eq!(renderer.render(&[source(&a, 1.0, 2.0)], crossfade, &canceled), None);
    let missing = FfmpegHookRenderer::with_options(dir.file("absent"), dir.file("out"), Duration::from_secs(1)).unwrap();
    assert_eq!(missing.render(&[source(&a, 1.0, 2.0)], crossfade, &cancel), None);
    assert!(missing.last_error().is_some());
}
