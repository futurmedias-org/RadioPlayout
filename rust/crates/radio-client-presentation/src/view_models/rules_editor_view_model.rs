//! Onglet RÈGLES : separations entre deux passages, assouplissement (prereglages Strict, Équilibré, Souple), tirage, et surcharges par categorie.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_client_core::{Error, Result, log_store::LogStore};
use radio_contracts::{CategoryDto, CategoryRuleDto, ItemKind, RotationRulesDto};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList},
};

use crate::{
    abstractions::background,
    services::{ConfirmRequest, DialogService, wording},
    text_order::TextKey,
};

/// Couts par defaut d'une regle enfreinte, par gravite : meme fichier, titre, artiste, album, deux lents.
pub const DEFAULT_TRACK_PENALTY: i32 = 100;
pub const DEFAULT_TITLE_PENALTY: i32 = 80;
pub const DEFAULT_ARTIST_PENALTY: i32 = 50;
pub const DEFAULT_ALBUM_PENALTY: i32 = 20;
pub const DEFAULT_ENERGY_PENALTY: i32 = 10;

/// Prereglage d'assouplissement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RulesPreset {
    Strict,
    Balanced,
    Flexible,
    Custom,
}

impl RulesPreset {
    const CHOICES: [Self; 3] = [Self::Strict, Self::Balanced, Self::Flexible];

    /// Le nom que donne le bouton.
    fn parse(name: &str) -> Option<Self> {
        let names = ["Strict", "Balanced", "Flexible"];
        let index = names.iter().position(|known| known.eq_ignore_ascii_case(name.trim()))?;
        Some(Self::CHOICES[index])
    }

    /// Ecart accepte ; Strict : regles dures.
    fn budget(self) -> Option<i32> {
        match self {
            Self::Strict => Some(0),
            Self::Balanced => Some(40),
            Self::Flexible => Some(100),
            Self::Custom => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Strict => "Strict",
            Self::Balanced => "Équilibré",
            Self::Flexible => "Souple",
            Self::Custom => "Personnalisé",
        }
    }
}

/// Une categorie et sa surcharge. Un champ vide laisse la regle de la station s'appliquer : sa valeur s'y lit en gris.
pub struct CategoryRuleRowViewModel {
    editor: Weak<RulesEditorViewModel>,
    category: CategoryDto,
    is_setting: Cell<bool>,
    pub title: Observable<String>,
    pub artist: Observable<String>,
    pub track: Observable<String>,
    pub album: Observable<String>,
    pub max_per_hour: Observable<String>,
    pub max_penalty: Observable<String>,
    pub is_dirty: Observable<bool>,
    pub error: Observable<String>,
}

bindable!(CategoryRuleRowViewModel {
    fn code,
    fn name,
    fn color,
    fn kind_label,
    title,
    artist,
    track,
    album,
    max_per_hour,
    max_penalty,
    is_dirty,
    error,
    fn has_override,
    fn inherited_title,
    fn inherited_artist,
    fn inherited_track,
    fn inherited_album,
    fn inherited_max_per_hour,
    fn inherited_max_penalty
});

impl CategoryRuleRowViewModel {
    fn new(editor: Weak<RulesEditorViewModel>, category: CategoryDto, rule: Option<&CategoryRuleDto>) -> Rc<Self> {
        let row = Rc::new(Self {
            editor,
            category,
            is_setting: Cell::default(),
            title: Observable::default(),
            artist: Observable::default(),
            track: Observable::default(),
            album: Observable::default(),
            max_per_hour: Observable::default(),
            max_penalty: Observable::default(),
            is_dirty: Observable::default(),
            error: Observable::default(),
        });
        row.load(rule);
        for field in row.fields() {
            field.changed(&Rc::downgrade(&row), |row, _| row.touched());
        }
        row
    }

    pub fn code(&self) -> &str {
        &self.category.code
    }

    pub fn name(&self) -> &str {
        &self.category.name
    }

    pub fn color(&self) -> Option<&str> {
        self.category.color.as_deref()
    }

    /// « musique », « jingle »…
    pub fn kind_label(&self) -> String {
        wording::kind_name(self.category.kind).to_lowercase()
    }

    fn fields(&self) -> [&Observable<String>; 6] {
        [
            &self.title,
            &self.artist,
            &self.track,
            &self.album,
            &self.max_per_hour,
            &self.max_penalty,
        ]
    }

    fn texts(&self) -> [String; 6] {
        self.fields().map(Observable::get)
    }

    pub fn has_override(&self) -> bool {
        // Tous lus : la vue suit chaque champ.
        self.texts().iter().any(|text| !text.trim().is_empty())
    }

    fn inherited(&self, value: fn(&RulesEditorViewModel) -> &Observable<i32>) -> String {
        self.editor
            .upgrade()
            .map_or_else(String::new, |editor| value(&editor).get().to_string())
    }

    pub fn inherited_title(&self) -> String {
        self.inherited(|rules| &rules.title_separation_min)
    }

    pub fn inherited_artist(&self) -> String {
        self.inherited(|rules| &rules.artist_separation_min)
    }

    pub fn inherited_track(&self) -> String {
        self.inherited(|rules| &rules.track_separation_min)
    }

    pub fn inherited_album(&self) -> String {
        self.inherited(|rules| &rules.album_separation_min)
    }

    /// La station n'a pas de plafond par heure.
    pub fn inherited_max_per_hour(&self) -> &'static str {
        "—"
    }

    pub fn inherited_max_penalty(&self) -> String {
        self.inherited(|rules| &rules.max_penalty)
    }

    fn touched(&self) {
        if self.is_setting.get() {
            return;
        }
        self.is_dirty.set(true);
        self.error.set("");
        if let Some(editor) = self.editor.upgrade() {
            editor.touched();
        }
    }

    fn load(&self, rule: Option<&CategoryRuleDto>) {
        let rule = rule.cloned().unwrap_or_default();
        let values = [
            rule.title_separation_min,
            rule.artist_separation_min,
            rule.track_separation_min,
            rule.album_separation_min,
            rule.max_per_hour,
            rule.max_penalty,
        ];
        self.is_setting.set(true);
        for (field, value) in self.fields().into_iter().zip(values) {
            field.set(value.map_or_else(String::new, |value| value.to_string()));
        }
        self.is_dirty.set(false);
        self.error.set("");
        self.is_setting.set(false);
    }

    /// La surcharge a enregistrer, ou le champ qui n'est pas un entier positif.
    fn to_dto(&self) -> std::result::Result<CategoryRuleDto, String> {
        const NAMES: [&str; 6] = ["titre", "artiste", "même fichier", "album", "max/heure", "écart accepté"];
        let mut values = [None; 6];
        for ((text, name), value) in self.texts().iter().zip(NAMES).zip(&mut values) {
            let text = text.trim();
            if !text.is_empty() {
                let number = text.parse().ok().filter(|number: &i32| *number >= 0);
                *value = Some(number.ok_or_else(|| format!("{} : {name} doit être un entier positif ou vide", self.code()))?);
            }
        }
        let [title, artist, track, album, max_per_hour, max_penalty] = values;
        Ok(CategoryRuleDto {
            category_id: self.category.id,
            title_separation_min: title,
            artist_separation_min: artist,
            max_per_hour,
            track_separation_min: track,
            album_separation_min: album,
            max_penalty,
        })
    }
}

/// Une surcharge prete a partir, et les textes d'ou elle vient.
struct ToSave {
    row: Rc<CategoryRuleRowViewModel>,
    texts: [String; 6],
    dto: CategoryRuleDto,
}

pub struct RulesEditorViewModel {
    this: Weak<Self>,
    store: Arc<dyn LogStore>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,
    saved: RefCell<RotationRulesDto>,
    is_setting: Cell<bool>,

    pub categories: ObservableList<Rc<CategoryRuleRowViewModel>>,
    pub artist_separation_min: Observable<i32>,
    pub title_separation_min: Observable<i32>,
    pub track_separation_min: Observable<i32>,
    pub album_separation_min: Observable<i32>,
    pub no_consecutive_slow: Observable<bool>,
    pub slow_energy_max: Observable<i32>,
    pub random_window_percent: Observable<i32>,
    pub hour_tolerance_sec: Observable<i32>,
    pub max_penalty: Observable<i32>,
    pub track_penalty: Observable<i32>,
    pub title_penalty: Observable<i32>,
    pub artist_penalty: Observable<i32>,
    pub album_penalty: Observable<i32>,
    pub energy_penalty: Observable<i32>,

    pub is_dirty: Observable<bool>,
    pub is_busy: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub loaded: Observable<bool>,
    /// Valeurs detaillees de l'assouplissement depliees.
    pub show_penalty_details: Observable<bool>,

    pub save_command: Command,
    pub revert_command: Command,
    pub apply_preset_command: Command,
}

bindable!(RulesEditorViewModel {
    categories,
    artist_separation_min,
    title_separation_min,
    track_separation_min,
    album_separation_min,
    no_consecutive_slow,
    slow_energy_max,
    random_window_percent,
    hour_tolerance_sec,
    max_penalty,
    track_penalty,
    title_penalty,
    artist_penalty,
    album_penalty,
    energy_penalty,
    is_dirty,
    is_busy,
    status,
    has_error,
    loaded,
    show_penalty_details,
    fn dirty_text,
    fn budget_text,
    fn is_strict,
    fn is_balanced,
    fn is_flexible,
    fn preset_text,
    fn override_count,
    fn override_text,
    save_command,
    revert_command,
    apply_preset_command
});

impl RulesEditorViewModel {
    pub fn new(store: Arc<dyn LogStore>, dialogs: Rc<dyn DialogService>, station_id: i32) -> Rc<Self> {
        let can_save = |rules: &Self| rules.is_dirty.get() && !rules.is_busy.get();
        let rules = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            dialogs,
            station_id,
            saved: RefCell::default(),
            is_setting: Cell::default(),
            categories: ObservableList::new(),
            artist_separation_min: Observable::default(),
            title_separation_min: Observable::default(),
            track_separation_min: Observable::default(),
            album_separation_min: Observable::default(),
            no_consecutive_slow: Observable::default(),
            slow_energy_max: Observable::default(),
            random_window_percent: Observable::default(),
            hour_tolerance_sec: Observable::default(),
            max_penalty: Observable::default(),
            track_penalty: Observable::default(),
            title_penalty: Observable::default(),
            artist_penalty: Observable::default(),
            album_penalty: Observable::default(),
            energy_penalty: Observable::default(),
            is_dirty: Observable::default(),
            is_busy: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            loaded: Observable::default(),
            show_penalty_details: Observable::default(),
            save_command: Command::future(this, |rules: Rc<Self>| async move { rules.save().await }).when(this, can_save),
            revert_command: Command::future(this, |rules: Rc<Self>| async move { rules.revert().await }).when(this, can_save),
            apply_preset_command: Command::with(this, |rules: &Self, name: Option<String>| {
                if let Some(preset) = name.as_deref().and_then(RulesPreset::parse) {
                    rules.apply_preset(preset);
                }
            }),
        });
        let this = &rules.this;
        for value in rules.numbers() {
            value.changed(this, |rules, _| rules.touched());
        }
        rules.no_consecutive_slow.changed(this, |rules, _| rules.touched());
        rules
    }

    fn numbers(&self) -> [&Observable<i32>; 13] {
        [
            &self.artist_separation_min,
            &self.title_separation_min,
            &self.track_separation_min,
            &self.album_separation_min,
            &self.slow_energy_max,
            &self.random_window_percent,
            &self.hour_tolerance_sec,
            &self.max_penalty,
            &self.track_penalty,
            &self.title_penalty,
            &self.artist_penalty,
            &self.album_penalty,
            &self.energy_penalty,
        ]
    }

    fn touched(&self) {
        if !self.is_setting.get() {
            self.is_dirty.set(true);
        }
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    // ------------------------------------------------------------------ textes

    pub fn dirty_text(&self) -> &'static str {
        if self.is_dirty.get() { "NON ENREGISTRÉES" } else { "" }
    }

    /// Ce que l'ecart accepte veut dire, en une phrase.
    pub fn budget_text(&self) -> String {
        match self.max_penalty.get() {
            0 => "Règles dures : un titre qui enfreint une séparation n'est tiré qu'en dernier recours, et c'est écrit dans le rapport de génération."
                .to_owned(),
            budget => format!(
                "Écart accepté {budget} : un titre légèrement trop proche (coûts cumulés jusqu'à {budget}) peut être tiré sans assouplir les règles ; l'écart est écrit en information."
            ),
        }
    }

    /// Le prereglage en cours ; personnalise quand les valeurs ne sont celles d'aucun.
    pub fn preset(&self) -> RulesPreset {
        let costs = [
            &self.track_penalty,
            &self.title_penalty,
            &self.artist_penalty,
            &self.album_penalty,
            &self.energy_penalty,
        ]
        .map(Observable::get);
        let budget = self.max_penalty.get();
        let known = RulesPreset::CHOICES.into_iter().find(|preset| preset.budget() == Some(budget));
        known.filter(|_| costs == DEFAULT_COSTS).unwrap_or(RulesPreset::Custom)
    }

    pub fn is_strict(&self) -> bool {
        self.preset() == RulesPreset::Strict
    }

    pub fn is_balanced(&self) -> bool {
        self.preset() == RulesPreset::Balanced
    }

    pub fn is_flexible(&self) -> bool {
        self.preset() == RulesPreset::Flexible
    }

    pub fn preset_text(&self) -> String {
        match self.preset() {
            RulesPreset::Custom => "Réglage actuel : personnalisé (voir les valeurs détaillées).".to_owned(),
            preset => format!("Réglage actuel : {}.", preset.name()),
        }
    }

    pub fn override_count(&self) -> usize {
        self.categories.with(|rows| rows.iter().filter(|row| row.has_override()).count())
    }

    pub fn override_text(&self) -> String {
        match self.override_count() {
            0 => "aucune surcharge : les règles de la station s'appliquent à toutes les catégories".to_owned(),
            1 => "1 catégorie avec surcharge".to_owned(),
            count => format!("{count} catégories avec surcharge"),
        }
    }

    // ------------------------------------------------------------------ chargement

    pub async fn load(&self) {
        self.is_busy.set(true);
        match self.read().await {
            Ok((rules, mut categories, overrides)) => {
                categories.sort_by_cached_key(|category| (category.kind != ItemKind::Music, TextKey::new(&category.code)));
                self.show(&rules);
                self.saved.replace(rules);
                self.categories.replace_all(categories.into_iter().map(|category| {
                    let rule = overrides.iter().rfind(|rule| rule.category_id == category.id);
                    CategoryRuleRowViewModel::new(self.this.clone(), category, rule)
                }));
                self.is_dirty.set(false);
                self.loaded.set(true);
                let count = self.categories.len();
                let s = if count > 1 { "s" } else { "" };
                self.set_status(format!("Règles chargées : {count} catégorie{s}, {}", self.override_text()), false);
            }
            Err(error) => self.set_status(format!("Règles indisponibles : {error}"), true),
        }
        self.is_busy.set(false);
    }

    /// Tout est lu avant d'afficher : une lecture refusee ne laisse pas l'onglet a moitie change.
    async fn read(&self) -> Result<(RotationRulesDto, Vec<CategoryDto>, Vec<CategoryRuleDto>)> {
        let (store, station) = (self.store.clone(), self.station_id);
        background(async move {
            let rules = store.get_rules(station).await?;
            let categories = store.get_categories(station).await?;
            Ok::<_, Error>((rules, categories, store.get_category_rules(station).await?))
        })
        .await
    }

    fn show(&self, rules: &RotationRulesDto) {
        self.is_setting.set(true);
        self.artist_separation_min.set(rules.artist_separation_min);
        self.title_separation_min.set(rules.title_separation_min);
        self.track_separation_min.set(rules.track_separation_min);
        self.album_separation_min.set(rules.album_separation_min);
        self.no_consecutive_slow.set(rules.no_consecutive_slow);
        self.slow_energy_max.set(rules.slow_energy_max);
        self.random_window_percent.set(rules.random_window_percent);
        self.hour_tolerance_sec.set(rules.hour_tolerance_sec);
        self.max_penalty.set(rules.max_penalty);
        self.track_penalty.set(rules.track_penalty);
        self.title_penalty.set(rules.title_penalty);
        self.artist_penalty.set(rules.artist_penalty);
        self.album_penalty.set(rules.album_penalty);
        self.energy_penalty.set(rules.energy_penalty);
        self.is_setting.set(false);
    }

    fn to_dto(&self) -> RotationRulesDto {
        RotationRulesDto {
            artist_separation_min: self.artist_separation_min.get(),
            title_separation_min: self.title_separation_min.get(),
            album_separation_min: self.album_separation_min.get(),
            no_consecutive_slow: self.no_consecutive_slow.get(),
            slow_energy_max: self.slow_energy_max.get(),
            random_window_percent: self.random_window_percent.get(),
            hour_tolerance_sec: self.hour_tolerance_sec.get(),
            track_separation_min: self.track_separation_min.get(),
            max_penalty: self.max_penalty.get(),
            track_penalty: self.track_penalty.get(),
            title_penalty: self.title_penalty.get(),
            artist_penalty: self.artist_penalty.get(),
            album_penalty: self.album_penalty.get(),
            energy_penalty: self.energy_penalty.get(),
        }
    }

    // ------------------------------------------------------------------ enregistrement

    /// Les regles de la station, puis chaque surcharge modifiee ; une ligne en erreur bloque tout, avec son message.
    async fn save(&self) {
        let dto = self.to_dto();
        if self
            .numbers()
            .iter()
            .any(|value| value.get() < 0 && !std::ptr::eq(*value, &self.random_window_percent))
        {
            self.set_status("Les séparations, coûts et tolérances sont positifs ou nuls", true);
            return;
        }
        if !(1..=100).contains(&dto.random_window_percent) {
            self.set_status("La fenêtre de tirage est entre 1 et 100 %", true);
            return;
        }
        let mut to_save = Vec::new();
        for row in self.categories.to_vec().into_iter().filter(|row| row.is_dirty.get()) {
            match row.to_dto() {
                Ok(dto) => to_save.push(ToSave {
                    texts: row.texts(),
                    row,
                    dto,
                }),
                Err(error) => {
                    row.error.set(error.as_str());
                    self.set_status(error, true);
                    return;
                }
            }
        }
        self.is_busy.set(true);
        match self.write(dto, &to_save).await {
            Ok(()) => {
                // Ce qui a change pendant l'enregistrement n'est pas parti : il reste a enregistrer.
                let is_dirty =
                    self.to_dto() != *self.saved.borrow() || self.categories.with(|rows| rows.iter().any(|row| row.is_dirty.get()));
                self.is_dirty.set(is_dirty);
                let count = to_save.len();
                let s = if count > 1 { "s" } else { "" };
                self.set_status(
                    format!("Règles enregistrées ({count} surcharge{s} écrite{s}) : elles s'appliquent aux prochaines générations"),
                    false,
                );
            }
            Err(error) => self.set_status(format!("Enregistrement refusé : {error}"), true),
        }
        self.is_busy.set(false);
    }

    async fn write(&self, dto: RotationRulesDto, rows: &[ToSave]) -> Result<()> {
        if dto != *self.saved.borrow() {
            let (store, station, rules) = (self.store.clone(), self.station_id, dto.clone());
            background(async move { store.save_rules(station, &rules).await }).await?;
            self.saved.replace(dto);
        }
        for ToSave { row, texts, dto } in rows {
            let (store, rule) = (self.store.clone(), dto.clone());
            background(async move { store.save_category_rule(&rule).await }).await?;
            if row.texts() == *texts {
                row.load(Some(dto));
            }
        }
        Ok(())
    }

    async fn revert(&self) {
        let request = ConfirmRequest::destructive(
            "Abandonner les modifications des règles ?",
            "Les règles enregistrées sont rechargées.",
            "Abandonner les modifications",
        )
        .or_else("Continuer l'édition");
        if !self.dialogs.confirm(request).await {
            return;
        }
        self.load().await;
        if !self.has_error.get() {
            self.set_status("Modifications abandonnées", false);
        }
    }

    /// L'ecart accepte et les couts par defaut ; les separations ne bougent pas.
    fn apply_preset(&self, preset: RulesPreset) {
        let Some(budget) = preset.budget() else { return };
        self.track_penalty.set(DEFAULT_TRACK_PENALTY);
        self.title_penalty.set(DEFAULT_TITLE_PENALTY);
        self.artist_penalty.set(DEFAULT_ARTIST_PENALTY);
        self.album_penalty.set(DEFAULT_ALBUM_PENALTY);
        self.energy_penalty.set(DEFAULT_ENERGY_PENALTY);
        self.max_penalty.set(budget);
        self.set_status(
            format!(
                "Assouplissement « {} » choisi : « Enregistrer » pour l'appliquer aux prochaines générations",
                preset.name()
            ),
            false,
        );
    }
}

/// Fichier, titre, artiste, album, deux lents.
const DEFAULT_COSTS: [i32; 5] = [
    DEFAULT_TRACK_PENALTY,
    DEFAULT_TITLE_PENALTY,
    DEFAULT_ARTIST_PENALTY,
    DEFAULT_ALBUM_PENALTY,
    DEFAULT_ENERGY_PENALTY,
];
