use std::rc::{Rc, Weak};

use radio_audio::TimeSpan;
use radio_ui::{
    bindable, bindable_enum,
    model::{Command, Observable, ObservableList},
};

use crate::services::{Tick, UiClock};

bindable_enum! {
    /// Gravite d'un bandeau : la couleur suit, l'icone et le texte disent toujours la meme chose.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
    pub enum Severity {
        /// Rien a signaler : neutre, discret.
        Ok,
        #[default]
        Info,
        /// Quelque chose ne va pas mais l'antenne continue.
        Warning,
        /// L'antenne ou une sortie est touchee.
        Error,
    }
}

/// Bandeaux non bloquants en bas a gauche.
pub trait ToastShow {
    fn show(&self, message: &str, severity: Severity, detail: Option<&str>);
}

/// Un bandeau.
#[derive(Debug)]
pub struct ToastViewModel {
    pub message: String,
    pub detail: Option<String>,
    pub severity: Severity,
    pub lifetime: TimeSpan,
    /// Temps avant disparition.
    pub remaining: Observable<TimeSpan>,
    /// Survole : le compte a rebours s'arrete, on a le temps de lire.
    pub is_held: Observable<bool>,
    pub dismiss_command: Command,
}

bindable!(ToastViewModel { message, detail, fn has_detail, severity, fn icon_key, is_held, fn progress, dismiss_command });

impl ToastViewModel {
    pub fn new(
        message: &str,
        detail: Option<&str>,
        severity: Severity,
        lifetime: TimeSpan,
        dismiss: impl Fn(&Rc<Self>) + 'static,
    ) -> Rc<Self> {
        Rc::new_cyclic(|weak: &Weak<Self>| {
            let this = weak.clone();
            Self {
                message: message.to_owned(),
                detail: detail.map(str::to_owned),
                severity,
                lifetime,
                remaining: Observable::new(lifetime),
                is_held: Observable::default(),
                dismiss_command: Command::from_fn(move |_| {
                    if let Some(this) = this.upgrade() {
                        dismiss(&this);
                    }
                }),
            }
        })
    }

    pub fn has_detail(&self) -> bool {
        self.detail.as_deref().is_some_and(|d| !d.trim().is_empty())
    }

    pub fn icon_key(&self) -> &'static str {
        match self.severity {
            Severity::Error => "Icon.octagon-alert",
            Severity::Warning => "Icon.triangle-alert",
            Severity::Ok => "Icon.circle-check",
            Severity::Info => "Icon.info",
        }
    }

    /// Part restante du temps de vie, de 1 a 0.
    pub fn progress(&self) -> f64 {
        if self.lifetime <= TimeSpan::ZERO {
            return 0.0;
        }
        (self.remaining.get().ticks() as f64 / self.lifetime.ticks() as f64).clamp(0.0, 1.0)
    }
}

/// Pile des bandeaux. Le temps s'ecoule sur l'horloge unique de l'interface.
#[derive(Debug, Default)]
pub struct ToastService {
    pub items: Rc<ObservableList<Rc<ToastViewModel>>>,
}

bindable!(ToastService { fn items });

impl ToastService {
    /// Bandeaux a la fois ; le plus ancien part.
    pub const MAX_VISIBLE: usize = 4;

    pub fn new(clock: &dyn UiClock) -> Rc<Self> {
        let service = Rc::<Self>::default();
        clock.tick().on(&Rc::downgrade(&service), Self::on_tick);
        service
    }

    pub fn items(&self) -> &ObservableList<Rc<ToastViewModel>> {
        &self.items
    }

    pub fn lifetime_for(severity: Severity) -> TimeSpan {
        TimeSpan::from_secs(match severity {
            Severity::Error => 9,
            Severity::Warning => 6,
            _ => 4,
        })
    }

    fn on_tick(&self, tick: &Tick) {
        for (i, toast) in self.items.to_vec().into_iter().enumerate().rev() {
            if toast.is_held.get() {
                continue;
            }
            toast.remaining.set(toast.remaining.get() - tick.delta);
            if toast.remaining.get() <= TimeSpan::ZERO {
                self.items.remove(i);
            }
        }
    }
}

impl ToastShow for ToastService {
    fn show(&self, message: &str, severity: Severity, detail: Option<&str>) {
        if message.trim().is_empty() {
            return;
        }
        // Le meme message repart pour un tour au lieu de s'empiler.
        let same = self
            .items
            .with(|items| items.iter().find(|t| t.message == message && t.severity == severity).cloned());
        if let Some(same) = same {
            same.remaining.set(same.lifetime);
            return;
        }
        let items = Rc::downgrade(&self.items);
        self.items.push(ToastViewModel::new(
            message,
            detail,
            severity,
            Self::lifetime_for(severity),
            move |toast| {
                if let Some(items) = items.upgrade() {
                    items.retain(|other| other != toast);
                }
            },
        ));
        while self.items.len() > Self::MAX_VISIBLE {
            self.items.remove(0);
        }
    }
}
