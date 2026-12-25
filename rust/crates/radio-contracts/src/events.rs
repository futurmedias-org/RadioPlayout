//! Porté de `Events.cs`.

use chrono::NaiveDate;

use crate::time::DateTime;
use crate::{record, wire_enum};

wire_enum! {
    /// Origine d'un declenchement d'actions.
    pub enum TriggerKind {
        /// Evenement horodate (event scheduler).
        Time = 0,
        /// Bouton nomme d'une interface (studio, web).
        Button = 1,
        /// Raccourci clavier nomme.
        Hotkey = 2,
        /// Entree GPIO : cle "peripherique:broche:front" (front = up | down).
        Gpio = 3,
        /// Appel REST nomme.
        Rest = 4,
        /// Debut d'un element : cle "*" (tous), nom d'ItemKind, ou "id:<MediaItemId>".
        ItemStart = 5,
        /// Fin (ou coupure) d'un element : memes cles qu'ItemStart.
        ItemEnd = 6,
        /// Silence detecte a l'antenne (detection au jalon 10).
        Silence = 7,
        /// Demarrage de l'automation.
        Startup = 8,
        /// Changement de mode : cle Auto | Assist | Live | *.
        ModeChanged = 9,
    }
}

wire_enum! {
    pub enum ScheduleKind {
        /// Une seule fois, a une date et heure locales.
        Once = 0,
        /// Tous les jours (masque d'heures, liste de minutes).
        Daily = 1,
        /// Certains jours de la semaine (masque System.DayOfWeek).
        Weekly = 2,
    }
}

wire_enum! {
    /// Ou inserer dans la playlist.
    pub enum InsertPosition {
        Top = 0,
        Next = 1,
        End = 2,
    }
}

record! {
    /// Planification d'un evenement en heure locale de la station. HoursMask : bit h = heure h (0 = toutes les heures).
    /// Minutes : liste "0" ou "0,20,40". LeadSeconds : les actions partent N secondes avant l'heure nominale
    /// (les insertions a heure fixe gardent l'heure nominale).
    pub struct EventScheduleDto {
        pub kind: ScheduleKind,
        pub once_local: Option<DateTime>,
        pub days_mask: i32,
        pub hours_mask: i32,
        pub minutes: String,
        pub second: i32,
        pub from_date: Option<NaiveDate>,
        pub to_date: Option<NaiveDate>,
        pub lead_seconds: i32,
    }
}

record! {
    /// Evenement horodate. ActionsXml : liste d'actions au format XML du produit.
    pub struct EventDto {
        pub id: i64,
        pub station_id: i32,
        pub name: String,
        pub is_enabled: bool,
        pub schedule: EventScheduleDto,
        pub actions_xml: String,
        pub last_fired_utc: Option<DateTime>,
        pub next_utc: Option<DateTime>,
    }
}

record! {
    /// Liaison declencheur -> actions (bouton, raccourci, GPIO, REST, fin d'element, silence, demarrage, mode).
    pub struct TriggerBindingDto {
        pub id: i64,
        pub station_id: i32,
        pub kind: TriggerKind,
        pub key: String,
        pub name: Option<String>,
        pub is_enabled: bool,
        pub actions_xml: String,
    }
}

record! {
    /// Liste d'actions nommee, reutilisable par RunList.
    pub struct ActionListDto {
        pub id: i64,
        pub station_id: i32,
        pub name: String,
        pub xml: String,
    }
}

record! {
    /// Resultat d'une execution : actions executees, erreurs (jamais levees vers l'antenne).
    pub struct ActionRunReportDto {
        pub trigger: TriggerKind,
        pub key: String,
        pub list_name: Option<String>,
        pub fired_utc: DateTime,
        pub executed: i32,
        pub errors: Vec<String>,
    }
}
