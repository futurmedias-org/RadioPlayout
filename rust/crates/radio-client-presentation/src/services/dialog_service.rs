use std::{
    cell::{Cell, RefCell},
    task::{Context, Poll, Waker},
};

use radio_ui::{bindable_enum, model::Dispatcher};

use crate::abstractions::Answer;

bindable_enum! {
    /// Gravite d'une confirmation (regle T7) : couleur du verbe et choix qui a le focus.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ConfirmSeverity {
        /// Rien n'est perdu : verbe en vert, focus sur le verbe.
        Normal,
        /// Quelque chose est perdu : verbe en rouge, focus sur le choix sur.
        Destructive,
    }
}

/// Une confirmation qui nomme l'action (regle T7) : question en titre, consequence, verbe sur le bouton, choix sur avec son propre verbe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmRequest {
    pub question: String,
    pub detail: String,
    pub verb: String,
    pub severity: ConfirmSeverity,
    pub safe_choice: String,
}

impl ConfirmRequest {
    pub const DEFAULT_SAFE_CHOICE: &str = "Annuler";

    pub fn new(question: impl Into<String>, detail: impl Into<String>, verb: impl Into<String>, severity: ConfirmSeverity) -> Self {
        Self {
            question: question.into(),
            detail: detail.into(),
            verb: verb.into(),
            severity,
            safe_choice: Self::DEFAULT_SAFE_CHOICE.to_owned(),
        }
    }

    pub fn normal(question: impl Into<String>, detail: impl Into<String>, verb: impl Into<String>) -> Self {
        Self::new(question, detail, verb, ConfirmSeverity::Normal)
    }

    pub fn destructive(question: impl Into<String>, detail: impl Into<String>, verb: impl Into<String>) -> Self {
        Self::new(question, detail, verb, ConfirmSeverity::Destructive)
    }

    #[must_use]
    pub fn or_else(mut self, safe_choice: impl Into<String>) -> Self {
        self.safe_choice = safe_choice.into();
        self
    }
}

/// Confirmations et selecteurs de fichiers. L'antenne reste visible et continue derriere ; rien ne bloque le fil de l'interface.
pub trait DialogService {
    /// Vrai si l'operateur choisit le verbe.
    fn confirm(&self, request: ConfirmRequest) -> Answer<bool>;

    fn info(&self, title: &str, message: &str) -> Answer<()>;

    /// Filtre au format « Audio|*.wav;*.mp3 ». `None` si l'operateur annule.
    fn pick_file(&self, filter: &str, initial_directory: Option<&str>) -> Answer<Option<String>>;

    fn save_file(&self, _filter: &str, _suggested_name: &str) -> Answer<Option<String>> {
        answered(None)
    }

    fn pick_folder(&self, _title: &str, _initial_directory: Option<&str>) -> Answer<Option<String>> {
        answered(None)
    }
}

/// Une reponse deja connue.
pub fn answered<T: 'static>(value: T) -> Answer<T> {
    Box::pin(std::future::ready(value))
}

/// Garde des changements de selection dans les editeurs : « Abandonner les modifications ? ».
pub mod selection_guard {
    use super::{Answer, Context, Dispatcher, Poll, Waker};

    /// Reponse immediate : la selection change, ou revient, aussitot. Reponse differee : elle revient d'abord sur l'element en cours, puis passe au
    /// nouveau si l'operateur abandonne ses modifications.
    pub fn apply(mut answer: Answer<bool>, switch_to: impl FnOnce() + 'static, stay: impl FnOnce()) {
        match answer.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(true) => switch_to(),
            Poll::Ready(false) => stay(),
            Poll::Pending => {
                stay();
                Dispatcher::spawn(async move {
                    if answer.await {
                        switch_to();
                    }
                });
            }
        }
    }
}

/// Pour les tests : reponse fixe et historique des demandes.
#[derive(Debug)]
pub struct StubDialogService {
    pub answer: Cell<bool>,
    pub file_to_pick: RefCell<Option<String>>,
    pub file_to_save: RefCell<Option<String>>,
    pub folder_to_pick: RefCell<Option<String>>,
    /// Titres et questions, dans l'ordre.
    pub asked: RefCell<Vec<String>>,
    pub confirmations: RefCell<Vec<ConfirmRequest>>,
}

impl Default for StubDialogService {
    fn default() -> Self {
        Self {
            answer: Cell::new(true),
            file_to_pick: RefCell::default(),
            file_to_save: RefCell::default(),
            folder_to_pick: RefCell::default(),
            asked: RefCell::default(),
            confirmations: RefCell::default(),
        }
    }
}

impl DialogService for StubDialogService {
    fn confirm(&self, request: ConfirmRequest) -> Answer<bool> {
        self.asked.borrow_mut().push(request.question.clone());
        self.confirmations.borrow_mut().push(request);
        answered(self.answer.get())
    }

    fn info(&self, title: &str, _message: &str) -> Answer<()> {
        self.asked.borrow_mut().push(title.to_owned());
        answered(())
    }

    fn pick_file(&self, _filter: &str, _initial_directory: Option<&str>) -> Answer<Option<String>> {
        self.asked.borrow_mut().push("pick".to_owned());
        answered(self.file_to_pick.borrow().clone())
    }

    fn save_file(&self, _filter: &str, suggested_name: &str) -> Answer<Option<String>> {
        self.asked.borrow_mut().push(format!("save:{suggested_name}"));
        answered(self.file_to_save.borrow().clone())
    }

    fn pick_folder(&self, _title: &str, initial_directory: Option<&str>) -> Answer<Option<String>> {
        self.asked
            .borrow_mut()
            .push(format!("folder:{}", initial_directory.unwrap_or_default()));
        answered(self.folder_to_pick.borrow().clone())
    }
}
