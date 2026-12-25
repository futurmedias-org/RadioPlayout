//! Événements, déclencheurs, listes d'actions.

use chrono::NaiveDate;
use radio_contracts::DateTime;

entity! {
    /// Evenement horodate d'une station (event scheduler). Planification en colonnes, actions en XML (Radio.Automation.Actions.ActionList).
    pub struct EventRow, table = "Events", auto = (id)
    {
        pub id: i64,
        pub station_id: i32,
        pub name: String,
        pub is_enabled: bool = true,
        /// Radio.Contracts.ScheduleKind : 0 Once, 1 Daily, 2 Weekly.
        pub schedule_kind: i32,
        pub once_local: Option<DateTime>,
        pub days_mask: i32,
        pub hours_mask: i32,
        pub minutes: String = "0".into(),
        pub second: i32,
        pub from_date: Option<NaiveDate>,
        pub to_date: Option<NaiveDate>,
        pub lead_seconds: i32,
        pub actions_xml: String = "<ActionList version=\"1\" />".into(),
        pub last_fired_utc: Option<DateTime>,
        pub updated_at_utc: DateTime = DateTime::utc_now(),
        pub updated_by: Option<String>,
    }
}

entity! {
    /// Liaison declencheur -> actions (Radio.Contracts.TriggerKind).
    pub struct TriggerBindingRow, table = "TriggerBindings", auto = (id)
    {
        pub id: i64,
        pub station_id: i32,
        pub kind: i32,
        pub key: String = "*".into(),
        pub name: Option<String>,
        pub is_enabled: bool = true,
        pub actions_xml: String = "<ActionList version=\"1\" />".into(),
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}

entity! {
    /// Liste d'actions nommee (RunList).
    pub struct ActionListRow, table = "ActionLists", auto = (id)
    {
        pub id: i64,
        pub station_id: i32,
        pub name: String,
        pub xml: String = "<ActionList version=\"1\" />".into(),
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}
