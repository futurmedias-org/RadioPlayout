use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
};

use radio_contracts::{CategoryDto, ClockSlotBranchDto, ClockSlotKind, PickSourceDto, clock_conditions};
use radio_ui::{
    bindable,
    model::{Observable, Trigger},
};

use super::{
    CategoryItem, CategoryTreePickerViewModel, ClockSlotChoices, MediaItemPicker,
    media_item_picker::{air_length, item_title},
};
use crate::abstractions::LocalEvent;

/// Une plage proposee : 06:00–10:00.
pub(super) const DEFAULT_RANGE: (i32, i32) = (6 * 60, 10 * 60);

/// Un cas d'un creneau « Condition » dans le volet de l'editeur d'horloges : jours coches (lundi d'abord), plage « de 06:30 à 09:15 » (fin exclue, « Toute la
/// journée », plage qui passe minuit), contenu (element fixe, titre tire dans une categorie, ou rien). Le dernier cas est « Sinon » : toujours vrai, seul
/// son contenu se choisit. La regle est celle du contrat, partagee avec le serveur.
pub struct ClockBranchViewModel {
    this: Weak<Self>,
    is_otherwise: bool,
    /// Libelle des lignes que le cas produit, venu du serveur et rendu tel quel.
    label: Option<String>,
    /// Les filtres (annees, energie…) restent tant que la categorie ne change pas.
    source: RefCell<Option<PickSourceDto>>,
    choices: RefCell<Rc<ClockSlotChoices>>,
    category_picker: OnceCell<Rc<CategoryTreePickerViewModel>>,
    /// Plage reprise quand « Toute la journée » est decochee.
    last_range: Cell<(i32, i32)>,
    // Un champ refuse ou reecrit sa saisie : il relit sa valeur.
    from_kept: Trigger,
    to_kept: Trigger,
    all_day_kept: Trigger,
    content_kept: Trigger,

    /// Un champ du cas a change : le creneau le dit a l'editeur.
    pub edited: LocalEvent<()>,
    pub days: Vec<Rc<BranchDay>>,
    pub picker: Rc<MediaItemPicker>,
    pub days_mask: Observable<i32>,
    pub from_minute: Observable<i32>,
    pub to_minute: Observable<i32>,
    /// Element fixe, titre tire, ou rien.
    pub content: Observable<Option<ClockSlotKind>>,
    pub category: Observable<Option<CategoryDto>>,
    pub media_item_id: Observable<Option<i64>>,
    pub media_title: Observable<String>,
    pub media_duration_ms: Observable<Option<i32>>,
    /// Pourquoi la derniere saisie d'heure du cas a ete refusee ; vide sinon.
    pub input_problem: Observable<String>,

    // Place dans le creneau et resultat du jugement, poses par l'editeur a chaque recompte.
    pub index: Observable<usize>,
    pub can_move_up: Observable<bool>,
    pub can_move_down: Observable<bool>,
    pub hits: Observable<i32>,
    pub judged_ms: Observable<i32>,
    /// Le cas est celui que l'apercu retient.
    pub is_previewed: Observable<bool>,
}

bindable!(ClockBranchViewModel {
    is_otherwise,
    fn is_case,
    days,
    picker,
    fn category_picker,
    fn category_button_text,
    fn category,
    fn has_no_day,
    fn has_empty_range,
    fn crosses_midnight,
    fn is_all_day = set_is_all_day,
    fn from_text = set_from_text,
    fn to_text = set_to_text,
    input_problem,
    fn has_input_problem,
    fn title,
    fn move_up_name,
    fn move_down_name,
    fn duplicate_name,
    fn remove_name,
    fn from_name,
    fn to_name,
    fn is_item = set_is_item,
    fn is_pick = set_is_pick,
    fn is_nothing = set_is_nothing,
    fn has_item,
    fn item_text,
    fn content_text,
    fn description,
    fn reach_text,
    fn is_never_reached,
    fn never_text,
    can_move_up,
    can_move_down,
    is_previewed
});

impl ClockBranchViewModel {
    /// Message pendant la saisie : aucun jour coche.
    pub const NO_DAY_TEXT: &str = "Cochez au moins un jour.";
    /// Message pendant la saisie : plage vide.
    pub const EMPTY_RANGE_TEXT: &str = "La fin doit différer du début.";
    /// Lundi d'abord, comme la grille (0 : dimanche).
    pub const WEEK_ORDER: [i32; 7] = [1, 2, 3, 4, 5, 6, 0];

    pub fn new(dto: &ClockSlotBranchDto, is_otherwise: bool, category: Option<CategoryDto>) -> Rc<Self> {
        let days_mask = if is_otherwise { clock_conditions::ALL_DAYS } else { dto.days_mask };
        let from_minute = if is_otherwise { 0 } else { dto.from_minute };
        let to_minute = if is_otherwise || dto.to_minute == 0 {
            clock_conditions::DAY_MINUTES
        } else {
            dto.to_minute
        };
        let branch = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            is_otherwise,
            label: dto.label.clone(),
            source: RefCell::new(dto.source.clone()),
            choices: RefCell::default(),
            category_picker: OnceCell::new(),
            last_range: Cell::new(DEFAULT_RANGE),
            from_kept: Trigger::default(),
            to_kept: Trigger::default(),
            all_day_kept: Trigger::default(),
            content_kept: Trigger::default(),
            edited: LocalEvent::new(),
            days: Self::WEEK_ORDER
                .map(|day| BranchDay::new(day, days_mask & (1 << day) != 0))
                .into_iter()
                .collect(),
            picker: MediaItemPicker::new(),
            days_mask: Observable::new(days_mask),
            from_minute: Observable::new(from_minute),
            to_minute: Observable::new(to_minute),
            content: Observable::new(dto.kind.filter(|kind| matches!(kind, ClockSlotKind::Item | ClockSlotKind::Pick))),
            category: Observable::new(category),
            media_item_id: Observable::new(dto.media_item_id),
            media_title: Observable::default(),
            media_duration_ms: Observable::default(),
            input_problem: Observable::default(),
            index: Observable::default(),
            can_move_up: Observable::default(),
            can_move_down: Observable::default(),
            hits: Observable::new(-1),
            judged_ms: Observable::default(),
            is_previewed: Observable::default(),
        });
        if !branch.is_all_day() {
            branch.last_range.set((from_minute, to_minute));
        }
        branch.follow();
        branch
    }

    fn follow(&self) {
        let this = &self.this;
        self.picker.picked.on(this, |branch, item| {
            branch.media_title.set(item_title(item));
            branch.media_duration_ms.set(air_length(item));
            branch.media_item_id.set(item.id());
        });
        for day in &self.days {
            day.is_checked.changed(this, |branch, _| {
                let mask = branch
                    .days
                    .iter()
                    .filter(|day| day.is_checked.get())
                    .map(|day| 1 << day.day)
                    .sum::<i32>();
                branch.days_mask.set(mask);
            });
        }
        self.days_mask.changed(this, |branch, mask| {
            for day in &branch.days {
                day.is_checked.set(mask & (1 << day.day) != 0);
            }
            branch.edited.raise(&());
        });
        self.from_minute.changed(this, |branch, _| branch.edited.raise(&()));
        self.to_minute.changed(this, |branch, _| branch.edited.raise(&()));
        self.content.changed(this, |branch, content| {
            if *content != Some(ClockSlotKind::Item) {
                branch.picker.close();
            }
            branch.edited.raise(&());
        });
        self.category.changed(this, |branch, category| {
            let source = category
                .as_ref()
                .map(|category| source_of(category, branch.source.borrow().as_ref()));
            branch.source.replace(source);
            branch.edited.raise(&());
        });
        self.media_item_id.changed(this, |branch, _| branch.edited.raise(&()));
    }

    pub fn is_otherwise(&self) -> bool {
        self.is_otherwise
    }

    pub fn is_case(&self) -> bool {
        !self.is_otherwise
    }

    pub fn source(&self) -> Option<PickSourceDto> {
        self.source.borrow().clone()
    }

    /// Listes de choix de l'editeur, partagees par les creneaux et leurs cas.
    pub fn choices(&self) -> Rc<ClockSlotChoices> {
        self.choices.borrow().clone()
    }

    pub(super) fn set_choices(&self, choices: Rc<ClockSlotChoices>) {
        self.choices.replace(choices);
    }

    /// Choix de la categorie d'un cas « Titre tiré » : le meme arbre que le creneau.
    pub fn category_picker(&self) -> Rc<CategoryTreePickerViewModel> {
        self.category_picker
            .get_or_init(|| {
                let (source, current, set) = (self.this.clone(), self.this.clone(), self.this.clone());
                CategoryTreePickerViewModel::for_choice(
                    move || source.upgrade().map(|branch| branch.choices().categories.get()).unwrap_or_default(),
                    move || current.upgrade()?.category.get(),
                    move |category| {
                        if let Some(branch) = set.upgrade() {
                            branch.category.set(category.clone());
                        }
                    },
                )
            })
            .clone()
    }

    /// Ce que montre le bouton du choix : « HIT · Genres › Hits », ou l'invitation a choisir.
    pub fn category_button_text(&self) -> String {
        choice_text(&self.category, &self.choices())
    }

    fn category(&self) -> Option<Rc<CategoryItem>> {
        category_item(&self.category, &self.choices())
    }

    // ------------------------------------------------------------------ jours et plage

    pub fn has_no_day(&self) -> bool {
        !self.is_otherwise && self.days_mask.get() == 0
    }

    pub fn has_empty_range(&self) -> bool {
        !self.is_otherwise && self.from_minute.get() == self.to_minute.get()
    }

    /// La plage passe minuit : elle appartient au jour ou elle commence.
    pub fn crosses_midnight(&self) -> bool {
        !self.is_otherwise && self.to_minute.get() < self.from_minute.get()
    }

    fn range(&self) -> (i32, i32) {
        (self.from_minute.get(), self.to_minute.get())
    }

    fn set_range(&self, (from, to): (i32, i32)) {
        self.from_minute.set(from);
        self.to_minute.set(to);
    }

    /// « Toute la journée » : de 00:00 a minuit ; decochee, la plage d'avant revient (06:00–10:00 a defaut).
    pub fn is_all_day(&self) -> bool {
        self.all_day_kept.track();
        self.range() == ALL_DAY
    }

    pub fn set_is_all_day(&self, value: bool) {
        if self.is_otherwise || value == self.is_all_day() {
            self.all_day_kept.raise();
        } else if value {
            self.last_range.set(self.range());
            self.set_range(ALL_DAY);
        } else {
            let (from, to) = self.last_range.get();
            let is_usable = from != to && (from, to) != ALL_DAY;
            self.set_range(if is_usable { (from, to) } else { DEFAULT_RANGE });
        }
    }

    /// Debut « 06:30 » ; accepte « 6:30 », « 06h30 », « 0630 », « 6 ». La vue l'applique a la sortie du champ ou a Entree, jamais a chaque frappe. Une saisie
    /// refusee laisse la valeur d'avant, le champ la reprend et [`input_problem`](Self::input_problem) dit pourquoi.
    pub fn from_text(&self) -> String {
        self.from_kept.track();
        clock_conditions::time(self.from_minute.get())
    }

    pub fn set_from_text(&self, value: String) {
        match parse_time(&value).filter(|minute| *minute < clock_conditions::DAY_MINUTES) {
            Some(minute) => {
                self.input_problem.set("");
                self.from_minute.set(minute);
            }
            None => {
                self.input_problem
                    .set(refusal(&value, "le début", &self.from_text(), "de 00:00 à 23:59"));
            }
        }
        self.from_kept.raise();
    }

    /// Fin (exclue) « 09:15 » ; « 00:00 » (ou « 24:00 ») vaut minuit en fin de journee.
    pub fn to_text(&self) -> String {
        self.to_kept.track();
        clock_conditions::time(self.to_minute.get())
    }

    pub fn set_to_text(&self, value: String) {
        match parse_time(&value) {
            Some(minute) => {
                self.input_problem.set("");
                self.to_minute.set(if minute == 0 { clock_conditions::DAY_MINUTES } else { minute });
            }
            None => {
                self.input_problem
                    .set(refusal(&value, "la fin", &self.to_text(), "de 00:00 à 24:00"));
            }
        }
        self.to_kept.raise();
    }

    pub fn has_input_problem(&self) -> bool {
        self.input_problem.with(|problem| !problem.is_empty())
    }

    // ------------------------------------------------------------------ noms lus par un lecteur d'ecran

    /// « Cas 1 », « Cas 2 »… ; « Sinon » pour le dernier.
    pub fn title(&self) -> String {
        if self.is_otherwise {
            "Sinon".to_owned()
        } else {
            format!("Cas {}", self.index.get() + 1)
        }
    }

    fn named(&self, action: &str) -> String {
        format!("{action} {}", self.title().to_lowercase())
    }

    pub fn move_up_name(&self) -> String {
        self.named("Monter le")
    }

    pub fn move_down_name(&self) -> String {
        self.named("Descendre le")
    }

    pub fn duplicate_name(&self) -> String {
        self.named("Dupliquer le")
    }

    pub fn remove_name(&self) -> String {
        self.named("Retirer le")
    }

    pub fn from_name(&self) -> String {
        self.named("Début du")
    }

    pub fn to_name(&self) -> String {
        self.named("Fin du")
    }

    // ------------------------------------------------------------------ contenu

    /// Trois boutons a bascule, un seul vrai a la fois : un faux venu de la vue ne change rien.
    fn is_content(&self, content: Option<ClockSlotKind>) -> bool {
        self.content_kept.track();
        self.content.get() == content
    }

    fn choose_content(&self, chosen: bool, content: Option<ClockSlotKind>) {
        if chosen {
            self.content.set(content);
        } else {
            self.content_kept.raise();
        }
    }

    pub fn is_item(&self) -> bool {
        self.is_content(Some(ClockSlotKind::Item))
    }

    pub fn set_is_item(&self, value: bool) {
        self.choose_content(value, Some(ClockSlotKind::Item));
    }

    pub fn is_pick(&self) -> bool {
        self.is_content(Some(ClockSlotKind::Pick))
    }

    pub fn set_is_pick(&self, value: bool) {
        self.choose_content(value, Some(ClockSlotKind::Pick));
    }

    pub fn is_nothing(&self) -> bool {
        self.is_content(None)
    }

    pub fn set_is_nothing(&self, value: bool) {
        self.choose_content(value, None);
    }

    pub fn has_item(&self) -> bool {
        self.media_item_id.get().is_some()
    }

    pub fn item_text(&self) -> String {
        item_text(&self.media_item_id, &self.media_title)
    }

    /// Ce que le cas donne : le titre de l'element, le code de la categorie, ou « rien ».
    pub fn content_text(&self) -> String {
        match self.content.get() {
            Some(ClockSlotKind::Item) if self.has_item() => self.item_text(),
            Some(ClockSlotKind::Item) => "élément à choisir".to_owned(),
            Some(ClockSlotKind::Pick) => self.category.with(|category| match category {
                Some(category) => format!("un titre de {}", category.code),
                None => "catégorie à choisir".to_owned(),
            }),
            _ => "rien".to_owned(),
        }
    }

    /// « lun–ven 06:30–09:15 : Jingle A », « sinon : rien ».
    pub fn description(&self) -> String {
        format!("{} : {}", clock_conditions::describe_branch(&self.to_dto()), self.content_text())
    }

    // ------------------------------------------------------------------ jugement

    /// Heures de la semaine ou le cas est retenu : « s'applique à 15 heures sur 168 » ; « Sinon » : « le reste : 113 heures sur 168 ».
    pub fn reach_text(&self) -> String {
        let hits = self.hits.get();
        if hits < 0 {
            return String::new();
        }
        let hours = format!("{hits} heure{} sur 168", if hits > 1 { "s" } else { "" });
        if self.is_otherwise {
            format!("le reste : {hours}")
        } else {
            format!("s'applique à {hours}")
        }
    }

    /// Un cas qui ne s'applique a aucune heure de la semaine, jugee a la position du creneau.
    pub fn is_never_reached(&self) -> bool {
        !self.is_otherwise && self.hits.get() == 0
    }

    pub fn never_text(&self) -> String {
        format!("jamais atteint à {}", clock_conditions::offset(self.judged_ms.get()))
    }

    pub fn set_item_info(&self, id: i64, title: &str, duration_ms: Option<i32>) {
        if self.media_item_id.get() == Some(id) {
            self.media_title.set(title);
            self.media_duration_ms.set(duration_ms);
        }
    }

    /// Le cas tel qu'il s'envoie : le contenu ne garde que ce que sa nature utilise.
    pub fn to_dto(&self) -> ClockSlotBranchDto {
        let kind = self.content.get();
        // Une propriete calculee suit ainsi la source, qui change avec la categorie.
        self.category.with(|_| ());
        ClockSlotBranchDto {
            days_mask: self.days_mask.get(),
            from_minute: self.from_minute.get(),
            to_minute: self.to_minute.get(),
            kind,
            media_item_id: self.media_item_id.get().filter(|_| kind == Some(ClockSlotKind::Item)),
            source: self.source().filter(|_| kind == Some(ClockSlotKind::Pick)),
            label: self.label.clone(),
        }
    }

    /// Copie du cas : meme contenu, meme plage ; jamais un « Sinon ».
    pub fn copy(&self) -> Rc<Self> {
        let copy = Self::new(&self.to_dto(), false, self.category.get());
        copy.media_title.set(self.media_title.get());
        copy.media_duration_ms.set(self.media_duration_ms.get());
        copy
    }
}

const ALL_DAY: (i32, i32) = (0, clock_conditions::DAY_MINUTES);

fn refusal(typed: &str, what: &str, kept: &str, range: &str) -> String {
    match typed.trim() {
        "" => format!("Heure vide : {what} reste {kept}."),
        typed => format!("« {typed} » n'est pas une heure {range} : {what} reste {kept}."),
    }
}

/// « 6:30 », « 06h30 », « 18 h 30 », « 0630 », « 630 », « 6 », « 24:00 » → minutes depuis minuit (0 a 1440) ; les espaces ne comptent pas.
pub fn parse_time(text: &str) -> Option<i32> {
    let mut text: String = text
        .chars()
        .filter(|c| !c.is_whitespace())
        .map(|c| if matches!(c, 'h' | 'H' | '.') { ':' } else { c })
        .collect();
    if text.ends_with(':') {
        text += "00";
    }
    let number = |part: &str| part.bytes().all(|b| b.is_ascii_digit()).then(|| part.parse::<i32>().ok())?;
    let (hours, minutes) = match text.split_once(':') {
        Some((hours, minutes)) if minutes.len() == 2 => (number(hours)?, number(minutes)?),
        Some(_) => return None,
        None => match (number(&text)?, text.len()) {
            (hours, ..=2) => (hours, 0),
            (both, 3..=4) => (both / 100, both % 100),
            _ => return None,
        },
    };
    (minutes <= 59 && (hours < 24 || (hours == 24 && minutes == 0))).then_some(hours * 60 + minutes)
}

/// La source d'une categorie choisie : la meme, avec ses filtres, si la categorie n'a pas change.
pub(super) fn source_of(category: &CategoryDto, current: Option<&PickSourceDto>) -> PickSourceDto {
    match current {
        Some(source) if source.category_id == Some(category.id) => source.clone(),
        _ => PickSourceDto {
            category_id: Some(category.id),
            ..PickSourceDto::default()
        },
    }
}

pub(super) fn choice_text(category: &Observable<Option<CategoryDto>>, choices: &ClockSlotChoices) -> String {
    category.with(|category| {
        choices
            .categories
            .with(|all| CategoryTreePickerViewModel::choice_text(category.as_ref(), all))
    })
}

pub(super) fn category_item(category: &Observable<Option<CategoryDto>>, choices: &ClockSlotChoices) -> Option<Rc<CategoryItem>> {
    let category = category.get()?;
    Some(choices.categories.with(|all| CategoryItem::new(category, all)))
}

pub(super) fn item_text(id: &Observable<Option<i64>>, title: &Observable<String>) -> String {
    match id.get() {
        None => "Choisir un élément…".to_owned(),
        Some(id) => match title.get() {
            title if title.is_empty() => format!("élément #{id}"),
            title => title,
        },
    }
}

/// Un jour du cas, en bascule : « lun » (lundi).
#[derive(Debug)]
pub struct BranchDay {
    /// 0 : dimanche.
    pub day: i32,
    pub is_checked: Observable<bool>,
}

bindable!(BranchDay { day, fn short, fn name, is_checked });

pub(super) const DAY_NAMES: [&str; 7] = ["dimanche", "lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi"];

impl BranchDay {
    fn new(day: i32, is_checked: bool) -> Rc<Self> {
        Rc::new(Self {
            day,
            is_checked: Observable::new(is_checked),
        })
    }

    pub fn short(&self) -> &'static str {
        &self.name()[..3]
    }

    pub fn name(&self) -> &'static str {
        DAY_NAMES[self.day as usize]
    }
}

/// Jour de l'apercu des creneaux Condition (« lundi »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewDayChoice {
    pub day: i32,
    pub label: &'static str,
}

bindable!(record PreviewDayChoice { day, label });

/// Heure de l'apercu des creneaux Condition (« 08:00 »).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewHourChoice {
    pub hour: i32,
    pub label: String,
}

bindable!(record PreviewHourChoice { hour, label });
