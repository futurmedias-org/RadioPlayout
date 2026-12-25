use std::{
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_client_core::{
    Result,
    mix_auditioner::{MixAudition, MixAuditionRequest},
};
use radio_ui::{
    bindable,
    instruments::MixHandle,
    model::{Command, Observable, ToValue, watch},
};

use super::{EditorScreenViewModel, editor_screen::Origin};
use crate::{
    abstractions::{Answer, Keep, start},
    services::{ConfirmRequest, UiClock},
    session::StationSession,
    shell::{
        Screen, ScreenSite, ScreenViewModel, ShellViewModel,
        screen_keys::{gesture, is, nudge_ms, press},
    },
    shortcuts::{KeyChord, KeyModifiers, ShortcutScope},
    view_models::{ListenVolumeViewModel, MixEditorViewModel, PlaylistItemViewModel, mix_editor_view_model::handle_name, time_text},
};

const HANDLES: [MixHandle; 5] = [
    MixHandle::Segue,
    MixHandle::PrevCueOut,
    MixHandle::PrevFadeEnd,
    MixHandle::NextCueIn,
    MixHandle::NextFadeEnd,
];

/// Ecran « Éditeur de mix » : la transition entre deux lignes consecutives de la playlist, au clavier comme a la souris.
pub struct MixEditorScreenViewModel {
    base: Rc<EditorScreenViewModel>,
    this: Weak<Self>,
    session: Rc<StationSession>,
    clock: Rc<dyn UiClock>,
    pub editor: Observable<Option<Rc<MixEditorViewModel>>>,
    followed: Keep,
    /// Les cinq poignees, dans l'ordre des touches 1 a 5.
    pub handles: Vec<Rc<MixHandleOption>>,
    pub close_command: Command,
}

bindable!(MixEditorScreenViewModel: ScreenViewModel { editor, fn has_content, fn is_empty, fn listen_volume, handles, close_command, ..base });

impl fmt::Debug for MixEditorScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MixEditorScreenViewModel")
    }
}

/// Une poignee sur son bouton : touche, nom, valeur ecrite, choisie ou non.
#[derive(Debug)]
pub struct MixHandleOption {
    screen: Weak<MixEditorScreenViewModel>,
    pub handle: MixHandle,
    pub key: &'static str,
    pub label: &'static str,
    pub select_command: Command,
}

bindable!(MixHandleOption { handle, key, label, fn value_text, fn is_selected, select_command });

impl MixHandleOption {
    fn new(screen: Weak<MixEditorScreenViewModel>, handle: MixHandle, key: &'static str) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| Self {
            screen,
            handle,
            key,
            label: handle_name(handle),
            select_command: Command::new(this, |option: &Self| {
                if let Some(editor) = option.editor() {
                    editor.selected_handle.set(option.handle);
                }
            }),
        })
    }

    fn editor(&self) -> Option<Rc<MixEditorViewModel>> {
        self.screen.upgrade()?.editor.get()
    }

    pub fn value_text(&self) -> String {
        self.editor()
            .map(|editor| editor.handle_value_text(self.handle))
            .unwrap_or_default()
    }

    pub fn is_selected(&self) -> bool {
        self.editor().is_some_and(|editor| editor.selected_handle.get() == self.handle)
    }
}

/// Poste sans audio : l'editeur le dit et reste utilisable pour caler.
struct NoMixAudition;

impl MixAudition for NoMixAudition {
    fn is_available(&self) -> bool {
        false
    }

    fn is_playing(&self) -> bool {
        false
    }

    fn previous_position_ms(&self) -> Option<i32> {
        None
    }

    fn next_position_ms(&self) -> Option<i32> {
        None
    }

    fn peak(&self) -> (f32, f32) {
        (0.0, 0.0)
    }

    fn play_transition(&self, _request: &MixAuditionRequest) -> Result<()> {
        Ok(())
    }

    fn stop(&self) {}
}

impl MixEditorScreenViewModel {
    pub fn new(site: &ScreenSite) -> Rc<Self> {
        Rc::new_cyclic(|this: &Weak<Self>| Self {
            base: EditorScreenViewModel::new(site, "mix", "Éditeur de mix", "Icon.blend", ShortcutScope::MixEditor),
            this: this.clone(),
            session: site.session.clone(),
            clock: site.clock.clone(),
            editor: Observable::default(),
            followed: Keep::default(),
            handles: HANDLES
                .into_iter()
                .zip(["1", "2", "3", "4", "5"])
                .map(|(handle, key)| MixHandleOption::new(this.clone(), handle, key))
                .collect(),
            close_command: Command::future(this, |screen: Rc<Self>| async move {
                screen.close().await;
            }),
        })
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

    /// Volume de l'ecoute au casque dans cet editeur : ni la transition, ni le gain des titres.
    pub fn listen_volume(&self) -> Option<Rc<ListenVolumeViewModel>> {
        self.session.listening().map(|listening| listening.mix.clone())
    }

    /// Ouvre la transition entre deux lignes ; faux si l'operateur garde celle en cours.
    pub async fn open(&self, previous: Rc<PlaylistItemViewModel>, next: Rc<PlaylistItemViewModel>, origin: Origin) -> bool {
        if let Some(current) = self.editor.get() {
            if (current.previous_entry_id(), current.next_entry_id()) == (previous.id, next.id) {
                self.base.set_return(origin);
                return true;
            }
            if !self.confirm_discard(&current).await {
                return false;
            }
            self.release(&current);
        }
        self.base.set_return(origin);
        let audition = self.session.studio().map(|studio| studio.mix_audition());
        let main = self.session.main.clone();
        let editor = MixEditorViewModel::new(
            self.session.cues.clone(),
            audition.unwrap_or_else(|| Arc::new(NoMixAudition)),
            &*self.clock,
            Rc::new(move |line, cues| {
                let main = main.clone();
                Box::pin(async move { main.apply_line_cues(line, cues, "Transition").await })
            }),
            Some(self.base.dialogs.clone()),
        );
        let this = self.this.clone();
        self.followed.add(editor.close_requested.subscribe(move |()| {
            if let Some(screen) = this.upgrade() {
                screen.ask_to_close();
            }
        }));
        let (this, opened) = (self.this.clone(), Rc::downgrade(&editor));
        self.followed.add(watch(
            move || opened.upgrade().is_some_and(|editor| editor.is_dirty()),
            move |is_dirty| {
                if let Some(screen) = this.upgrade() {
                    screen.base.badge(if *is_dirty { "●" } else { "" }, "warning");
                }
            },
        ));
        self.editor.set(Some(editor.clone()));
        editor.open(&previous, &next).await;
        true
    }

    fn ask_to_close(&self) {
        let this = self.this.clone();
        start(async move {
            if let Some(screen) = this.upgrade() {
                screen.close().await;
            }
        });
    }

    /// Ferme, avec confirmation si la transition n'est pas appliquee, et revient a l'ecran d'origine. Vrai si ferme.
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

    async fn confirm_discard(&self, editor: &MixEditorViewModel) -> bool {
        if !editor.is_dirty() {
            return true;
        }
        let detail = format!(
            "Les réglages entre {} et {} seront perdus ; la playlist garde la transition d'origine.",
            time_text::item_quoted(&editor.previous_artist(), &editor.previous_title()),
            time_text::item_quoted(&editor.next_artist(), &editor.next_title())
        );
        let request = ConfirmRequest::destructive("Fermer sans appliquer la transition ?", detail, "Fermer sans appliquer");
        self.base.dialogs.confirm(request.or_else("Continuer l'édition")).await
    }

    fn release(&self, editor: &Rc<MixEditorViewModel>) {
        editor.dispose();
        let is_open = self.editor.with(|open| open.as_ref().is_some_and(|open| Rc::ptr_eq(open, editor)));
        if is_open {
            self.followed.clear();
            self.editor.set(None);
            self.base.badge("", "warning");
        }
    }
}

impl Screen for MixEditorScreenViewModel {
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
        let weak = Rc::downgrade(shell);
        shell.main().mix_editor_requested.on(&self.this, move |screen, (previous, next)| {
            let Some(shell) = weak.upgrade() else { return };
            let origin = shell.origin();
            shell.navigate("mix");
            let (this, previous, next) = (screen.this.clone(), previous.clone(), next.clone());
            start(async move {
                if let Some(screen) = this.upgrade() {
                    screen.open(previous, next, origin).await;
                }
            });
        });
    }

    fn on_deactivated(&self) {
        if let Some(editor) = self.editor.get() {
            editor.stop_audition();
        }
    }

    fn needs_close_confirmation(&self) -> bool {
        self.editor.with(|editor| editor.as_ref().is_some_and(|editor| editor.is_dirty()))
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
        if in_text_input {
            return false;
        }
        if let Some(delta) = nudge_ms(chord, 100) {
            editor.nudge_command.execute(&delta.to_value());
            return true;
        }
        let Some(gesture) = gesture(chord) else { return false };
        let command = match gesture.as_str() {
            "Space" => &editor.toggle_play_command,
            "P" => &editor.play_transition_command,
            "Shift+P" => &editor.play_from_segue_command,
            "S" => &editor.segue_at_playhead_command,
            "Return" => &editor.apply_and_close_command,
            "Ctrl+S" => &editor.apply_command,
            "Ctrl+Z" => &editor.revert_command,
            "+" => &editor.zoom_in_command,
            "-" => &editor.zoom_out_command,
            "0" => &editor.zoom_transition_command,
            "Escape" => {
                self.ask_to_close();
                return true;
            }
            digit => {
                let option = self.handles.iter().find(|option| option.key == digit);
                if let Some(option) = option {
                    editor.selected_handle.set(option.handle);
                }
                return option.is_some();
            }
        };
        press(command)
    }
}
