//! Fichiers audio de la demonstration : ceux de `RADIO_DEMO_MEDIA`, sinon quelques sons courts synthetises une fois dans le dossier du poste.

use std::{
    f64::consts::PI,
    fs, io,
    path::{Path, PathBuf},
};

use crate::{dotnet_random::DotnetRandom, text_order::TextKey};

const EXTENSIONS: [&str; 6] = ["wav", "mp3", "flac", "ogg", "m4a", "opus"];
const RATE: u32 = 48_000;

/// Un son : (instant, duree totale) en secondes vers les deux canaux.
type Voice = Box<dyn FnMut(f64, f64) -> (f64, f64)>;

/// Fichiers de `RADIO_DEMO_MEDIA`, sinon les sons synthetises dans `data_dir`/demo-media. Lit et ecrit le disque : jamais sur le fil de l'interface.
pub fn files(data_dir: &Path) -> Vec<String> {
    let folder = std::env::var("RADIO_DEMO_MEDIA").ok().filter(|dir| !dir.trim().is_empty());
    let given = folder.map(|dir| audio_files(Path::new(&dir))).unwrap_or_default();
    if given.is_empty() {
        synthesize(&data_dir.join("demo-media")).unwrap_or_default()
    } else {
        given
    }
}

fn audio_files(dir: &Path) -> Vec<String> {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten().map(|entry| entry.path());
    let mut files: Vec<_> = entries.filter(|path| is_audio(path) && path.is_file()).map(text_of).collect();
    files.sort_by_cached_key(|file| TextKey::new(file));
    files
}

fn is_audio(path: &Path) -> bool {
    let extension = path.extension().and_then(|e| e.to_str()).map(str::to_lowercase);
    extension.is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
}

fn text_of(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// Sons de demonstration (48 kHz stereo 16 bits), ecrits s'ils manquent ; rend leurs chemins.
pub fn synthesize(dir: &Path) -> io::Result<Vec<String>> {
    fs::create_dir_all(dir)?;
    let sounds: [(&str, f64, Voice); 6] = [
        ("01 Identifiant station.wav", 3.2, arpeggio(&[523.25, 659.25, 783.99, 1046.5], 0.18)),
        ("02 Virgule sonore.wav", 2.4, sweep(220.0, 1760.0)),
        ("03 Impact.wav", 1.6, impact()),
        ("04 Tapis info.wav", 9.0, pad(&[220.0, 277.18, 329.63, 440.0])),
        ("05 Jingle court.wav", 2.0, arpeggio(&[392.0, 493.88, 587.33, 783.99, 987.77], 0.12)),
        ("06 Top horaire.wav", 4.0, Box::new(pips)),
    ];
    let mut paths = Vec::with_capacity(sounds.len());
    for (name, seconds, voice) in sounds {
        let path = dir.join(name);
        if !path.is_file() {
            write_wav(&path, seconds, voice)?;
        }
        paths.push(text_of(path));
    }
    Ok(paths)
}

fn write_wav(path: &Path, seconds: f64, mut voice: Voice) -> io::Result<()> {
    let frames = (seconds * f64::from(RATE)) as u32;
    let data_bytes = frames * 4;
    let mut wav = Vec::with_capacity(44 + data_bytes as usize);
    wav.extend(b"RIFF");
    wav.extend((36 + data_bytes).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend([1u16, 2].into_iter().flat_map(u16::to_le_bytes));
    wav.extend([RATE, RATE * 4].into_iter().flat_map(u32::to_le_bytes));
    wav.extend([4u16, 16].into_iter().flat_map(u16::to_le_bytes));
    wav.extend(b"data");
    wav.extend(data_bytes.to_le_bytes());
    for i in 0..frames {
        let t = f64::from(i) / f64::from(RATE);
        let fade = (t / 0.01).min((seconds - t) / 0.08).min(1.0);
        let (left, right) = voice(t, seconds);
        for sample in [left, right] {
            wav.extend(((sample * fade * 0.7 * f64::from(i16::MAX)) as i16).to_le_bytes());
        }
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    fs::write(&tmp, wav)?;
    fs::rename(&tmp, path)
}

fn envelope(t: f64, attack: f64, decay: f64) -> f64 {
    if t < 0.0 { 0.0 } else { (t / attack).min(1.0) * (-t / decay).exp() }
}

fn arpeggio(notes: &'static [f64], step: f64) -> Voice {
    Box::new(move |t, _| {
        let (mut left, mut right) = (0.0, 0.0);
        for (n, note) in notes.iter().enumerate() {
            let local = t - n as f64 * step;
            if local < 0.0 {
                continue;
            }
            let level = envelope(local, 0.005, 0.9);
            let s = (2.0 * PI * note * local).sin() + 0.35 * (4.0 * PI * note * local).sin();
            let pan = n as f64 / (notes.len() - 1).max(1) as f64;
            left += s * level * (1.0 - 0.5 * pan);
            right += s * level * (0.5 + 0.5 * pan);
        }
        (left * 0.3, right * 0.3)
    })
}

fn sweep(from: f64, to: f64) -> Voice {
    Box::new(move |t, len| {
        let k = (to / from).ln() / len;
        let phase = 2.0 * PI * from * ((k * t).exp() - 1.0) / k;
        let level = (PI * (t / len).min(1.0)).sin();
        let s = phase.sin() * level * 0.6;
        (s * (1.0 - t / len * 0.6), s * (0.4 + t / len * 0.6))
    })
}

fn impact() -> Voice {
    let mut random = DotnetRandom::new(3);
    let mut low = 0.0;
    Box::new(move |t, _| {
        low += (random.next_double() * 2.0 - 1.0 - low) * 0.08;
        let boom = (2.0 * PI * (55.0 + 80.0 * (-t * 18.0).exp()) * t).sin() * envelope(t, 0.002, 0.45);
        let s = boom * 0.9 + low * envelope(t, 0.001, 0.12) * 1.5;
        (s, s)
    })
}

fn pad(chord: &'static [f64]) -> Voice {
    Box::new(move |t, _| {
        let (mut left, mut right) = (0.0, 0.0);
        for (n, note) in chord.iter().enumerate() {
            let tremolo = 1.0 + 0.15 * (2.0 * PI * (0.3 + n as f64 * 0.07) * t).sin();
            left += (2.0 * PI * note * t * 1.001).sin() * tremolo;
            right += (2.0 * PI * note * t * 0.999).sin() * tremolo;
        }
        let level = (t / 1.2).min(1.0);
        (left * 0.12 * level, right * 0.12 * level)
    })
}

fn pips(t: f64, _: f64) -> (f64, f64) {
    let sounding = (0..6).any(|pip| {
        let start = f64::from(pip) * 0.6;
        let length = if pip == 5 { 0.5 } else { 0.1 };
        t >= start && t < start + length
    });
    let s = if sounding { (2.0 * PI * 1000.0 * t).sin() * 0.5 } else { 0.0 };
    (s, s)
}
