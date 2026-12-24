//! Webhooks des alertes.

use radio_contracts::DateTime;

radio_contracts::wire_enum! {
    /// Gravite d'un evenement d'alerte (ADR-0053) : un webhook ne recoit que ce qui atteint sa gravite minimale.
    pub enum AlertSeverity { Info = 0, Warning = 1, Critical = 2 }
}

entity! {
    /// Webhook Discord des alertes (ADR-0053), regle depuis l'administration web. `url` est un secret : quiconque la connait ecrit dans le salon ;
    /// elle ne sort d'ici que vers Discord, jamais vers une page, un journal ou l'audit.
    pub struct AlertWebhookRow, table = "AlertWebhooks", auto = (id)
    {
        pub id: i32,
        pub name: String,
        pub url: String,
        pub is_enabled: bool = true,
        /// Codes des stations concernees, separes par des virgules ; vide = toutes, y compris celles creees plus tard.
        pub stations: String,
        /// Cles des evenements choisis (catalogue `AlertEvents`), separees par des virgules.
        pub events: String,
        pub min_severity: AlertSeverity = AlertSeverity::Info,
        /// Delai de regroupement par (station, evenement), en secondes.
        pub group_seconds: i32 = 300,
        pub created_at_utc: DateTime = DateTime::utc_now(),
        pub updated_at_utc: DateTime = DateTime::utc_now(),
    }
}
