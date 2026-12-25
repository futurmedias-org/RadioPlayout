use std::{fmt, rc::Rc};

use chrono::NaiveDate;
use radio_client_core::Result;
use radio_contracts::{VoiceTrackScheduleItemDto, VoiceTrackScheduleKind, VoiceTrackScheduleState};
use radio_ui::{bindable, model::Observable};

use crate::abstractions::Answer;

/// Relit un emplacement au serveur, juste avant sa prise ; `None` : il n'existe plus.
pub type SlotResolver = Rc<dyn Fn(i64, NaiveDate) -> Answer<Result<Option<VoiceTrackScheduleItemDto>>>>;

/// Suite de voix a enregistrer, dans l'ordre de passage. Chaque voix est relue au serveur juste avant sa prise, car deux emplacements qui se suivent se calent l'un
/// sur l'autre ; une voix enregistree ailleurs, ou dont l'heure a ete chargee entre-temps, est passee d'elle-meme.
pub struct VoiceTrackChain {
    /// Ligne de log, et jour local de la station.
    items: Vec<(i64, NaiveDate)>,
    resolve: SlotResolver,
    /// Rang de la voix proposee.
    pub index: Observable<usize>,
    pub recorded: Observable<usize>,
    pub skipped: Observable<usize>,
    /// La voix proposee, telle que relue.
    current: Observable<Option<VoiceTrackScheduleItemDto>>,
}

bindable!(VoiceTrackChain { fn count, index, recorded, skipped, fn position_text, fn remaining, fn remaining_text, fn is_finished, fn summary_text });

impl fmt::Debug for VoiceTrackChain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "VoiceTrackChain({})", self.position_text())
    }
}

impl VoiceTrackChain {
    pub fn new(items: Vec<(i64, NaiveDate)>, resolve: SlotResolver) -> Rc<Self> {
        Rc::new(Self {
            items,
            resolve,
            index: Observable::default(),
            recorded: Observable::default(),
            skipped: Observable::default(),
            current: Observable::default(),
        })
    }

    pub fn count(&self) -> usize {
        self.items.len()
    }

    pub fn current(&self) -> Option<VoiceTrackScheduleItemDto> {
        self.current.get()
    }

    /// « 3 / 12 ».
    pub fn position_text(&self) -> String {
        format!("{} / {}", (self.index.get() + 1).min(self.count()), self.count())
    }

    /// Voix encore a faire, celle proposee comprise.
    pub fn remaining(&self) -> usize {
        self.count().saturating_sub(self.index.get())
    }

    pub fn remaining_text(&self) -> String {
        match self.remaining() {
            0 => "suite terminée".to_owned(),
            1 => "dernière voix de la suite".to_owned(),
            n => format!("{n} voix restantes"),
        }
    }

    pub fn is_finished(&self) -> bool {
        self.remaining() == 0
    }

    /// « 11 voix enregistrées, 1 passée ».
    pub fn summary_text(&self) -> String {
        let recorded = match self.recorded.get() {
            1 => "1 voix enregistrée".to_owned(),
            n => format!("{n} voix enregistrées"),
        };
        match self.skipped.get() {
            0 => recorded,
            1 => format!("{recorded}, 1 passée"),
            n => format!("{recorded}, {n} passées"),
        }
    }

    /// La prochaine voix encore a enregistrer, a partir du rang courant ; `None` en fin de suite.
    pub async fn resolve_current(&self) -> Result<Option<VoiceTrackScheduleItemDto>> {
        while let Some((id, day)) = self.items.get(self.index.get()).copied() {
            let item = (self.resolve)(id, day).await?;
            let open = item.filter(|item| {
                item.kind == VoiceTrackScheduleKind::Slot && item.state == VoiceTrackScheduleState::ToRecord && item.editable
            });
            if open.is_some() {
                self.current.set(open.clone());
                return Ok(open);
            }
            self.next();
        }
        self.current.set(None);
        Ok(None)
    }

    fn next(&self) {
        self.index.update(|index| *index += 1);
    }

    /// La voix proposee vient d'etre enregistree.
    pub fn mark_recorded(&self) {
        self.recorded.update(|n| *n += 1);
        self.next();
    }

    /// « Passer » : la voix proposee reste a enregistrer.
    pub fn skip(&self) {
        self.skipped.update(|n| *n += 1);
        self.next();
    }
}
