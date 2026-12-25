//! Gestes ecrits selon le systeme : conventions d'Apple sous macOS (« ⇧⌘G »), rien ne change sous Windows. Garde statique : plus aucun geste ecrit en dur dans
//! les vues et les chaines affichees.

use radio_client_presentation::shortcuts::{
    ShortcutPlatform,
    shortcut_catalog::{ALL, canonical, command_key_name, display, display_text, set_platform},
};

use radio_client_presentation::view_models::transport_lock;

use crate::{
    harness::DemoPost,
    sources::{self, Literal, written_gestures},
};

/// Conventions de macOS le temps d'un test (reglage propre au fil).
struct Mac;

impl Mac {
    fn new() -> Self {
        set_platform(ShortcutPlatform::MacOS);
        Self
    }
}

impl Drop for Mac {
    fn drop(&mut self) {
        set_platform(ShortcutPlatform::Windows);
    }
}

// ---- rendu des gestes

#[test]
fn gestures_follow_the_platform_conventions() {
    for (gesture, mac, windows) in [
        ("Ctrl+S", "⌘S", "Ctrl+S"),
        ("Alt+D1", "⌥1", "Alt+1"),
        ("Ctrl+Shift+G", "⇧⌘G", "Ctrl+Maj+G"),
        ("Ctrl+Maj+G", "⇧⌘G", "Ctrl+Maj+G"),
        ("Ctrl+Up", "⌘↑", "Ctrl+↑"),
        ("Ctrl+Return", "⌘↩", "Ctrl+Entrée"),
        ("Shift+Return", "⇧↩", "Maj+Entrée"),
        ("Back", "⌫", "Retour arrière"),
        ("Delete", "⌦", "Suppr"),
        ("Escape", "⎋", "Échap"),
        ("Space", "Espace", "Espace"),
        ("F1", "F1", "F1"),
        ("Shift+F1", "⇧F1", "Maj+F1"),
        ("Ctrl+F1", "⌘F1", "Ctrl+F1"),
        ("Ctrl+OemComma", "⌘,", "Ctrl+,"),
        ("Ctrl+Shift+M", "⇧⌘M", "Ctrl+Maj+M"),
        ("Ctrl+PageDown", "⌘⇟", "Ctrl+Page suiv."),
        ("Alt+Home", "⌥↖", "Alt+Origine"),
        ("Win+X", "⌃X", "Windows+X"),
        ("Ctrl+Shift+Alt+Win+K", "⌃⌥⇧⌘K", "Ctrl+Maj+Alt+Windows+K"),
        ("F1 à F9", "F1 à F9", "F1 à F9"),
    ] {
        let shown = {
            let _mac = Mac::new();
            display(gesture)
        };
        assert_eq!(shown, mac, "symboles d'Apple sans « + », dans l'ordre ⌃ ⌥ ⇧ ⌘");
        assert_eq!(display(gesture), windows, "sous Windows, rien ne change");
    }
}

#[test]
fn gestures_quoted_in_a_sentence_follow_the_platform() {
    for (text, mac) in [
        ("Jour précédent (Alt+←)", "Jour précédent (⌥←)"),
        ("Aller à l'heure en cours (Ctrl+Maj+N)", "Aller à l'heure en cours (⇧⌘N)"),
        (
            "les carts gardent F1 à F9, F11 et Maj+F1 à Maj+F12.",
            "les carts gardent F1 à F9, F11 et ⇧F1 à ⇧F12.",
        ),
        ("carts F1–F9 / F11 / Maj+F1–F12", "carts F1–F9 / F11 / ⇧F1–F12"),
        ("glisser ⋮⋮ ou Ctrl+↑ / ↓ pour réordonner", "glisser ⋮⋮ ou ⌘↑ / ↓ pour réordonner"),
        ("Curseur −10 ms (Ctrl+→ : +10 ms)", "Curseur −10 ms (⌘→ : +10 ms)"),
        (
            "Clic : une case · Ctrl+clic : en ajouter · Maj+clic ou glisser",
            "Clic : une case · ⌘-clic : en ajouter · ⇧-clic ou glisser",
        ),
        ("molette = zoom · Maj+molette = défiler", "molette = zoom · ⇧-molette = défiler"),
        ("← (Maj ×10, Ctrl ÷10)", "← (⇧ ×10, ⌘ ÷10)"),
        (
            "Mode d'antenne (Ctrl+1 AUTO, Ctrl+2 ASSIST, Ctrl+3 LIVE)",
            "Mode d'antenne (⌘1 AUTO, ⌘2 ASSIST, ⌘3 LIVE)",
        ),
        (
            "Fermer (Échap) · Entrée : en suivant · Retour arrière : nouvelle prise · Suppr",
            "Fermer (⎋) · ↩ : en suivant · ⌫ : nouvelle prise · ⌦",
        ),
        (
            "Supprimer l'entrée ; Entrées et Échappement",
            "Supprimer l'entrée ; Entrées et Échappement",
        ),
        ("Aide, Ctrl+F1).", "Aide, ⌘F1)."),
    ] {
        {
            let _mac = Mac::new();
            assert_eq!(display_text(text), mac);
            assert_eq!(display_text(mac), mac, "un texte deja ecrit pour macOS ne change plus");
        }
        assert_eq!(display_text(text), text, "sous Windows, la phrase reste telle quelle");
    }
}

#[test]
fn markup_extensions_render_a_gesture_a_key_or_a_sentence() {
    {
        let _mac = Mac::new();
        assert_eq!(display("Échap"), "⎋", "une touche dessinee seule suit aussi les conventions");
        assert_eq!(display_text("Insérer en fin d'heure (Maj+Entrée)"), "Insérer en fin d'heure (⇧↩)");
        assert_eq!(command_key_name(), "⌘");
    }
    assert_eq!(display("Ctrl+Maj+G"), "Ctrl+Maj+G");
    assert_eq!(command_key_name(), "Ctrl");
}

#[test]
fn the_settings_file_format_does_not_change_under_macos() {
    let _mac = Mac::new();
    assert_eq!(canonical("⇧⌘G"), None, "un geste ecrit a l'ecran n'est jamais relu comme reglage");
    assert_eq!(canonical("Ctrl+Maj+G").as_deref(), Some("Ctrl+Shift+G"));
    assert_eq!(
        ALL.iter().find(|d| d.key == "PlaySelectedNow").unwrap().default_gesture,
        "Ctrl+Return"
    );
}

// ---- garde statique

#[test]
fn no_gesture_is_written_by_hand_in_the_views() {
    let (mut offenders, mut rendered) = (Vec::new(), 0);
    for (file, source) in sources::files(&sources::desktop(), "axaml") {
        let mut masked = mask(&source, "<!--", "-->", |_| true).0;
        for extension in ["{c:Key", "{c:Gesture"] {
            let (text, count) = mask(&masked, extension, "}", |inside| inside.starts_with(char::is_whitespace));
            masked = text;
            rendered += count;
        }
        offenders.extend(written_gestures(&masked).into_iter().map(|at| sources::place(&file, &masked, at)));
    }
    assert!(
        rendered > 150,
        "les libelles des vues passent par {{c:Key …}} et {{c:Gesture …}} : {rendered}"
    );
    assert!(
        offenders.is_empty(),
        "un geste se lit sous Windows comme sous macOS : {offenders:#?}"
    );
}

/// Efface ce qui est entre deux bornes, en gardant longueurs et sauts de ligne.
fn mask(text: &str, open: &str, close: &str, concerned: impl Fn(&str) -> bool) -> (String, usize) {
    let (mut masked, mut count, mut from) = (String::with_capacity(text.len()), 0, 0);
    while let Some(start) = text[from..].find(open).map(|at| from + at) {
        let inside = start + open.len();
        let end = text[inside..].find(close).map_or(text.len(), |at| inside + at + close.len());
        masked.push_str(&text[from..start]);
        if concerned(&text[inside..end]) {
            masked.extend(text[start..end].bytes().map(|b| if b == b'\n' { '\n' } else { ' ' }));
            count += 1;
        } else {
            masked.push_str(&text[start..end]);
        }
        from = end;
    }
    masked.push_str(&text[from..]);
    (masked, count)
}

/// Un geste ecrit y est legitime : le catalogue, et l'analyseur des gestes des editeurs.
const GESTURE_SOURCES: [&str; 5] = [
    "Shortcuts/ShortcutCatalog.cs",
    "Shell/ScreenKeys.cs",
    "shortcuts/shortcut_catalog.rs",
    "shortcuts/tables.rs",
    "shell/screen_keys.rs",
];

#[test]
fn no_gesture_is_written_by_hand_in_displayed_strings() {
    type Read = fn(&str) -> Vec<Literal>;
    let sides: [(&str, Vec<_>, Read, usize); 2] = [
        (
            "cs",
            vec![sources::presentation(), sources::desktop()],
            sources::csharp_literals,
            30,
        ),
        ("rs", vec![sources::rust_sources()], sources::rust_literals, 10),
    ];
    for (extension, folders, read, least) in sides {
        let (mut offenders, mut checked) = (Vec::new(), 0);
        for (file, source) in folders.iter().flat_map(|folder| sources::files(folder, extension)) {
            if GESTURE_SOURCES.iter().any(|name| file.ends_with(name)) {
                continue;
            }
            for literal in read(&source).iter().filter(|literal| !written_gestures(&literal.text).is_empty()) {
                checked += 1;
                if !allowed(&source, literal) {
                    offenders.push(format!("{} « {} »", sources::place(&file, &source, literal.start), literal.text));
                }
            }
        }
        assert!(checked > least, "{checked} textes lus seulement ({extension})");
        assert!(
            offenders.is_empty(),
            "une chaine affichee ecrit ses gestes par le catalogue : {offenders:#?}"
        );
    }
}

/// Permis : un argument de l'affichage du catalogue ; ou un geste au format des reglages qui n'est pas lui-meme la valeur affichee.
fn allowed(source: &str, literal: &Literal) -> bool {
    let before = source[..literal.start].trim_end();
    // `display(&format!(` est le `Display($"…")` du C#.
    let displayed = ["Display(", "DisplayText(", "display(", "display_text(", "display(&format!("];
    if displayed.iter().any(|call| before.ends_with(call)) {
        return true;
    }
    canonical(&literal.text).as_ref() == Some(&literal.text)
        && !["=", "=>", "return", "?", ":", "+"].iter().any(|end| before.ends_with(end))
}

// ---- le poste sous macOS

/// Part des ViewModels : ce que l'Antenne, le Cartoucheur, le rail et la palette ecrivent.
#[test]
fn antenna_settings_help_and_palette_write_macos_gestures() {
    let _mac = Mac::new();
    let post = DemoPost::new();
    let main = post.main();
    let is_windows = |text: &str| text.contains("Ctrl") || !written_gestures(text).is_empty();
    let key = |index: usize| {
        main.cartwall
            .right
            .selected_page()
            .unwrap()
            .cells
            .get(index)
            .unwrap()
            .key_label
            .get()
    };
    assert_eq!((key(0), key(4), key(11)), ("⇧F1".to_owned(), "⇧F5".to_owned(), "⇧F12".to_owned()));

    for item in post.shell.items() {
        for text in [item.gesture.get(), item.tool_tip.get()] {
            assert!(!is_windows(&text), "{} : {text}", item.key);
        }
    }
    assert!(!is_windows(&transport_lock::hint()));

    let palette = &post.shell.palette;
    palette.open();
    let all = palette.all();
    for command in &all {
        assert!(
            !is_windows(&command.gesture) && !is_windows(&command.title),
            "{} {}",
            command.title,
            command.gesture
        );
    }
    for gesture in ["⇧⌘M", "⌘F1"] {
        assert!(all.iter().any(|c| c.gesture == gesture), "{gesture}");
    }
    palette.query.set("cmd");
    assert!(!palette.results.is_empty(), "« cmd » trouve les actions ecrites « ⌘… »");
}
