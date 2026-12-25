use radio_audio::TimeSpan;
use radio_ui::bindable_enum;

use crate::{services::wording, view_models::time_text};

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
    pub enum PlayoutMode {
        #[default]
        Auto,
        Assist,
        Live,
    }
}

impl From<radio_automation::PlayoutMode> for PlayoutMode {
    fn from(mode: radio_automation::PlayoutMode) -> Self {
        match mode {
            radio_automation::PlayoutMode::Assist => Self::Assist,
            radio_automation::PlayoutMode::Live => Self::Live,
            _ => Self::Auto,
        }
    }
}

impl From<PlayoutMode> for radio_automation::PlayoutMode {
    fn from(mode: PlayoutMode) -> Self {
        match mode {
            PlayoutMode::Auto => Self::Auto,
            PlayoutMode::Assist => Self::Assist,
            PlayoutMode::Live => Self::Live,
        }
    }
}

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub enum ItemType {
        Music,
        Jingle,
        Ad,
        News,
        Voicetrack,
        Bed,
        Hook,
        Stream,
        Command,
    }
}

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ItemTiming {
        #[default]
        Normal,
        Hard,
        Soft,
    }
}

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum ItemStatus {
        #[default]
        Queued,
        Playing,
        Played,
        Missing,
    }
}

bindable_enum! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum DeckState {
        #[default]
        Empty,
        Loading,
        Ready,
        Playing,
        Fading,
        Error,
    }
}

bindable_enum! {
    /// Etat visuel d'une carte de deck : l'etat moteur croise avec la pause.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum DeckVisualState {
        Empty,
        Loading,
        Ready,
        OnAir,
        Paused,
        Fading,
        Error,
    }
}

/// Libelles courts des ViewModels : le vocabulaire de [`wording`] et les formats de [`time_text`].
pub mod labels {
    use super::{ItemTiming, ItemType, PlayoutMode, TimeSpan, time_text, wording};

    pub fn mode(mode: PlayoutMode) -> &'static str {
        wording::mode_name(mode)
    }

    /// Code de la pastille de type.
    pub fn item_type(item: ItemType) -> &'static str {
        wording::type_code(item)
    }

    pub fn timing(timing: ItemTiming) -> &'static str {
        match timing {
            ItemTiming::Hard => "H",
            ItemTiming::Soft => "S",
            ItemTiming::Normal => "",
        }
    }

    /// Duree « 3:31 », sans signe.
    pub fn short_clock(time: TimeSpan) -> String {
        time_text::duration(if time.is_negative() { -time } else { time })
    }

    /// Reste sans signe : « 3:26 », dixiemes sous 10 s.
    pub fn countdown(time: TimeSpan) -> String {
        time_text::remaining_unsigned(time)
    }
}
