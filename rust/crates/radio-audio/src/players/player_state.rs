use crate::fades::FadeCurve;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(i32)]
pub enum PlayerState {
    #[default]
    Empty = 0,
    Loading = 1,
    Ready = 2,
    Playing = 3,
    /// Fin naturelle ou stop.
    Ended = 4,
    /// Fichier illisible : l'element est a sauter.
    Error = 5,
}

impl PlayerState {
    pub(crate) fn from_i32(value: i32) -> PlayerState {
        match value {
            1 => PlayerState::Loading,
            2 => PlayerState::Ready,
            3 => PlayerState::Playing,
            4 => PlayerState::Ended,
            5 => PlayerState::Error,
            _ => PlayerState::Empty,
        }
    }
}

/// Commande controle -> thread audio. Valeur sans pointeur, transportee par ring buffer.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) enum PlayerCommand {
    #[default]
    Resume,
    Play {
        issued_ticks: i64,
        fade_in_frames: i32,
        curve: FadeCurve,
    },
    Stop,
    FadeOut {
        frames: i32,
        curve: FadeCurve,
    },
    SetGain(f32),
    Pause,
    /// Rampe de l'enveloppe de baisse (voix posee) jusqu'au gain lineaire vise.
    RampGain {
        target: f32,
        frames: i32,
    },
}
