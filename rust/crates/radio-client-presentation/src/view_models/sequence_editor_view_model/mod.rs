//! Onglet SÉQUENCES : la liste des sequences musicales, la sequence affichee en colonnes, un bloc chacune, qui s'en sert et ce qui empeche de la supprimer.
//!
//! La vue pose [`current_slot`](SequenceEditorViewModel::set_current_slot), la categorie choisie dans un bloc, et
//! [`picker_has_focus`](SequenceEditorViewModel::picker_has_focus) tant que le clavier est dans un arbre de categories ; elle choisit la case de
//! [`slot_added`](SequenceEditorViewModel::slot_added).

mod add;
mod block;
mod delete;
mod usage;

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    sync::Arc,
};

pub use block::{SequenceBlockViewModel, SequenceSlotViewModel};
pub use delete::{DELETE_NEW_HINT, DELETE_NONE_HINT, DELETE_NOT_TOLD_HINT, unsaved_clock_cites, unsaved_grid_cites};
use radio_client_core::{Result, log_store::LogStore};
use radio_contracts::{CategoryDto, ClockDto, GridAssignmentDto, GridExceptionDto, ItemKind, LogListDto, MusicTemplateDto, text};
use radio_ui::{
    bindable,
    model::{Command, Observable, ObservableList, Trigger},
};
pub use usage::{blocks_played_by, blocks_text};

use super::{CategoryTreePickerViewModel, SequenceItem};
use crate::{
    abstractions::{Answer, LocalEvent, background},
    services::{ConfirmRequest, DialogService, answered, dialog_service::selection_guard},
    text_order::TextKey,
};

/// « 1 bloc », « 3 blocs ».
fn count(n: usize, word: &str) -> String {
    if n == 1 { format!("1 {word}") } else { format!("{n} {word}s") }
}

/// « 1re », « 2e », « 3e »…
pub fn rank(position: usize) -> String {
    if position == 1 { "1re".to_owned() } else { format!("{position}e") }
}

/// « La séquence X vient d'être supprimée par un autre poste… » : le formulaire reste, avec les deux issues.
pub fn edited_gone_text(code: &str) -> String {
    format!(
        "La séquence {} vient d'être supprimée par un autre poste : « Dupliquer » la garde comme nouvelle séquence avec vos modifications, « Annuler » les abandonne.",
        text::upper(code.trim())
    )
}

/// Horloges, grille et exceptions de la liste principale : qui se sert de chaque sequence.
#[derive(Default)]
struct Usage {
    clocks: Vec<ClockDto>,
    grid: Vec<GridAssignmentDto>,
    exceptions: Vec<GridExceptionDto>,
}

impl Usage {
    /// Une lecture qui echoue n'empeche pas d'editer.
    async fn read(store: &dyn LogStore, station: i32) -> Self {
        let read = async {
            Ok::<_, radio_client_core::Error>(Self {
                clocks: store.get_clocks(station).await?,
                grid: store.get_grid(station, LogListDto::MAIN_ID).await?,
                exceptions: store.get_exceptions(station, LogListDto::MAIN_ID).await?,
            })
        };
        read.await.unwrap_or_default()
    }
}

struct Loaded {
    categories: Vec<CategoryDto>,
    sequences: Vec<MusicTemplateDto>,
    usage: Usage,
}

/// Ce que ce poste fait d'une sequence sans l'avoir encore enregistre.
type UnsavedUses = Rc<dyn Fn(i32) -> Vec<String>>;

pub struct SequenceEditorViewModel {
    this: Weak<Self>,
    store: Arc<dyn LogStore>,
    dialogs: Rc<dyn DialogService>,
    station_id: i32,

    /// Les champs changent parce que le programme les pose, pas l'operateur.
    is_setting: Cell<bool>,
    /// Sequence choisie avant la derniere selection.
    previous: RefCell<Option<Rc<SequenceItem>>>,
    /// Categories de la station, musique d'abord.
    categories: RefCell<Vec<CategoryDto>>,
    usage: RefCell<Usage>,
    unsaved_uses: RefCell<Option<UnsavedUses>>,
    /// Ce que ce poste cite sans l'avoir enregistre vient de changer.
    delete_state: Trigger,
    /// Numero de la sequence en cours de modification (0 : nouvelle) ; reste celui-la si la liste relue ne la contient plus.
    editing_id: Cell<i32>,
    /// Lectures et ecritures en cours : l'onglet est occupe tant qu'il en reste une.
    works: Cell<u32>,
    /// Derniere lecture lancee : une plus ancienne qui finit apres elle n'ecrit rien.
    read_version: Cell<u32>,
    /// Une ecriture est en vol : une relecture demandee pendant ce temps se fait apres elle.
    is_writing: Cell<bool>,
    reload_after_write: Cell<bool>,
    current_slot: RefCell<Option<Rc<SequenceSlotViewModel>>>,
    /// Bloc qui recoit la categorie de la fenetre d'ajout ; aucun : fenetre fermee.
    add_target: Observable<Option<Rc<SequenceBlockViewModel>>>,
    add_index: Observable<usize>,
    /// Le clavier est dans un arbre de categories : Suppr, Inser et Ctrl+↑/↓ n'y visent pas la categorie choisie d'un bloc.
    pub picker_has_focus: Cell<bool>,

    /// Une sequence vient d'etre enregistree : la grille relit sa liste.
    pub saved: LocalEvent<MusicTemplateDto>,
    /// Une sequence vient d'etre supprimee.
    pub deleted: LocalEvent<i32>,
    /// Une categorie vient d'etre ajoutee : la vue la choisit et lui donne le clavier.
    pub slot_added: LocalEvent<Rc<SequenceSlotViewModel>>,

    /// Volet des categories : on en glisse une dans un bloc ; double-clic ou Entrée l'ajoutent apres la categorie choisie.
    pub category_panel: Rc<CategoryTreePickerViewModel>,
    /// Fenetre d'ajout d'un bloc : le meme arbre, avec recherche.
    pub add_picker: Rc<CategoryTreePickerViewModel>,
    pub sequences: ObservableList<Rc<SequenceItem>>,
    pub blocks: ObservableList<Rc<SequenceBlockViewModel>>,

    pub selected: Observable<Option<Rc<SequenceItem>>>,
    pub code: Observable<String>,
    pub name: Observable<String>,
    pub notes: Observable<String>,
    pub is_new: Observable<bool>,
    pub is_dirty: Observable<bool>,
    pub is_busy: Observable<bool>,
    /// Une suppression attend sa reponse : la liste et le formulaire sont inactifs.
    pub is_deleting: Observable<bool>,
    pub status: Observable<String>,
    pub has_error: Observable<bool>,
    pub loaded: Observable<bool>,
    /// « Utilisée par STD (blocs 1 et 2) · 112 cases de la grille », ou ce qu'il faut faire pour qu'elle serve.
    pub usage_text: Observable<String>,
    pub is_unused: Observable<bool>,
    /// Supprimee par un autre poste pendant qu'on la modifie.
    pub edited_gone: Observable<bool>,

    pub open_add_command: Command,
    pub open_add_after_command: Command,
    pub close_add_command: Command,
    pub new_command: Command,
    pub duplicate_command: Command,
    pub delete_command: Command,
    pub add_block_command: Command,
    pub remove_block_command: Command,
    pub remove_slot_command: Command,
    pub move_slot_up_command: Command,
    pub move_slot_down_command: Command,
    pub save_command: Command,
    pub revert_command: Command,
}

bindable!(SequenceEditorViewModel {
    category_panel,
    add_picker,
    sequences,
    blocks,
    selected,
    code,
    name,
    notes,
    is_new,
    is_dirty,
    is_busy,
    is_deleting,
    status,
    has_error,
    loaded,
    usage_text,
    is_unused,
    edited_gone,
    fn add_title,
    fn add_where_text,
    fn add_button_text,
    fn title,
    fn dirty_text,
    fn slot_count,
    fn is_editable,
    fn delete_reason,
    fn has_delete_reason,
    fn delete_reason_line,
    fn delete_hint,
    open_add_command,
    open_add_after_command,
    close_add_command,
    new_command,
    duplicate_command,
    delete_command,
    add_block_command,
    remove_block_command,
    remove_slot_command,
    move_slot_up_command,
    move_slot_down_command,
    save_command,
    revert_command
});

type ChosenSlot = Option<Rc<SequenceSlotViewModel>>;
type ChosenBlock = Option<Rc<SequenceBlockViewModel>>;

impl SequenceEditorViewModel {
    pub fn new(store: Arc<dyn LogStore>, dialogs: Rc<dyn DialogService>, station_id: i32) -> Rc<Self> {
        let editor = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            dialogs,
            station_id,
            is_setting: Cell::default(),
            previous: RefCell::default(),
            categories: RefCell::default(),
            usage: RefCell::default(),
            unsaved_uses: RefCell::default(),
            delete_state: Trigger::default(),
            editing_id: Cell::default(),
            works: Cell::default(),
            read_version: Cell::default(),
            is_writing: Cell::default(),
            reload_after_write: Cell::default(),
            current_slot: RefCell::default(),
            add_target: Observable::default(),
            add_index: Observable::default(),
            picker_has_focus: Cell::default(),
            saved: LocalEvent::new(),
            deleted: LocalEvent::new(),
            slot_added: LocalEvent::new(),
            category_panel: CategoryTreePickerViewModel::new(),
            add_picker: CategoryTreePickerViewModel::new(),
            sequences: ObservableList::new(),
            blocks: ObservableList::new(),
            selected: Observable::default(),
            code: Observable::default(),
            name: Observable::default(),
            notes: Observable::default(),
            is_new: Observable::default(),
            is_dirty: Observable::default(),
            is_busy: Observable::default(),
            is_deleting: Observable::default(),
            status: Observable::default(),
            has_error: Observable::default(),
            loaded: Observable::default(),
            usage_text: Observable::default(),
            is_unused: Observable::default(),
            edited_gone: Observable::default(),
            open_add_command: Command::with(this, |editor: &Self, block: ChosenBlock| {
                if let Some(block) = block {
                    editor.open_add_at(&block, block.slots.len());
                }
            }),
            open_add_after_command: Command::with(this, |editor: &Self, slot: ChosenSlot| {
                if let Some((block, index)) = slot.and_then(|slot| editor.place_of(&slot)) {
                    editor.open_add_at(&block, index + 1);
                }
            }),
            close_add_command: Command::new(this, |editor: &Self| editor.add_picker.close()),
            new_command: Command::future(this, |editor: Rc<Self>| async move {
                if editor.confirm_discard().await {
                    editor.start_new();
                }
            })
            .when(this, |editor| !editor.is_busy.get()),
            duplicate_command: Command::future(this, |editor: Rc<Self>| async move {
                // Supprimee ailleurs : la copie reprend les modifications, rien ne se perd.
                if editor.selected.with(Option::is_none) || editor.confirm_discard().await {
                    editor.duplicate();
                }
            })
            .when(this, |editor| {
                !editor.is_busy.get() && !editor.is_new.get() && (editor.selected.with(Option::is_some) || editor.edited_gone.get())
            }),
            delete_command: Command::future(this, |editor: Rc<Self>| async move { editor.delete().await }).when(this, Self::can_delete),
            add_block_command: Command::new(this, |editor: &Self| {
                editor.add_block();
            }),
            remove_block_command: Command::future_with(this, |editor: Rc<Self>, block: ChosenBlock| async move {
                editor.remove_block(block).await;
            }),
            remove_slot_command: Command::with(this, |editor: &Self, slot: ChosenSlot| {
                if let Some((block, index)) = slot.and_then(|slot| editor.place_of(&slot)) {
                    block.slots.remove(index);
                    editor.touch();
                }
            }),
            move_slot_up_command: Command::with(this, |editor: &Self, slot: ChosenSlot| editor.shift_slot(slot, -1)),
            move_slot_down_command: Command::with(this, |editor: &Self, slot: ChosenSlot| editor.shift_slot(slot, 1)),
            save_command: Command::future(this, |editor: Rc<Self>| async move { editor.save().await }).when(this, Self::can_save),
            revert_command: Command::new(this, Self::revert).when(this, Self::can_save),
        });
        editor.follow();
        editor
    }

    fn follow(&self) {
        let this = &self.this;
        self.code.changed(this, |editor, _| editor.touch());
        self.name.changed(this, |editor, _| editor.touch());
        self.notes.changed(this, |editor, _| editor.touch());
        self.selected.changed(this, |editor, item| {
            let previous = editor.previous.replace(item.clone());
            if let Some(item) = item
                && !editor.is_setting.get()
            {
                editor.show(item.clone(), previous);
            }
        });
        self.add_picker.picked.on(this, |editor, category| editor.add_picked(category));
        self.add_picker.cancelled.on(this, |editor, ()| {
            editor.add_target.set(None);
        });
        self.category_panel
            .picked
            .on(this, |editor, category| editor.panel_picked(category));
    }

    fn quietly(&self, set: impl FnOnce()) {
        let before = self.is_setting.replace(true);
        set();
        self.is_setting.set(before);
    }

    fn touch(&self) {
        if !self.is_setting.get() {
            self.is_dirty.set(true);
        }
    }

    fn set_status(&self, text: impl Into<String>, is_error: bool) {
        self.status.set(text);
        self.has_error.set(is_error);
    }

    fn typed_code(&self) -> String {
        self.code.with(|code| text::upper(code.trim()))
    }

    // ------------------------------------------------------------------ textes

    pub fn title(&self) -> String {
        if self.is_new.get() {
            return "Nouvelle séquence".to_owned();
        }
        self.code.with(|code| {
            if code.trim().is_empty() {
                "Séquence".to_owned()
            } else {
                format!("Séquence {}", text::upper(code))
            }
        })
    }

    pub fn dirty_text(&self) -> &'static str {
        if self.is_dirty.get() { "NON ENREGISTRÉE" } else { "" }
    }

    pub fn slot_count(&self) -> usize {
        self.blocks.with(|blocks| blocks.iter().map(|block| block.slots.len()).sum())
    }

    /// Faux pendant une suppression.
    pub fn is_editable(&self) -> bool {
        !self.is_deleting.get()
    }

    // ------------------------------------------------------------------ selection

    /// Une sequence vient d'etre choisie ; un refus d'abandonner les modifications garde celle en cours.
    fn show(&self, item: Rc<SequenceItem>, previous: Option<Rc<SequenceItem>>) {
        let stay_on = previous.filter(|_| !self.is_new.get());
        let this = self.this.clone();
        let switch_to = move || {
            if let Some(editor) = this.upgrade()
                && editor.sequences.index_of(&item).is_some()
            {
                editor.edit(&item, false);
            }
        };
        selection_guard::apply(self.confirm_discard(), switch_to, || {
            self.quietly(|| {
                self.selected.set(stay_on);
            });
        });
    }

    fn confirm_discard(&self) -> Answer<bool> {
        if !self.is_dirty.get() {
            return answered(true);
        }
        let question = if self.is_new.get() {
            "Abandonner la nouvelle séquence ?".to_owned()
        } else {
            format!(
                "Abandonner les modifications de la séquence {} ?",
                self.code.with(|code| text::upper(code))
            )
        };
        self.dialogs.confirm(
            ConfirmRequest::destructive(question, "Elles ne sont pas enregistrées.", "Abandonner les modifications")
                .or_else("Continuer l'édition"),
        )
    }

    fn edit(&self, item: &Rc<SequenceItem>, as_new: bool) {
        self.quietly(|| {
            self.selected.set((!as_new).then(|| item.clone()));
            self.is_new.set(as_new);
            self.editing_id.set(if as_new { 0 } else { item.id });
            self.edited_gone.set(false);
            self.code.set(if as_new { "" } else { item.code() });
            self.name.set(if as_new && item.id != 0 {
                format!("{} (copie)", item.name)
            } else {
                item.name.clone()
            });
            self.notes.set(item.notes.clone().unwrap_or_default());
            // La fenetre d'ajout visait un bloc qui n'est plus a l'ecran.
            self.add_picker.close();
            self.current_slot.take();
            self.blocks.replace_all(self.blocks_of(item, as_new));
            if self.blocks.is_empty() {
                self.add_block();
            }
            self.is_dirty.set(false);
            self.update_usage();
        });
    }

    fn blocks_of(&self, sequence: &MusicTemplateDto, as_new: bool) -> Vec<Rc<SequenceBlockViewModel>> {
        let categories = self.categories.borrow();
        let mut slots: Vec<_> = sequence.slots.iter().collect();
        slots.sort_by_key(|slot| (slot.block, slot.position));
        let blocks = slots.chunk_by(|a, b| a.block == b.block).map(|slots| {
            let block = SequenceBlockViewModel::new(slots[0].block);
            for dto in slots {
                let category = categories.iter().find(|category| Some(category.id) == dto.source.category_id);
                let mut dto = (*dto).clone();
                if as_new {
                    dto.id = 0;
                }
                block.slots.push(SequenceSlotViewModel::stored(&block, category.cloned(), &dto));
            }
            block
        });
        blocks.collect()
    }

    /// Sequence vide : un bloc 1 sans creneau.
    fn start_new(&self) {
        let empty = MusicTemplateDto {
            station_id: self.station_id,
            ..MusicTemplateDto::default()
        };
        self.edit(&SequenceItem::new(empty), true);
        self.set_status("Nouvelle séquence : un code, un nom, puis les catégories de chaque bloc", false);
    }

    /// Copie de la sequence affichee, au code a saisir. Supprimee par un autre poste : le formulaire devient une nouvelle sequence, modifications et code
    /// compris.
    fn duplicate(&self) {
        if let Some(source) = self.selected.get() {
            self.edit(&source, true);
            self.set_status(format!("Copie de {} : choisissez un nouveau code", source.code), false);
        } else if self.edited_gone.get() {
            self.is_new.set(true);
            self.editing_id.set(0);
            self.edited_gone.set(false);
            self.is_dirty.set(true);
            self.update_usage();
            self.set_status(
                format!(
                    "Nouvelle séquence reprise de {}, supprimée par un autre poste : enregistrez-la pour la garder",
                    self.typed_code()
                ),
                false,
            );
        }
    }

    // ------------------------------------------------------------------ lecture

    fn enter(&self) {
        self.works.update(|works| works + 1);
        self.is_busy.set(true);
    }

    fn leave(&self) {
        self.works.update(|works| works.saturating_sub(1));
        self.is_busy.set(self.works.get() > 0);
    }

    fn next_read(&self) -> u32 {
        self.read_version.update(|version| version.wrapping_add(1));
        self.read_version.get()
    }

    /// Lit ou relit les categories, les sequences et qui s'en sert. Une modification commencee pendant la lecture reste a l'ecran ; de deux lectures, la plus
    /// recente l'emporte.
    pub async fn load(&self) {
        self.read_all(true).await;
    }

    /// L'operateur a accepte de perdre ses modifications : la relecture qui suit les remplace.
    pub fn discard_edits(&self) {
        self.is_dirty.set(false);
    }

    async fn read_all(&self, announce: bool) {
        if self.is_writing.get() {
            self.reload_after_write.set(true);
            return;
        }
        let version = self.next_read();
        self.enter();
        let (store, station) = (self.store.clone(), self.station_id);
        let read: Result<Loaded> = background(async move {
            Ok(Loaded {
                categories: store.get_categories(station).await?,
                sequences: store.get_templates(station).await?,
                usage: Usage::read(&*store, station).await,
            })
        })
        .await;
        if version == self.read_version.get() {
            match read {
                Ok(read) => self.show_all(read, announce),
                Err(error) => self.set_status(format!("Séquences indisponibles : {error}"), true),
            }
        }
        self.leave();
    }

    fn show_all(&self, read: Loaded, announce: bool) {
        self.usage.replace(read.usage);
        let mut categories = read.categories;
        categories.sort_by_cached_key(|category| (category.kind != ItemKind::Music, TextKey::new(&category.code)));
        if *self.categories.borrow() != categories {
            self.category_panel.set_categories(&categories);
            self.add_picker.set_categories(&categories);
            self.categories.replace(categories);
        }
        let keep = self.selected.with(|item| item.as_ref().map(|item| item.id));
        let is_editing = self.is_dirty.get();
        self.quietly(|| {
            self.take_sequences(read.sequences);
            if is_editing {
                self.selected.set(keep.and_then(|id| self.sequence(id)));
            }
        });
        if is_editing {
            self.update_usage();
            self.notice_edited_gone();
        } else {
            match keep.and_then(|id| self.sequence(id)).or_else(|| self.sequences.get(0)) {
                Some(item) => self.edit(&item, false),
                None => self.start_new(),
            }
        }
        self.loaded.set(true);
        if announce && !self.edited_gone.get() {
            let categories = self.categories.borrow().len();
            self.set_status(
                format!("{} · {}", count(self.sequences.len(), "séquence"), count(categories, "catégorie")),
                false,
            );
        }
    }

    fn take_sequences(&self, mut sequences: Vec<MusicTemplateDto>) {
        sequences.sort_by_cached_key(|sequence| TextKey::new(&sequence.code));
        self.sequences
            .replace_all(sequences.into_iter().map(SequenceItem::new).collect::<Vec<_>>());
    }

    fn sequence(&self, id: i32) -> Option<Rc<SequenceItem>> {
        self.sequences.with(|items| items.iter().find(|item| item.id == id).cloned())
    }

    /// Une horloge, la grille ou une exception vient d'etre ecrite sur ce poste : relit qui se sert de chaque sequence, sans toucher a ce qui est en cours
    /// d'edition. Sans reponse, l'affichage reste tel quel.
    pub async fn refresh_usage(&self) {
        // Une lecture ou une ecriture en cours relit deja la liste.
        if !self.loaded.get() || self.is_busy.get() {
            return;
        }
        let shown = self.selected.get().filter(|_| !self.is_new.get());
        let index = shown.as_ref().and_then(|item| self.sequences.index_of(item)).unwrap_or(0);
        if self.reread().await && shown.is_some() && self.selected.with(Option::is_none) && !self.is_dirty.get() {
            self.show_neighbour(index);
        }
    }

    /// Affiche la sequence de cette place, la derniere si la liste est plus courte ; liste vide : une nouvelle sequence.
    fn show_neighbour(&self, index: usize) {
        self.is_dirty.set(false);
        match self.sequences.get(index.min(self.sequences.len().saturating_sub(1))) {
            Some(item) => self.edit(&item, false),
            None => self.start_new(),
        }
    }

    /// Relit la liste et qui s'en sert, sans toucher a l'edition en cours. Faux : le serveur n'a pas repondu.
    async fn reread(&self) -> bool {
        let version = self.next_read();
        let (store, station) = (self.store.clone(), self.station_id);
        let read: Result<_> =
            background(async move { Ok((store.get_templates(station).await?, Usage::read(&*store, station).await)) }).await;
        let Ok((sequences, usage)) = read else {
            return false;
        };
        if version != self.read_version.get() {
            return true;
        }
        self.usage.replace(usage);
        let keep = self
            .selected
            .with(|item| item.as_ref().map(|item| item.id))
            .filter(|_| !self.is_new.get());
        self.quietly(|| {
            self.take_sequences(sequences);
            self.selected.set(keep.and_then(|id| self.sequence(id)));
        });
        self.update_usage();
        self.notice_edited_gone();
        true
    }

    /// La sequence en cours de modification n'est plus dans la liste : jamais de recreation silencieuse, le poste le dit et donne les deux issues.
    fn notice_edited_gone(&self) {
        let id = self.editing_id.get();
        if self.is_new.get() || id == 0 || self.sequence(id).is_some() {
            return;
        }
        let gone = self.code.with(|code| edited_gone_text(code));
        self.edited_gone.set(true);
        self.usage_text.set(gone.clone());
        self.is_unused.set(false);
        self.set_status(gone, true);
    }

    // ------------------------------------------------------------------ edition des blocs

    fn add_block(&self) -> Rc<SequenceBlockViewModel> {
        let last = self.blocks.with(|blocks| blocks.iter().map(|block| block.number).max());
        let block = SequenceBlockViewModel::new(last.unwrap_or(0).saturating_add(1));
        self.blocks.push(block.clone());
        self.touch();
        if !self.is_setting.get() {
            self.update_usage();
        }
        block
    }

    async fn remove_block(&self, block: ChosenBlock) {
        let Some(block) = block.filter(|_| self.blocks.len() > 1) else {
            self.set_status("Une séquence garde au moins un bloc", true);
            return;
        };
        if !block.is_empty() {
            let question = if block.slots.len() == 1 {
                format!("Supprimer le bloc {} et sa catégorie ?", block.number)
            } else {
                format!("Supprimer le bloc {} et ses {} ?", block.number, block.count_text())
            };
            let request = ConfirmRequest::destructive(
                question,
                "La séquence garde ses autres blocs ; rien n'est écrit avant « Enregistrer ».",
                "Supprimer le bloc",
            );
            if !self.dialogs.confirm(request).await {
                return;
            }
        }
        if self.add_target.with(|target| target.as_ref() == Some(&block)) {
            self.add_picker.close();
        }
        // Une autre sequence a pu s'afficher pendant la question.
        if let Some(index) = self.blocks.index_of(&block) {
            self.blocks.remove(index);
            self.touch();
        }
    }

    /// Bloc et rang d'une case de la sequence affichee.
    fn place_of(&self, slot: &Rc<SequenceSlotViewModel>) -> Option<(Rc<SequenceBlockViewModel>, usize)> {
        let block = slot.block().filter(|block| self.blocks.index_of(block).is_some())?;
        let index = block.slots.index_of(slot)?;
        Some((block, index))
    }

    fn shift_slot(&self, slot: ChosenSlot, delta: isize) {
        let Some((block, index)) = slot.and_then(|slot| self.place_of(&slot)) else {
            return;
        };
        if let Some(to) = index.checked_add_signed(delta).filter(|to| *to < block.slots.len()) {
            block.slots.move_item(index, to);
            self.touch();
        }
    }

    /// Glisser-deposer : la categorie va a la place `index` du bloc `target`. Rend la case a sa nouvelle place ; aucune si rien n'a bouge.
    pub fn move_slot_to(
        &self,
        slot: &Rc<SequenceSlotViewModel>,
        target: &Rc<SequenceBlockViewModel>,
        index: usize,
    ) -> Option<Rc<SequenceSlotViewModel>> {
        self.blocks.index_of(target)?;
        let (block, from) = self.place_of(slot)?;
        if block == *target {
            let to = if index > from { index - 1 } else { index };
            let to = to.min(block.slots.len() - 1);
            if from == to {
                return None;
            }
            block.slots.move_item(from, to);
            self.touch();
            return Some(slot.clone());
        }
        block.slots.remove(from);
        let moved = slot.moved_to(target);
        target.slots.insert(index.min(target.slots.len()), moved.clone());
        self.touch();
        self.set_status(format!("{} déplacé dans le bloc {}", moved.label, target.number), false);
        Some(moved)
    }

    // ------------------------------------------------------------------ enregistrement

    fn can_save(&self) -> bool {
        self.is_dirty.get() && !self.is_busy.get()
    }

    async fn save(&self) {
        let code = self.typed_code();
        let name = self.name.with(|name| name.trim().to_owned());
        let mut blocks = self.blocks.to_vec();
        blocks.sort_by_key(|block| block.number);
        let slots: Vec<_> = blocks.iter().flat_map(|block| block.slots.to_vec()).collect();
        let missing = if code.is_empty() {
            Some("Le code de la séquence est obligatoire (ex. JOURNEE)")
        } else if name.is_empty() {
            Some("Le nom de la séquence est obligatoire")
        } else if slots.is_empty() {
            Some("Ajoutez au moins une catégorie dans un bloc")
        } else {
            None
        };
        if let Some(missing) = missing {
            self.set_status(missing, true);
            return;
        }
        let empty: Vec<_> = blocks.iter().filter(|block| block.is_empty()).map(|block| block.number).collect();
        if !empty.is_empty() && !self.dialogs.confirm(without_blocks(&empty)).await {
            return;
        }
        let sent = MusicTemplateDto {
            // Le numero de la sequence editee, meme disparue de la liste : le serveur le dit, rien n'est recree.
            id: if self.is_new.get() { 0 } else { self.editing_id.get() },
            station_id: self.station_id,
            code,
            name,
            notes: Some(self.notes.with(|notes| notes.trim().to_owned())).filter(|notes| !notes.is_empty()),
            slots: slots.iter().zip(0..).map(|(slot, position)| slot.to_dto(position)).collect(),
            ..MusicTemplateDto::default()
        };
        self.start_writing();
        let store = self.store.clone();
        match background(async move { store.save_template(&sent).await }).await {
            Err(error) => self.set_status(format!("Enregistrement refusé : {error}"), true),
            Ok(saved) => {
                self.show_saved(saved.clone(), slots.len());
                self.saved.raise(&saved);
            }
        }
        self.end_writing().await;
    }

    fn show_saved(&self, saved: MusicTemplateDto, slot_count: usize) {
        let key = TextKey::new(&saved.code);
        let item = SequenceItem::new(saved);
        self.quietly(|| {
            let code = text::upper(&item.code);
            self.sequences
                .retain(|other| other.id != item.id && text::upper(&other.code) != code);
            let index = self
                .sequences
                .with(|items| items.iter().take_while(|other| TextKey::new(&other.code) < key).count());
            self.sequences.insert(index, item.clone());
        });
        self.edit(&item, false);
        self.set_status(
            format!(
                "Séquence {} enregistrée : {}, {}",
                item.code,
                count(self.blocks.len(), "bloc"),
                count(slot_count, "catégorie")
            ),
            false,
        );
    }

    fn start_writing(&self) {
        self.is_writing.set(true);
        self.enter();
    }

    /// Une relecture demandee pendant l'ecriture se fait maintenant, sans effacer ce que la barre d'etat vient de dire.
    async fn end_writing(&self) {
        self.is_writing.set(false);
        self.leave();
        if self.reload_after_write.take() {
            self.read_all(false).await;
        }
    }

    fn revert(&self) {
        match self.selected.get() {
            Some(item) => self.edit(&item, false),
            None => self.start_new(),
        }
        self.set_status("Modifications abandonnées", false);
    }
}

/// « Enregistrer sans les blocs 2 et 3 ? ».
fn without_blocks(empty: &[i32]) -> ConfirmRequest {
    let (which, detail) = if let [number] = empty {
        (
            format!("le bloc {number}"),
            "Ce bloc n'a aucune catégorie : il ne sera pas enregistré.",
        )
    } else {
        (
            format!("les {}", blocks_text(empty)),
            "Ces blocs n'ont aucune catégorie : ils ne seront pas enregistrés.",
        )
    };
    ConfirmRequest::normal(format!("Enregistrer sans {which} ?"), detail, "Enregistrer quand même").or_else("Continuer l'édition")
}
