use std::{
    cell::{Cell, RefCell},
    fmt,
    rc::{Rc, Weak},
};

use indexmap::IndexSet;
use radio_client_core::{
    client_config::SharedConfig,
    client_themes::{self, ComposedTheme, Palette, ThemePresetConfig},
};
use radio_contracts::{DateTime, text::eq_ignore_case, theme_guard as guard};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use crate::{
    abstractions::start,
    services::{ConfirmRequest, DialogService, settings_file::written},
};

/// Les couleurs qui resument un theme : fonds, texte, accent.
const SWATCHES: [&str; 6] = [
    "Brush.Bg",
    "Brush.Layer2",
    "Brush.Layer4",
    "Brush.Text.Primary",
    "Brush.Cue",
    "Brush.Cue.Fill",
];

const UNNAMED: &str = "Thème sur mesure";

/// Applique une palette complete a l'interface, a chaud ; une erreur est une phrase.
pub type ApplyTheme = Rc<dyn Fn(&Palette) -> Result<(), String>>;

/// Un theme enregistre dans la liste de Paramètres › Apparence.
#[derive(Debug)]
pub struct ThemePresetItem {
    pub preset: ThemePresetConfig,
    pub swatches: Vec<String>,
    pub use_command: Command,
    pub delete_command: Command,
    pub is_active: Observable<bool>,
}

bindable!(ThemePresetItem { fn name, fn description, fn has_description, swatches, use_command, delete_command, is_active });

impl ThemePresetItem {
    pub fn name(&self) -> &str {
        &self.preset.name
    }

    pub fn description(&self) -> Option<&str> {
        self.preset.description.as_deref()
    }

    pub fn has_description(&self) -> bool {
        self.description().is_some_and(|text| !text.trim().is_empty())
    }
}

struct Preview {
    colors: Palette,
    description: String,
}

/// Theme sur mesure (Paramètres › Apparence, ADR-0050) : une description qui nomme des couleurs, un apercu applique a tout le poste, puis « Garder » (un nom,
/// enregistre aussitot dans les reglages du poste) ou « Annuler » (l'etat d'avant). Les themes gardes se reprennent ou se suppriment ; le theme d'origine reste
/// toujours a un clic. Tout echec s'ecrit ici et ne change rien ; toute palette passe par le garde-fou.
pub struct ThemeDesignerViewModel {
    this: Weak<Self>,
    config: SharedConfig,
    dialogs: Rc<dyn DialogService>,
    apply: ApplyTheme,
    utc_now: Rc<dyn Fn() -> DateTime>,
    shown: RefCell<Option<Preview>>,
    /// Le dernier enregistrement demande : lui seul ecrit sa reussite.
    last_save: Cell<u64>,

    pub description: Observable<String>,
    pub error_text: Observable<String>,
    pub status_text: Observable<String>,
    pub has_preview: Observable<bool>,
    pub preview_name: Observable<String>,
    pub preview_corrections: Observable<String>,
    preview_swatches: Observable<Vec<String>>,
    pub presets: ObservableList<Rc<ThemePresetItem>>,
    pub is_origin_active: Observable<bool>,

    pub create_command: Command,
    pub keep_command: Command,
    pub discard_preview_command: Command,
    pub use_origin_command: Command,
    use_preset_command: Command,
    delete_preset_command: Command,
}

bindable!(ThemeDesignerViewModel {
    fn max_description_length, fn max_name_length, description, error_text, status_text, fn has_error, fn has_status, create_command, has_preview,
    preview_name, preview_corrections, fn preview_swatches, fn has_preview_corrections, fn can_choose, keep_command, discard_preview_command, presets,
    is_origin_active, use_origin_command, use_preset_command, delete_preset_command,
});

impl fmt::Debug for ThemeDesignerViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ThemeDesignerViewModel({:?})", self.presets)
    }
}

impl ThemeDesignerViewModel {
    pub fn new(
        config: SharedConfig,
        dialogs: Rc<dyn DialogService>,
        apply: Option<ApplyTheme>,
        utc_now: Rc<dyn Fn() -> DateTime>,
    ) -> Rc<Self> {
        let designer = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            config,
            dialogs,
            apply: apply.unwrap_or_else(|| Rc::new(|_| Ok(()))),
            utc_now,
            shown: RefCell::default(),
            last_save: Cell::default(),
            description: Observable::default(),
            error_text: Observable::default(),
            status_text: Observable::default(),
            has_preview: Observable::default(),
            preview_name: Observable::default(),
            preview_corrections: Observable::default(),
            preview_swatches: Observable::default(),
            presets: ObservableList::new(),
            is_origin_active: Observable::default(),
            create_command: Command::new(this, Self::create).when(this, |vm| !is_blank(&vm.description)),
            keep_command: Command::new(this, Self::keep).when(this, |vm| !is_blank(&vm.preview_name)),
            discard_preview_command: Command::new(this, Self::discard_preview),
            use_origin_command: Command::new(this, Self::use_origin),
            use_preset_command: Command::with(this, |vm: &Self, item: Option<Rc<ThemePresetItem>>| {
                if let Some(item) = item {
                    vm.use_preset(&item);
                }
            }),
            delete_preset_command: Command::future_with(this, |vm: Rc<Self>, item: Option<Rc<ThemePresetItem>>| async move {
                if let Some(item) = item {
                    vm.delete_preset(&item).await;
                }
            }),
        });
        designer.refresh();
        // Une session qui s'ouvre repart du theme enregistre : un apercu reste d'une session fermee ne survit pas. Un theme choisi mais illisible laisse le
        // theme d'origine : ici, on le dit.
        designer.reapply_active();
        designer
    }

    pub fn max_description_length(&self) -> i32 {
        guard::MAX_DESCRIPTION_LENGTH
    }

    pub fn max_name_length(&self) -> i32 {
        guard::MAX_NAME_LENGTH
    }

    // ---- description

    pub fn has_error(&self) -> bool {
        !self.error_text.with(String::is_empty)
    }

    pub fn has_status(&self) -> bool {
        !self.status_text.with(String::is_empty)
    }

    fn create(&self) {
        self.error_text.set("");
        self.status_text.set("");
        let written = self.description.get();
        let Some(description) = guard::clean_description(Some(&written)) else {
            self.error_text.set(format!(
                "Décrivez le thème voulu en {} caractères au plus.",
                guard::MAX_DESCRIPTION_LENGTH
            ));
            return;
        };
        match client_themes::compose(description) {
            Some(theme) => self.show_preview(&theme, description),
            None => {
                self.error_text.set(format!(
                    "Aucune couleur reconnue dans cette description. Nommez-en une ou deux parmi : {}.",
                    client_themes::KNOWN_COLORS
                ));
            }
        }
    }

    // ---- apercu

    /// Les couleurs demandees, « #rrggbb ».
    pub fn preview_swatches(&self) -> Vec<String> {
        self.preview_swatches.get()
    }

    pub fn has_preview_corrections(&self) -> bool {
        !self.preview_corrections.with(String::is_empty)
    }

    /// Reprendre ou supprimer un theme attend que l'apercu soit garde ou annule.
    pub fn can_choose(&self) -> bool {
        !self.has_preview.get()
    }

    fn show_preview(&self, theme: &ComposedTheme, description: &str) {
        let guarded = guard::repair(Some(&theme.colors));
        if let Some(refusal) = guarded.refusal {
            self.error_text.set(refusal);
            return;
        }
        if !self.try_apply(&guard::expand(&guarded.colors)) {
            return;
        }
        let corrections: IndexSet<String> = guarded.corrections.into_iter().collect();
        let corrections: Vec<String> = corrections.into_iter().take(6).collect();
        self.preview_name.set(clean_name(&theme.name));
        self.preview_corrections.set(corrections.join(" "));
        self.preview_swatches.set(swatches_of(&guarded.colors));
        self.shown.replace(Some(Preview {
            colors: guarded.colors,
            description: description.to_owned(),
        }));
        self.has_preview.set(true);
    }

    /// « Garder » : le theme montre, sous ce nom, enregistre tout de suite dans les reglages du poste et applique aux prochains lancements.
    fn keep(&self) {
        let Some(Preview { colors, description }) = self.shown.take() else {
            return;
        };
        let preset = ThemePresetConfig {
            id: uuid::Uuid::new_v4().simple().to_string(),
            name: self.unique_name(clean_name(&self.preview_name.get())),
            description: Some(description),
            created_utc: (self.utc_now)(),
            colors,
        };
        let name = preset.name.clone();
        self.config.update(|config| {
            config.active_theme_id = Some(preset.id.clone());
            config.theme_presets.push(preset);
        });
        self.close_preview();
        self.description.set("");
        self.refresh();
        self.save(format!("Thème « {name} » gardé : c'est maintenant le thème de ce poste."));
    }

    fn unique_name(&self, name: String) -> String {
        self.config.read(|config| {
            let is_free = |name: &str| !config.theme_presets.iter().any(|preset| eq_ignore_case(&preset.name, name));
            if is_free(&name) {
                return name;
            }
            (2..)
                .map(|i| format!("{name} ({i})"))
                .find(|name| is_free(name))
                .unwrap_or_default()
        })
    }

    /// « Annuler » : retour exact a l'etat d'avant l'apercu.
    fn discard_preview(&self) {
        self.close_preview();
        self.reapply_active();
        self.status_text.set("Aperçu annulé : le thème précédent est rétabli.");
    }

    fn close_preview(&self) {
        self.shown.take();
        self.has_preview.set(false);
        self.preview_name.set("");
        self.preview_corrections.set("");
        self.preview_swatches.set(Vec::new());
    }

    // ---- themes enregistres

    /// Le theme d'origine, toujours accessible : abandonne aussi un apercu.
    fn use_origin(&self) {
        self.close_preview();
        self.config.update(|config| config.active_theme_id = None);
        self.error_text.set("");
        self.try_apply(&guard::origin_palette());
        self.refresh();
        self.save("Thème d'origine rétabli.".to_owned());
    }

    fn use_preset(&self, item: &ThemePresetItem) {
        if !self.can_choose() {
            return;
        }
        self.error_text.set("");
        self.status_text.set("");
        let palette = match client_themes::palette(&item.preset) {
            Ok(palette) => palette,
            Err(problem) => {
                self.error_text.set(problem);
                return;
            }
        };
        if !self.try_apply(&palette) {
            return;
        }
        self.config.update(|config| config.active_theme_id = Some(item.preset.id.clone()));
        self.refresh();
        self.save(format!("Thème « {} » appliqué.", item.name()));
    }

    async fn delete_preset(&self, item: &ThemePresetItem) {
        if !self.can_choose() {
            return;
        }
        let name = item.name();
        let question = ConfirmRequest::destructive(
            format!("Supprimer le thème « {name} » ?"),
            "Il disparaît de ce poste. Un thème supprimé ne se récupère pas : il faudrait le recréer.",
            "Supprimer le thème",
        );
        if !self.dialogs.confirm(question.or_else("Garder le thème")).await {
            return;
        }
        let was_active = self.config.update(|config| {
            config.theme_presets.retain(|preset| preset.id != item.preset.id);
            let was_active = config.active_theme_id.as_deref() == Some(&item.preset.id);
            if was_active {
                config.active_theme_id = None;
            }
            was_active
        });
        if was_active {
            self.try_apply(&guard::origin_palette());
        }
        self.refresh();
        self.save(if was_active {
            format!("Thème « {name} » supprimé : retour au thème d'origine.")
        } else {
            format!("Thème « {name} » supprimé.")
        });
    }

    fn reapply_active(&self) {
        let palette = self.config.read(client_themes::active).unwrap_or_else(|problem| {
            self.error_text.set(problem);
            None
        });
        self.try_apply(&palette.unwrap_or_else(guard::origin_palette));
    }

    /// Un echec revient au theme d'origine et se dit, sans rien casser.
    fn try_apply(&self, palette: &Palette) -> bool {
        let Err(problem) = (self.apply)(palette) else { return true };
        self.error_text.set(format!("Le thème n'a pas pu s'appliquer : {problem}"));
        let _ = (self.apply)(&guard::origin_palette());
        false
    }

    fn refresh(&self) {
        let (presets, active) = self
            .config
            .read(|config| (config.theme_presets.clone(), config.active_theme_id.clone()));
        self.is_origin_active.set(active.is_none());
        self.presets.replace_all(presets.into_iter().map(|preset| {
            Rc::new(ThemePresetItem {
                swatches: swatches_of(&preset.colors),
                use_command: self.use_preset_command.clone(),
                delete_command: self.delete_preset_command.clone(),
                is_active: Observable::new(active.as_ref() == Some(&preset.id)),
                preset,
            })
        }));
    }

    fn save(&self, done: String) {
        let number = self.last_save.get() + 1;
        self.last_save.set(number);
        let (config, designer) = (self.config.clone(), self.this.clone());
        let saved = written(move || config.save().map_err(|error| error.to_string()));
        start(async move {
            let saved = saved.await.unwrap_or_else(|| Err("écriture interrompue".to_owned()));
            // Une ecriture plus recente porte tous les choix : c'est elle qui dira ce qu'il en est.
            let Some(designer) = designer.upgrade().filter(|designer| designer.last_save.get() == number) else {
                return;
            };
            match saved {
                Ok(()) => {
                    designer.status_text.set(done);
                }
                Err(problem) => {
                    designer.status_text.set("");
                    designer.error_text.set(format!(
                        "{done} Mais les réglages du poste n'ont pas pu s'écrire ({problem}) : le choix sera perdu au prochain lancement."
                    ));
                }
            }
        });
    }
}

fn is_blank(text: &Observable<String>) -> bool {
    text.with(|text| text.trim().is_empty())
}

fn clean_name(name: &str) -> String {
    guard::clean_text(Some(name), guard::MAX_NAME_LENGTH as usize).unwrap_or_else(|| UNNAMED.to_owned())
}

fn swatches_of(colors: &Palette) -> Vec<String> {
    let palette = guard::expand(colors);
    SWATCHES.iter().filter_map(|key| palette.get(*key).cloned()).collect()
}
