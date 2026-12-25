//! Emplacements prevus par l'horloge, une voix ou la suite : apres chaque validation, la voix suivante s'ouvre.

use std::rc::Rc;

use radio_client_core::Result;
use radio_contracts::{VoiceTrackScheduleItemDto, VoiceTrackScheduleState};

use super::{CloseIntent, Origin, VoiceTrackScreenViewModel};
use crate::{
    abstractions::start,
    local_time::to_local,
    programming::{LogVoiceTrackFactory, VoiceRecordingTarget, VoiceSlotRecording},
    view_models::{VoiceTrackPlace, time_text},
};

const NOTHING_TO_RECORD: &str = "Aucune voix à enregistrer dans la suite : elles sont déjà faites, ou leurs heures sont verrouillées.";

fn hour_label(item: &VoiceTrackScheduleItemDto) -> String {
    time_text::hour_minute(to_local(item.hour_start_utc))
}

impl VoiceTrackScreenViewModel {
    pub fn has_slot(&self) -> bool {
        self.slot_text.with(|text| !text.is_empty())
    }

    pub fn has_chain(&self) -> bool {
        self.chain.with(Option::is_some)
    }

    /// « Suite : 3 / 12 · 10 voix restantes ».
    pub fn chain_text(&self) -> String {
        let chain = self.chain.get();
        chain.map_or_else(String::new, |chain| {
            format!("Suite : {} · {}", chain.position_text(), chain.remaining_text())
        })
    }

    /// « Emplacement de 15:19 · « VT après l'ouverture » · 0:20 prévues (heure 15:00) », « Reprise de … » s'il est deja rempli.
    pub fn slot_caption(item: &VoiceTrackScheduleItemDto, hour_label: &str) -> String {
        let what = if item.state == VoiceTrackScheduleState::Recorded {
            "Reprise de l'emplacement de"
        } else {
            "Emplacement de"
        };
        let mut caption = format!("{what} {}", time_text::hour_minute(to_local(item.scheduled_at_utc)));
        if let Some(label) = item.label.as_deref().filter(|label| !label.is_empty()) {
            caption.push_str(&format!(" · « {label} »"));
        }
        if let Some(planned) = item.nominal_ms {
            caption.push_str(&format!(" · {} prévues", time_text::duration_ms(planned.into())));
        }
        if !hour_label.is_empty() {
            caption.push_str(&format!(" (heure {hour_label})"));
        }
        caption
    }

    /// Ouvre la voix d'un emplacement, ou la premiere de la suite. Faux si une prise est deja en cours, ou si rien ne s'ouvre : le motif part a `failed`.
    pub async fn open_slot(&self, recording: VoiceSlotRecording, origin: Origin) -> bool {
        if self.is_taken() {
            return false;
        }
        self.leave_slot_mode();
        self.base.set_return(origin);
        let failed = recording.reply.failed.clone();
        let target = recording.target.clone();
        self.recording.replace(Some(recording));
        let opened = match target {
            VoiceRecordingTarget::Chain(chain) => {
                self.chain.set(Some(chain));
                self.open_next_in_chain().await
            }
            VoiceRecordingTarget::One { item, hour_label } => {
                self.is_opening.set(true);
                let opened = self.open_slot_item(&item, &hour_label).await;
                self.is_opening.set(false);
                opened.map(|()| true)
            }
        };
        match opened {
            Ok(true) => true,
            Ok(false) => {
                self.end_chain(Some(NOTHING_TO_RECORD));
                self.recording.take();
                false
            }
            Err(error) => {
                failed(&error.to_string());
                self.leave_slot_mode();
                false
            }
        }
    }

    async fn open_slot_item(&self, item: &VoiceTrackScheduleItemDto, hour_label: &str) -> Result<()> {
        LogVoiceTrackFactory::check_slot(item)?;
        let previous = self.context_entry(item.previous.as_ref()).await;
        let next = self.context_entry(item.next.as_ref()).await;
        self.release();
        let track = self.new_track();
        let (factory, this) = (self.log_factory(), self.this.clone());
        let (slot, hour) = (Rc::new(item.clone()), Rc::<str>::from(hour_label));
        track.set_commit_handler(Rc::new(move |plan| {
            let (factory, this, slot, hour) = (factory.clone(), this.clone(), slot.clone(), hour.clone());
            Box::pin(async move {
                let (hour, message) = factory.commit_slot(&slot, &hour, plan).await?;
                if let Some(screen) = this.upgrade() {
                    screen.is_slot_done.set(true);
                    let reply = screen.recording.borrow().as_ref().map(|recording| recording.reply.clone());
                    if let Some(reply) = reply {
                        (reply.applied)(hour, &message);
                    }
                }
                Ok(message)
            })
        }));
        let (previous, previous_wave) = previous.unzip();
        let (next, next_wave) = next.unzip();
        let place = VoiceTrackPlace {
            anchor_entry_id: item.log_entry_id,
            next_entry_id: next.as_ref().map(|next| next.id),
            previous,
            next,
            previous_wave: previous_wave.flatten(),
            next_wave: next_wave.flatten(),
        };
        self.show_track(track, place).await?;
        self.is_slot_done.set(false);
        self.intent.set(CloseIntent::None);
        self.slot_text.set(Self::slot_caption(item, hour_label));
        Ok(())
    }

    /// La prochaine voix de la suite encore a faire, relue au serveur ; faux en fin de suite. Une voix qui ne s'ouvre pas est passee.
    async fn open_next_in_chain(&self) -> Result<bool> {
        let Some(chain) = self.chain.get() else { return Ok(false) };
        self.is_opening.set(true);
        let opened = loop {
            let item = match chain.resolve_current().await {
                Ok(Some(item)) => item,
                Ok(None) => break Ok(false),
                Err(error) => break Err(error),
            };
            match self.open_slot_item(&item, &hour_label(&item)).await {
                Ok(()) => break Ok(true),
                Err(error) => {
                    self.tell_failure(&format!("voix de {} passée : {error}", Self::slot_caption(&item, "")));
                    chain.skip();
                }
            }
        };
        self.is_opening.set(false);
        opened
    }

    fn tell_failure(&self, reason: &str) {
        let failed = self.recording.borrow().as_ref().map(|recording| recording.reply.failed.clone());
        if let Some(failed) = failed {
            failed(reason);
        }
    }

    /// Apres une validation ou « Passer » : la voix suivante, ou le bilan et le retour en fin de suite.
    async fn continue_chain(&self) {
        self.release();
        let has_next = self.open_next_in_chain().await.unwrap_or_else(|error| {
            self.tell_failure(&error.to_string());
            false
        });
        if !has_next {
            self.leave_slot_mode();
            self.base.go_back();
        }
    }

    pub(super) fn can_skip_in_chain(&self) -> bool {
        self.chain.get().is_some_and(|chain| !chain.is_finished()) && !self.is_opening.get()
    }

    /// Ferme la prise ouverte ; la question de l'abandon n'est posee que si une prise serait perdue.
    pub(super) async fn close_take(self: Rc<Self>, intent: CloseIntent) {
        let Some(track) = self.track.get().filter(|track| !track.is_closed.get()) else {
            let chain = self.chain.get().filter(|_| intent == CloseIntent::Skip);
            if let Some(chain) = chain {
                chain.skip();
                self.continue_chain().await;
            } else {
                self.leave_slot_mode();
                self.base.go_back();
            }
            return;
        };
        self.intent.set(intent);
        track.clone().abandon().await;
        if !track.is_closed.get() {
            self.intent.set(CloseIntent::None);
        }
    }

    /// Fin de la suite, terminee ou arretee : son bilan part a l'appelant.
    fn end_chain(&self, summary: Option<&str>) {
        let chain = self.chain.get();
        self.chain.set(None);
        let summary = summary.map(str::to_owned).or_else(|| {
            let chain = chain?;
            let end = if chain.is_finished() { "terminée" } else { "arrêtée" };
            Some(format!("Suite {end} : {}.", chain.summary_text()))
        });
        let finished = self.recording.borrow().as_ref().and_then(|recording| recording.finished.clone());
        if let Some((finished, summary)) = finished.zip(summary) {
            finished(&summary);
        }
        self.slot_text.set("");
    }

    /// L'ecran redevient un voice track ordinaire : la suite s'arrete, l'emplacement n'est plus vise.
    pub(super) fn leave_slot_mode(&self) {
        self.end_chain(None);
        self.recording.take();
    }

    /// La prise est finie : dans une suite, apres une validation ou « Passer », la voix suivante s'ouvre ; un abandon arrete la suite.
    pub(super) fn take_closed(&self) {
        let (is_done, intent) = (self.is_slot_done.replace(false), self.intent.replace(CloseIntent::None));
        if let Some(chain) = self.chain.get().filter(|_| is_done || intent == CloseIntent::Skip) {
            if is_done {
                chain.mark_recorded();
            } else {
                chain.skip();
            }
            let this = self.this.clone();
            return start(async move {
                if let Some(screen) = this.upgrade() {
                    screen.continue_chain().await;
                }
            });
        }
        self.release();
        self.leave_slot_mode();
        self.base.go_back();
    }
}
