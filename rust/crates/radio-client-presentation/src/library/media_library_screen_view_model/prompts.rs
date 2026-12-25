//! Fenetres « Nouveau dossier » et « Nouvelle catégorie ».

use radio_contracts::{CategoryCreateRequest, ItemKind, text};

use super::MediaLibraryScreenViewModel;
use crate::{services::category_rules, view_models::KindValue};

pub(super) const DEFAULT_KIND: KindValue = KindValue(ItemKind::Music);

impl MediaLibraryScreenViewModel {
    // ------------------------------------------------------------------ nouveau dossier

    /// Titre de la fenetre : il dit ou le dossier se cree.
    pub fn folder_prompt_title(&self) -> String {
        self.folder_parent.with(|parent| match parent {
            Some(parent) => format!("Nouveau dossier dans « {} »", parent.name),
            None => "Nouveau dossier".to_owned(),
        })
    }

    /// Le dossier se cree dans le dossier choisi de l'arbre, a la racine sinon.
    pub(super) fn new_folder(&self) {
        self.folder_name.set("");
        self.folder_parent.set(self.browser.current_folder());
        self.is_folder_prompt_open.set(true);
        self.focus_folder_name_requested.raise(&());
    }

    /// Un refus est ecrit par le navigateur (nom deja pris) ; la saisie reste ouverte.
    pub(super) async fn create_folder(&self) {
        let (name, parent) = (self.folder_name.get(), self.folder_parent.get());
        if let Some(created) = self.browser.create_folder(&name, parent.as_ref()).await {
            self.is_folder_prompt_open.set(false);
            if let Some(picker) = self.move_picker.get() {
                picker.reload(Some(&created));
            }
        }
    }

    // ------------------------------------------------------------------ nouvelle categorie

    /// Visible seulement avec le droit de classer la mediatheque de la station.
    pub fn can_manage_categories(&self) -> bool {
        self.browser.can_manage_categories()
    }

    pub fn has_category_prompt_error(&self) -> bool {
        self.category_prompt_error.with(|error| !error.is_empty())
    }

    /// La couleur saisie, quand elle est bien ecrite (« #RRGGBB ») : la pastille de l'arbre telle qu'elle sera.
    pub fn category_color_preview(&self) -> Option<String> {
        self.category_color
            .with(|color| category_rules::is_color(color).then(|| color.trim().to_owned()))
    }

    pub fn has_category_color_preview(&self) -> bool {
        self.category_color_preview().is_some()
    }

    /// Le refus ecrit parlait de la saisie d'avant : il s'efface des qu'on la corrige.
    pub(super) fn forget_category_error(&self) {
        for field in [&self.category_code, &self.category_name, &self.category_color] {
            field.changed(&self.this, |screen, _| {
                screen.category_prompt_error.set("");
            });
        }
        self.category_kind.changed(&self.this, |screen, _| {
            screen.category_prompt_error.set("");
        });
    }

    pub(super) fn new_category(&self) {
        self.category_code.set("");
        self.category_name.set("");
        let selected = self.browser.selected_category();
        self.category_kind
            .set(selected.map_or(DEFAULT_KIND, |category| KindValue(category.kind)));
        self.category_color.set("");
        self.category_prompt_error.set("");
        self.is_category_prompt_open.set(true);
        self.focus_category_code_requested.raise(&());
    }

    pub(super) async fn create_category(&self) {
        let optional = |text: String| Some(text.trim().to_owned()).filter(|text| !text.is_empty());
        let request = CategoryCreateRequest {
            code: self.category_code.with(|code| code.trim().to_owned()),
            name: optional(self.category_name.get()),
            kind: self.category_kind.get().0,
            color: optional(self.category_color.get()),
        };
        self.is_creating_category.set(true);
        match self.browser.create_category(request).await {
            Ok(_) => {
                self.category_prompt_error.set("");
                self.is_category_prompt_open.set(false);
            }
            Err(refusal) => {
                self.category_prompt_error.set(format!("Catégorie non créée : {refusal}"));
            }
        }
        self.is_creating_category.set(false);
    }

    /// Une pastille de la palette : sa couleur va dans le champ ; la meme une seconde fois, ou « Aucune », la retire.
    pub(super) fn pick_category_color(&self, color: Option<String>) {
        let is_same = |color: &String| self.category_color.with(|current| text::eq_ignore_case(current.trim(), color));
        self.category_color.set(color.filter(|color| !is_same(color)).unwrap_or_default());
    }
}
