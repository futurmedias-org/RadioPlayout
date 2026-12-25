use std::{
    cell::{Cell, OnceCell, RefCell},
    rc::{Rc, Weak},
    time::Duration,
};

use radio_contracts::{
    CategoryDto, ClockSlotBranchDto, ClockSlotDto, ClockSlotKind, PickSourceDto, clock_conditions, text, voice_slot_rules,
};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};

use crate::{
    abstractions::LocalEvent,
    view_models::{
        CategoryItem, CategoryTreePickerViewModel, ClockBranchViewModel, LogListItem, MediaItemPicker, MediaItemRow, MediaItemSearcher,
        SequenceChoice,
        clock_branch_view_model::{DEFAULT_RANGE, category_item, choice_text, item_text, source_of},
        clock_planner::{self, ClockKindInfo, SlotPlan, time},
        media_item_picker::{air_length, item_title},
    },
};

/// Du lundi au vendredi.
const WEEK_DAYS: i32 = 0b011_1110;
/// Borne d'une heure tapee.
const LAST_OFFSET_MS: i32 = 24 * clock_planner::HOUR_MS;

/// Listes de choix du volet d'un creneau : une instance par editeur d'horloges, partagee par tous ses creneaux.
#[derive(Debug)]
pub struct ClockSlotChoices {
    pub categories: Observable<Vec<CategoryDto>>,
    /// « Aucune séquence » en tete.
    pub sequences: ObservableList<Rc<SequenceChoice>>,
    pub screen_lists: ObservableList<Rc<LogListItem>>,
    /// Natures proposees : les neuf, puis « Condition », grisee face a un serveur de moins de 1.30.
    pub kinds: ObservableList<Rc<ClockKindInfo>>,
}

bindable!(ClockSlotChoices {
    sequences,
    screen_lists,
    kinds
});

impl Default for ClockSlotChoices {
    fn default() -> Self {
        Self {
            categories: Observable::default(),
            sequences: ObservableList::new(),
            screen_lists: ObservableList::new(),
            kinds: clock_planner::kinds_for(false, true).into_iter().map(Rc::new).collect(),
        }
    }
}

/// Ce que l'editeur prete a ses creneaux.
#[derive(Clone)]
pub struct SlotTools {
    /// Sans mediatheque : la recherche le dit.
    pub searcher: Option<MediaItemSearcher>,
    pub search_delay: Duration,
    pub choices: Rc<ClockSlotChoices>,
}

impl Default for SlotTools {
    fn default() -> Self {
        Self {
            searcher: None,
            search_delay: MediaItemPicker::DEFAULT_DELAY,
            choices: Rc::default(),
        }
    }
}

/// Ce qu'un champ modifiable vient de changer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotEdit {
    /// L'element, la categorie, la nature ou les cas : la mediatheque a peut-etre quelque chose a en dire.
    Content,
    Other,
}

/// Un creneau d'horloge. Il se lit dans la liste (depart, nature, libelle et source, heure dite, duree, ecart) et s'edite dans le volet de droite. Porte aussi
/// le resultat du compteur de temps.
pub struct ClockSlotViewModel {
    this: Weak<Self>,
    /// Identifiant serveur (0 : nouveau creneau ou copie).
    id: i32,
    tools: SlotTools,
    /// Les filtres (annees, energie…) sont conserves tant que la categorie ne change pas.
    source: RefCell<PickSourceDto>,
    /// Liste du DTO, gardee meme si elle n'est pas connue du poste : rien n'est perdu a l'enregistrement.
    screen_list_id: Cell<Option<i32>>,
    category_picker: OnceCell<Rc<CategoryTreePickerViewModel>>,
    /// Cible de la liste de l'horloge : une heure dite au-dela se dit des la sortie du champ.
    target_ms: Cell<i32>,
    // Un champ refuse ou reecrit sa saisie : il relit sa valeur.
    kind_kept: Trigger,
    timing_kept: Trigger,
    offset_kept: Trigger,
    fill_until_kept: Trigger,
    max_items_kept: Trigger,
    block_kept: Trigger,
    duration_kept: Trigger,

    /// Un champ modifiable a change : l'editeur marque l'horloge modifiee et recompte le temps.
    pub edited: LocalEvent<SlotEdit>,
    pub kind: Observable<ClockSlotKind>,
    pub label: Observable<String>,
    pub category: Observable<Option<CategoryDto>>,
    pub template: Observable<Rc<SequenceChoice>>,
    pub media_item_id: Observable<Option<i64>>,
    pub media_title: Observable<String>,
    pub media_duration_ms: Observable<Option<i32>>,
    pub offset_ms: Observable<i32>,
    pub timing: Observable<i32>,
    pub fill_until_ms: Observable<Option<i32>>,
    pub max_items: Observable<Option<i32>>,
    pub block: Observable<i32>,
    /// Creneau Ecran : la liste separee dont l'heure est recopiee ici.
    pub screen_list: Observable<Option<Rc<LogListItem>>>,
    /// Creneau Voice track : duree prevue de la voix, sinon 20 s.
    pub duration_ms: Observable<Option<i32>>,
    /// Cas du creneau Condition, dans l'ordre ; le dernier est toujours « Sinon ». Gardes si la nature change.
    pub branches: ObservableList<Rc<ClockBranchViewModel>>,
    /// Pourquoi la derniere saisie du volet a ete refusee ; vide sinon.
    pub input_problem: Observable<String>,

    // Resultat du compteur de temps.
    pub index: Observable<usize>,
    pub start_ms: Observable<i32>,
    pub end_ms: Observable<i32>,
    pub planned_ms: Observable<i32>,
    pub is_estimated: Observable<bool>,
    pub gap_ms: Observable<i32>,
    /// Position jugee d'une condition (ms depuis le top).
    pub judged_ms: Observable<i32>,
    /// Depart estime assez loin de la position jugee pour changer de cas a au moins une heure de la semaine.
    pub has_drift: Observable<bool>,
    /// Un cas (pas « Sinon ») ne s'applique a aucune heure de la semaine.
    pub has_unreached_case: Observable<bool>,

    /// Choix d'un element fixe, en ligne dans le volet.
    pub item_picker: Rc<MediaItemPicker>,
    pub open_item_picker_command: Command,
    pub close_item_picker_command: Command,
    pub pick_item_command: Command,
    pub add_branch_command: Command,
    pub duplicate_branch_command: Command,
    pub remove_branch_command: Command,
    pub move_branch_up_command: Command,
    pub move_branch_down_command: Command,
}

bindable!(ClockSlotViewModel {
    label,
    fn kind_choice = set_kind_choice,
    fn kind_label,
    fn kind_short,
    fn kind_help,
    fn brush_key,
    fn color_hex,
    fn choices,
    fn category_picker,
    fn category_button_text,
    fn category,
    fn template_choice = set_template_choice,
    fn screen_list_choice = set_screen_list_choice,
    fn screen_list_text,
    fn is_marker,
    fn shows_source,
    fn shows_template,
    fn shows_item,
    fn shows_offset,
    fn shows_fill_until,
    fn shows_max_items,
    fn shows_block,
    fn shows_list,
    fn shows_duration,
    fn shows_chained,
    fn max_items_unit,
    fn has_item,
    fn number,
    branches,
    fn shows_branches,
    fn is_newer_kind,
    fn is_editable,
    fn can_add_branch,
    fn judged_text,
    has_drift,
    fn drift_text,
    fn shows_condition_pill,
    fn condition_tone,
    fn condition_text,
    fn is_chained = set_is_chained,
    fn is_hard = set_is_hard,
    fn is_soft = set_is_soft,
    fn start_text,
    fn end_text,
    fn range_text,
    fn planned_text,
    fn has_gap,
    fn is_overrun,
    fn gap_text,
    fn timing_text,
    fn item_text,
    fn headline,
    fn source_text,
    fn summary,
    fn offset_text = set_offset_text,
    fn fill_until_text = set_fill_until_text,
    fn max_items_text = set_max_items_text,
    fn block_text = set_block_text,
    fn duration_text = set_duration_text,
    fn duration_hint,
    input_problem,
    fn has_input_problem,
    fn is_picking_item = set_is_picking_item,
    fn item_search = set_item_search,
    fn item_search_status,
    fn item_results,
    open_item_picker_command,
    close_item_picker_command,
    pick_item_command,
    add_branch_command,
    duplicate_branch_command,
    remove_branch_command,
    move_branch_up_command,
    move_branch_down_command
});

type Case = Option<Rc<ClockBranchViewModel>>;

impl ClockSlotViewModel {
    pub fn new(
        dto: &ClockSlotDto,
        category: Option<CategoryDto>,
        template: Rc<SequenceChoice>,
        screen_list: Option<Rc<LogListItem>>,
        tools: SlotTools,
    ) -> Rc<Self> {
        let on_case = |this: &Weak<Self>, act: fn(&Self, &Rc<ClockBranchViewModel>)| {
            Command::with(this, move |slot: &Self, case: Case| {
                if let Some(case) = case {
                    act(slot, &case);
                }
            })
        };
        let slot = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            id: dto.id,
            source: RefCell::new(dto.source.clone()),
            screen_list_id: Cell::new(dto.log_list_id),
            category_picker: OnceCell::new(),
            target_ms: Cell::new(clock_planner::HOUR_MS),
            kind_kept: Trigger::default(),
            timing_kept: Trigger::default(),
            offset_kept: Trigger::default(),
            fill_until_kept: Trigger::default(),
            max_items_kept: Trigger::default(),
            block_kept: Trigger::default(),
            duration_kept: Trigger::default(),
            edited: LocalEvent::new(),
            kind: Observable::new(dto.kind),
            label: Observable::new(dto.label.clone().unwrap_or_default()),
            category: Observable::new(category),
            template: Observable::new(template),
            media_item_id: Observable::new(dto.media_item_id),
            media_title: Observable::default(),
            media_duration_ms: Observable::default(),
            offset_ms: Observable::new(dto.offset_ms),
            timing: Observable::new(dto.timing),
            fill_until_ms: Observable::new(dto.fill_until_ms),
            max_items: Observable::new(dto.max_items),
            block: Observable::new(dto.block.max(1)),
            screen_list: Observable::new(screen_list),
            duration_ms: Observable::new(dto.duration_ms),
            branches: ObservableList::new(),
            input_problem: Observable::default(),
            index: Observable::default(),
            start_ms: Observable::default(),
            end_ms: Observable::default(),
            planned_ms: Observable::default(),
            is_estimated: Observable::default(),
            gap_ms: Observable::default(),
            judged_ms: Observable::default(),
            has_drift: Observable::default(),
            has_unreached_case: Observable::default(),
            item_picker: MediaItemPicker::new(),
            open_item_picker_command: Command::new(this, |slot: &Self| slot.item_picker.open()),
            close_item_picker_command: Command::new(this, |slot: &Self| slot.item_picker.close()),
            pick_item_command: Command::with(this, |slot: &Self, item: Option<Rc<MediaItemRow>>| {
                if let Some(item) = item {
                    slot.item_picker.pick(&item);
                }
            }),
            add_branch_command: Command::new(this, Self::add_branch),
            duplicate_branch_command: on_case(this, Self::duplicate_branch),
            remove_branch_command: on_case(this, Self::remove_branch),
            move_branch_up_command: on_case(this, |slot, case| slot.move_branch(case, -1)),
            move_branch_down_command: on_case(this, |slot, case| slot.move_branch(case, 1)),
            tools,
        });
        slot.item_picker.set_searcher(slot.tools.searcher.clone());
        slot.item_picker.delay.set(slot.tools.search_delay);
        slot.load_branches(dto);
        slot.follow();
        slot
    }

    fn follow(&self) {
        let this = &self.this;
        self.item_picker.picked.on(this, |slot, item| {
            slot.media_title.set(item_title(item));
            slot.media_duration_ms.set(air_length(item));
            slot.media_item_id.set(item.id());
        });
        self.kind.changed(this, |slot, kind| {
            if *kind == ClockSlotKind::Marker && slot.timing.get() == 0 {
                slot.timing.set(1);
            }
            if *kind == ClockSlotKind::AutoHook && slot.max_items.get().is_none() {
                slot.max_items.set(clock_planner::DEFAULT_HOOKS);
            }
            if *kind != ClockSlotKind::Item {
                slot.item_picker.is_open.set(false);
            }
            if *kind == ClockSlotKind::Condition {
                slot.seed_branches();
            }
            slot.edited.raise(&SlotEdit::Content);
        });
        self.category.changed(this, |slot, category| {
            let source = category.as_ref().map(|category| source_of(category, Some(&slot.source.borrow())));
            slot.source.replace(source.unwrap_or_default());
            slot.edited.raise(&SlotEdit::Content);
        });
        self.media_item_id.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Content));
        self.screen_list.changed(this, |slot, list| {
            if let Some(list) = list {
                slot.screen_list_id.set(Some(list.0.id));
            }
            slot.edited.raise(&SlotEdit::Other);
        });
        self.label.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.template.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.offset_ms.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.timing.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.fill_until_ms.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.max_items.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.block.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
        self.duration_ms.changed(this, |slot, _| slot.edited.raise(&SlotEdit::Other));
    }

    pub fn id(&self) -> i32 {
        self.id
    }

    pub fn source(&self) -> PickSourceDto {
        self.source.borrow().clone()
    }

    pub fn screen_list_id(&self) -> Option<i32> {
        self.screen_list_id.get()
    }

    /// La liste de l'ecran : celle qui est choisie, sinon celle du DTO.
    pub fn list_id(&self) -> Option<i32> {
        self.screen_list
            .with(|list| list.as_ref().map(|list| list.0.id))
            .or(self.screen_list_id.get())
    }

    /// Listes de choix du volet, lues sur le creneau affiche : la liste et le choix partent ensemble quand la vue se detache.
    pub fn choices(&self) -> Rc<ClockSlotChoices> {
        self.tools.choices.clone()
    }

    pub(super) fn set_target_ms(&self, target_ms: i32) {
        self.target_ms.set(target_ms);
    }

    // ------------------------------------------------------------------ choix du volet

    // Ces listes deroulantes n'ont pas d'entree « aucune » : un null qui en vient (liste videe ou relue, vue detachee) n'est jamais une decision de l'operateur.

    /// Nature choisie dans la liste. Une entree grisee, ou un creneau d'une nature plus recente que ce poste : rien ne change.
    pub fn kind_choice(&self) -> Rc<ClockKindInfo> {
        self.kind_kept.track();
        let kind = self.kind.get();
        let listed = self
            .tools
            .choices
            .kinds
            .with(|kinds| kinds.iter().find(|k| k.kind == kind).cloned());
        listed.unwrap_or_else(|| Rc::new(self.kind_info()))
    }

    pub fn set_kind_choice(&self, value: Option<Rc<ClockKindInfo>>) {
        let Some(value) = value.filter(|_| !self.is_newer_kind()) else {
            return;
        };
        if value.is_available() {
            self.kind.set(value.kind);
        } else {
            self.kind_kept.raise();
        }
    }

    /// La liste des natures a ete refaite : la liste du volet relit la nature.
    pub(super) fn refresh_kind_choice(&self) {
        self.kind_kept.raise();
    }

    /// Choix de la categorie d'un « titre tiré » ou d'un remplissage : l'arbre des categories, relu a chaque ouverture. Il ne rend jamais « aucune ».
    pub fn category_picker(&self) -> Rc<CategoryTreePickerViewModel> {
        self.category_picker
            .get_or_init(|| {
                let (current, set, choices) = (self.this.clone(), self.this.clone(), self.choices());
                CategoryTreePickerViewModel::for_choice(
                    move || choices.categories.get(),
                    move || current.upgrade()?.category.get(),
                    move |category| {
                        if let Some(slot) = set.upgrade() {
                            slot.category.set(category.clone());
                        }
                    },
                )
            })
            .clone()
    }

    /// Ce que montre le bouton du choix : « HIT · Genres › Hits », ou l'invitation a choisir.
    pub fn category_button_text(&self) -> String {
        choice_text(&self.category, &self.tools.choices)
    }

    fn category(&self) -> Option<Rc<CategoryItem>> {
        category_item(&self.category, &self.tools.choices)
    }

    pub fn template_choice(&self) -> Rc<SequenceChoice> {
        self.template.get()
    }

    pub fn set_template_choice(&self, value: Option<Rc<SequenceChoice>>) {
        if let Some(value) = value {
            self.template.set(value);
        }
    }

    pub fn screen_list_choice(&self) -> Option<Rc<LogListItem>> {
        self.screen_list.get()
    }

    pub fn set_screen_list_choice(&self, value: Option<Rc<LogListItem>>) {
        if value.is_some() {
            self.screen_list.set(value);
        }
    }

    pub fn screen_list_text(&self) -> String {
        self.screen_list.with(|list| match (list, self.screen_list_id.get()) {
            (Some(list), _) => list.0.name.clone(),
            (None, Some(id)) => format!("liste #{id}"),
            (None, None) => "Choisir l'écran…".to_owned(),
        })
    }

    // ------------------------------------------------------------------ nature

    pub fn kind_info(&self) -> ClockKindInfo {
        clock_planner::info(self.kind.get())
    }

    pub fn kind_label(&self) -> &'static str {
        self.kind_info().label
    }

    pub fn kind_short(&self) -> &'static str {
        self.kind_info().short
    }

    pub fn kind_help(&self) -> &'static str {
        self.kind_info().help
    }

    pub fn brush_key(&self) -> &'static str {
        self.kind_info().brush_key
    }

    /// Couleur de la categorie pour un tirage ou un remplissage ; sinon la vue prend la couleur de la nature.
    pub fn color_hex(&self) -> Option<String> {
        if self.shows_source() {
            self.category.with(|category| category.as_ref()?.color.clone())
        } else {
            None
        }
    }

    fn is(&self, kind: ClockSlotKind) -> bool {
        self.kind.get() == kind
    }

    pub fn is_marker(&self) -> bool {
        self.is(ClockSlotKind::Marker)
    }

    pub fn shows_source(&self) -> bool {
        matches!(self.kind.get(), ClockSlotKind::Pick | ClockSlotKind::Fill)
    }

    pub fn shows_template(&self) -> bool {
        matches!(self.kind.get(), ClockSlotKind::Template | ClockSlotKind::Fill)
    }

    pub fn shows_item(&self) -> bool {
        self.is(ClockSlotKind::Item)
    }

    pub fn shows_offset(&self) -> bool {
        self.is_marker() || self.timing.get() != 0
    }

    pub fn shows_fill_until(&self) -> bool {
        self.is(ClockSlotKind::Fill)
    }

    pub fn shows_max_items(&self) -> bool {
        matches!(
            self.kind.get(),
            ClockSlotKind::Fill | ClockSlotKind::AdBreak | ClockSlotKind::AutoHook
        )
    }

    pub fn shows_block(&self) -> bool {
        self.shows_template()
    }

    pub fn shows_list(&self) -> bool {
        self.is(ClockSlotKind::ListInsert)
    }

    pub fn shows_duration(&self) -> bool {
        self.is(ClockSlotKind::VoiceTrack)
    }

    /// « Enchaîné » n'a pas de sens pour un repere, qui donne toujours une heure.
    pub fn shows_chained(&self) -> bool {
        !self.is_marker()
    }

    /// Unite du plafond dans le volet.
    pub fn max_items_unit(&self) -> &'static str {
        if self.is(ClockSlotKind::AdBreak) { "spots" } else { "titres" }
    }

    /// Nature inconnue de ce poste (serveur plus recent) : lue telle quelle, jamais modifiee ni enregistree.
    pub fn is_newer_kind(&self) -> bool {
        clock_planner::is_newer(self.kind.get())
    }

    pub fn is_editable(&self) -> bool {
        !self.is_newer_kind()
    }

    pub fn has_item(&self) -> bool {
        self.media_item_id.get().is_some()
    }

    pub fn number(&self) -> usize {
        self.index.get() + 1
    }

    // ------------------------------------------------------------------ creneau Condition

    pub fn shows_branches(&self) -> bool {
        self.is(ClockSlotKind::Condition)
    }

    pub fn can_add_branch(&self) -> bool {
        self.branches.len() < clock_conditions::MAX_BRANCHES as usize
    }

    /// « jugé à +30:00 » : la position prevue du creneau, a laquelle ses cas sont compares.
    pub fn judged_text(&self) -> String {
        format!("jugé à {}", clock_conditions::offset(self.judged_ms.get()))
    }

    /// « prévu vers 40:30, jugé à 30:00 : donnez-lui une heure souple » ; vide sans ecart qui compte.
    pub fn drift_text(&self) -> String {
        if !self.has_drift.get() {
            return String::new();
        }
        let (start, judged) = (time(self.start_ms.get()), time(self.judged_ms.get()));
        format!("prévu vers {start}, jugé à {judged} : donnez-lui une heure souple")
    }

    pub fn shows_condition_pill(&self) -> bool {
        self.shows_branches()
    }

    /// Ambre si un cas n'est jamais atteint ou si le depart estime change de cas.
    pub fn condition_tone(&self) -> &'static str {
        if self.has_drift.get() || self.has_unreached_case.get() {
            "warning"
        } else {
            "neutral"
        }
    }

    /// « lun–ven 06:30–09:15 : Jingle A · sinon : rien » ; au-dela de deux cas avant « Sinon », « + n autres ».
    pub fn condition_text(&self) -> String {
        let branches = self.branches.to_vec();
        let Some(last) = branches.last() else {
            return "aucun cas".to_owned();
        };
        let cases: Vec<_> = branches.iter().filter(|b| b.is_case()).collect();
        let mut parts: Vec<String> = cases.iter().take(2).map(|b| b.description()).collect();
        match cases.len().saturating_sub(2) {
            0 => {}
            1 => parts.push("+ 1 autre".to_owned()),
            others => parts.push(format!("+ {others} autres")),
        }
        if last.is_otherwise() {
            parts.push(format!("sinon : {}", last.content_text()));
        }
        parts.join(" · ")
    }

    fn load_branches(&self, dto: &ClockSlotDto) {
        if dto.kind != ClockSlotKind::Condition {
            return;
        }
        let mut list = clock_conditions::normalize(dto.branches.as_deref());
        if list.is_empty() {
            // Donnee abimee : au moins « Sinon », a completer.
            list.push(clock_conditions::otherwise(None, None, None, None));
        }
        self.attach_all(&list);
    }

    /// Cas d'un creneau qui devient une condition.
    fn seed_branches(&self) {
        if self.branches.is_empty() {
            self.attach_all(&Self::default_branches());
        }
    }

    fn attach_all(&self, cases: &[ClockSlotBranchDto]) {
        for (index, case) in cases.iter().enumerate() {
            self.attach_branch(ClockBranchViewModel::new(case, index + 1 == cases.len(), None), index);
        }
    }

    /// Du lundi au vendredi de 06:00 a 10:00, un element fixe a choisir ; sinon rien.
    pub fn default_branches() -> Vec<ClockSlotBranchDto> {
        let case = ClockSlotBranchDto {
            kind: Some(ClockSlotKind::Item),
            ..new_case()
        };
        vec![case, clock_conditions::otherwise(None, None, None, None)]
    }

    /// Le cas recoit les listes de choix et la recherche du creneau ; sa categorie est retrouvee par son identifiant.
    fn attach_branch(&self, branch: Rc<ClockBranchViewModel>, at: usize) {
        branch.edited.on(&self.this, |slot, ()| slot.edited.raise(&SlotEdit::Content));
        let choices = self.choices();
        branch.picker.set_searcher(self.tools.searcher.clone());
        branch.picker.delay.set(self.tools.search_delay);
        if branch.category.get().is_none()
            && let Some(id) = branch.source().and_then(|source| source.category_id)
            && let Some(category) = choices.categories.with(|all| all.iter().find(|c| c.id == id).cloned())
        {
            branch.category.set(category);
        }
        branch.set_choices(choices);
        self.branches.insert(at, branch);
        self.reindex_branches();
    }

    fn reindex_branches(&self) {
        let branches = self.branches.to_vec();
        for (index, branch) in branches.iter().enumerate() {
            branch.index.set(index);
            branch.can_move_up.set(branch.is_case() && index > 0);
            let next_is_case = branches.get(index + 1).is_some_and(|next| next.is_case());
            branch.can_move_down.set(branch.is_case() && next_is_case);
        }
    }

    /// « Ajouter un cas » : un cas de plus juste avant « Sinon », 12 cas au plus.
    fn add_branch(&self) {
        if !self.can_add_branch() {
            return;
        }
        let count = self.branches.len();
        let has_otherwise = self.branches.with(|all| all.last().is_some_and(|last| last.is_otherwise()));
        let at = if has_otherwise { count - 1 } else { count };
        self.attach_branch(ClockBranchViewModel::new(&new_case(), false, None), at);
        self.edited.raise(&SlotEdit::Content);
    }

    /// Une copie juste apres lui : deux plages pour le meme contenu sont deux cas.
    fn duplicate_branch(&self, branch: &Rc<ClockBranchViewModel>) {
        let index = self.branches.index_of(branch).filter(|_| branch.is_case() && self.can_add_branch());
        if let Some(index) = index {
            self.attach_branch(branch.copy(), index + 1);
            self.edited.raise(&SlotEdit::Content);
        }
    }

    fn remove_branch(&self, branch: &Rc<ClockBranchViewModel>) {
        if let Some(index) = self.branches.index_of(branch).filter(|_| branch.is_case()) {
            branch.edited.clear();
            self.branches.remove(index);
            self.reindex_branches();
            self.edited.raise(&SlotEdit::Content);
        }
    }

    /// Monte ou descend un cas d'un rang ; « Sinon » reste le dernier.
    pub fn move_branch(&self, branch: &Rc<ClockBranchViewModel>, delta: isize) {
        let Some(from) = self.branches.index_of(branch).filter(|_| branch.is_case()) else {
            return;
        };
        let to = from.checked_add_signed(delta);
        if let Some(to) = to.filter(|to| self.branches.get(*to).is_some_and(|other| other.is_case())) {
            self.branches.move_item(from, to);
            self.reindex_branches();
            self.edited.raise(&SlotEdit::Content);
        }
    }

    /// Resultat du jugement : position jugee, heures atteintes par cas, cas de l'apercu, ecart du depart estime.
    pub fn apply_condition(&self, judged_ms: i32, hits: &[i32], previewed: i32, drift: bool) {
        self.judged_ms.set(judged_ms);
        let branches = self.branches.to_vec();
        for (index, branch) in branches.iter().enumerate() {
            branch.judged_ms.set(judged_ms);
            branch.hits.set(hits.get(index).copied().unwrap_or(-1));
            branch.is_previewed.set(index as i32 == previewed);
        }
        self.has_unreached_case.set(branches.iter().any(|b| b.is_never_reached()));
        self.has_drift.set(drift);
    }

    // ------------------------------------------------------------------ depart : trois boutons a bascule, un seul vrai a la fois

    fn choose_timing(&self, chosen: bool, timing: i32) {
        if chosen {
            self.timing.set(timing);
        } else {
            self.timing_kept.raise();
        }
    }

    pub fn is_chained(&self) -> bool {
        self.timing_kept.track();
        self.timing.get() == 0
    }

    pub fn set_is_chained(&self, value: bool) {
        self.choose_timing(value && self.shows_chained(), 0);
    }

    pub fn is_hard(&self) -> bool {
        self.timing_kept.track();
        self.effective_timing() == 1
    }

    pub fn set_is_hard(&self, value: bool) {
        self.choose_timing(value, 1);
    }

    pub fn is_soft(&self) -> bool {
        self.timing_kept.track();
        self.timing.get() == 2
    }

    pub fn set_is_soft(&self, value: bool) {
        self.choose_timing(value, 2);
    }

    /// Un repere sans timing est fixe.
    fn effective_timing(&self) -> i32 {
        match self.timing.get() {
            0 if self.is_marker() => 1,
            timing => timing,
        }
    }

    // ------------------------------------------------------------------ lecture

    /// Depart dans l'heure : « 0:00 », « 15:00 ».
    pub fn start_text(&self) -> String {
        time(self.start_ms.get())
    }

    /// Fin planifiee ; vide pour un repere.
    pub fn end_text(&self) -> String {
        if self.is_marker() { String::new() } else { time(self.end_ms.get()) }
    }

    pub fn range_text(&self) -> String {
        if self.is_marker() {
            self.start_text()
        } else {
            format!("{} → {}", self.start_text(), self.end_text())
        }
    }

    pub fn planned_text(&self) -> String {
        if self.is_marker() {
            return String::new();
        }
        let about = if self.is_estimated.get() { "≈ " } else { "" };
        format!("{about}{}", time(self.planned_ms.get()))
    }

    pub fn has_gap(&self) -> bool {
        self.gap_ms.get() != 0
    }

    /// L'ecart est un debordement qui coupe (heure fixe en retard) ; sinon un trou ou une attente.
    pub fn is_overrun(&self) -> bool {
        self.gap_ms.get() < 0 && self.effective_timing() == 1
    }

    /// « trou 0:45 » (rien avant l'heure fixe), « déborde 0:20 » (coupe), « retard 0:20 » (heure souple : attend).
    pub fn gap_text(&self) -> String {
        let gap = self.gap_ms.get();
        let what = match gap {
            0 => return String::new(),
            1.. => "trou",
            _ if self.is_overrun() => "déborde",
            _ => "retard",
        };
        format!("{what} {}", time(gap))
    }

    /// « fixe 15:00 », « souple 30:00 » ; vide pour un creneau enchaine.
    pub fn timing_text(&self) -> String {
        if self.shows_offset() {
            format!(
                "{} {}",
                clock_planner::timing_word(self.effective_timing()),
                time(self.offset_ms.get())
            )
        } else {
            String::new()
        }
    }

    pub fn item_text(&self) -> String {
        item_text(&self.media_item_id, &self.media_title)
    }

    /// Libelle de la ligne, jamais vide : celui qui est saisi, sinon ce que fait le creneau.
    pub fn headline(&self) -> String {
        let label = self.label.with(|label| label.trim().to_owned());
        if !label.is_empty() {
            return label;
        }
        let fixed = str::to_owned;
        match self.kind.get() {
            ClockSlotKind::Pick => {
                let name = self.category.with(|category| category.as_ref().map(|c| c.name.clone()));
                name.filter(|name| !name.is_empty()).unwrap_or_else(|| fixed("Catégorie à choisir"))
            }
            ClockSlotKind::Item if self.has_item() => self.item_text(),
            ClockSlotKind::Item => fixed("Élément à choisir"),
            ClockSlotKind::Template => format!("Bloc {}", self.block.get()),
            ClockSlotKind::Marker if self.effective_timing() == 2 => fixed("Repère souple"),
            ClockSlotKind::Marker => fixed("Repère fixe"),
            ClockSlotKind::Fill => format!("Remplissage {}", self.fill_bound()),
            ClockSlotKind::AdBreak => fixed("Spots des campagnes"),
            ClockSlotKind::AutoHook => fixed("Extraits à venir"),
            ClockSlotKind::ListInsert => self.screen_list.with(|list| match (list, self.screen_list_id.get()) {
                (Some(list), _) => list.0.name.clone(),
                (None, Some(id)) => format!("Écran de la liste #{id}"),
                (None, None) => fixed("Écran à choisir"),
            }),
            ClockSlotKind::VoiceTrack => fixed(voice_slot_rules::PENDING_TITLE),
            ClockSlotKind::Condition => fixed("Selon l'heure"),
            ClockSlotKind::Unknown(_) => fixed(self.kind_label()),
        }
    }

    /// Precision lue apres le libelle : la categorie, la sequence et le bloc, l'element, le plafond, la liste de l'ecran.
    pub fn source_text(&self) -> String {
        let is_labelled = self.label.with(|label| !label.trim().is_empty());
        let category = self
            .category
            .with(|category| category.as_ref().map(|c| format!("{} · {}", c.code, c.name)));
        match self.kind.get() {
            ClockSlotKind::Pick => category.unwrap_or_default(),
            ClockSlotKind::Item if is_labelled && self.has_item() => self.item_text(),
            ClockSlotKind::Item => String::new(),
            ClockSlotKind::Template => format!("{} · bloc {}", self.sequence_text(), self.block.get()),
            ClockSlotKind::Marker if self.effective_timing() == 2 => "attend la fin du titre en cours".to_owned(),
            ClockSlotKind::Marker => "coupe ce qui précède".to_owned(),
            ClockSlotKind::Fill => {
                let mut text = category.unwrap_or_else(|| format!("{} · bloc {}", self.sequence_text(), self.block.get()));
                if is_labelled {
                    text += &format!(" · {}", self.fill_bound());
                }
                if let Some(max) = self.max_items.get() {
                    text += &format!(" · {max} titres au plus");
                }
                text
            }
            ClockSlotKind::AdBreak => self
                .max_items
                .get()
                .map_or_else(|| "sans plafond".to_owned(), |max| format!("{max} spots au plus")),
            ClockSlotKind::AutoHook => format!("{} prochains titres", self.max_items.get().unwrap_or(clock_planner::DEFAULT_HOOKS)),
            ClockSlotKind::ListInsert => self.screen_list.with(|list| match list {
                Some(list) => match list.0.target_ms {
                    Some(target) => format!("{} · cible {}", list.0.code, time(target)),
                    None => list.0.code.clone(),
                },
                None => String::new(),
            }),
            ClockSlotKind::VoiceTrack => format!("voix de {} prévue, enregistrée au poste", self.nominal_text()),
            ClockSlotKind::Condition => self.condition_text(),
            ClockSlotKind::Unknown(_) => "lecture seule : mettez ce poste à jour pour le modifier".to_owned(),
        }
    }

    fn nominal_text(&self) -> String {
        time(voice_slot_rules::nominal(self.duration_ms.get()))
    }

    fn sequence_text(&self) -> String {
        self.template
            .with(|template| template.id.map(|_| template.code.clone()))
            .unwrap_or_else(|| "séquence de l'heure".to_owned())
    }

    fn fill_bound(&self) -> String {
        match self.fill_until_ms.get() {
            Some(until) => format!("jusqu'à {}", time(until)),
            None => "jusqu'au repère suivant".to_owned(),
        }
    }

    /// Description courte du creneau, pour une infobulle.
    pub fn summary(&self) -> String {
        let block = self.block.get();
        let label = self.kind_label();
        let what = match self.kind.get() {
            ClockSlotKind::Pick => self.category.with(|category| match category {
                Some(category) => format!("un titre de {} ({})", category.code, category.name),
                None => "un titre (catégorie à choisir)".to_owned(),
            }),
            ClockSlotKind::Item => self.item_text(),
            ClockSlotKind::Template => {
                let own = self.template.with(|t| t.id.map(|_| t.code.clone()));
                format!("bloc {block} de {}", own.unwrap_or_else(|| "la séquence de l'heure".to_owned()))
            }
            ClockSlotKind::Marker => {
                let timing = clock_planner::timing_word(if self.effective_timing() == 2 { 2 } else { 1 });
                format!("repère {timing} à {}", time(self.offset_ms.get()))
            }
            ClockSlotKind::Fill => {
                let source = self.category.with(|c| c.as_ref().map(|c| format!("sur {}", c.code)));
                let source = source.unwrap_or_else(|| {
                    let own = self.template.with(|t| t.id.map(|_| t.code.clone()));
                    format!("bloc {block} de {}", own.unwrap_or_else(|| "la séquence de l'heure".to_owned()))
                });
                let until = self.fill_until_ms.get().map(|ms| format!(" jusqu'à {}", time(ms)));
                let max = self.max_items.get().map(|max| format!(", {max} titres au plus"));
                format!("remplissage {source}{}{}", until.unwrap_or_default(), max.unwrap_or_default())
            }
            ClockSlotKind::AdBreak => {
                let max = self.max_items.get().map(|max| format!(" ({max} au plus)"));
                format!("spots des campagnes{}", max.unwrap_or_default())
            }
            ClockSlotKind::AutoHook => {
                let count = self.max_items.get().unwrap_or(clock_planner::DEFAULT_HOOKS);
                format!("extraits des {count} prochains titres")
            }
            ClockSlotKind::ListInsert => self.screen_list.with(|list| match (list, self.screen_list_id.get()) {
                (Some(list), _) => {
                    let target = list.0.target_ms.map(|ms| format!(", cible {}", time(ms)));
                    let target = target.unwrap_or_default();
                    format!("l'écran « {} » ({}) recopié dans l'heure{target}", list.0.name, list.0.code)
                }
                (None, Some(id)) => format!("l'écran de la liste #{id}"),
                (None, None) => "un écran (liste à choisir)".to_owned(),
            }),
            ClockSlotKind::VoiceTrack => format!("une voix à enregistrer à l'avance, durée prévue {}", self.nominal_text()),
            ClockSlotKind::Condition => format!("{} ({})", self.condition_text(), self.judged_text()),
            ClockSlotKind::Unknown(_) => clock_planner::NEWER_KIND_HELP.to_owned(),
        };
        let mut text = format!("{label} : {what}");
        let timing = self.timing.get();
        if !self.is_marker() && timing != 0 {
            let word = if timing == 1 { "heure fixe" } else { "heure souple" };
            text += &format!(" · {word} {}", time(self.offset_ms.get()));
        }
        self.label.with(|label| {
            if !label.is_empty() && !self.is(ClockSlotKind::Item) {
                text += &format!(" · « {label} »");
            }
        });
        text
    }

    // ------------------------------------------------------------------ champs texte

    // La vue les applique a la sortie du champ ou a Entree, jamais a chaque frappe. Une saisie refusee laisse la valeur d'avant, le champ la reprend et
    // `input_problem` dit pourquoi : le champ montre toujours exactement ce qui sera enregistre.

    pub fn offset_text(&self) -> String {
        self.offset_kept.track();
        time(self.offset_ms.get())
    }

    pub fn set_offset_text(&self, value: String) {
        let target = self.target_ms.get();
        match (typed_offset(&value), value.trim()) {
            (Some(ms), _) => {
                self.offset_ms.set(ms);
                self.input_problem.set(if target > 0 && ms > target {
                    format!(
                        "L'heure {} dépasse la cible de l'horloge ({}) : l'enregistrement sera refusé.",
                        time(ms),
                        time(target)
                    )
                } else {
                    String::new()
                });
            }
            (None, "") => {
                self.input_problem
                    .set(format!("Heure vide : l'heure reste {}.", self.offset_text()));
            }
            (None, typed) => {
                self.input_problem.set(format!(
                    "« {typed} » n'est pas une heure depuis le top (m:ss, de 0:00 à 24:00:00) : l'heure reste {}.",
                    self.offset_text()
                ));
            }
        }
        self.offset_kept.raise();
    }

    pub fn fill_until_text(&self) -> String {
        self.fill_until_kept.track();
        self.fill_until_ms.get().map(time).unwrap_or_default()
    }

    pub fn set_fill_until_text(&self, value: String) {
        match (typed_offset(&value), value.trim()) {
            (None, "") => {
                self.input_problem.set("");
                self.fill_until_ms.set(None);
            }
            (Some(ms), _) => {
                self.input_problem.set("");
                self.fill_until_ms.set(ms);
            }
            (None, typed) => {
                let kept = self.fill_until_ms.get().map_or_else(|| "le repère suivant".to_owned(), time);
                self.input_problem.set(format!(
                    "« {typed} » n'est pas une heure depuis le top (m:ss, vide = repère suivant) : la borne reste {kept}."
                ));
            }
        }
        self.fill_until_kept.raise();
    }

    pub fn has_input_problem(&self) -> bool {
        self.input_problem.with(|problem| !problem.is_empty())
    }

    pub fn max_items_text(&self) -> String {
        self.max_items_kept.track();
        self.max_items.get().map(|max| max.to_string()).unwrap_or_default()
    }

    pub fn set_max_items_text(&self, value: String) {
        let typed = value.trim();
        match text::parse_int(typed).filter(|max| *max > 0) {
            None if typed.is_empty() => {
                self.input_problem.set("");
                self.max_items.set(None);
            }
            Some(max) => {
                self.input_problem.set("");
                self.max_items.set(max);
            }
            None => {
                let kept = self.max_items.get().map_or_else(|| "vide".to_owned(), |max| max.to_string());
                self.input_problem.set(format!(
                    "« {typed} » n'est pas un nombre de {} (1 ou plus, vide = sans plafond) : le plafond reste {kept}.",
                    self.max_items_unit()
                ));
            }
        }
        self.max_items_kept.raise();
    }

    pub fn block_text(&self) -> String {
        self.block_kept.track();
        self.block.get().to_string()
    }

    pub fn set_block_text(&self, value: String) {
        let typed = value.trim();
        match text::parse_int(typed).filter(|block| *block > 0) {
            Some(block) => {
                self.input_problem.set("");
                self.block.set(block);
            }
            None => {
                self.input_problem.set(format!(
                    "« {typed} » n'est pas un numéro de bloc (1, 2…) : le bloc reste {}.",
                    self.block.get()
                ));
            }
        }
        self.block_kept.raise();
    }

    /// Duree prevue d'une voix (m:ss, « 25s » ou des secondes) ; vide = 20 s ; ramenee dans les bornes du serveur, et c'est dit.
    pub fn duration_text(&self) -> String {
        self.duration_kept.track();
        self.duration_ms.get().map(time).unwrap_or_default()
    }

    pub fn set_duration_text(&self, value: String) {
        let typed = value.trim();
        let seconds = if typed.contains(':') || typed.ends_with(['s', 'S']) {
            typed.to_owned()
        } else {
            format!("{typed}s")
        };
        match clock_planner::parse_clock(&seconds).filter(|ms| *ms > 0) {
            _ if typed.is_empty() => {
                self.input_problem.set("");
                self.duration_ms.set(None);
            }
            Some(ms) => {
                let kept = ms.clamp(voice_slot_rules::MIN_NOMINAL_MS, voice_slot_rules::MAX_NOMINAL_MS);
                self.input_problem.set(if kept == ms {
                    String::new()
                } else {
                    format!("Durée ramenée à {} ({}).", time(kept), nominal_range())
                });
                self.duration_ms.set(kept);
            }
            None => {
                let kept = self.duration_ms.get().map_or_else(|| "0:20 (vide)".to_owned(), time);
                self.input_problem.set(format!(
                    "« {typed} » n'est pas une durée (m:ss ou secondes) : la durée reste {kept}."
                ));
            }
        }
        self.duration_kept.raise();
    }

    pub fn duration_hint(&self) -> String {
        match self.duration_ms.get() {
            None => format!("vide = {}", time(voice_slot_rules::DEFAULT_NOMINAL_MS)),
            Some(_) => nominal_range(),
        }
    }

    /// Efface les messages de saisie du creneau et de ses cas.
    pub fn clear_input_problems(&self) {
        self.input_problem.set("");
        for branch in self.branches.to_vec() {
            branch.input_problem.set("");
        }
    }

    // ------------------------------------------------------------------ element fixe : recherche en ligne

    pub fn is_picking_item(&self) -> bool {
        self.item_picker.is_open.get()
    }

    pub fn set_is_picking_item(&self, value: bool) {
        self.item_picker.is_open.set(value);
    }

    pub fn item_search(&self) -> String {
        self.item_picker.text.get()
    }

    pub fn set_item_search(&self, value: String) {
        self.item_picker.text.set(value);
    }

    pub fn item_search_status(&self) -> String {
        self.item_picker.status.get()
    }

    fn item_results(&self) -> radio_ui::value::Value {
        radio_ui::model::Member::read(&self.item_picker.results)
    }

    // ------------------------------------------------------------------ echanges avec l'editeur

    pub fn to_dto(&self, position: usize) -> ClockSlotDto {
        let kind = self.kind.get();
        ClockSlotDto {
            id: self.id,
            position: position as i32,
            kind,
            label: self
                .label
                .with(|label| Some(label.trim().to_owned()).filter(|label| !label.is_empty())),
            offset_ms: self.offset_ms.get(),
            timing: self.timing.get(),
            media_item_id: self.media_item_id.get().filter(|_| kind == ClockSlotKind::Item),
            music_template_id: self.template.with(|template| template.id).filter(|_| self.shows_template()),
            source: if self.shows_source() {
                self.source()
            } else {
                PickSourceDto::default()
            },
            fill_until_ms: self.fill_until_ms.get().filter(|_| kind == ClockSlotKind::Fill),
            max_items: self.max_items.get().filter(|_| self.shows_max_items()),
            block: if self.shows_block() { self.block.get() } else { 1 },
            log_list_id: self.list_id().filter(|_| kind == ClockSlotKind::ListInsert),
            duration_ms: self.duration_ms.get().filter(|_| kind == ClockSlotKind::VoiceTrack),
            branches: (kind == ClockSlotKind::Condition).then(|| self.branches.with(|all| all.iter().map(|b| b.to_dto()).collect())),
        }
    }

    /// Copie sans identifiant.
    pub fn copy(&self) -> Rc<Self> {
        let dto = ClockSlotDto { id: 0, ..self.to_dto(0) };
        let copy = Self::new(
            &dto,
            self.category.get(),
            self.template.get(),
            self.screen_list.get(),
            self.tools.clone(),
        );
        copy.media_title.set(self.media_title.get());
        copy.media_duration_ms.set(self.media_duration_ms.get());
        // Les cas copies gardent aussi le titre de leur element : personne ne le redemanderait.
        for (own, copied) in self.branches.to_vec().iter().zip(copy.branches.to_vec()) {
            copied.media_title.set(own.media_title.get());
            copied.media_duration_ms.set(own.media_duration_ms.get());
        }
        copy
    }

    pub fn apply_plan(&self, plan: &SlotPlan, index: usize) {
        self.index.set(index);
        self.start_ms.set(plan.start_ms);
        self.end_ms.set(plan.end_ms);
        self.planned_ms.set(plan.length_ms());
        self.is_estimated.set(plan.is_estimated);
        self.gap_ms.set(plan.gap_ms);
    }

    pub fn set_item_info(&self, id: i64, title: &str, duration_ms: Option<i32>) {
        if self.media_item_id.get() == Some(id) {
            self.media_title.set(title);
            self.media_duration_ms.set(duration_ms);
        }
    }
}

/// Du lundi au vendredi, 06:00–10:00, rien.
fn new_case() -> ClockSlotBranchDto {
    ClockSlotBranchDto {
        days_mask: WEEK_DAYS,
        from_minute: DEFAULT_RANGE.0,
        to_minute: DEFAULT_RANGE.1,
        ..ClockSlotBranchDto::default()
    }
}

fn typed_offset(text: &str) -> Option<i32> {
    clock_planner::parse_clock(text).filter(|ms| *ms <= LAST_OFFSET_MS)
}

fn nominal_range() -> String {
    format!(
        "de {} à {}",
        time(voice_slot_rules::MIN_NOMINAL_MS),
        time(voice_slot_rules::MAX_NOMINAL_MS)
    )
}
