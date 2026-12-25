//! Disposition du cartwall d'une station. Porte de `ICartwallStore.cs`.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use radio_automation::cartwall::CartwallLayout;

use crate::error::Result;
use crate::files;
use crate::runtime::blocking;

/// Disposition du cartwall d'une station : lue et écrite par l'API, ou en fichier local (maquette, secours hors ligne).
#[async_trait]
pub trait CartwallStore: Send + Sync {
    async fn load(&self, station_id: i32) -> Result<CartwallLayout>;
    async fn save(&self, station_id: i32, layout: &CartwallLayout) -> Result<()>;
}

type DefaultLayout = Arc<dyn Fn(i32) -> CartwallLayout + Send + Sync>;

/// Fichier JSON local par station. Sert de cache hors ligne : la vérité reste la base du serveur.
#[derive(Clone)]
pub struct JsonFileCartwallStore {
    directory: PathBuf,
    default_layout: DefaultLayout,
}

impl JsonFileCartwallStore {
    pub fn new(directory: impl Into<PathBuf>) -> io::Result<Self> {
        Self::with_default(directory, |_| CartwallLayout::standard())
    }

    /// `default_layout` : la disposition d'une station qui n'en a pas encore.
    pub fn with_default(
        directory: impl Into<PathBuf>,
        default_layout: impl Fn(i32) -> CartwallLayout + Send + Sync + 'static,
    ) -> io::Result<Self> {
        let directory = directory.into();
        std::fs::create_dir_all(&directory)?;
        Ok(JsonFileCartwallStore {
            directory,
            default_layout: Arc::new(default_layout),
        })
    }

    fn path_for(&self, station_id: i32) -> PathBuf {
        self.directory.join(format!("cartwall-{station_id}.json"))
    }
}

#[async_trait]
impl CartwallStore for JsonFileCartwallStore {
    /// Fichier absent ou corrompu : disposition par défaut, écrite aussitôt.
    async fn load(&self, station_id: i32) -> Result<CartwallLayout> {
        let path = self.path_for(station_id);
        let read = blocking(move || {
            files::read_all_text(&path)
                .ok()
                .and_then(|json| CartwallLayout::from_json(&json).ok())
        })
        .await;
        if let Some(layout) = read {
            return Ok(layout);
        }
        let layout = (self.default_layout)(station_id);
        self.save(station_id, &layout).await?;
        Ok(layout)
    }

    async fn save(&self, station_id: i32, layout: &CartwallLayout) -> Result<()> {
        let (path, json) = (self.path_for(station_id), layout.to_json());
        blocking(move || files::write_atomic(&path, files::native_newlines(json).as_bytes())).await?;
        Ok(())
    }
}
