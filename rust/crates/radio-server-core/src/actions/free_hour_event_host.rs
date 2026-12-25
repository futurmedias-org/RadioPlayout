//! Porte de `Actions/FreeHourEventHost.cs`.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use radio_audio::TimeSpan;
use radio_automation::actions::{ActionContext, ActionFailure, ActionHost};
use radio_automation::{Clock, EntryTiming, PlayoutMode};
use radio_contracts::{DateTime, IncidentDto, InsertPosition, TimeZone};
use radio_server_encoders::BoxFuture;

/// Debut de l'heure libre a l'antenne, `None` sinon ([`LogLoader::free_hour_on_air`](crate::scheduling::LogLoader::free_hour_on_air)).
pub type FreeHourOnAir = Arc<dyn Fn() -> BoxFuture<'static, Result<Option<DateTime>, ActionFailure>> + Send + Sync>;

/// Ou vont les incidents ; appele au fil des actions, sans attendre.
pub type IncidentSink = Arc<dyn Fn(IncidentDto) + Send + Sync>;

type Done = Result<(), ActionFailure>;

/// Evenements a heure fixe pendant une heure libre (complement ADR-0011 du 2026-11-17) : un evenement ne coupe jamais une heure libre a l'antenne. Pendant qu'une ligne
/// d'une heure libre joue (ou une ligne hors log qui la suit : ecran insere, ajout a la main), une action d'un evenement tire a son heure qui couperait l'antenne est
/// adaptee, avec un incident « programmation » qui le dit :
///
/// - insertion a heure fixe (`timing=Hard`) : decalee, inseree a sa position sans heure fixe. Elle passe apres la ligne a l'antenne, comme un ecran « après la ligne » ;
///   pendant le debordement, c'est la fin de l'emission, donc la reprise. Rien n'est perdu, la garde de recalage compte l'ecran dans la fin de l'heure libre ;
/// - PlayNext, Fade, Stop, SkipNext, Resume : sautees (elles couperaient ou sauteraient une ligne de l'heure libre).
///
/// Le reste passe tel quel : insertions sans heure fixe, SetMode, Log, cartouches, et tout ce qui ne vient pas d'un evenement tire a son heure (bouton, raccourci, GPIO,
/// REST, « tirer maintenant », ligne Commande) : c'est un geste voulu. Sans heure libre a l'antenne, rien ne change ; la question n'est posee que pour une action
/// d'evenement qui couperait. Une erreur de lecture laisse l'action passer comme avant.
pub struct FreeHourEventHost {
    inner: Arc<dyn ActionHost>,
    free_hour_on_air: FreeHourOnAir,
    incident: IncidentSink,
    zone: TimeZone,
    clock: Arc<dyn Clock>,
    lookup_timeout: Duration,
}

impl FreeHourEventHost {
    /// Delai de la question « heure libre a l'antenne ? » (une lecture en memoire dans le cas courant, en base seulement pour une heure que le chargeur ne connait pas
    /// encore). Au-dela, l'action passe telle quelle : une heure libre chargee, marquee par un poste ou deja vue par la garde de recalage est toujours connue en memoire,
    /// et une station sans heure libre doit jouer exactement comme avant.
    pub const DEFAULT_LOOKUP_TIMEOUT: Duration = Duration::from_millis(1500);

    pub fn new(
        inner: Arc<dyn ActionHost>,
        free_hour_on_air: FreeHourOnAir,
        incident: IncidentSink,
        zone: TimeZone,
        clock: Arc<dyn Clock>,
    ) -> Self {
        FreeHourEventHost {
            inner,
            free_hour_on_air,
            incident,
            zone,
            clock,
            lookup_timeout: Self::DEFAULT_LOOKUP_TIMEOUT,
        }
    }

    pub fn with_lookup_timeout(self, lookup_timeout: Duration) -> Self {
        FreeHourEventHost { lookup_timeout, ..self }
    }

    /// Heure libre a l'antenne quand une action de l'evenement en cours couperait, `None` sinon.
    async fn guard(&self, run: &ActionContext) -> Option<DateTime> {
        if !run.on_schedule {
            return None;
        }
        let event = &run.key;
        match tokio::time::timeout(self.lookup_timeout, (self.free_hour_on_air)()).await {
            Ok(Ok(free)) => free,
            Ok(Err(error)) => {
                tracing::warn!("Heure libre a l'antenne inconnue pour l'evenement {event} ({error}) : action executee telle quelle");
                None
            }
            Err(_) => {
                let ms = self.lookup_timeout.as_millis();
                tracing::warn!(
                    "Heure libre a l'antenne : pas de reponse en {ms} ms pour l'evenement {event}, action executee telle quelle"
                );
                None
            }
        }
    }

    fn trace(&self, run: &ActionContext, free: DateTime, what: &str) {
        let local = |utc: DateTime, format| utc.in_zone(self.zone).naive().format(format).to_string();
        let message = format!(
            "Événement « {} » de {} pendant l'heure libre de {} h : {what}",
            run.key,
            local(run.nominal_utc, "%H:%M"),
            local(free, "%H")
        );
        tracing::info!("{message}");
        (self.incident)(IncidentDto {
            at_utc: self.clock.utc_now(),
            kind: "programmation".to_owned(),
            message,
            entry_id: None,
            source: "server".to_owned(),
        });
    }

    /// Insertion a heure fixe pendant une heure libre : sans heure fixe, apres la ligne a l'antenne. Une position « fin » devient « après la ligne » : a la fin de la
    /// playlist, derriere l'heure suivante deja chargee, l'ecran passerait tres tard ou serait saute a un top.
    async fn placed(
        &self,
        run: &ActionContext,
        timing: EntryTiming,
        at: Option<DateTime>,
        position: InsertPosition,
        what: &str,
    ) -> (EntryTiming, Option<DateTime>, InsertPosition) {
        if timing != EntryTiming::Hard {
            return (timing, at, position);
        }
        let Some(free) = self.guard(run).await else {
            return (timing, at, position);
        };
        let place = "passe sans heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre.";
        self.trace(run, free, &format!("{what} {place}"));
        let position = match position {
            InsertPosition::End => InsertPosition::Top,
            position => position,
        };
        (EntryTiming::Normal, None, position)
    }

    /// Vrai si l'action couperait l'heure libre : elle est sautee, avec sa trace.
    async fn skip(&self, run: &ActionContext, kind: &str) -> bool {
        let Some(free) = self.guard(run).await else { return false };
        let what = format!("« {kind} » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.");
        self.trace(run, free, &what);
        true
    }
}

#[async_trait]
impl ActionHost for FreeHourEventHost {
    async fn insert_media(
        &self,
        run: &ActionContext,
        media_item_id: Option<i64>,
        file_path: Option<&str>,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Done {
        let (timing, at, position) = self.placed(run, timing, fixed_time_utc, position, "l'élément inséré").await;
        self.inner.insert_media(run, media_item_id, file_path, position, timing, at).await
    }

    async fn insert_media_at(&self, run: &ActionContext, media_item_id: i64, index: i32) -> Done {
        self.inner.insert_media_at(run, media_item_id, index).await
    }

    async fn insert_hook(
        &self,
        run: &ActionContext,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Done {
        let what = "l'élément « extraits à venir »";
        let (timing, at, position) = self.placed(run, timing, fixed_time_utc, position, what).await;
        self.inner.insert_hook(run, count, position, timing, at).await
    }

    async fn insert_from_source(
        &self,
        run: &ActionContext,
        category_id: Option<i32>,
        virtual_folder_id: Option<i32>,
        count: i32,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        let (timing, at, position) = self.placed(run, timing, fixed_time_utc, position, "le tirage inséré").await;
        self.inner
            .insert_from_source(run, category_id, virtual_folder_id, count, position, timing, at)
            .await
    }

    async fn insert_list(
        &self,
        run: &ActionContext,
        list: &str,
        position: InsertPosition,
        timing: EntryTiming,
        fixed_time_utc: Option<DateTime>,
    ) -> Result<i32, ActionFailure> {
        let what = format!("l'écran « {list} »");
        let (timing, at, position) = self.placed(run, timing, fixed_time_utc, position, &what).await;
        self.inner.insert_list(run, list, position, timing, at).await
    }

    async fn play_next(&self, run: &ActionContext) -> Done {
        if self.skip(run, "PlayNext").await {
            return Ok(());
        }
        self.inner.play_next(run).await
    }

    async fn fade(&self, run: &ActionContext, fade: Option<TimeSpan>) -> Done {
        if self.skip(run, "Fade").await {
            return Ok(());
        }
        self.inner.fade(run, fade).await
    }

    async fn stop(&self, run: &ActionContext, fade: bool) -> Done {
        if self.skip(run, "Stop").await {
            return Ok(());
        }
        self.inner.stop(run, fade).await
    }

    async fn skip_next(&self, run: &ActionContext) -> Done {
        if self.skip(run, "SkipNext").await {
            return Ok(());
        }
        self.inner.skip_next(run).await
    }

    async fn resume(&self, run: &ActionContext) -> Done {
        if self.skip(run, "Resume").await {
            return Ok(());
        }
        self.inner.resume(run).await
    }

    async fn set_mode(&self, run: &ActionContext, mode: PlayoutMode) -> Done {
        self.inner.set_mode(run, mode).await
    }

    async fn trigger_cart(&self, run: &ActionContext, page: Option<&str>, index: i32) -> Done {
        self.inner.trigger_cart(run, page, index).await
    }

    async fn stop_carts(&self, run: &ActionContext, fade: bool) -> Done {
        self.inner.stop_carts(run, fade).await
    }

    async fn log(&self, run: &ActionContext, level: &str, message: &str) -> Done {
        self.inner.log(run, level, message).await
    }
}
