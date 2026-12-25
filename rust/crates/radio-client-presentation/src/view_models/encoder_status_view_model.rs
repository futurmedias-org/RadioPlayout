use std::rc::Rc;

use radio_ui::{bindable, model::Observable};

#[derive(Debug)]
pub struct EncoderStatusViewModel {
    pub name: String,
    pub format: String,
    /// Connecte et le flux avance.
    pub is_connected: Observable<bool>,
    /// Aucun octet envoye depuis quelques secondes : la puce ecrit BLOQUÉ au lieu de COUPÉ.
    pub is_stalled: Observable<bool>,
    pub listeners: Observable<i32>,
}

bindable!(EncoderStatusViewModel { name, format, is_connected, is_stalled, listeners, fn state_label });

impl EncoderStatusViewModel {
    pub fn new(name: &str, format: &str) -> Rc<Self> {
        Rc::new(Self {
            name: name.to_owned(),
            format: format.to_owned(),
            is_connected: Observable::default(),
            is_stalled: Observable::default(),
            listeners: Observable::default(),
        })
    }

    pub fn state_label(&self) -> &'static str {
        if self.is_connected.get() {
            "OK"
        } else if self.is_stalled.get() {
            "BLOQUÉ"
        } else {
            "COUPÉ"
        }
    }
}
