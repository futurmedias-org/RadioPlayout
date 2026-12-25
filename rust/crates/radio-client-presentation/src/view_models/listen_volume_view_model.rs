use std::{
    cell::Cell,
    fmt,
    rc::{Rc, Weak},
    sync::Arc,
};

use radio_audio::TimeSpan;
use radio_client_core::{
    ClientConfig, SharedConfig,
    listen_volume::{ListenChannel, ListenVolumes},
};
use radio_ui::{
    bindable,
    model::{Command, Trigger},
};

use crate::{
    abstractions::{LocalEvent, Subscription, write_to_disk},
    numbers,
    services::{Tick, UiClock},
};

/// Un volume d'ecoute sur son curseur : 0 a 100 %, effet immediat sur le casque. Partage par tous les ecrans qui ecoutent sous ce reglage.
pub struct ListenVolumeViewModel {
    volumes: Arc<ListenVolumes>,
    pub channel: ListenChannel,
    what: &'static str,
    refreshed: Trigger,
    /// Niveau a retrouver au reclic sur le haut-parleur ; 100 % si le volume etait deja coupe a l'ouverture.
    before_mute: Cell<i32>,
    changed: LocalEvent<()>,
    pub toggle_mute_command: Command,
}

bindable!(ListenVolumeViewModel {
    fn percent = set_percent, fn percent_text, fn tool_tip, fn is_muted, fn icon_key, fn mute_tool_tip, fn db_text, toggle_mute_command,
});

impl fmt::Debug for ListenVolumeViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ListenVolumeViewModel({:?}, {})", self.channel, self.percent_text())
    }
}

impl ListenVolumeViewModel {
    fn new(volumes: Arc<ListenVolumes>, channel: ListenChannel, what: &'static str) -> Rc<Self> {
        Rc::new_cyclic(|this| Self {
            volumes,
            channel,
            what,
            refreshed: Trigger::default(),
            before_mute: Cell::new(100),
            changed: LocalEvent::new(),
            toggle_mute_command: Command::new(this, Self::toggle_mute),
        })
    }

    fn whole_percent(&self) -> i32 {
        self.refreshed.track();
        self.volumes.percent(self.channel)
    }

    /// Position du curseur, en pourcents entiers.
    pub fn percent(&self) -> f64 {
        self.whole_percent().into()
    }

    pub fn set_percent(&self, value: f64) {
        if value.is_finite() && self.volumes.set_percent(self.channel, value.round_ties_even() as i32) {
            self.refreshed.raise();
            self.changed.raise(&());
        }
    }

    pub fn percent_text(&self) -> String {
        format!("{} %", self.whole_percent())
    }

    /// L'echelle du curseur n'est pas lineaire : l'infobulle ecrit les dB ; elle dit aussi ce que ce volume ne touche pas.
    pub fn tool_tip(&self) -> String {
        format!(
            "Volume d'écoute {} : {} ({}). Glisser ou molette. Agit tout de suite, au casque seulement : ni l'antenne, ni le gain de l'élément.",
            self.what,
            self.percent_text(),
            self.db_text()
        )
    }

    pub fn is_muted(&self) -> bool {
        self.whole_percent() == 0
    }

    pub fn icon_key(&self) -> &'static str {
        match self.whole_percent() {
            0 => "Icon.volume-x",
            ..50 => "Icon.volume-1",
            _ => "Icon.volume-2",
        }
    }

    pub fn mute_tool_tip(&self) -> String {
        if self.is_muted() {
            format!("Remettre le volume {} à {} %", self.what, self.before_mute.get())
        } else {
            format!("Couper le volume {}", self.what)
        }
    }

    /// Clic sur le haut-parleur : couper, ou revenir au niveau d'avant.
    pub fn toggle_mute(&self) {
        if self.is_muted() {
            self.set_percent(self.before_mute.get().into());
        } else {
            self.before_mute.set(self.whole_percent());
            self.set_percent(0.0);
        }
    }

    pub fn db_text(&self) -> String {
        let db = ListenVolumes::to_db(self.whole_percent());
        if db == f64::NEG_INFINITY {
            "coupé".to_owned()
        } else {
            numbers::decibels(db)
        }
    }
}

/// Les trois volumes d'ecoute vus des ecrans : lus dans la configuration du poste a l'ouverture, ecrits dans son fichier peu apres le dernier mouvement du
/// curseur. Le fichier est relu avant d'ecrire : seules ces cles changent. Sans fichier, les volumes vivent en memoire.
pub struct ListenVolumesViewModel {
    this: Weak<Self>,
    config: Option<SharedConfig>,
    save_in: Cell<TimeSpan>,
    clock: Option<Rc<dyn UiClock>>,
    saving: Cell<Option<Subscription>>,
    is_pending: Cell<bool>,
    pub cue: Rc<ListenVolumeViewModel>,
    pub mix: Rc<ListenVolumeViewModel>,
    pub pfl: Rc<ListenVolumeViewModel>,
}

bindable!(ListenVolumesViewModel { cue, mix, pfl });

impl fmt::Debug for ListenVolumesViewModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries([&self.cue, &self.mix, &self.pfl]).finish()
    }
}

impl ListenVolumesViewModel {
    /// Attente apres le dernier mouvement avant d'ecrire le fichier : un glissement ne fait qu'une ecriture.
    pub const SAVE_DELAY: TimeSpan = TimeSpan::from_millis(400);

    pub fn new(volumes: &Arc<ListenVolumes>, config: Option<&SharedConfig>, clock: Option<Rc<dyn UiClock>>) -> Rc<Self> {
        if let Some(config) = config {
            let saved = config.read(|c| c.listen_volume.clone());
            for channel in [ListenChannel::Cue, ListenChannel::Mix, ListenChannel::Pfl] {
                volumes.set_percent(channel, saved.of(channel));
            }
        }
        let all = Rc::new_cyclic(|this: &Weak<Self>| Self {
            this: this.clone(),
            config: config.cloned(),
            save_in: Cell::new(TimeSpan::ZERO),
            clock,
            saving: Cell::default(),
            is_pending: Cell::default(),
            cue: ListenVolumeViewModel::new(volumes.clone(), ListenChannel::Cue, "du cue"),
            mix: ListenVolumeViewModel::new(volumes.clone(), ListenChannel::Mix, "du mix"),
            pfl: ListenVolumeViewModel::new(volumes.clone(), ListenChannel::Pfl, "de la pré-écoute"),
        });
        for volume in [&all.cue, &all.mix, &all.pfl] {
            let changed = Rc::downgrade(volume);
            volume.changed.on(&all.this, move |all, ()| {
                if let Some(volume) = changed.upgrade() {
                    all.on_changed(&volume);
                }
            });
        }
        all
    }

    fn on_changed(&self, volume: &ListenVolumeViewModel) {
        let Some(config) = &self.config else { return };
        // En memoire tout de suite : tout enregistrement du poste (Parametres, jeton de session) ecrit la bonne valeur.
        config.update(|c| c.listen_volume.set(volume.channel, volume.whole_percent()));
        let Some(clock) = &self.clock else {
            self.save();
            return;
        };
        self.save_in.set(Self::SAVE_DELAY);
        if !self.is_pending.replace(true) {
            let this = self.this.clone();
            self.saving.set(Some(clock.tick().subscribe(move |tick| {
                if let Some(this) = this.upgrade() {
                    this.on_tick(tick);
                }
            })));
        }
    }

    fn on_tick(&self, tick: &Tick) {
        self.save_in.set(self.save_in.get() - tick.delta);
        if self.save_in.get() <= TimeSpan::ZERO {
            drop(self.saving.take());
            self.is_pending.set(false);
            self.save();
        }
    }

    fn save(&self) {
        let Some((path, volumes)) = self
            .config
            .as_ref()
            .and_then(|config| config.read(|c| Some((c.storage_path.clone()?, c.listen_volume.clone()))))
        else {
            return;
        };
        write_to_disk(move || {
            let mut current = ClientConfig::load(Some(&path));
            current.listen_volume = volumes;
            // Fichier verrouille, disque plein : le reglage vaut pour la session et repartira au prochain enregistrement.
            if let Err(error) = current.save(None) {
                tracing::warn!("Volumes d'écoute non enregistrés : {error}");
            }
        });
    }
}
