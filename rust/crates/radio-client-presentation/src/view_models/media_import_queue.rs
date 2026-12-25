use std::{
    cell::{Cell, RefCell},
    collections::HashSet,
    fmt, fs, io,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::Arc,
};

use futures_util::future::{AbortHandle, abortable};
use radio_client_core::{Progress, Result, media_store::MediaStore};
use radio_contracts::{MediaUploadRequest, MediaUploadResultDto, text};
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, Observable, ObservableList},
};

use super::{CategoryItem, time_text};
use crate::{
    abstractions::{Inbox, LocalEvent, background, blocking, start},
    numbers,
};

/// Etat d'une ligne de la bande IMPORTS, toujours ecrit en toutes lettres a cote de la barre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MediaImportState {
    /// En file, pas encore partie (ou retenue : categorie a choisir, tags a saisir).
    #[default]
    Pending,
    /// Le fichier part vers le serveur (« ENVOI 43 % »).
    Uploading,
    /// Tout est envoye, le serveur range, analyse et cree la fiche.
    Analyzing,
    Added,
    /// Le contenu etait deja dans la base : la fiche existante est renvoyee, rien n'est cree.
    Duplicate,
    Cancelled,
    Error,
}

bindable_enum! {
    MediaImportState { Pending, Uploading, Analyzing, Added, Duplicate, Cancelled, Error }
}

/// Une ligne de la bande IMPORTS : un fichier du poste, sa categorie cible, sa progression et son etat ecrit.
pub struct MediaImportItem {
    pub local_path: PathBuf,
    pub file_name: String,
    pub length: i64,
    pub size_text: String,
    /// Categorie cible ; `None` = a choisir dans la bande avant le depart.
    pub category_id: Observable<Option<i32>>,
    pub category_name: Observable<String>,
    pub state: Observable<MediaImportState>,
    /// Part envoyee (0..1).
    pub progress: Observable<f64>,
    /// Avertissement du serveur, raison d'un doublon ou message d'erreur.
    pub message: Observable<String>,
    /// Identifiant de la fiche creee (ou existante pour un doublon).
    pub result_id: Observable<Option<i64>>,
    transfer: RefCell<Option<AbortHandle>>,
    /// Vrai apres DÉMARRER : la ligne retenue (tags a saisir) peut partir.
    released: Observable<bool>,
    /// Titre et artiste saisis dans la bande a la place des tags du fichier (un seul fichier).
    manual_tags: RefCell<Option<(String, String)>>,
}

bindable!(MediaImportItem {
    file_name,
    length,
    size_text,
    category_id,
    category_name,
    state,
    progress,
    message,
    result_id,
    fn needs_category,
    fn is_finished,
    fn is_active,
    fn is_success,
    fn can_cancel,
    fn state_text
});

impl fmt::Debug for MediaImportItem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaImportItem({} {})", self.file_name, self.state_text())
    }
}

impl MediaImportItem {
    fn new(local_path: PathBuf, length: i64, category_id: Option<i32>, category_name: Option<&str>) -> Rc<Self> {
        Rc::new(Self {
            file_name: file_name(&local_path),
            local_path,
            length,
            size_text: MediaImportQueue::size_label(length),
            category_id: Observable::new(category_id),
            category_name: Observable::new(category_name.unwrap_or_default().to_owned()),
            state: Observable::default(),
            progress: Observable::default(),
            message: Observable::default(),
            result_id: Observable::default(),
            transfer: RefCell::default(),
            released: Observable::default(),
            manual_tags: RefCell::default(),
        })
    }

    pub fn needs_category(&self) -> bool {
        self.category_id.get().is_none()
    }

    pub fn is_finished(&self) -> bool {
        use MediaImportState::{Added, Cancelled, Duplicate, Error};
        matches!(self.state.get(), Added | Duplicate | Cancelled | Error)
    }

    pub fn is_active(&self) -> bool {
        matches!(self.state.get(), MediaImportState::Uploading | MediaImportState::Analyzing)
    }

    pub fn is_success(&self) -> bool {
        matches!(self.state.get(), MediaImportState::Added | MediaImportState::Duplicate)
    }

    pub fn can_cancel(&self) -> bool {
        !self.is_finished()
    }

    pub fn state_text(&self) -> String {
        match self.state.get() {
            MediaImportState::Pending => "EN ATTENTE",
            MediaImportState::Uploading => {
                let percent = (self.progress.get().clamp(0.0, 1.0) * 100.0).round_ties_even();
                return format!("ENVOI {percent} %");
            }
            MediaImportState::Analyzing => "ANALYSE",
            MediaImportState::Added => "AJOUTÉ",
            MediaImportState::Duplicate => "DOUBLON",
            MediaImportState::Cancelled => "ANNULÉ",
            MediaImportState::Error => "ERREUR",
        }
        .to_owned()
    }

    fn is_pending(&self) -> bool {
        self.state.get() == MediaImportState::Pending
    }

    fn report(&self, value: f64) {
        if self.is_active() && !value.is_nan() {
            self.progress.set(value.clamp(0.0, 1.0));
            if value >= 1.0 {
                self.state.set(MediaImportState::Analyzing);
            }
        }
    }

    fn interrupt(&self) {
        if let Some(transfer) = &*self.transfer.borrow() {
            transfer.abort();
        }
    }
}

/// Taille d'un fichier, 0 s'il ne se lit pas. Appelee hors du fil de l'interface.
pub type LengthOf = Arc<dyn Fn(&Path) -> i64 + Send + Sync>;

/// File d'envoi de la mediatheque : une ligne par fichier, deux transferts a la fois dans l'ordre d'arrivee, annulation par ligne ou globale, categorie choisie
/// dans la bande quand la cible n'en donne pas, tags du fichier gardes par defaut. Le magasin fait le reste (copie, analyse, fiche) ; ici on ne garde que ce
/// qu'il repond. Un transfert parti va au bout meme si l'antenne se ferme.
pub struct MediaImportQueue {
    this: Weak<Self>,
    store: Arc<dyn MediaStore>,
    length_of: LengthOf,
    pumping: Cell<bool>,

    /// Un envoi s'est termine (ajout ou doublon) : le navigateur met la liste et l'arbre a jour.
    pub completed: LocalEvent<(Rc<MediaImportItem>, MediaUploadResultDto)>,
    /// Plus aucun transfert en cours ni en attente.
    pub idle: LocalEvent<()>,
    pub items: ObservableList<Rc<MediaImportItem>>,
    /// Categories proposees dans la bande quand un fichier n'a pas de cible.
    pub categories: ObservableList<Rc<CategoryItem>>,
    /// Garder titre / artiste / album des tags du fichier (par defaut). Decoche : les fichiers attendent DÉMARRER pour laisser saisir Titre / Artiste.
    pub keep_file_tags: Observable<bool>,
    /// Titre et artiste appliques quand un seul fichier est retenu et que les tags du fichier ne sont pas gardes.
    pub title: Observable<String>,
    pub artist: Observable<String>,
    /// Categorie choisie dans la bande pour les fichiers sans cible.
    pub pending_category: Observable<Option<Rc<CategoryItem>>>,

    pub start_held_command: Command,
    pub cancel_command: Command,
    pub cancel_all_command: Command,
    pub clear_finished_command: Command,
}

bindable!(MediaImportQueue {
    items,
    categories,
    keep_file_tags,
    title,
    artist,
    pending_category,
    fn is_visible,
    fn summary_text,
    fn has_held,
    fn needs_category,
    fn active_count,
    fn has_finished,
    fn show_tag_fields,
    start_held_command,
    cancel_command,
    cancel_all_command,
    clear_finished_command
});

impl fmt::Debug for MediaImportQueue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MediaImportQueue({})", self.summary_text())
    }
}

impl MediaImportQueue {
    pub const PARALLELISM: usize = 2;
    /// Extensions acceptees a l'ajout (selecteur, dossier, depot depuis l'explorateur).
    pub const AUDIO_EXTENSIONS: [&str; 9] = [".mp3", ".flac", ".wav", ".aac", ".m4a", ".ogg", ".opus", ".aif", ".aiff"];

    pub fn new(store: Arc<dyn MediaStore>) -> Rc<Self> {
        Self::with_length(store, Arc::new(|path| fs::metadata(path).map_or(0, |file| file.len() as i64)))
    }

    pub fn with_length(store: Arc<dyn MediaStore>, length_of: LengthOf) -> Rc<Self> {
        let queue = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            store,
            length_of,
            pumping: Cell::default(),
            completed: LocalEvent::new(),
            idle: LocalEvent::new(),
            items: ObservableList::new(),
            categories: ObservableList::new(),
            keep_file_tags: Observable::new(true),
            title: Observable::default(),
            artist: Observable::default(),
            pending_category: Observable::default(),
            start_held_command: Command::new(this, Self::start_held).when(this, Self::can_start_held),
            cancel_command: Command::with(this, |queue: &Self, item: Option<Rc<MediaImportItem>>| {
                if let Some(item) = item {
                    queue.cancel(&item);
                }
            }),
            cancel_all_command: Command::new(this, Self::cancel_all).when(this, |queue| queue.any(|item| !item.is_finished())),
            clear_finished_command: Command::new(this, |queue: &Self| queue.items.retain(|item| !item.is_finished()))
                .when(this, Self::has_finished),
        });
        queue.keep_file_tags.changed(&queue.this, |queue, _| queue.pump());
        queue
    }

    /// La bande se montre des qu'il y a une ligne et disparait quand tout est efface.
    pub fn is_visible(&self) -> bool {
        !self.items.is_empty()
    }

    /// Titre et artiste n'ont de sens que pour un seul fichier retenu sans les tags du fichier.
    pub fn show_tag_fields(&self) -> bool {
        !self.keep_file_tags.get() && self.held().len() == 1
    }

    pub fn has_held(&self) -> bool {
        !self.held().is_empty()
    }

    pub fn needs_category(&self) -> bool {
        self.held().iter().any(|item| item.needs_category())
    }

    pub fn active_count(&self) -> i32 {
        self.count(|item| item.is_active()) as i32
    }

    pub fn has_finished(&self) -> bool {
        self.any(MediaImportItem::is_finished)
    }

    pub fn summary_text(&self) -> String {
        let of = |state| self.count(|item| item.state.get() == state);
        let (pending, held) = (of(MediaImportState::Pending), self.held().len());
        let mut parts = Vec::new();
        let mut add = |count: usize, word: &str| {
            if count > 0 {
                parts.push(format!("{count} {word}"));
            }
        };
        add(self.count(|item| item.is_active()), "en cours");
        add(pending, if held == pending { "à démarrer" } else { "en attente" });
        for (state, word) in [
            (MediaImportState::Added, "ajouté"),
            (MediaImportState::Duplicate, "doublon"),
            (MediaImportState::Error, "erreur"),
            (MediaImportState::Cancelled, "annulé"),
        ] {
            let count = of(state);
            add(count, &format!("{word}{}", if count > 1 { "s" } else { "" }));
        }
        parts.join(" · ")
    }

    fn count(&self, matches: impl Fn(&MediaImportItem) -> bool) -> usize {
        self.items.with(|items| items.iter().filter(|item| matches(item)).count())
    }

    fn any(&self, matches: impl Fn(&MediaImportItem) -> bool) -> bool {
        self.items.with(|items| items.iter().any(|item| matches(item)))
    }

    // ------------------------------------------------------------------ ajout

    pub fn is_audio_file(path: &Path) -> bool {
        let name = file_name(path);
        let extension = name.rfind('.').map_or("", |dot| &name[dot..]);
        Self::AUDIO_EXTENSIONS.iter().any(|known| known.eq_ignore_ascii_case(extension))
    }

    /// Fichiers audio d'une liste de chemins : les dossiers sont parcourus recursivement, le reste ignore. Ordre stable, sans doublon. Lit le disque.
    pub fn expand_audio_files(paths: &[PathBuf]) -> Vec<PathBuf> {
        let mut result = Vec::new();
        let mut seen = HashSet::new();
        for path in paths {
            if path.to_string_lossy().trim().is_empty() {
                continue;
            }
            let files = if path.is_dir() {
                // Un dossier qui ne se lit pas en entier est ignore.
                audio_files_in(path).unwrap_or_default()
            } else if Self::is_audio_file(path) {
                vec![path.clone()]
            } else {
                Vec::new()
            };
            result.extend(files.into_iter().filter(|file| seen.insert(folded(file))));
        }
        result
    }

    /// Met des fichiers en file (dossiers developpes, extensions filtrees). Sans categorie, ou quand les tags du fichier ne sont pas gardes, les lignes restent
    /// EN ATTENTE jusqu'a DÉMARRER. Rend le nombre de lignes ajoutees.
    pub async fn enqueue(&self, paths: Vec<PathBuf>, category_id: Option<i32>, category_name: Option<&str>) -> usize {
        let length_of = self.length_of.clone();
        let files = blocking(move || {
            let files = Self::expand_audio_files(&paths);
            files.into_iter().map(|file| (length_of(&file), file)).collect::<Vec<_>>()
        })
        .await
        .unwrap_or_default();
        let mut queued: HashSet<String> = self.items.with(|items| {
            items
                .iter()
                .filter(|item| !item.is_finished())
                .map(|item| folded(&item.local_path))
                .collect()
        });
        // Deja en file : pas deux fois.
        let added: Vec<_> = files
            .into_iter()
            .filter(|(_, file)| queued.insert(folded(file)))
            .map(|(length, file)| MediaImportItem::new(file, length, category_id, category_name))
            .collect();
        let count = added.len();
        self.items.extend(added);
        self.pump();
        count
    }

    /// Lignes retenues : sans categorie, ou en attente d'un DÉMARRER parce que les tags du fichier ne sont pas gardes.
    fn held(&self) -> Vec<Rc<MediaImportItem>> {
        let keep = self.keep_file_tags.get();
        self.items.with(|items| {
            let held = items.iter().filter(|item| item.is_pending() && (item.needs_category() || !keep));
            held.cloned().collect()
        })
    }

    fn can_start_held(&self) -> bool {
        let held = self.held();
        !held.is_empty() && (self.pending_category.get().is_some() || held.iter().all(|item| !item.needs_category()))
    }

    /// DÉMARRER : donne la categorie choisie aux lignes qui n'en ont pas et lance tout ce qui est retenu.
    fn start_held(&self) {
        let held = self.held();
        let (title, artist) = (self.title.get().trim().to_owned(), self.artist.get().trim().to_owned());
        // Sans les tags du fichier, Titre / Artiste ne s'appliquent qu'a un fichier seul (les memes valeurs sur dix fichiers n'auraient pas de sens).
        let is_tagged = !self.keep_file_tags.get() && held.len() == 1 && !(title.is_empty() && artist.is_empty());
        let category = self.pending_category.get();
        for item in &held {
            if let Some(category) = category.as_ref().filter(|_| item.needs_category()) {
                item.category_name.set(category.name.clone());
                item.category_id.set(category.id);
            }
            item.released.set(true);
            if is_tagged {
                item.manual_tags.replace(Some((title.clone(), artist.clone())));
            }
        }
        self.title.set("");
        self.artist.set("");
        self.pump();
    }

    // ------------------------------------------------------------------ pompe : deux transferts a la fois, dans l'ordre

    fn is_ready(&self, item: &MediaImportItem) -> bool {
        item.is_pending() && !item.needs_category() && (self.keep_file_tags.get() || item.released.get())
    }

    fn pump(&self) {
        let Some(this) = self.this.upgrade() else { return };
        if self.pumping.replace(true) {
            return;
        }
        while self.count(MediaImportItem::is_active) < Self::PARALLELISM {
            let next = self.items.with(|items| items.iter().find(|item| self.is_ready(item)).cloned());
            let Some(item) = next else { break };
            let queue = this.clone();
            // L'etat change ici : la boucle compte ce transfert, meme s'il attend son tour pour commencer.
            item.state.set(MediaImportState::Uploading);
            item.progress.set(0.0);
            start(async move { queue.run(item).await });
        }
        self.pumping.set(false);
    }

    async fn run(&self, item: Rc<MediaImportItem>) {
        let (transfer, handle) = abortable(self.upload(item.clone()));
        item.transfer.replace(Some(handle));
        let outcome = transfer.await;
        item.transfer.take();
        let mut result = None;
        match outcome {
            Err(_) => {
                item.message.set("");
                item.state.set(MediaImportState::Cancelled);
            }
            Ok(Err(error)) => {
                item.message.set(error.to_string());
                item.state.set(MediaImportState::Error);
            }
            Ok(Ok(uploaded)) => {
                let warning = uploaded.warning.clone();
                item.progress.set(1.0);
                item.result_id.set(uploaded.item.id);
                if uploaded.created {
                    item.message.set(warning.unwrap_or_default());
                    item.state.set(MediaImportState::Added);
                } else {
                    let headline = time_text::item_label(&uploaded.item.artist, &uploaded.item.title);
                    let warning = warning.map(|warning| format!(" · {warning}")).unwrap_or_default();
                    item.message.set(format!("déjà dans la base : {headline}{warning}"));
                    item.state.set(MediaImportState::Duplicate);
                }
                result = Some(uploaded);
            }
        }
        if let Some(result) = result {
            self.completed.raise(&(item, result));
        }
        self.pump();
        let is_idle = !self.any(|item| item.is_active() || self.is_ready(item));
        if is_idle {
            self.idle.raise(&());
        }
    }

    async fn upload(&self, item: Rc<MediaImportItem>) -> Result<MediaUploadResultDto> {
        let tags = item.manual_tags.borrow().clone();
        let keep_file_tags = tags.is_none();
        let (title, artist) = tags.unwrap_or_default();
        let request = MediaUploadRequest {
            category_id: item.category_id.get().unwrap_or_default(),
            file_name: item.file_name.clone(),
            length: item.length,
            keep_file_tags,
            title: Some(title).filter(|title| !title.is_empty()),
            artist: Some(artist).filter(|artist| !artist.is_empty()),
        };
        let (store, path) = (self.store.clone(), item.local_path.clone());
        let received = Inbox::new(move |value: f64| item.report(value));
        let progress: Progress<f64> = Arc::new(received.sender());
        background(async move { store.upload(&path, &request, Some(&progress)).await }).await
    }

    // ------------------------------------------------------------------ annulation et nettoyage

    /// Annule une ligne : en attente, elle est retiree de la course ; en cours, le transfert est interrompu.
    fn cancel(&self, item: &MediaImportItem) {
        if item.is_pending() {
            item.state.set(MediaImportState::Cancelled);
            self.pump();
        } else {
            item.interrupt();
        }
    }

    fn cancel_all(&self) {
        let items = self.items.to_vec();
        for item in items.iter().filter(|item| item.is_pending()) {
            item.state.set(MediaImportState::Cancelled);
        }
        for item in items.iter().filter(|item| item.is_active()) {
            item.interrupt();
        }
    }

    /// « 4,2 Mo », « 812 Ko », « 1,1 Go ».
    pub fn size_label(bytes: i64) -> String {
        const KILO: i64 = 1 << 10;
        const MEGA: i64 = 1 << 20;
        const GIGA: i64 = 1 << 30;
        let of = |unit: i64| bytes as f64 / unit as f64;
        match bytes {
            GIGA.. => format!("{} Go", numbers::french_fixed(of(GIGA), 1)),
            MEGA.. => format!("{} Mo", numbers::french_fixed(of(MEGA), 1)),
            KILO.. => format!("{} Ko", numbers::french_fixed(of(KILO), 0)),
            _ => format!("{bytes} o"),
        }
    }
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

fn folded(path: &Path) -> String {
    text::upper(&path.to_string_lossy())
}

fn audio_files_in(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    let mut pending = vec![folder.to_owned()];
    // Un raccourci vers un dossier parent ferait tourner en rond.
    let mut linked = HashSet::new();
    while let Some(folder) = pending.pop() {
        for entry in fs::read_dir(&folder)? {
            let entry = entry?;
            let path = entry.path();
            let is_link = entry.file_type()?.is_symlink();
            if path.is_dir() {
                if !is_link || linked.insert(fs::canonicalize(&path)?) {
                    pending.push(path);
                }
            } else if MediaImportQueue::is_audio_file(&path) {
                files.push(path);
            }
        }
    }
    files.sort_by_cached_key(|file| folded(file).encode_utf16().collect::<Vec<_>>());
    Ok(files)
}
