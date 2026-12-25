use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    rc::{Rc, Weak},
    task::{Poll, Waker},
};

use radio_ui::{
    bindable,
    model::{Command, Observable},
};

use crate::{
    abstractions::Answer,
    services::{ConfirmRequest, ConfirmSeverity, DialogService, answered},
};

/// Une demande affichee dans la fenetre (regle T7) : la question en titre, la consequence dessous, le verbe sur le bouton.
#[derive(Debug)]
pub struct DialogRequestViewModel {
    pub request: ConfirmRequest,
    /// Information seule : un bouton « Fermer », pas de choix sur.
    pub is_info: bool,
    pub confirm_command: Command,
    pub cancel_command: Command,
    answer: Cell<Option<bool>>,
    waker: RefCell<Option<Waker>>,
    host: Weak<DialogHostViewModel>,
}

bindable!(DialogRequestViewModel {
    fn question, fn detail, fn has_detail, fn verb, fn safe_choice, is_info, fn is_confirm, fn is_destructive, fn is_normal, fn icon_key, confirm_command,
    cancel_command,
});

impl DialogRequestViewModel {
    fn new(request: ConfirmRequest, is_info: bool, host: &Weak<DialogHostViewModel>) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| Self {
            request,
            is_info,
            confirm_command: Command::new(weak, |this| this.close(true)),
            cancel_command: Command::new(weak, |this| this.close(false)),
            answer: Cell::new(None),
            waker: RefCell::default(),
            host: host.clone(),
        })
    }

    pub fn question(&self) -> &str {
        &self.request.question
    }

    pub fn detail(&self) -> &str {
        &self.request.detail
    }

    pub fn has_detail(&self) -> bool {
        !self.request.detail.trim().is_empty()
    }

    pub fn verb(&self) -> &str {
        &self.request.verb
    }

    pub fn safe_choice(&self) -> &str {
        &self.request.safe_choice
    }

    pub fn is_confirm(&self) -> bool {
        !self.is_info
    }

    pub fn is_destructive(&self) -> bool {
        self.request.severity == ConfirmSeverity::Destructive
    }

    pub fn is_normal(&self) -> bool {
        !self.is_destructive()
    }

    pub fn icon_key(&self) -> &'static str {
        match (self.is_info, self.is_destructive()) {
            (true, _) => "Icon.info",
            (false, true) => "Icon.triangle-alert",
            (false, false) => "Icon.circle-check",
        }
    }

    pub fn is_answered(&self) -> bool {
        self.answer.get().is_some()
    }

    fn close(&self, value: bool) {
        if self.is_answered() {
            return;
        }
        self.answer.set(Some(value));
        if let Some(host) = self.host.upgrade() {
            host.on_closed(self);
        }
        if let Some(waker) = self.waker.take() {
            waker.wake();
        }
    }
}

/// Hote des dialogues de la coquille : un a la fois, les suivants attendent leur tour. L'antenne reste visible et continue derriere.
#[derive(Debug)]
pub struct DialogHostViewModel {
    pub current: Observable<Option<Rc<DialogRequestViewModel>>>,
    pending: RefCell<VecDeque<Rc<DialogRequestViewModel>>>,
    this: Weak<Self>,
}

bindable!(DialogHostViewModel { current, fn is_open });

impl DialogHostViewModel {
    pub fn new() -> Rc<Self> {
        Rc::new_cyclic(|weak| Self {
            current: Observable::default(),
            pending: RefCell::default(),
            this: weak.clone(),
        })
    }

    pub fn is_open(&self) -> bool {
        self.current.with(Option::is_some)
    }

    fn enqueue(&self, request: ConfirmRequest, is_info: bool) -> Answer<bool> {
        let dialog = DialogRequestViewModel::new(request, is_info, &self.this);
        if self.is_open() {
            self.pending.borrow_mut().push_back(dialog.clone());
        } else {
            self.current.set(dialog.clone());
        }
        Box::pin(std::future::poll_fn(move |context| match dialog.answer.get() {
            Some(answer) => Poll::Ready(answer),
            None => {
                dialog.waker.replace(Some(context.waker().clone()));
                Poll::Pending
            }
        }))
    }

    fn on_closed(&self, closed: &DialogRequestViewModel) {
        if self.current.get().is_some_and(|current| *current == *closed) {
            let next = self.pending.borrow_mut().pop_front();
            self.current.set(next);
        }
    }
}

impl DialogService for DialogHostViewModel {
    fn confirm(&self, request: ConfirmRequest) -> Answer<bool> {
        self.enqueue(request, false)
    }

    fn info(&self, title: &str, message: &str) -> Answer<()> {
        let closed = self.enqueue(ConfirmRequest::normal(title, message, "Fermer"), true);
        Box::pin(async move {
            closed.await;
        })
    }

    /// Sans selecteur de fichiers, rien n'est choisi.
    fn pick_file(&self, _filter: &str, _initial_directory: Option<&str>) -> Answer<Option<String>> {
        answered(None)
    }
}
