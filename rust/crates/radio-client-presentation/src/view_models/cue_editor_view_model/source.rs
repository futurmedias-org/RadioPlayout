use std::{fmt, rc::Rc, sync::Arc};

use radio_client_core::{Result, cue_store::CueStore};
use radio_contracts::{ManualCuesDto, MediaCueDto};

use crate::{abstractions::background, editors::PlaylistLineCues};

/// D'ou viennent les marqueurs d'un editeur, et ou ils s'enregistrent : la mediatheque, ou une ligne de la playlist.
#[derive(Clone)]
pub enum CueSource {
    Store(Arc<dyn CueStore>),
    Line(Rc<PlaylistLineCues>),
}

impl CueSource {
    pub(super) async fn get(&self, id: i64) -> Result<Option<MediaCueDto>> {
        match self {
            Self::Store(store) => {
                let store = store.clone();
                background(async move { store.get(id).await }).await
            }
            Self::Line(line) => line.get().await,
        }
    }

    pub(super) async fn save(&self, id: i64, manual: ManualCuesDto) -> Result<MediaCueDto> {
        match self {
            Self::Store(store) => {
                let store = store.clone();
                background(async move { store.save(id, &manual).await }).await
            }
            Self::Line(line) => line.save(manual).await,
        }
    }

    pub(super) fn none_unavailable_reason(&self) -> Option<&'static str> {
        match self {
            Self::Store(store) => store.none_unavailable_reason(),
            Self::Line(line) => line.none_unavailable_reason(),
        }
    }

    /// Meme magasin, ou meme ligne de playlist.
    pub fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Store(own), Self::Store(other)) => Arc::ptr_eq(own, other),
            (Self::Line(own), Self::Line(other)) => Rc::ptr_eq(&own.line, &other.line),
            _ => false,
        }
    }
}

impl fmt::Debug for CueSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Store(_) => f.write_str("CueSource::Store"),
            Self::Line(line) => write!(f, "CueSource::Line({})", line.line.id),
        }
    }
}
