use std::{
    cell::{Cell, RefCell},
    fmt,
    path::PathBuf,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use super::{EditorScreenViewModel, PlaylistLineCues, editor_screen::Origin};
use crate::{
    abstractions::{Answer, Keep, start},
    library::MediaLibraryScreenViewModel,
    services::{ConfirmRequest, CueEditorSettings, UiClock, demo_cue_store::NoAudition, station_sync},
    session::StationSession,
    shell::{
        Screen, ScreenSite, ScreenViewModel, ShellViewModel,
        screen_keys::{gesture, is},
    },
    shortcuts::{KeyChord, KeyModifiers, ShortcutScope, shortcut_catalog},
    view_models::{CueEditorViewModel, CueSource, ListenVolumeViewModel, time_text},
};

/// Ecran « Éditeur de cue », ouvert depuis la playlist ou la mediatheque. Fermer revient a l'ecran d'origine, avec confirmation si des marqueurs ne sont pas
/// enregistres. La pre-ecoute s'arrete quand on quitte l'ecran.
pub struct CueEditorScreenViewModel {
    base: Rc<EditorScreenViewModel>,
    this: Weak<Self>,
    session: Rc<StationSession>,
    clock: Rc<dyn UiClock>,
    settings: RefCell<CueEditorSettings>,
    settings_path: PathBuf,
    /// Les preferences du poste sont lues, ou l'operateur les a changees avant.
    has_settings: Cell<bool>,
    pub editor: Observable<Option<Rc<CueEditorViewModel>>>,
    source: Observable<Option<CueSourceRef>>,
    followed: Keep,
    /// La mediatheque a change pendant que l'ecran n'etait pas affiche.
    is_stale: Cell<bool>,
    pub close_command: Command,
    pub reload_external_command: Command,
}

/// Magasin de l'editeur ouvert.
#[derive(Debug, Clone)]
struct CueSourceRef(CueSource);

impl PartialEq for CueSourceRef {
    fn eq(&self, other: &Self) -> bool {
        self.0.is_same(&other.0)
    }
}

bindable!(CueEditorScreenViewModel: ScreenViewModel {
    editor, fn has_content, fn is_empty, fn listen_volume, fn cursor_then_key_text, fn is_playlist_line, fn playlist_line_text, fn can_save_to_library,
    fn also_save_to_library = set_also_save_to_library, close_command, reload_external_command, ..base
});

impl fmt::Debug for CueEditorScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("CueEditorScreenViewModel")
    }
}

impl CueEditorScreenViewModel {
    pub fn new(site: &ScreenSite) -> Rc<Self> {
        let screen = Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: EditorScreenViewModel::new(site, "cue", "Éditeur de cue", "Icon.audio-waveform", ShortcutScope::CueEditor),
            this: this.clone(),
            session: site.session.clone(),
            clock: site.clock.clone(),
            settings: RefCell::default(),
            settings_path: site.data_dir.join("cue-editor.json"),
            has_settings: Cell::default(),
            editor: Observable::default(),
            source: Observable::default(),
            followed: Keep::default(),
            is_stale: Cell::default(),
            close_command: Command::future(this, |screen: Rc<Self>| async move {
                screen.close().await;
            }),
            reload_external_command: Command::future(this, |screen: Rc<Self>| async move { screen.reload_external().await }),
        });
        site.session.sync.changed().on(&screen.this, |screen, domains| {
            if station_sync::touches(domains, station_sync::CUES) {
                screen.on_changed_elsewhere();
            }
        });
        screen.read_settings();
        screen
    }

    fn read_settings(&self) {
        let (this, path) = (self.this.clone(), self.settings_path.clone());
        start(async move {
            let settings = CueEditorSettings::load(path).await;
            if let Some(screen) = this.upgrade()
                && !screen.has_settings.replace(true)
            {
                screen.settings.replace(settings.clone());
                if let Some(editor) = screen.editor.get() {
                    editor.show_advanced.set(settings.show_advanced);
                    editor.wave_normalized.set(settings.wave_normalized);
                }
            }
        });
    }

    pub fn has_content(&self) -> bool {
        self.editor.with(Option::is_some)
    }

    pub fn is_empty(&self) -> bool {
        !self.has_content()
    }

    pub fn screen(&self) -> &EditorScreenViewModel {
        &self.base
    }

    /// Volume de l'ecoute au casque dans cet editeur : ni le gain de l'element, ni ses marqueurs.
    pub fn listen_volume(&self) -> Option<Rc<ListenVolumeViewModel>> {
        self.session.listening().map(|listening| listening.cue.clone())
    }

    pub fn cursor_then_key_text(&self) -> String {
        format!(
            "Placez le curseur (clic, ← → 0,1 s · {} 1 s · {} 0,01 s), puis la touche du marqueur",
            shortcut_catalog::modifier_name(KeyModifiers::SHIFT),
            shortcut_catalog::command_key_name()
        )
    }

    /// Ouvre un element : `id` est sa cle dans `source`. Un autre element ouvert avec des marqueurs non enregistres demande confirmation ; faux si l'operateur
    /// garde l'edition en cours.
    pub async fn open(&self, source: CueSource, id: i64, origin: Origin) -> bool {
        let source = CueSourceRef(source);
        if let Some(current) = self.editor.get() {
            let is_same = current.media_item_id() == Some(id) && self.source.with(|open| open.as_ref() == Some(&source));
            if is_same {
                // L'edition continue, mais la case « aussi dans la mediatheque » repart decochee.
                self.base.set_return(origin);
                self.set_also_save_to_library(false);
                return true;
            }
            if !self.confirm_discard(&current).await {
                return false;
            }
            self.release(&current);
        }
        self.base.set_return(origin);
        self.source.set(Some(source.clone()));
        let studio = self.session.studio();
        let audition = studio.map_or_else(|| Arc::new(NoAudition) as _, |studio| studio.cue_audition.clone());
        let editor = CueEditorViewModel::new(source.0, audition, &*self.clock);
        {
            let settings = self.settings.borrow();
            editor.show_advanced.set(settings.show_advanced);
            editor.wave_normalized.set(settings.wave_normalized);
        }
        self.follow(&editor);
        self.editor.set(Some(editor.clone()));
        editor.load(id).await;
        true
    }

    fn follow(&self, editor: &CueEditorViewModel) {
        let when = |act: fn(&Self, bool)| {
            let this = self.this.clone();
            move |value: &bool| {
                if let Some(screen) = this.upgrade() {
                    act(&screen, *value);
                }
            }
        };
        let badge = when(|screen, is_dirty| screen.base.badge(if is_dirty { "●" } else { "" }, "warning"));
        let advanced = when(|screen, is_shown| screen.keep(|settings| settings.show_advanced = is_shown));
        let normalized = when(|screen, is_normalized| screen.keep(|settings| settings.wave_normalized = is_normalized));
        let this = self.this.clone();
        let close = editor.close_requested.subscribe(move |()| {
            let this = this.clone();
            start(async move {
                if let Some(screen) = this.upgrade() {
                    screen.close().await;
                }
            });
        });
        self.followed.add(editor.is_dirty.subscribe(badge));
        self.followed.add(editor.show_advanced.subscribe(advanced));
        self.followed.add(editor.wave_normalized.subscribe(normalized));
        self.followed.add(close);
    }

    /// Retient une preference du poste.
    fn keep(&self, change: impl FnOnce(&mut CueEditorSettings)) {
        let mut settings = self.settings.borrow().clone();
        change(&mut settings);
        if *self.settings.borrow() != settings {
            self.has_settings.set(true);
            settings.save(&self.settings_path);
            self.settings.replace(settings);
        }
    }

    // ---- reperes d'une ligne de la playlist

    fn line(&self) -> Option<Rc<PlaylistLineCues>> {
        self.source.with(|source| match source {
            Some(CueSourceRef(CueSource::Line(line))) => Some(line.clone()),
            _ => None,
        })
    }

    /// L'editeur montre les reperes d'une ligne de la playlist, et non la fiche de la mediatheque.
    pub fn is_playlist_line(&self) -> bool {
        self.line().is_some()
    }

    /// Bandeau de l'editeur : ce qu'enregistrer change.
    pub fn playlist_line_text(&self) -> String {
        let Some(line) = self.line() else { return String::new() };
        format!(
            "Repères de la ligne de {} dans la playlist : enregistrer change ce que l'antenne jouera pour cette ligne.",
            line.line.time_text()
        )
    }

    /// La case « Enregistrer aussi dans la médiathèque » existe.
    pub fn can_save_to_library(&self) -> bool {
        self.line().is_some_and(|line| line.can_save_to_library())
    }

    /// Decochee a chaque ouverture ; cochee, la fiche de l'element change aussi.
    pub fn also_save_to_library(&self) -> bool {
        self.line().is_some_and(|line| line.also_library.get())
    }

    pub fn set_also_save_to_library(&self, also: bool) {
        if let Some(line) = self.line() {
            line.also_library.set(also);
        }
    }

    // ---- fermeture

    /// Ferme l'editeur et revient a l'ecran d'origine. Vrai si ferme.
    pub async fn close(&self) -> bool {
        if let Some(editor) = self.editor.get() {
            if !self.confirm_discard(&editor).await {
                return false;
            }
            self.release(&editor);
        }
        self.base.go_back();
        true
    }

    async fn confirm_discard(&self, editor: &CueEditorViewModel) -> bool {
        if !editor.is_dirty.get() {
            return true;
        }
        let item = time_text::item_quoted(&editor.artist.get(), &editor.title.get());
        let detail = format!(
            "Les marqueurs modifiés depuis le dernier enregistrement seront perdus. {} dans l'éditeur enregistre et ferme.",
            shortcut_catalog::display("Return")
        );
        let request = ConfirmRequest::destructive(
            format!("Fermer sans enregistrer les marqueurs de {item} ?"),
            detail,
            "Fermer sans enregistrer",
        );
        self.base.dialogs.confirm(request.or_else("Continuer l'édition")).await
    }

    fn release(&self, editor: &Rc<CueEditorViewModel>) {
        editor.dispose();
        let is_open = self.editor.with(|open| open.as_ref().is_some_and(|open| Rc::ptr_eq(open, editor)));
        if is_open {
            self.followed.clear();
            self.editor.set(None);
            self.source.set(None);
            self.base.badge("", "warning");
        }
    }

    // ---- change ailleurs

    fn on_changed_elsewhere(&self) {
        let Some(editor) = self.editor.get() else { return };
        if self.base.base.is_active.get() {
            start(async move { editor.on_external_change().await });
        } else {
            self.is_stale.set(true);
        }
    }

    /// « Recharger » du bandeau : la version du serveur remplace les marqueurs modifies ici, apres confirmation.
    async fn reload_external(&self) {
        let Some(editor) = self.editor.get() else { return };
        if editor.is_dirty.get() {
            let item = time_text::item_quoted(&editor.artist.get(), &editor.title.get());
            let request = ConfirmRequest::destructive(
                format!("Recharger les marqueurs de {item} ?"),
                "Ils ont été modifiés ailleurs ; vos marqueurs non enregistrés seront remplacés par la version du serveur.",
                "Recharger",
            );
            if !self.base.dialogs.confirm(request.or_else("Continuer l'édition")).await {
                return;
            }
        }
        editor.reload_from_server().await;
    }

    /// Une demande d'un autre ecran : celui-ci s'affiche, puis s'ouvre dessus.
    fn show(&self, shell: &Weak<ShellViewModel>, source: CueSource, id: i64) {
        let (Some(shell), this) = (shell.upgrade(), self.this.clone()) else {
            return;
        };
        let origin = shell.origin();
        shell.navigate("cue");
        start(async move {
            if let Some(screen) = this.upgrade() {
                screen.open(source, id, origin).await;
            }
        });
    }
}

impl Screen for CueEditorScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base.base
    }

    fn is_editor(&self) -> bool {
        true
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn attached(&self, shell: &Rc<ShellViewModel>) {
        let (main, weak) = (shell.main(), Rc::downgrade(shell));
        let at = weak.clone();
        main.cue_editor_requested.on(&self.this, move |screen, id| {
            screen.show(&at, CueSource::Store(screen.session.cues.clone()), *id);
        });
        let at = weak.clone();
        main.line_cue_editor_requested.on(&self.this, move |screen, line| {
            let session = &screen.session;
            let cues = PlaylistLineCues::new(session.main.clone(), line.clone(), session.cues.clone(), session.media_cues());
            screen.show(&at, CueSource::Line(cues), line.id);
        });
        if let Some(library) = shell.screen::<MediaLibraryScreenViewModel>("mediatheque") {
            library.cue_editor_requested.on(&self.this, move |screen, id| {
                screen.show(&weak, CueSource::Store(screen.session.media_cues()), *id);
            });
        }
    }

    fn on_activated(&self) {
        if let Some(editor) = self.editor.get()
            && self.is_stale.take()
        {
            start(async move { editor.on_external_change().await });
        }
    }

    /// La pre-ecoute s'arrete, l'edition reste ouverte (le rail le signale par « ● »).
    fn on_deactivated(&self) {
        if let Some(editor) = self.editor.get() {
            editor.stop_audition();
        }
        self.set_also_save_to_library(false);
    }

    fn needs_close_confirmation(&self) -> bool {
        self.editor
            .with(|editor| editor.as_ref().is_some_and(|editor| editor.is_dirty.get()))
    }

    fn confirm_close(&self) -> Answer<bool> {
        let this = self.this.clone();
        Box::pin(async move {
            match this.upgrade().and_then(|screen| Some((screen.editor.get()?, screen))) {
                Some((editor, screen)) => screen.confirm_discard(&editor).await,
                None => true,
            }
        })
    }

    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        if self.base.handle_common_key(chord) {
            return true;
        }
        let Some(editor) = self.editor.get() else {
            let is_back = is(chord, "Escape", KeyModifiers::NONE);
            if is_back {
                self.base.go_back();
            }
            return is_back;
        };
        // Champs de temps : la saisie garde ses touches.
        !in_text_input && gesture(chord).is_some_and(|gesture| editor.handle_key(&gesture))
    }
}
