//! Reechantillonneur de WDL, reduit au mode que NAudio regle ici : interpolation lineaire et filtres recursifs.
//!
//! Version MODIFIEE : portee de C++ en C# par Mark Heath pour NAudio, puis en Rust pour ce projet, sans les modes sinc et point.
//!
//! ```text
//! Copyright (C) 2005 and later Cockos Incorporated
//!
//! Portions copyright other contributors, see each source file for more information
//!
//! This software is provided 'as-is', without any express or implied warranty. In no event will the authors be held liable for any damages
//! arising from the use of this software.
//!
//! Permission is granted to anyone to use this software for any purpose, including commercial applications, and to alter it and redistribute
//! it freely, subject to the following restrictions:
//!
//! 1. The origin of this software must not be misrepresented; you must not claim that you wrote the original software. If you use this
//!    software in a product, an acknowledgment in the product documentation would be appreciated but is not required.
//! 2. Altered source versions must be plainly marked as such, and must not be misrepresented as being the original software.
//! 3. This notice may not be removed or altered from any source distribution.
//! ```

/// Filtres en cascade par canal.
const FILTERS: usize = 2;
const FILTER_POS: f32 = 0.693;
const FILTER_Q: f32 = 0.707;

/// Qui mene : `Input`, on fournit ce qu'on a et il rend ce qu'il peut ; `Output`, on demande des frames et il dit combien il en lit.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedMode {
    Input,
    Output,
}

pub(crate) struct WdlResampler {
    feed: FeedMode,
    channels: usize,
    ratio: f64,
    /// Position de lecture, en fraction de frame.
    fraction: f64,
    /// Entree recue et pas encore consommee, puis la place de la suivante.
    input: Vec<f32>,
    /// Frames d'entree gardees dans `input`.
    held: usize,
    last_requested: usize,
    filter: IirFilter,
}

impl WdlResampler {
    pub fn new(feed: FeedMode, rate_in: u32, rate_out: u32, channels: usize) -> Self {
        WdlResampler {
            feed,
            channels,
            ratio: f64::from(rate_in.max(1)) / f64::from(rate_out.max(1)),
            fraction: 0.0,
            input: Vec::new(),
            held: 0,
            last_requested: 0,
            filter: IirFilter::new(channels),
        }
    }

    /// Reserve la memoire pour des blocs d'au plus `frames` frames d'entree : le thread de capture n'alloue plus. En entree menee, il reste
    /// au plus quelques frames d'un bloc a l'autre.
    pub fn reserve(&mut self, frames: usize) {
        self.input.reserve((2 * frames + 64) * self.channels);
    }

    /// Oublie tout ce qui a ete recu, apres un deplacement dans la source.
    pub fn reset(&mut self) {
        self.fraction = 0.0;
        self.held = 0;
        self.last_requested = 0;
        self.filter.history.fill([0.0; 4]);
    }

    /// `frames` : l'entree disponible (`Input`) ou la sortie voulue (`Output`). Rend la place des frames d'entree a remplir : toute la tranche.
    pub fn prepare(&mut self, frames: usize) -> &mut [f32] {
        let wanted = match self.feed {
            FeedMode::Input => frames,
            FeedMode::Output => ((self.ratio * frames as f64) as usize + 4).saturating_sub(self.held),
        };
        self.input.resize((self.held + wanted) * self.channels, 0.0);
        self.last_requested = wanted;
        &mut self.input[self.held * self.channels..]
    }

    /// Convertit apres `prepare` ; `provided` : frames d'entree reellement deposees. Moins que demande : c'est la fin, tout ce qui reste sort.
    ///
    /// Ecrit a partir de `offset` dans `output` et rend le nombre de frames. (Le filtre de sortie de NAudio partait toujours du debut.)
    pub fn process(&mut self, output: &mut [f32], offset: usize, provided: usize, max_out: usize) -> usize {
        let channels = self.channels;
        if self.ratio > 1.0 && provided > 0 {
            self.filter.set((1.0 / self.ratio) * f64::from(FILTER_POS));
            let start = self.held * channels;
            self.filter.apply(&mut self.input[start..], provided);
        }

        self.held += provided.min(self.last_requested);
        let mut available = self.held;
        if provided < self.last_requested {
            // Du silence derriere la fin, pour pouvoir livrer les dernieres frames.
            let padding = (self.last_requested - provided) * 2;
            self.input.resize((self.held + padding) * channels, 0.0);
            self.input[self.held * channels..].fill(0.0);
            available += padding;
        }

        let mut position = self.fraction;
        let mut produced = 0;
        for frame in output[offset..].chunks_exact_mut(channels).take(max_out) {
            let whole = position as usize;
            if whole + 1 >= available {
                break; // plus assez d'entree
            }
            let after = position - whole as f64;
            let before = 1.0 - after;
            let pair = &self.input[whole * channels..(whole + 2) * channels];
            for (c, out) in frame.iter_mut().enumerate() {
                *out = (f64::from(pair[c]) * before + f64::from(pair[c + channels]) * after) as f32;
            }
            position += self.ratio;
            produced += 1;
        }

        if self.ratio < 1.0 && produced > 0 {
            self.filter.set(self.ratio * f64::from(FILTER_POS));
            self.filter.apply(&mut output[offset..], produced);
        }

        if produced > 0 && available > self.held {
            // Frames tirees du silence ajoute : elles ne comptent pas.
            let excess = (position - self.held as f64) / self.ratio;
            if excess > 0.0 {
                produced = produced.saturating_sub((excess + 0.5) as usize);
            }
        }

        let consumed = position as usize;
        self.fraction = position - consumed as f64;
        let kept = self.held.saturating_sub(consumed);
        if kept > 0 {
            self.input.copy_within(consumed * channels..(consumed + kept) * channels, 0);
        }
        self.held = kept;
        produced
    }
}

/// Passe-bas du second ordre, `FILTERS` fois en cascade sur chaque canal.
struct IirFilter {
    position: f64,
    a1: f64,
    a2: f64,
    b0: f64,
    b1: f64,
    b2: f64,
    history: Vec<[f64; 4]>,
    channels: usize,
}

impl IirFilter {
    fn new(channels: usize) -> Self {
        IirFilter {
            position: -1.0,
            a1: 0.0,
            a2: 0.0,
            b0: 0.0,
            b1: 0.0,
            b2: 0.0,
            history: vec![[0.0; 4]; channels * FILTERS],
            channels,
        }
    }

    fn set(&mut self, position: f64) {
        if (position - self.position).abs() < 0.000001 {
            return;
        }
        self.position = position;
        let angle = position * std::f64::consts::PI;
        let (cos, sin) = (angle.cos(), angle.sin());
        let alpha = sin / (2.0 * f64::from(FILTER_Q));
        let scale = 1.0 / (1.0 + alpha);
        self.b1 = (1.0 - cos) * scale;
        self.b0 = self.b1 * 0.5;
        self.b2 = self.b0;
        self.a1 = -2.0 * cos * scale;
        self.a2 = (1.0 - alpha) * scale;
    }

    fn apply(&mut self, samples: &mut [f32], frames: usize) {
        for channel in 0..self.channels {
            for h in &mut self.history[channel * FILTERS..][..FILTERS] {
                for sample in samples[channel..].iter_mut().step_by(self.channels).take(frames) {
                    let x = f64::from(*sample);
                    let y = x * self.b0 + h[0] * self.b1 + h[1] * self.b2 - h[2] * self.a1 - h[3] * self.a2;
                    *h = [x, h[0], y, h[2]];
                    *sample = y as f32;
                }
            }
        }
    }
}
