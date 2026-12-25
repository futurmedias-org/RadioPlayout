use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
    time::Duration,
};

use futures_util::future::{AbortHandle, abortable};
use radio_automation::air_time;
use radio_client_core::Result;
use radio_contracts::MediaItemDto;
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, delay},
};

use super::{MediaItemRow, time_text};
use crate::{
    abstractions::{Answer, LocalEvent, start},
    shortcuts::shortcut_catalog,
};

/// Cherche un texte dans la mediatheque ; lacher la reponse annule l'appel.
pub type MediaItemSearcher = Rc<dyn Fn(String) -> Answer<Result<Vec<MediaItemDto>>>>;

/// Recherche d'un element de la mediatheque, ouverte en ligne (creneau fixe, cas d'une condition) : texte, etat, resultats (40 au plus), choix.
/// Sans mediatheque, la recherche le dit.
pub struct MediaItemPicker {
    this: Weak<Self>,
    searcher: RefCell<Option<MediaItemSearcher>>,
    running: Cell<Option<AbortHandle>>,
    pub delay: Cell<Duration>,
    pub picked: LocalEvent<Rc<MediaItemRow>>,
    pub is_open: Observable<bool>,
    pub text: Observable<String>,
    pub status: Observable<String>,
    pub results: ObservableList<Rc<MediaItemRow>>,
    pub open_command: Command,
    pub close_command: Command,
    pub pick_command: Command,
}

bindable!(MediaItemPicker {
    is_open,
    text,
    status,
    results,
    open_command,
    close_command,
    pick_command
});

impl fmt::Debug for MediaItemPicker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaItemPicker({})", self.status.get())
    }
}

impl MediaItemPicker {
    pub const DEFAULT_DELAY: Duration = Duration::from_millis(250);
    const SHOWN: usize = 40;

    pub fn new() -> Rc<Self> {
        let picker = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            searcher: RefCell::default(),
            running: Cell::default(),
            delay: Cell::new(Self::DEFAULT_DELAY),
            picked: LocalEvent::new(),
            is_open: Observable::default(),
            text: Observable::default(),
            status: Observable::default(),
            results: ObservableList::new(),
            open_command: Command::new(this, Self::open),
            close_command: Command::new(this, Self::close),
            pick_command: Command::with(this, |picker: &Self, item: Option<Rc<MediaItemRow>>| {
                if let Some(item) = item {
                    picker.pick(&item);
                }
            }),
        });
        picker.text.changed(&picker.this, |picker, _| {
            if picker.is_open.get() {
                picker.search();
            }
        });
        picker
    }

    pub fn set_searcher(&self, searcher: Option<MediaItemSearcher>) {
        let old = self.searcher.replace(searcher);
        drop(old);
    }

    pub fn searcher(&self) -> Option<MediaItemSearcher> {
        self.searcher.borrow().clone()
    }

    pub fn open(&self) {
        self.is_open.set(true);
        if self.searcher.borrow().is_none() {
            self.status
                .set("Médiathèque indisponible : l'élément ne peut pas être choisi depuis ce poste");
            return;
        }
        self.search();
    }

    pub fn close(&self) {
        self.is_open.set(false);
        self.cancel();
    }

    pub fn pick(&self, item: &Rc<MediaItemRow>) {
        self.is_open.set(false);
        self.picked.raise(item);
    }

    fn cancel(&self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }

    /// Lance une recherche ; la precedente est abandonnee. Elle ne retient pas le selecteur.
    fn search(&self) {
        self.cancel();
        let Some(searcher) = self.searcher() else { return };
        let (this, pause) = (self.this.clone(), self.delay.get());
        let text = self.text.with(|text| text.trim().to_owned());
        let (search, handle) = abortable(async move {
            if !pause.is_zero() {
                delay(pause).await;
            }
            if let Some(picker) = this.upgrade() {
                picker.status.set("recherche…");
            }
            let found = searcher(text).await;
            if let Some(picker) = this.upgrade() {
                picker.show(found);
            }
        });
        self.running.set(Some(handle));
        start(async move {
            let _ = search.await;
        });
    }

    fn show(&self, found: Result<Vec<MediaItemDto>>) {
        let items = match found {
            Ok(items) => items,
            Err(error) => {
                self.status.set(format!("Recherche impossible : {error}"));
                return;
            }
        };
        let count = items.len();
        self.results.replace_all(items.into_iter().take(Self::SHOWN).map(MediaItemRow::new));
        self.status.set(match count {
            0 => "aucun élément".to_owned(),
            _ if count > Self::SHOWN => format!("{} premiers sur {count} · précisez la recherche", Self::SHOWN),
            _ => {
                let plural = if count > 1 { "s" } else { "" };
                format!(
                    "{count} élément{plural} · {} ou clic = prendre",
                    shortcut_catalog::display("Return")
                )
            }
        });
    }
}

impl Drop for MediaItemPicker {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// « Artiste – Titre » d'un element choisi.
pub fn item_title(item: &MediaItemDto) -> String {
    time_text::item_label(&item.artist, &item.title)
}

/// Temps d'antenne d'un element, comme le generateur le mesure : jusqu'au segue, sinon au cue-out.
pub fn air_length(item: &MediaItemDto) -> i32 {
    air_time::line_ms(item.kind, Some(&item.file_path), &item.cues, item.duration_ms)
}
