use std::{
    cell::Cell,
    fmt,
    rc::{Rc, Weak},
    time::Duration,
};

use futures_util::future::{AbortHandle, abortable};
use radio_audio::TimeSpan;
use radio_contracts::{ItemKind, MediaItemDto, MediaQueryDto};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, delay},
};

use crate::{
    abstractions::start,
    numbers,
    services::wording,
    view_models::{KindChip, MediaSearcher, time_text},
};

/// Une ligne du choix d'un son : nom de l'element, nature, duree jouee.
#[derive(Debug)]
pub struct CartPickRow {
    pub id: i64,
    pub headline: String,
    pub kind_label: String,
    pub duration_text: String,
}

bindable!(CartPickRow {
    id,
    headline,
    kind_label,
    duration_text
});

impl CartPickRow {
    pub fn new(item: &MediaItemDto) -> Rc<Self> {
        let end = i64::from(item.cues.cue_out_ms.unwrap_or(item.duration_ms));
        Rc::new(Self {
            id: item.id,
            headline: time_text::item_label(&item.artist, &item.title),
            kind_label: wording::kind_name(item.kind).to_owned(),
            duration_text: time_text::duration(TimeSpan::from_millis((end - i64::from(item.cues.cue_in_ms)).max(0))),
        })
    }
}

/// Recherche dans la mediatheque sans quitter l'antenne : elle peut compter des milliers d'elements, le serveur cherche et seule une page arrive. Par nature,
/// et au clavier : la frappe reste au champ, ↑ ↓ choisissent.
pub struct MediaPickerViewModel {
    this: Weak<Self>,
    search: MediaSearcher,
    running: Cell<Option<AbortHandle>>,
    /// Delai avant de chercher apres une frappe.
    pub search_delay: Cell<Duration>,
    pub results: ObservableList<Rc<CartPickRow>>,
    pub kind_chips: Vec<Rc<KindChip>>,
    pub query: Observable<String>,
    pub selected: Observable<Option<Rc<CartPickRow>>>,
    pub is_placing: Observable<bool>,
    /// Une recherche est partie et n'est pas revenue.
    pub is_searching: Observable<bool>,
    pub status: Observable<String>,
    /// Le statut est un refus : ecrit en ambre.
    pub is_refused: Observable<bool>,
    pub set_kind_command: Command,
}

bindable!(MediaPickerViewModel {
    results,
    kind_chips,
    query,
    selected,
    is_placing,
    is_searching,
    status,
    is_refused,
    set_kind_command
});

impl fmt::Debug for MediaPickerViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaPickerViewModel({})", self.status.get())
    }
}

impl MediaPickerViewModel {
    /// Lignes demandees a la fois : au-dela, la phrase demande de preciser la recherche.
    pub const PAGE_SIZE: i32 = 60;

    /// Natures proposees apres « Tout », dans cet ordre. La premiere recherche part tout de suite.
    pub fn new(kinds: &[ItemKind], search: MediaSearcher) -> Rc<Self> {
        let all = KindChip::new("Tout", None);
        all.is_selected.set(true);
        let chips = kinds.iter().map(|kind| KindChip::new(wording::kind_plural(*kind), Some(*kind)));
        let picker = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            search,
            running: Cell::default(),
            search_delay: Cell::new(Duration::from_millis(200)),
            results: ObservableList::new(),
            kind_chips: std::iter::once(all).chain(chips).collect(),
            query: Observable::default(),
            selected: Observable::default(),
            is_placing: Observable::default(),
            is_searching: Observable::new(true),
            status: Observable::new("recherche…".to_owned()),
            is_refused: Observable::default(),
            set_kind_command: Command::with(this, |picker: &Self, chip: Rc<KindChip>| {
                for other in &picker.kind_chips {
                    other.is_selected.set(*other == chip);
                }
                picker.search(false);
            }),
        });
        picker.query.changed(&picker.this, |picker, _| picker.search(true));
        picker.search(false);
        picker
    }

    /// Lance une recherche ; la precedente est abandonnee.
    fn search(&self, wait: bool) {
        self.cancel();
        let Some(this) = self.this.upgrade() else { return };
        let (search, handle) = abortable(async move { this.search_now(wait).await });
        self.running.set(Some(handle));
        self.is_searching.set(true);
        start(async move {
            // Abandonnee : la suivante ecrira le resultat.
            let _ = search.await;
        });
    }

    pub fn cancel(&self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }

    async fn search_now(&self, wait: bool) {
        let pause = self.search_delay.get();
        if wait && !pause.is_zero() {
            delay(pause).await;
        }
        let text = self.query.with(|q| q.trim().to_owned());
        let query = MediaQueryDto {
            text: Some(text.clone()).filter(|t| !t.is_empty()),
            kind: self.kind_chips.iter().find(|c| c.is_selected.get()).and_then(|c| c.kind),
            take: Self::PAGE_SIZE,
            ..MediaQueryDto::default()
        };
        let found = (self.search)(query).await;
        let page = match found {
            Ok(page) => page,
            Err(error) => {
                self.is_searching.set(false);
                self.is_refused.set(true);
                self.status.set(format!("Recherche impossible : {error}"));
                return;
            }
        };
        let rows: Vec<_> = page.items.iter().filter(|i| !i.is_missing).map(CartPickRow::new).collect();
        let (count, first) = (rows.len(), rows.first().cloned());
        self.results.replace_all(rows);
        self.selected.set(first);
        self.is_refused.set(false);
        self.status.set(if count == 0 && !text.is_empty() {
            format!("Rien pour « {text} ». Effacez un mot, ou changez de nature.")
        } else if count == 0 {
            "Aucun élément de cette nature dans la médiathèque.".to_owned()
        } else if i64::from(page.total) > count as i64 {
            format!(
                "{count} premiers sur {} : précisez la recherche",
                numbers::french_integer(page.total.into())
            )
        } else {
            format!("{count} élément{}", if count > 1 { "s" } else { "" })
        });
        self.is_searching.set(false);
    }

    /// ↑ ↓ depuis le champ de recherche : la frappe reste au champ, la ligne choisie change.
    pub fn move_selection(&self, delta: i32) {
        let count = self.results.len() as i32;
        if count == 0 {
            return;
        }
        let index = match self.selected.get() {
            Some(selected) => self.results.index_of(&selected).map_or(-1, |i| i as i32),
            None if delta > 0 => -1,
            None => count,
        };
        let row = self.results.get((index + delta).clamp(0, count - 1) as usize);
        self.selected.set(row);
    }
}

impl Drop for MediaPickerViewModel {
    fn drop(&mut self) {
        self.cancel();
    }
}
