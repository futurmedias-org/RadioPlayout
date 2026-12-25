//! Faux stereo_tool_cmd (tests du traitement integre, ADR-0041). Meme ligne de commande que Stereo Tool 11.05 :
//! `faux - - -b 32f -r 48000 [-s preset.sts] [-k "<cle>"] [-w port] [-l trames] -q`
//!
//! PCM float 32 bits entrelace stereo sur stdin, traite ([`FakeProcessing`]) puis recopie sur stdout avec un retard fixe en trames (des zeros
//! d'abord) : autant de trames en sortie qu'en entree, sauf remplissage. Pilotage par variables d'environnement (jamais par la ligne de
//! commande, qui doit rester celle du vrai programme) :
//!
//! - `FAKE_ST_DELAY_FRAMES` retard en trames (0) ; `FAKE_ST_GAIN` gain applique (1) ; `FAKE_ST_DRIVE` attaque avant compresseur (1) ;
//!   `FAKE_ST_CLIP` ecretage dur a ce niveau (0 = aucun) ; `FAKE_ST_COMP_THRESHOLD` seuil du compresseur (0 = aucun) ; `FAKE_ST_COMP_RATIO`
//!   taux (4) ;
//! - `FAKE_ST_MUTE_FRAMES` sortie muette pour les N premieres trames (balayage de calibration detruit) ;
//! - `FAKE_ST_PAD_LATE_MS` entree absente depuis ce delai : un bloc de silence est ajoute a la sortie (comportement soupconne de -l) ;
//! - `FAKE_ST_CONTROL` fichier relu toutes les 10 ms : « run » (defaut), « stall » (plus rien lu ni ecrit), « crash » (code 3) ;
//! - `FAKE_ST_ARGS_LOG` fichier ou ajouter la ligne de commande recue (une ligne, arguments separes par U+001F) ;
//! - `FAKE_ST_STARTUP_MS` attente avant le premier octet lu (demarrage lent).
//!
//! Un preset dont le contenu contient « FAIL » fait sortir le faux tout de suite (code 2, « Cannot load sts » sur stderr).

use std::fs;
use std::io::{self, Read, Write};
use std::sync::mpsc::{RecvTimeoutError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use super::fake_processing::variable;
use super::{FakeProcessing, FakeProcessingSettings};

const CHANNELS: usize = 2;
const FRAME_BYTES: usize = CHANNELS * size_of::<f32>();

/// Programme entier, arguments sans le nom du programme ; rend son code de sortie.
pub fn run(args: &[String]) -> i32 {
    let value = |flag: &str| args.iter().position(|a| a == flag).and_then(|i| args.get(i + 1));
    let sts = value("-s");
    let rate = value("-r").and_then(|r| r.parse().ok()).unwrap_or(44100);
    let block = value("-l")
        .and_then(|l| l.parse::<i32>().ok())
        .map_or(1024, |l| l.clamp(32, 32768) as usize);
    let settings = FakeProcessingSettings::from_environment(rate, block);
    if let Some(log) = std::env::var_os("FAKE_ST_ARGS_LOG").filter(|f| !f.is_empty()) {
        fs::File::options()
            .append(true)
            .create(true)
            .open(log)
            .and_then(|mut f| f.write_all((args.join("\u{1f}") + "\n").as_bytes()))
            .expect("journal des arguments");
    }
    eprintln!(
        "Fake Stereo Tool 11.05 (tests) : {rate} Hz, bloc {block}, retard {} trames, gain {}, licence {}",
        settings.delay_frames,
        settings.gain,
        if value("-k").is_some() { "fournie" } else { "absente" }
    );
    if value("-b").is_none_or(|b| b != "32f") || args.len() < 2 || args[0] != "-" || args[1] != "-" {
        eprintln!("usage : faux - - -b 32f -r <hz> ...");
        return 64;
    }
    if let Some(sts) = sts
        && fs::read(sts).map_or(true, |content| content.windows(4).any(|w| w == b"FAIL"))
    {
        eprintln!("Cannot load sts file {sts}");
        return 2;
    }
    thread::sleep(Duration::from_millis(variable("FAKE_ST_STARTUP_MS", 0)));
    // Erreur : tube ferme par le serveur, fin normale d'un arret.
    process(settings, block).unwrap_or(1)
}

fn process(settings: FakeProcessingSettings, block: usize) -> io::Result<i32> {
    let control = std::env::var_os("FAKE_ST_CONTROL");
    let (pad_late, pad_frames) = (Duration::from_millis(settings.pad_late_ms), settings.pad_frames);
    let mut processing = FakeProcessing::new(settings, CHANNELS);
    // Lecture de stdin sur son propre thread : la boucle principale peut ainsi constater qu'une entree tarde (remplissage) ou se figer (stall).
    let (sender, incoming) = sync_channel::<Vec<f32>>(64);
    thread::spawn(move || {
        let mut stdin = io::stdin().lock();
        let mut buf = vec![0u8; block * FRAME_BYTES];
        let mut carry = 0;
        while let Ok(n @ 1..) = stdin.read(&mut buf[carry..]) {
            let total = carry + n;
            let usable = total - total % FRAME_BYTES;
            let samples: Vec<f32> = buf[..usable].as_chunks().0.iter().map(|b| f32::from_le_bytes(*b)).collect();
            if !samples.is_empty() && sender.send(samples).is_err() {
                return;
            }
            carry = total - usable;
            buf.copy_within(usable..total, 0);
        }
    });

    let mut stdout = io::stdout().lock();
    let mut write = |samples: &[f32]| {
        let bytes: Vec<u8> = samples.iter().flat_map(|v| v.to_le_bytes()).collect();
        stdout.write_all(&bytes).and_then(|()| stdout.flush())
    };
    let mut out = vec![0f32; block.max(pad_frames) * CHANNELS];
    let mut state = "run".to_owned();
    let mut last_poll: Option<Instant> = None;
    let mut started = false;
    loop {
        if let Some(control) = &control
            && last_poll.is_none_or(|at| at.elapsed() >= Duration::from_millis(10))
        {
            last_poll = Some(Instant::now());
            // Fichier en cours d'ecriture : vide, l'ordre precedent tient.
            if let Ok(text) = fs::read_to_string(control)
                && !text.trim().is_empty()
            {
                state = text.trim().to_owned();
            }
        }
        match state.as_str() {
            "crash" => {
                eprintln!("Segmentation fault (simulation)");
                return Ok(3);
            }
            "stall" => {
                thread::sleep(Duration::from_millis(10));
                continue;
            }
            _ => {}
        }
        let pads = !pad_late.is_zero() && started;
        match incoming.recv_timeout(if pads { pad_late } else { Duration::from_millis(10) }) {
            Ok(samples) => {
                started = true;
                if out.len() < samples.len() {
                    out.resize(samples.len(), 0.0);
                }
                processing.process(&samples, &mut out);
                write(&out[..samples.len()])?;
            }
            // Entree en retard : du silence est rendu a la place (des trames de plus en sortie qu'en entree).
            Err(RecvTimeoutError::Timeout) if pads => {
                processing.pad(&mut out, pad_frames);
                write(&out[..pad_frames * CHANNELS])?;
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(0),
        }
    }
}
