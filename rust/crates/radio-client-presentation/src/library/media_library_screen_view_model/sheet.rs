//! La fiche complete dans le volet : ouverture, fermeture confirmee, ce que ses gestes changent dans la liste.

use std::rc::Rc;

use super::MediaLibraryScreenViewModel;
use crate::{
    abstractions::start,
    services::ConfirmRequest,
    shortcuts::shortcut_catalog::display,
    view_models::{MediaDetailViewModel, time_text},
};

/// Ce que la confirmation de fermeture dit des cases : en cours d'envoi, en attente.
pub fn closing_checks_detail(sheet: &MediaDetailViewModel) -> String {
    let mut parts = Vec::new();
    if let Some(name) = sheet.sending_check() {
        parts.push(format!(
            "La case « {name} » est en cours d'envoi : sa réponse, ou un refus du serveur, ne s'affichera plus."
        ));
    }
    if sheet.has_pending_checks() {
        parts.push(format!(
            "Des cases attendent encore d'être envoyées ({}) : elles ne le seront pas.",
            sheet.pending_checks_text()
        ));
    }
    parts.join(" ")
}

impl MediaLibraryScreenViewModel {
    pub fn is_sheet_open(&self) -> bool {
        self.sheet.with(Option::is_some)
    }

    /// F2, double-clic sur une ligne, « Ouvrir la fiche », volet Médiathèque du LOG ; une autre fiche ouverte se ferme d'abord.
    pub async fn open_sheet(&self, id: i64) {
        if let Some(open) = self.sheet.get()
            && (open.media_item_id == id || !self.close_sheet().await)
        {
            return;
        }
        let sheet = MediaDetailViewModel::new(self.session.media.clone(), id, self.can_edit(), Some(self.dialogs.clone()));
        self.follow_sheet(&sheet);
        self.sheet.set(Some(sheet.clone()));
        sheet.load().await;
    }

    fn follow_sheet(&self, sheet: &Rc<MediaDetailViewModel>) {
        let this = &self.this;
        sheet.saved.on(this, |screen, id| {
            let (browser, id) = (screen.browser.clone(), *id);
            start(async move { browser.refresh_item(id).await });
        });
        sheet.enabled_changed.on(this, |screen, (id, enabled)| {
            let (browser, id, enabled) = (screen.browser.clone(), *id, *enabled);
            start(async move { browser.on_item_enabled_elsewhere(id, enabled).await });
        });
        let deleted = Rc::downgrade(sheet);
        sheet.deleted.on(this, move |screen, id| {
            let is_shown = screen
                .sheet
                .with(|sheet| sheet.as_ref().is_some_and(|sheet| Rc::as_ptr(sheet) == deleted.as_ptr()));
            if is_shown {
                screen.sheet.set(None);
            }
            let (browser, id) = (screen.browser.clone(), *id);
            start(async move { browser.on_item_deleted_elsewhere(id).await });
        });
        sheet
            .cue_editor_requested
            .on(this, |screen, id| screen.cue_editor_requested.raise(id));
        sheet.secondary_categories_changed.on(this, |screen, id| {
            let (browser, id) = (screen.browser.clone(), *id);
            start(async move { browser.on_secondary_changed_in_sheet(id).await });
        });
    }

    /// Échap / Fermer : confirmation si des champs ne sont pas enregistres, ou si des cases attendent d'etre envoyees. Vrai si la fiche est fermee.
    pub async fn close_sheet(&self) -> bool {
        const STAY: &str = "Continuer l'édition";
        let Some(sheet) = self.sheet.get() else { return true };
        let name = || time_text::item_quoted(&sheet.artist.get(), &sheet.title.get());
        // Une case partie sera peut-etre appliquee, mais un refus ou une reponse perdue ne s'afficherait plus.
        if sheet.has_pending_checks() || sheet.sending_check().is_some() {
            let verb = if sheet.has_pending_checks() {
                "Fermer sans les envoyer"
            } else {
                "Fermer quand même"
            };
            let question = ConfirmRequest::destructive(format!("Fermer la fiche de {} ?", name()), closing_checks_detail(&sheet), verb);
            if !self.dialogs.confirm(question.or_else(STAY)).await {
                return false;
            }
        }
        if sheet.is_dirty() {
            let question = ConfirmRequest::destructive(
                format!("Fermer la fiche de {} sans enregistrer ?", name()),
                format!(
                    "Les champs modifiés depuis le dernier enregistrement seront perdus. {} enregistre la fiche.",
                    display("Ctrl+S")
                ),
                "Fermer sans enregistrer",
            );
            if !self.dialogs.confirm(question.or_else(STAY)).await {
                return false;
            }
        }
        // Rien ne part apres la fermeture.
        sheet.drop_pending_checks();
        self.sheet.set(None);
        true
    }
}
