//! Porte de `HealthMonitor` (`Health/HealthMonitor.cs`).

use std::any::Any;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex};

use radio_audio::TimeSpan;
use radio_automation::{Clock, DateTimeSpans, Event};
use radio_contracts::{DateTime, HealthCheckDto, HealthReportDto, HealthStatus};

use crate::support::{lock, minutes_seconds};

type Check = Arc<dyn Fn() -> HealthCheckDto + Send + Sync>;

/// Sante du serveur : des controles nommes (audio qui avance, base, encodeurs, silence, disque des piges) evalues a la demande ; le pire statut fait le statut global.
/// Le watchdog systemd n'est nourri que si rien n'est en panne : un serveur dont l'audio ne rend plus de blocs est relance par systemd plutot que de rester muet.
pub struct HealthMonitor {
    checks: Mutex<Vec<(String, Check)>>,
    started_utc: DateTime,
    last: Mutex<HealthStatus>,
    status_changed: Event<HealthReportDto>,
}

impl Default for HealthMonitor {
    fn default() -> Self {
        Self::new()
    }
}

impl HealthMonitor {
    pub fn new() -> Self {
        HealthMonitor {
            checks: Mutex::default(),
            started_utc: DateTime::utc_now(),
            last: Mutex::new(HealthStatus::Ok),
            status_changed: Event::new(),
        }
    }

    pub fn status_changed(&self) -> &Event<HealthReportDto> {
        &self.status_changed
    }

    /// Un controle repond tout de suite : ni base ni reseau.
    pub fn register_check(&self, name: &str, check: impl Fn() -> HealthCheckDto + Send + Sync + 'static) {
        lock(&self.checks).push((name.to_owned(), Arc::new(check)));
    }

    /// Controle simple : statut et message.
    pub fn register(&self, name: &str, check: impl Fn() -> (HealthStatus, String) + Send + Sync + 'static) {
        let own = name.to_owned();
        self.register_check(name, move || {
            let (status, message) = check();
            result(&own, status, message, DateTime::utc_now())
        });
    }

    pub fn evaluate(&self) -> HealthReportDto {
        let checks = lock(&self.checks).clone();
        let run = |(name, check): &(String, Check)| {
            catch_unwind(AssertUnwindSafe(|| check())).unwrap_or_else(|panic| {
                let message = format!("contrôle en erreur : {}", panic_text(&*panic));
                result(name, HealthStatus::Failed, message, DateTime::utc_now())
            })
        };
        let checks: Vec<HealthCheckDto> = checks.iter().map(run).collect();
        let now = DateTime::utc_now();
        let report = HealthReportDto {
            status: checks.iter().map(|c| c.status).max().unwrap_or(HealthStatus::Ok),
            at_utc: now,
            checks,
            uptime: now.naive() - self.started_utc.naive(),
        };
        let changed = std::mem::replace(&mut *lock(&self.last), report.status) != report.status;
        if changed {
            let bad = report.checks.iter().filter(|c| c.status != HealthStatus::Ok);
            let details = bad.map(|c| format!("{} : {}", c.name, c.message)).collect::<Vec<_>>().join(" ; ");
            let text = format!("Santé : {} ({details})", report.status);
            match report.status {
                HealthStatus::Failed => tracing::error!("{text}"),
                HealthStatus::Degraded => tracing::warn!("{text}"),
                _ => tracing::info!("{text}"),
            }
            self.status_changed.raise(&report);
        }
        report
    }

    /// Controle « compteur qui avance » : en panne si la valeur n'a pas bouge depuis `max_stall`.
    pub fn progress(
        name: &str,
        counter: impl Fn() -> i64 + Send + Sync + 'static,
        max_stall: TimeSpan,
        clock: Arc<dyn Clock>,
    ) -> impl Fn() -> HealthCheckDto + Send + Sync + 'static {
        let name = name.to_owned();
        let last = Mutex::new((counter(), clock.utc_now()));
        move || {
            let (value, now) = (counter(), clock.utc_now());
            let mut last = lock(&last);
            if value != last.0 {
                *last = (value, now);
            }
            let stall = now.since(last.1);
            if stall > max_stall {
                let message = format!("aucune progression depuis {}", minutes_seconds(stall));
                return result(&name, HealthStatus::Failed, message, now);
            }
            result(&name, HealthStatus::Ok, value.to_string(), now)
        }
    }
}

fn result(name: &str, status: HealthStatus, message: String, at: DateTime) -> HealthCheckDto {
    HealthCheckDto {
        name: name.to_owned(),
        status,
        message,
        checked_at_utc: at,
    }
}

fn panic_text(panic: &(dyn Any + Send)) -> &str {
    let text = panic.downcast_ref::<&str>().copied();
    text.or_else(|| panic.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("panne")
}
