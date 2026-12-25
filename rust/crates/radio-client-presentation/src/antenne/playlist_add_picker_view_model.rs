use std::{
    fmt,
    rc::{Rc, Weak},
};

use radio_contracts::ItemKind;
use radio_ui::{bindable, model::Command};

use crate::{
    antenne::{CartPickRow, MediaPickerViewModel},
    view_models::{ItemStatus, MainViewModel, MediaSearcher, PlaylistItemViewModel},
};

/// « Ajouter un élément… » de l'ecran Antenne : une recherche dans la mediatheque sans quitter l'antenne. Entrée ou un clic insere apres la ligne choisie a
/// l'ouverture (en fin de playlist sans ligne choisie), Échap ferme. Une recherche tapee pas encore revenue n'insere rien. Un refus reste ecrit dans la recherche,
/// qui reste ouverte.
pub struct PlaylistAddPickerViewModel {
    air: Weak<MainViewModel>,
    close: Box<dyn Fn()>,
    /// La ligne apres laquelle l'element s'insere ; `None` : en fin de playlist ; une ligne deja passee : en suivant.
    pub anchor: Option<Rc<PlaylistItemViewModel>>,
    pub title: &'static str,
    pub confirm_label: &'static str,
    pub media: Rc<MediaPickerViewModel>,
    pub confirm_command: Command,
    pub pick_command: Command,
    pub cancel_command: Command,
}

bindable!(PlaylistAddPickerViewModel { title, fn where_text, confirm_label, confirm_command, pick_command, cancel_command, ..media });

impl fmt::Debug for PlaylistAddPickerViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "PlaylistAddPickerViewModel({})", self.where_text())
    }
}

impl PlaylistAddPickerViewModel {
    /// La musique, puis l'habillage.
    const KINDS: [ItemKind; 5] = [ItemKind::Music, ItemKind::Jingle, ItemKind::Ad, ItemKind::News, ItemKind::Bed];

    pub fn new(
        air: &Rc<MainViewModel>,
        anchor: Option<Rc<PlaylistItemViewModel>>,
        search: MediaSearcher,
        close: impl Fn() + 'static,
    ) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            air: Rc::downgrade(air),
            close: Box::new(close),
            anchor,
            title: "Ajouter un élément",
            confirm_label: "Insérer",
            media: MediaPickerViewModel::new(&Self::KINDS, search),
            confirm_command: Command::future(this, |picker: Rc<Self>| async move { picker.confirm().await }).when(this, Self::can_confirm),
            // Clic sur une ligne de resultat : elle devient la ligne choisie, puis s'insere.
            pick_command: Command::with(this, |picker: &Self, row: Rc<CartPickRow>| {
                if picker.media.is_searching.get() || picker.media.is_placing.get() {
                    return;
                }
                picker.media.selected.set(Some(row));
                super::cartwall_screen_view_model::press(&picker.confirm_command);
            }),
            cancel_command: Command::new(this, Self::cancel),
        })
    }

    /// Ou l'element ira, ecrit sous le titre.
    pub fn where_text(&self) -> String {
        match self.place() {
            Some(place) => format!("Inséré {place}"),
            None => "Inséré en fin de playlist".to_owned(),
        }
    }

    /// « après « Titre » », « après l'écran « Écran pub H15 » », « en suivant » ; `None` sans ancre (en fin).
    fn place(&self) -> Option<String> {
        let anchor = self.anchor.as_ref()?;
        if !matches!(anchor.status.get(), ItemStatus::Queued | ItemStatus::Playing) {
            return Some("en suivant".to_owned());
        }
        Some(match anchor.screen.get().filter(|s| !s.is_empty()) {
            Some(screen) => format!("après l'écran « {screen} »"),
            None => format!("après {}", anchor.item_quoted()),
        })
    }

    fn can_confirm(&self) -> bool {
        self.media.selected.with(Option::is_some) && !self.media.is_placing.get() && !self.media.is_searching.get()
    }

    /// Entrée, clic ou double-clic : insere la ligne choisie a sa place, referme et le dit ; un refus reste ecrit ici.
    pub async fn confirm(&self) {
        let Some((row, air)) = self.media.selected.get().zip(self.air.upgrade()) else {
            return;
        };
        let media = &self.media;
        media.is_placing.set(true);
        media.is_refused.set(false);
        media.status.set("Insertion…");
        let outcome = air.insert_media_after(row.id, self.anchor.as_ref()).await;
        media.is_placing.set(false);
        match outcome {
            Err(refusal) => {
                media.status.set(format!("Insertion refusée : {refusal}"));
                media.is_refused.set(true);
            }
            // Recalee par les gardes du direct : le bandeau dit ou elle est allee, et pourquoi.
            Ok(moved) => {
                let place = moved
                    .map(|moved| format!(", {moved}"))
                    .unwrap_or_else(|| format!(" {}", self.place().unwrap_or_else(|| "en fin de playlist".to_owned())));
                air.last_info.set(format!("« {} » ajouté{place}", row.headline));
                self.cancel();
            }
        }
    }

    pub fn cancel(&self) {
        self.media.cancel();
        (self.close)();
    }
}
