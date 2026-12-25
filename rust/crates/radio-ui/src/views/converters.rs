//! Convertisseurs que les vues du poste citent : portage de `DesignConverters.cs` et des petites classes `*Converters` a cote des vues. Un etat du
//! ViewModel y devient un ton ou un pinceau de jeton ; une valeur d'enumeration y arrive par son nom.

use crate::{
    converters::ValueConverter,
    ui::Ui,
    value::{Brush, Color, Thickness, Value},
};

/// Vue de chaque ViewModel que l'application affiche (`ViewLocator.cs`).
const VIEWS: &[(&str, &str)] = &[
    ("ConnectViewModel", "ConnectView"),
    ("ShellViewModel", "ShellView"),
    ("AntenneScreenViewModel", "AntenneScreenView"),
    ("CartwallScreenViewModel", "CartwallScreenView"),
    ("ComingSoonScreenViewModel", "ComingSoonScreenView"),
    ("MediaLibraryScreenViewModel", "MediaLibraryScreenView"),
    ("CueEditorScreenViewModel", "CueEditorScreenView"),
    ("MixEditorScreenViewModel", "MixEditorScreenView"),
    ("VoiceTrackScreenViewModel", "VoiceTrackScreenView"),
    ("ProgrammingScreenViewModel", "ProgrammingScreenView"),
    ("AircheckScreenViewModel", "AircheckScreenView"),
    ("PosteSettingsScreenViewModel", "SettingsScreenView"),
    ("HelpScreenViewModel", "HelpScreenView"),
];

/// Tons et textes : la valeur lue, puis ce qu'elle devient ; le dernier vaut pour toutes les autres.
type Table = &'static [(&'static str, &'static str)];

const TEXTS: &[(&str, Table, &str)] = &[
    ("DesignConverters.ModeTone", &[("Assist", "assist"), ("Live", "live")], "auto"),
    (
        "DesignConverters.DeckTone",
        &[("OnAir", "onair"), ("Ready", "ready"), ("Paused", "warning"), ("Error", "error")],
        "neutral",
    ),
    (
        "DesignConverters.ImportTone",
        &[
            ("Uploading", "cue"),
            ("Analyzing", "info"),
            ("Added", "ready"),
            ("Duplicate", "warning"),
            ("Error", "error"),
        ],
        "neutral",
    ),
    (
        "DesignConverters.KindName",
        &[
            ("Music", "Musique"),
            ("Jingle", "Jingle"),
            ("Id", "Identifiant"),
            ("Sweeper", "Virgule sonore"),
            ("Ad", "Pub"),
            ("News", "Info"),
            ("Voicetrack", "Voice track"),
            ("Bed", "Tapis"),
            ("Hook", "Extraits à venir"),
            ("Stream", "Flux"),
            ("Command", "Commande"),
        ],
        "Autre",
    ),
    (
        "ProgrammingConverters.HourStateTone",
        &[("0", "cue"), ("1", "ready"), ("2", "info")],
        "neutral",
    ),
    (
        "ProgrammingConverters.SeverityTone",
        &[("Error", "error"), ("Warning", "warning")],
        "info",
    ),
    (
        "ProgrammingConverters.BalanceTone",
        &[("DÉBORDE", "error"), ("MANQUE", "warning"), ("À L'HEURE", "ready")],
        "neutral",
    ),
    ("ProgrammingConverters.GapTone", &[("True", "error")], "warning"),
    (
        "VoiceConverters.StateTone",
        &[
            ("Previewing", "cue"),
            ("Recording", "onair"),
            ("RecordingWithNext", "onair"),
            ("Done", "ready"),
            ("Cancelled", "neutral"),
        ],
        "info",
    ),
    (
        "VoiceConverters.CounterTone",
        &[("Warning", "Warning"), ("Critical", "Critical")],
        "Normal",
    ),
    (
        "VoiceConverters.ZoneTone",
        &[("bon", "ready"), ("trop fort", "error"), ("trop bas", "warning")],
        "neutral",
    ),
    ("VoiceConverters.GateTone", &[("True", "ready")], "neutral"),
    (
        "GenerateDialog.ActionTone",
        &[("Generate", "ready"), ("Overwrite", "warning"), ("Keep", "neutral")],
        "info",
    ),
    ("LibraryConverters.EmptyIcon", &[("True", "Icon.archive")], "Icon.search"),
];

/// Jetons de couleur du systeme de design.
const BRUSHES: &[(&str, Table, &str)] = &[
    (
        "DesignConverters.DeckAccent",
        &[
            ("OnAir", "Brush.OnAir"),
            ("Ready", "Brush.Ready"),
            ("Paused", "Brush.Warning"),
            ("Error", "Brush.Error"),
        ],
        "Brush.Hairline.Strong",
    ),
    (
        "DesignConverters.SeverityBrush",
        &[("Error", "Brush.Error"), ("Warning", "Brush.Warning"), ("Info", "Brush.Info")],
        "Brush.Ready",
    ),
    (
        "DesignConverters.SeveritySoft",
        &[
            ("Error", "Brush.Error.Soft"),
            ("Warning", "Brush.Warning.Soft"),
            ("Info", "Brush.Info.Soft"),
        ],
        "Brush.Ready.Soft",
    ),
    (
        "DesignConverters.TypeBrush",
        &[
            ("Music", "Brush.Type.Music"),
            ("Jingle", "Brush.Type.Jingle"),
            ("Ad", "Brush.Type.Ad"),
            ("News", "Brush.Type.News"),
            ("Voicetrack", "Brush.Type.Voicetrack"),
            ("Bed", "Brush.Type.Bed"),
            ("Hook", "Brush.Type.Hook"),
            ("Stream", "Brush.Type.Stream"),
        ],
        "Brush.Type.Command",
    ),
    (
        "DesignConverters.RemainingBrush",
        &[("Critical", "Brush.OnAir"), ("Warning", "Brush.Warning")],
        "Brush.Text.Primary",
    ),
    (
        "ProgrammingConverters.SeverityBrush",
        &[("Error", "Brush.Error"), ("Warning", "Brush.Warning")],
        "Brush.Info",
    ),
];

/// Etats d'hebergement d'une station (`StationHostingStates`), ton, mot et icone de leur puce.
const HOSTING: &[(&str, &str, &str, &str)] = &[
    ("onAir", "onair", "À L'ANTENNE", "Icon.radio-tower"),
    ("starting", "info", "DÉMARRAGE", "Icon.loader-circle"),
    ("stopping", "info", "ARRÊT EN COURS", "Icon.loader-circle"),
    ("stopped", "warning", "ARRÊTÉE", "Icon.circle-stop"),
    ("pending", "warning", "EN ATTENTE", "Icon.hourglass"),
    ("error", "error", "EN ERREUR", "Icon.circle-alert"),
];

pub(crate) fn register(ui: &Ui) {
    for (view_model, view) in VIEWS {
        ui.set_view_of(view_model, view);
    }
    for (name, table, other) in TEXTS {
        let converter = ValueConverter::new(move |_, value, _| Some(Value::text(look_up(table, other, value))));
        ui.set_converter(name, converter);
    }
    for (name, table, other) in BRUSHES {
        let converter = ValueConverter::new(move |ui, value, _| token(ui, look_up(table, other, value)));
        ui.set_converter(name, converter);
    }
    for (name, kept) in [
        ("AircheckConverters.IsError", "Error"),
        ("VoiceConverters.IsRecordTone", "Record"),
        ("VoiceConverters.IsStopTone", "Stop"),
        ("ShellConverters.IsOnAirTone", "onair"),
    ] {
        let converter = ValueConverter::new(move |_, value, _| Some(Value::Bool(value.as_text() == Some(kept))));
        ui.set_converter(name, converter);
    }
    let set = |name: &str, convert: fn(&Ui, &Value, &Value) -> Option<Value>| ui.set_converter(name, ValueConverter::new(convert));
    set("DesignConverters.HexBrush", |ui, hex, _| hex_brush(ui, hex, "Brush.Type.Bed"));
    set("ProgrammingConverters.ClockFill", |ui, hex, _| hex_brush(ui, hex, "Brush.Layer2"));
    set("ProgrammingConverters.CellText", |ui, light, _| match light.as_bool()? {
        true => Some(Value::Brush(Brush::new(Color::from_argb(0xffff_ffff)))),
        false => token(ui, "Brush.Text.Inverse"),
    });
    set("DesignConverters.IndentMargin", |_, indent, _| {
        Some(Value::Thickness(Thickness::new(indent.as_double()?.max(0.0), 0.0, 0.0, 0.0)))
    });
    set("DesignConverters.MarkerBrush", |ui, key, _| {
        token(
            ui,
            match key.as_text().unwrap_or_default() {
                "Brush.Alert" => "Brush.Warning",
                "Brush.Type.Voicetrack" => "Brush.Mode.Assist",
                "" => "Brush.Text.Secondary",
                key => key,
            },
        )
    });
    set("DesignConverters.Percent", |_, part, _| {
        Some(Value::Double(part.as_double()?.clamp(0.0, 1.0) * 100.0))
    });
    set("DesignConverters.PlayedOpacity", |_, played, _| {
        Some(Value::Double(if played.as_bool() == Some(true) { 0.45 } else { 1.0 }))
    });
    set("CampaignsPage.EndedOpacity", |_, status, _| {
        Some(Value::Double(if status.as_text() == Some("Ended") { 0.6 } else { 1.0 }))
    });
    set("AirConverters.LockOr", |_, locked, icon| {
        Some(if locked.as_bool()? {
            Value::text("Icon.lock")
        } else {
            icon.clone()
        })
    });
    set("DesignConverters.HostingTone", |_, state, _| {
        Some(hosting(state, |found| found.1, "neutral", |_| "warning".to_owned()))
    });
    set("DesignConverters.HostingPill", |_, state, _| {
        Some(hosting(state, |found| found.2, "", str::to_uppercase))
    });
    set("DesignConverters.HostingIcon", |_, state, _| {
        Some(hosting(
            state,
            |found| found.3,
            "Icon.circle-stop",
            |_| "Icon.circle-stop".to_owned(),
        ))
    });
    set("ProgrammingConverters.IsHorizon", |_, days, wanted| {
        let wanted = wanted.as_text().and_then(|text| text.parse::<i64>().ok());
        Some(Value::Bool(wanted.is_some() && wanted == days.as_int()))
    });
    let integer = ValueConverter::new(|_, value, _| match value {
        Value::Int(number) => Some(Value::Double(*number as f64)),
        _ => Some(Value::Null),
    })
    .with_back(|_, value, _| Some(Value::Int(value.as_double()?.round_ties_even() as i64)));
    ui.set_converter("ProgrammingConverters.Integer", integer.clone());
    ui.set_converter("SettingsConverters.Integer", integer);
    let double = ValueConverter::new(|_, value, _| Some(value.as_double().filter(|v| !v.is_nan()).map_or(Value::Null, Value::Double)))
        .with_back(|_, value, _| value.as_double().map(Value::Double));
    ui.set_converter("SettingsConverters.Double", double);
    // Une date est un texte ISO des deux cotes ; `null` d'un champ vide n'ecrit rien.
    let date = ValueConverter::new(|_, value, _| Some(value.clone())).with_back(|_, value, _| (!value.is_null()).then(|| value.clone()));
    ui.set_converter("ProgrammingConverters.Date", date);
    let width = ValueConverter::many(|_, values| {
        let number = |index: usize| match values.get(index) {
            Some(Value::Double(number)) => *number,
            _ => 0.0,
        };
        Some(Value::Double((number(0).clamp(0.0, 1.0) * (number(1) - 12.0).max(0.0)).max(0.0)))
    });
    ui.set_converter("ShellConverters.ProgressWidth", width);
}

fn look_up(table: Table, other: &'static str, value: &Value) -> &'static str {
    let name = value.display();
    table.iter().find(|(from, _)| *from == name).map_or(other, |(_, to)| to)
}

fn hosting(
    state: &Value,
    pick: fn(&(&str, &'static str, &'static str, &'static str)) -> &'static str,
    none: &str,
    other: fn(&str) -> String,
) -> Value {
    match state.as_text().unwrap_or_default() {
        "" => Value::text(none),
        state => match HOSTING.iter().find(|(name, ..)| *name == state) {
            Some(found) => Value::text(pick(found)),
            None => Value::text(&other(state)),
        },
    }
}

/// Jeton de couleur, gris s'il manque.
fn token(ui: &Ui, key: &str) -> Option<Value> {
    let found = ui.find_resource(key).and_then(|value| value.as_brush());
    Some(Value::Brush(found.unwrap_or_else(|| Brush::new(Color::from_argb(0xff80_8080)))))
}

fn hex_brush(ui: &Ui, hex: &Value, other: &str) -> Option<Value> {
    match hex.as_text().and_then(|hex| Color::parse(hex).ok()) {
        Some(color) => Some(Value::Brush(Brush::new(color))),
        None => token(ui, other),
    }
}
