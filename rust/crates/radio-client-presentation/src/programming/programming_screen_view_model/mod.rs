//! Ecran Programmation : onglets, modifications non enregistrees, dialogue « Régénérer… », palette. Le reste est a cote : `keys` (clavier), `sync` (ce qui change
//! ailleurs), `voice` (enregistreur de voice track).

mod keys;
mod sync;
mod voice;

use std::{
    cell::Cell,
    collections::BTreeSet,
    fmt,
    rc::{Rc, Weak},
};

use radio_contracts::{DateTime, TimeZone, perm, permission_catalog};
use radio_ui::{
    bindable,
    model::{Command, Data, Observable, watch},
    value::Value,
};
pub use sync::tab_domains;
pub use voice::LogVoiceRecorder;

use super::{
    LogPageViewModel, PageSite, ProgrammingPage, ProgrammingTab, ProgrammingTabItem, VoiceTrackPageOptions, VoiceTrackPageViewModel,
    pages::{self, Pages},
};
use crate::{
    abstractions::{Answer, Keep, LocalEvent, start},
    local_time::machine_zone,
    services::{ConfirmRequest, DialogService, UiClock, answered, station_sync::sync_text},
    session::StationSession,
    shell::{PaletteCommand, Screen, ScreenSite, ScreenViewModel, ShellViewModel},
    shortcuts::{KeyChord, KeyUse, ShortcutScope, shortcut_catalog as catalog},
    view_models::{GenerateViewModel, LogEditorViewModel, MediaBrowserOptions, MediaBrowserViewModel},
};

/// Ce qu'un poste ou un test choisit autrement.
pub struct ProgrammingOptions {
    pub utc_now: Rc<dyn Fn() -> DateTime>,
    /// Fuseau de la station, celui du poste par defaut.
    pub zone: TimeZone,
    pub pages: Rc<dyn Fn(&PageSite) -> Pages>,
}

impl Default for ProgrammingOptions {
    fn default() -> Self {
        Self {
            utc_now: Rc::new(DateTime::utc_now),
            zone: machine_zone(),
            pages: Rc::new(pages::create),
        }
    }
}

impl fmt::Debug for ProgrammingOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProgrammingOptions({})", self.zone)
    }
}

pub struct ProgrammingScreenViewModel {
    base: ScreenViewModel,
    this: Weak<Self>,
    session: Rc<StationSession>,
    dialogs: Rc<dyn DialogService>,
    shell: Weak<ShellViewModel>,
    zone: TimeZone,
    utc_now: Rc<dyn Fn() -> DateTime>,
    /// Le compte peut modifier quelque chose de la programmation : tous les onglets. Sinon, VOICE TRACK seulement.
    pub can_program: bool,
    pub log: Rc<LogEditorViewModel>,
    pub log_page: Rc<LogPageViewModel>,
    pub voice_page: Rc<VoiceTrackPageViewModel>,
    pages: Pages,
    pub tabs: Vec<Rc<ProgrammingTabItem>>,
    pub selected_tab: Observable<ProgrammingTab>,
    /// La premiere lecture est partie.
    is_open: Cell<bool>,
    pub generate: Observable<Option<Rc<GenerateViewModel>>>,
    /// Volet des touches de l'onglet.
    pub show_keys: Observable<bool>,
    /// Fiche demandee depuis le volet de la mediatheque : l'ecran Médiathèque l'ouvre.
    pub media_sheet_requested: LocalEvent<i64>,
    sync: sync::Pending,
    keep: Keep,

    pub select_tab_command: Command,
    pub show_unsaved_command: Command,
    pub reload_external_command: Command,
    pub open_generate_command: Command,
    pub close_generate_command: Command,
    pub toggle_keys_command: Command,
    pub open_library_command: Command,
}

bindable!(ProgrammingScreenViewModel: ScreenViewModel, IScreenKeyHandler {
    can_program,
    log,
    log_page,
    voice_page,
    fn grid_page,
    fn clocks,
    fn sequences,
    fn rules,
    fn campaign_page,
    tabs,
    selected_tab,
    fn is_log_tab,
    fn is_grid_tab,
    fn is_clocks_tab,
    fn is_sequences_tab,
    fn is_rules_tab,
    fn is_campaigns_tab,
    fn is_voice_tracks_tab,
    fn can_edit_selected_tab,
    fn read_only_hint,
    fn show_read_only_hint,
    fn has_unsaved_changes,
    fn unsaved_text,
    fn has_unsaved_text,
    fn has_external_change,
    fn external_change_text,
    fn external_reload_label,
    fn external_reload_hint,
    generate,
    fn is_generate_open,
    show_keys,
    fn keys,
    fn keys_title,
    select_tab_command,
    show_unsaved_command,
    reload_external_command,
    open_generate_command,
    close_generate_command,
    toggle_keys_command,
    open_library_command,
    ..base
});

impl fmt::Debug for ProgrammingScreenViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProgrammingScreenViewModel({:?})", self.selected_tab.get())
    }
}

impl ProgrammingScreenViewModel {
    pub fn new(site: &ScreenSite) -> Rc<Self> {
        Self::with(site, ProgrammingOptions::default())
    }

    pub fn with(site: &ScreenSite, options: ProgrammingOptions) -> Rc<Self> {
        let ProgrammingOptions { utc_now, zone, pages } = options;
        let (session, clock) = (site.session.clone(), site.clock.clone());
        let can_program = [
            perm::PROGRAMMATION_LOG,
            perm::PROGRAMMATION_GENERER,
            perm::PROGRAMMATION_HORLOGES,
            perm::PROGRAMMATION_GRILLE,
            perm::PROGRAMMATION_REGLES,
            perm::PROGRAMMATION_CAMPAGNES,
        ]
        .iter()
        .any(|right| session.can(right));
        let log = LogEditorViewModel::new(
            session.log.clone(),
            site.dialogs.clone(),
            session.station_id,
            &session.main.station_name.get(),
            zone,
            utc_now.clone(),
        );
        // La suite d'une heure regeneree entre dans la playlist d'antenne : il faut aussi le droit de charger les heures.
        log.can_generate.set(session.can(perm::PROGRAMMATION_GENERER));
        log.can_load_hours.set(session.can(perm::ANTENNE_HEURES));
        let media = media_pane(&session, clock.clone(), &log, site.dialogs.clone(), utc_now.clone());
        let screen = Rc::new_cyclic(|this: &Weak<Self>| {
            let select = this.clone();
            let page_site = PageSite {
                session: session.clone(),
                clock: clock.clone(),
                dialogs: site.dialogs.clone(),
                zone,
                utc_now: utc_now.clone(),
                select_tab: Rc::new(move |tab| {
                    if let Some(screen) = select.upgrade() {
                        screen.selected_tab.set(tab);
                    }
                }),
            };
            let tabs = ProgrammingTab::ALL
                .iter()
                .filter(|tab| can_program || **tab == ProgrammingTab::VoiceTracks);
            Self {
                base: ScreenViewModel::new("programmation", "Programmation", "Icon.calendar-clock"),
                this: this.clone(),
                dialogs: site.dialogs.clone(),
                shell: site.shell.clone(),
                zone,
                utc_now: utc_now.clone(),
                can_program,
                log_page: LogPageViewModel::new(log.clone(), Some(media), Some(session.media.clone())),
                voice_page: voice_page(this, &session, clock, site.dialogs.clone(), can_program, zone, utc_now),
                pages: if can_program { pages(&page_site) } else { Vec::new() },
                tabs: tabs.map(|tab| Rc::new(ProgrammingTabItem::new(this.clone(), *tab))).collect(),
                selected_tab: Observable::new(if can_program {
                    ProgrammingTab::Log
                } else {
                    ProgrammingTab::VoiceTracks
                }),
                is_open: Cell::default(),
                generate: Observable::default(),
                show_keys: Observable::default(),
                media_sheet_requested: LocalEvent::new(),
                sync: sync::Pending::default(),
                keep: Keep::default(),
                select_tab_command: Command::with(this, |screen: &Self, item: Option<Rc<ProgrammingTabItem>>| {
                    if let Some(item) = item {
                        screen.selected_tab.set(item.tab);
                    }
                }),
                show_unsaved_command: Command::new(this, Self::show_unsaved),
                reload_external_command: Command::future(this, |screen: Rc<Self>| async move { screen.reload_external().await }),
                open_generate_command: Command::new(this, Self::open_generate),
                close_generate_command: Command::new(this, Self::close_generate),
                toggle_keys_command: Command::new(this, |screen: &Self| {
                    screen.show_keys.set(!screen.show_keys.get());
                }),
                open_library_command: Command::new(this, |screen: &Self| screen.navigate("mediatheque")),
                log,
                session,
            }
        });
        screen.follow();
        screen
    }

    fn follow(&self) {
        let this = &self.this;
        self.selected_tab.changed(this, |screen, tab| screen.on_tab_changed(*tab));
        self.log.generate_requested.on(this, |screen, dialog| {
            screen.generate.set(Some(dialog.clone()));
        });
        // Une generation deja en cours sur le serveur se suit ; sinon l'apercu se calcule : on lit d'abord ce qui sera ecrit.
        self.generate.changed(this, |_, dialog| {
            if let Some(dialog) = dialog.clone() {
                start(dialog.open());
            }
        });
        self.voice_page
            .hour_changed
            .on(this, |screen, hour| screen.log.apply_edited_hour(hour.clone(), None));
        if let Some(media) = &self.log_page.media {
            media.detail_requested.on(this, |screen, id| {
                screen.navigate("mediatheque");
                screen.media_sheet_requested.raise(id);
            });
        }
        self.session.sync.changed().on(this, |screen, domains| screen.on_sync(domains));
        // Les pages disent ce qu'elles ont de non enregistre ; le rail et la synchronisation suivent.
        let of = this.clone();
        let dirty = move || -> BTreeSet<ProgrammingTab> {
            let screen = of.upgrade();
            let pages = screen.iter().flat_map(|screen| &screen.pages);
            pages
                .filter(|(_, page)| page.unsaved_part().is_some())
                .map(|(tab, _)| *tab)
                .collect()
        };
        let to = this.clone();
        self.keep.add(watch(dirty, move |dirty| {
            if let Some(screen) = to.upgrade() {
                screen.resume_deferred_sync(dirty);
                screen.base.badge.set(if dirty.is_empty() { "" } else { "●" });
            }
        }));
    }

    fn navigate(&self, key: &str) {
        if let Some(shell) = self.shell.upgrade() {
            shell.navigate(key);
        }
    }

    // ---- pages

    fn page(&self, tab: ProgrammingTab) -> Option<&Rc<dyn ProgrammingPage>> {
        self.pages.iter().find(|(of, _)| *of == tab).map(|(_, page)| page)
    }

    fn page_data(&self, tab: ProgrammingTab) -> Option<Data> {
        self.page(tab).map(|page| page.data())
    }

    pub fn grid_page(&self) -> Option<Data> {
        self.page_data(ProgrammingTab::Grid)
    }

    pub fn clocks(&self) -> Option<Data> {
        self.page_data(ProgrammingTab::Clocks)
    }

    pub fn sequences(&self) -> Option<Data> {
        self.page_data(ProgrammingTab::Sequences)
    }

    pub fn rules(&self) -> Option<Data> {
        self.page_data(ProgrammingTab::Rules)
    }

    pub fn campaign_page(&self) -> Option<Data> {
        self.page_data(ProgrammingTab::Campaigns)
    }

    // ---- lecture

    /// Premiere visite : la journee courante, ou les voix pour un compte qui ne programme pas. Les autres onglets se lisent a leur premiere ouverture.
    pub fn ensure_loaded(&self) {
        let is_first = !self.is_open.replace(true);
        if self.selected_tab.get() == ProgrammingTab::VoiceTracks {
            self.voice_page.ensure_loaded();
        }
        if is_first && self.can_program {
            self.log.start_loading(None);
        }
    }

    // ---- onglets

    pub fn tab(&self, tab: ProgrammingTab) -> Option<&Rc<ProgrammingTabItem>> {
        self.tabs.iter().find(|item| item.tab == tab)
    }

    fn on_tab_changed(&self, tab: ProgrammingTab) {
        // Un onglet que ce compte n'a pas (lien d'un autre ecran, palette) ramene au premier.
        if self.tab(tab).is_none() {
            self.selected_tab.set(self.tabs[0].tab);
            return;
        }
        if let Some(page) = self.page(tab) {
            page.shown();
        }
        if tab == ProgrammingTab::VoiceTracks {
            self.voice_page.ensure_loaded();
        } else {
            self.voice_page.stop_listening();
        }
        self.apply_pending_sync();
    }

    fn step_tab(&self, delta: isize) {
        let current = self.tabs.iter().position(|item| item.tab == self.selected_tab.get()).unwrap_or(0);
        let next = (current as isize + delta).rem_euclid(self.tabs.len() as isize);
        self.selected_tab.set(self.tabs[next as usize].tab);
    }

    pub fn is_log_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::Log
    }

    pub fn is_grid_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::Grid
    }

    pub fn is_clocks_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::Clocks
    }

    pub fn is_sequences_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::Sequences
    }

    pub fn is_rules_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::Rules
    }

    pub fn is_campaigns_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::Campaigns
    }

    pub fn is_voice_tracks_tab(&self) -> bool {
        self.selected_tab.get() == ProgrammingTab::VoiceTracks
    }

    pub fn can_edit_selected_tab(&self) -> bool {
        self.session.can(self.selected_tab.get().edit_permission())
    }

    /// Pourquoi l'onglet se lit sans se modifier ; vide sinon.
    pub fn read_only_hint(&self) -> String {
        let tab = self.selected_tab.get();
        if tab == ProgrammingTab::VoiceTracks || self.can_edit_selected_tab() {
            return String::new();
        }
        let right = permission_catalog::label_of(tab.edit_permission());
        format!(
            "Lecture seule : votre compte n'a pas le droit « {right} » sur cette station. Ce que vous essayerez de changer sera refusé."
        )
    }

    pub fn show_read_only_hint(&self) -> bool {
        !self.read_only_hint().is_empty()
    }

    // ---- modifications non enregistrees

    pub(super) fn is_dirty(&self, tab: ProgrammingTab) -> bool {
        self.page(tab).is_some_and(|page| page.unsaved_part().is_some())
    }

    pub fn has_unsaved_changes(&self) -> bool {
        self.pages.iter().any(|(_, page)| page.unsaved_part().is_some())
    }

    /// « Non enregistré : la grille (3 cases), l'horloge MATIN » ; vide quand tout est enregistre.
    pub fn unsaved_text(&self) -> String {
        // Dans l'ordre des onglets, quel que soit celui des pages.
        let parts: Vec<_> = ProgrammingTab::ALL
            .iter()
            .filter_map(|tab| self.page(*tab)?.unsaved_part())
            .collect();
        if parts.is_empty() {
            String::new()
        } else {
            format!("Non enregistré : {}", parts.join(", "))
        }
    }

    pub fn has_unsaved_text(&self) -> bool {
        !self.unsaved_text().is_empty()
    }

    /// Va au premier onglet qui garde une modification.
    fn show_unsaved(&self) {
        if let Some(item) = self.tabs.iter().find(|item| item.has_unsaved()) {
            self.selected_tab.set(item.tab);
        }
    }

    pub fn external_change_text(&self) -> &'static str {
        sync_text::MODIFIED_ELSEWHERE
    }

    pub fn external_reload_label(&self) -> &'static str {
        sync_text::RELOAD
    }

    pub fn external_reload_hint(&self) -> &'static str {
        sync_text::RELOAD_HINT
    }

    // ---- dialogue Générer / Régénérer

    pub fn is_generate_open(&self) -> bool {
        self.generate.with(Option::is_some)
    }

    /// Le dialogue sur la journee affichee.
    pub fn open_generate(&self) {
        if self.session.can(perm::PROGRAMMATION_GENERER) {
            self.log.open_generate_command.execute(&Value::Null);
            return;
        }
        let right = permission_catalog::label_of(perm::PROGRAMMATION_GENERER);
        let told = self.dialogs.info(
            "Génération indisponible",
            &format!("Votre compte n'a pas le droit « {right} » sur cette station."),
        );
        start(told);
    }

    /// Fermer pendant une generation ne l'arrete pas : le dialogue ferme la suit encore, et le LOG se relit a la fin.
    pub fn close_generate(&self) {
        if let Some(running) = self.generate.get().filter(|dialog| dialog.is_running.get()) {
            self.log.set_status(running.detach(), false);
        }
        self.generate.set(None);
    }

    // ---- touches de l'onglet

    pub fn keys(&self) -> Vec<Rc<KeyUse>> {
        let of_tab = catalog::uses_in(self.selected_tab.get().shortcut_scope());
        let uses = of_tab.into_iter().chain(catalog::uses_in(ShortcutScope::Programming));
        uses.map(|key| Rc::new(*key)).collect()
    }

    pub fn keys_title(&self) -> String {
        format!("Touches · {}", catalog::scope_name(self.selected_tab.get().shortcut_scope()))
    }

    // ---- palette

    /// Une action de la palette : l'ecran s'ouvre d'abord sur cet onglet.
    fn command_on(&self, tab: ProgrammingTab, act: impl Fn(&Self) + 'static) -> Command {
        Command::new(&self.this, move |screen: &Self| {
            screen.navigate("programmation");
            screen.selected_tab.set(tab);
            act(screen);
        })
    }
}

/// Volet Médiathèque du LOG : consultation et insertion, jamais de modification.
fn media_pane(
    session: &StationSession,
    clock: Rc<dyn UiClock>,
    log: &LogEditorViewModel,
    dialogs: Rc<dyn DialogService>,
    utc_now: Rc<dyn Fn() -> DateTime>,
) -> Rc<MediaBrowserViewModel> {
    MediaBrowserViewModel::new(MediaBrowserOptions {
        target: Some(log.hour_insert_target()),
        pfl: session.media_pfl(),
        dialogs: Some(dialogs),
        pfl_volume: session.listening().map(|volumes| volumes.pfl.clone()),
        utc_now,
        ..MediaBrowserOptions::new(session.media.clone(), clock)
    })
}

fn voice_page(
    screen: &Weak<ProgrammingScreenViewModel>,
    session: &Rc<StationSession>,
    clock: Rc<dyn UiClock>,
    dialogs: Rc<dyn DialogService>,
    can_program: bool,
    zone: TimeZone,
    utc_now: Rc<dyn Fn() -> DateTime>,
) -> Rc<VoiceTrackPageViewModel> {
    let screen = screen.clone();
    VoiceTrackPageViewModel::new(VoiceTrackPageOptions {
        store: session.log.clone(),
        dialogs,
        station_id: session.station_id,
        can_record: session.can(perm::VOIX_ENREGISTRER),
        zone,
        utc_now,
        clock: Some(clock),
        audition: session.studio().map(|studio| studio.pfl_audition.clone()),
        listen_volume: session.listening().map(|volumes| volumes.pfl.clone()),
        resolve_voice_file: Some(voice::file_resolver(session)),
        open_in_log: can_program.then(|| -> Rc<dyn Fn(&_)> {
            Rc::new(move |item| {
                if let Some(screen) = screen.upgrade() {
                    screen.open_in_log(item);
                }
            })
        }),
    })
}

impl Screen for ProgrammingScreenViewModel {
    fn base(&self) -> &ScreenViewModel {
        &self.base
    }

    fn antenna_keys_active(&self) -> bool {
        false
    }

    fn on_activated(&self) {
        self.ensure_loaded();
        self.apply_pending_sync();
    }

    /// Ni la pre-ecoute du volet Médiathèque ni celle d'une voix ne continuent derriere un autre ecran.
    fn on_deactivated(&self) {
        if let Some(media) = self.log_page.media.as_ref().filter(|media| media.is_pfl_playing()) {
            media.pfl_command.execute(&Value::Null);
        }
        self.voice_page.stop_listening();
    }

    fn handle_key(&self, chord: &KeyChord, in_text_input: bool) -> bool {
        self.on_key(chord, in_text_input)
    }

    fn palette(&self) -> Vec<PaletteCommand> {
        const SECTION: &str = "Programmation";
        let action = |title: &str, gesture: String, icon: &str, command, keywords: &str| {
            PaletteCommand::new(format!("Programmation : {title}"), SECTION, icon, command)
                .gesture(gesture)
                .keywords(keywords)
        };
        let tabs = self.tabs.iter().map(|item| {
            let open = self.command_on(item.tab, |_| {});
            action(item.label, item.gesture.clone(), item.icon_key, open, item.summary)
        });
        let mut actions: Vec<_> = tabs.collect();
        if self.can_program {
            actions.push(action(
                "régénérer… (aperçu avant d'écrire)",
                catalog::display("Ctrl+Shift+G"),
                "Icon.refresh-cw",
                self.command_on(ProgrammingTab::Log, Self::open_generate),
                "generer log journee heures",
            ));
            actions.push(action(
                "aller à l'heure en cours",
                catalog::display("Ctrl+Shift+N"),
                "Icon.clock",
                self.command_on(ProgrammingTab::Log, |screen| {
                    screen.log.go_to_now_command.execute(&Value::Null);
                }),
                "maintenant log",
            ));
        }
        actions.push(action(
            "enregistrer la suite des voix",
            catalog::display("Ctrl+Return"),
            "Icon.mic",
            self.command_on(ProgrammingTab::VoiceTracks, |screen| {
                if let Some(screen) = screen.this.upgrade() {
                    start(async move { screen.voice_page.record_next_when_loaded().await });
                }
            }),
            "voice track vt voix préparer avance emplacement suite enchaîner",
        ));
        actions
    }

    /// Une heure en cours de saisie dans l'onglet HORLOGES compte dans la confirmation qui suit.
    fn apply_pending_input(&self) -> Option<String> {
        self.pages.iter().find_map(|(_, page)| page.apply_pending_input())
    }

    fn needs_close_confirmation(&self) -> bool {
        self.has_unsaved_changes()
    }

    fn confirm_close(&self) -> Answer<bool> {
        if !self.has_unsaved_changes() {
            return answered(true);
        }
        let question = ConfirmRequest::destructive(
            "Quitter sans enregistrer la programmation ?",
            format!("{}. Ces modifications seront perdues.", self.unsaved_text()),
            "Quitter sans enregistrer",
        );
        let answer = self.dialogs.confirm(question.or_else("Continuer l'édition"));
        let screen = self.this.clone();
        Box::pin(async move {
            let quits = answer.await;
            if let Some(screen) = screen.upgrade().filter(|_| !quits) {
                screen.show_unsaved();
            }
            quits
        })
    }
}
