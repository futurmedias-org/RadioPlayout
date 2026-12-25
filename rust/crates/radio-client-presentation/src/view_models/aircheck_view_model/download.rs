use std::{
    cell::RefCell,
    fmt,
    path::{Path, PathBuf},
    rc::Rc,
};

use chrono::NaiveDate;
use futures_util::future::AbortHandle;
use radio_ui::{bindable, bindable_enum, model::Observable};

use super::AircheckHourViewModel;
use crate::view_models::MediaImportQueue;

bindable_enum! {
    /// Etat d'une ligne de la bande TÉLÉCHARGEMENTS, toujours ecrit en toutes lettres a cote de la barre.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum AircheckDownloadState {
        #[default]
        Pending,
        Downloading,
        Done,
        /// Le fichier existait deja sur le poste avec la meme taille.
        AlreadyThere,
        Cancelled,
        Error,
    }
}

/// Une ligne de la bande TÉLÉCHARGEMENTS : une heure, son fichier cible, sa progression et son etat ecrit.
pub struct AircheckDownloadItem {
    pub(super) source: Rc<AircheckHourViewModel>,
    pub date: NaiveDate,
    pub hour: i32,
    pub file_name: String,
    pub size_bytes: i64,
    pub size_text: String,
    pub target_path: String,
    /// « 24/09 10h ».
    pub label: String,
    pub state: Observable<AircheckDownloadState>,
    /// Part recue (0..1).
    pub progress: Observable<f64>,
    /// Message d'erreur ou precision (« déjà sur le poste »).
    pub message: Observable<String>,
    pub(super) transfer: RefCell<Option<AbortHandle>>,
}

bindable!(AircheckDownloadItem {
    hour,
    file_name,
    size_bytes,
    size_text,
    target_path,
    label,
    state,
    progress,
    message,
    fn is_finished,
    fn is_active,
    fn is_success,
    fn can_cancel,
    fn state_text,
});

impl fmt::Debug for AircheckDownloadItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "AircheckDownloadItem({} {})", self.file_name, self.state_text())
    }
}

impl AircheckDownloadItem {
    pub(super) fn new(source: Rc<AircheckHourViewModel>, target_path: String) -> Rc<Self> {
        let size_bytes = source.size_bytes.get();
        Rc::new(Self {
            date: source.date,
            hour: source.hour,
            file_name: source.file_name(),
            size_bytes,
            size_text: MediaImportQueue::size_label(size_bytes),
            target_path,
            label: format!("{} {:02}h", source.date.format("%d/%m"), source.hour),
            source,
            state: Observable::default(),
            progress: Observable::default(),
            message: Observable::default(),
            transfer: RefCell::default(),
        })
    }

    pub fn is_pending(&self) -> bool {
        self.state.get() == AircheckDownloadState::Pending
    }

    pub fn is_active(&self) -> bool {
        self.state.get() == AircheckDownloadState::Downloading
    }

    pub fn is_finished(&self) -> bool {
        !self.is_pending() && !self.is_active()
    }

    pub fn is_success(&self) -> bool {
        matches!(self.state.get(), AircheckDownloadState::Done | AircheckDownloadState::AlreadyThere)
    }

    pub fn can_cancel(&self) -> bool {
        !self.is_finished()
    }

    pub fn state_text(&self) -> String {
        match self.state.get() {
            AircheckDownloadState::Pending => "EN ATTENTE",
            AircheckDownloadState::Downloading => {
                return format!("{} %", (self.progress.get().clamp(0.0, 1.0) * 100.0).round_ties_even());
            }
            AircheckDownloadState::Done => "TERMINÉ",
            AircheckDownloadState::AlreadyThere => "DÉJÀ LÀ",
            AircheckDownloadState::Cancelled => "ANNULÉ",
            AircheckDownloadState::Error => "ERREUR",
        }
        .to_owned()
    }

    /// Progression rapportee par le magasin, une fois revenue sur le fil de l'interface.
    pub(super) fn report(&self, value: f64) {
        if self.is_active() {
            self.progress.set(value.clamp(0.0, 1.0));
        }
    }

    pub(super) fn target(&self) -> PathBuf {
        PathBuf::from(&self.target_path)
    }

    pub(super) fn folder(&self) -> String {
        Path::new(&self.target_path)
            .parent()
            .map(|folder| folder.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    pub(super) fn interrupt(&self) {
        if let Some(transfer) = &*self.transfer.borrow() {
            transfer.abort();
        }
    }
}
