//! Ce que les editeurs envoient a leur ViewModel.

use crate::{bindable, bindable_enum};

bindable_enum! {
    /// Marqueurs d'un element, dans l'editeur de cue.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum CueMarker {
        CueIn,
        IntroEnd,
        Intro2,
        Intro3,
        HookIn,
        HookOut,
        LoopIn,
        LoopOut,
        OutroStart,
        Segue,
        Anchor,
        CueOut,
    }
}

/// Marqueur tire a un instant ; `continuing` tant que le glisser dure. Le ViewModel le recoit en `Rc<MarkerMove>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkerMove {
    pub marker: CueMarker,
    pub ms: i32,
    pub continuing: bool,
}

bindable!(record MarkerMove { marker, ms, continuing });

/// Zoom d'un facteur autour d'un instant.
#[derive(Debug, Clone, PartialEq)]
pub struct ZoomRequest {
    pub factor: f64,
    pub anchor_ms: i32,
}

bindable!(record ZoomRequest { factor, anchor_ms });

bindable_enum! {
    /// Poignees de l'editeur de mix.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum MixHandle {
        Segue,
        PrevCueOut,
        PrevFadeEnd,
        NextCueIn,
        NextFadeEnd,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MixHandleMove {
    pub handle: MixHandle,
    pub timeline_ms: i32,
}

bindable!(record MixHandleMove { handle, timeline_ms });

bindable_enum! {
    /// Blocs du voice track : la voix, et le depart de l'element suivant.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum VoiceTrackHandle {
        Voice,
        Next,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceTrackHandleMove {
    pub handle: VoiceTrackHandle,
    pub axis_ms: i32,
}

bindable!(record VoiceTrackHandleMove { handle, axis_ms });
