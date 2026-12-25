//! Les textes de l'aide : ce que fait chaque ecran, puis ses touches, tirees du catalogue unique.

use std::rc::Rc;

use super::{HelpKeyRow, HelpSection};
use crate::shortcuts::{
    KeyMeaning, KeyModifiers, ShortcutScope,
    shortcut_catalog::{self as catalog, Gestures, display, same_gesture},
};

type Rows = Vec<Rc<HelpKeyRow>>;

fn uses(scope: ShortcutScope) -> impl Iterator<Item = Rc<HelpKeyRow>> {
    catalog::uses_in(scope)
        .into_iter()
        .map(|key| HelpKeyRow::key(key.display(), key.action_text()))
}

/// Les touches de plusieurs fenetres, chacune sous son intertitre ; vide : sans intertitre.
fn grouped<const N: usize>(groups: [(ShortcutScope, &str); N]) -> Rows {
    let rows = groups.into_iter().flat_map(|(scope, header)| {
        let header = (!header.is_empty()).then(|| HelpKeyRow::header(header));
        header.into_iter().chain(uses(scope))
    });
    rows.collect()
}

/// `gestures` : les gestes de l'antenne tels que ce poste les a regles.
pub(super) fn build(gestures: &Gestures) -> Vec<Rc<HelpSection>> {
    use ShortcutScope as Scope;

    let (first, last) = (display("Shift+F1"), display("Shift+F12"));
    let editors_subtitle = format!(
        "Écrans d'écoute : Espace écoute, les flèches calent ({} ×10, {} ÷10).",
        catalog::modifier_name(KeyModifiers::SHIFT),
        catalog::command_key_name()
    );
    let meanings = catalog::MEANINGS
        .iter()
        .map(|key| HelpKeyRow::key(key.display(), poste_meaning(key)));
    vec![
        HelpSection::new(
            "antenne",
            "Antenne",
            format!(
                "Touches modifiables dans Paramètres › Raccourcis ; les carts gardent F1 à F9, F11 (volet de gauche) et {first} à {last} (volet de droite)."
            ),
            "Icon.radio-tower",
            antenna_rows(gestures),
        )
        .described(antenne_description()),
        HelpSection::new(
            "cartoucheur",
            "Cartoucheur",
            "Les carts en grand, détachables vers le second écran ; leurs touches valent ici et sur l'Antenne.",
            "Icon.layout-grid",
            cartwall_rows(),
        )
        .described(cartwall_description()),
        HelpSection::new(
            "programmation",
            "Programmation",
            "Touches communes aux sept onglets, puis celles de chaque onglet et du dialogue Générer.",
            "Icon.calendar-clock",
            grouped([
                (Scope::Programming, "Tous les onglets"),
                (Scope::Log, "LOG"),
                (Scope::Grid, "GRILLE"),
                (Scope::Clocks, "HORLOGES"),
                (Scope::Sequences, "SÉQUENCES"),
                (Scope::Rules, "RÈGLES"),
                (Scope::Campaigns, "CAMPAGNES"),
                (Scope::VoiceTracks, "VOICE TRACK"),
                (Scope::Generate, "Générer / Régénérer"),
            ]),
        )
        .described(programming_description()),
        HelpSection::new(
            "mediatheque",
            "Médiathèque",
            "La liste, la recherche, les ajouts et la fiche d'un élément.",
            "Icon.library-big",
            grouped([(Scope::MediaLibrary, ""), (Scope::MediaDetail, "Fiche d'un élément")]),
        ),
        HelpSection::new(
            "editeurs",
            "Cue · Mix · Voice track",
            editors_subtitle,
            "Icon.audio-waveform",
            grouped([
                (Scope::CueEditor, "Éditeur de cue"),
                (Scope::MixEditor, "Éditeur de mix"),
                (Scope::VoiceTrack, "Voice track entre deux éléments"),
                (Scope::VoiceOver, "Voice track pendant un élément"),
            ]),
        ),
        HelpSection::new(
            "piges",
            "Piges",
            "Écoute au casque (jamais à l'antenne), extrait, téléchargements.",
            "Icon.archive",
            uses(Scope::AircheckScreen).collect(),
        ),
        HelpSection::new(
            "parametres",
            "Paramètres",
            "Réglages de ce poste ; ceux de la station sont dans l'administration du serveur.",
            "Icon.settings",
            uses(Scope::PosteSettings).collect(),
        ),
        HelpSection::new(
            "partout",
            "Partout et dialogues",
            "Ce qui vaut sur tous les écrans, dans les dialogues et dans cette aide.",
            "Icon.command",
            everywhere_rows(),
        ),
        HelpSection::new(
            "sens",
            "Sens des touches",
            "Une touche garde ce sens dans tous les écrans ; un écran peut ne pas s'en servir, jamais lui en donner un autre.",
            "Icon.keyboard",
            meanings.collect(),
        ),
        HelpSection::new(
            "apropos",
            "À propos",
            "Version du poste, contrat avec le serveur, licences tierces.",
            "Icon.info",
            Vec::new(),
        ),
    ]
    .into_iter()
    .map(Rc::new)
    .collect()
}

/// Le Cartoucheur en quelques phrases.
pub fn cartwall_description() -> Vec<String> {
    vec![
        "Deux volets côte à côte : la page 1 à gauche, la page 2 à droite. Chacun a ses onglets de pages ; choisir dans l'un la page de l'autre échange les deux. Une station d'une seule page la montre sur toute la largeur.".to_owned(),
        "Remplir une case : cliquez une case vide et cherchez un élément, ou glissez une ligne de la Médiathèque jusqu'à Cartoucheur sur le rail, puis sur la case. Plusieurs lignes remplissent les cases vides qui suivent.".to_owned(),
        "Remplacer ou retirer : clic droit sur la case. Un cart qui joue se change une fois arrêté. Tout s'enregistre tout de suite, pour tous les postes de la station ; il faut le droit « Modifier le cartwall », le mode AUTO n'y change rien.".to_owned(),
        "Jouer : un clic, ou sa touche, écrite sur la case ; un second appui l'arrête en fondu. SOLO : un cart coupe le précédent. MIX : ils se superposent. Le choix s'enregistre aussi.".to_owned(),
    ]
}

/// L'ecran Antenne en quelques phrases ; les gestes suivent le systeme.
pub fn antenne_description() -> Vec<String> {
    let [ctrl_u, shift_f1, shift_f12, ctrl_shift_m] = ["Ctrl+U", "Shift+F1", "Shift+F12", "Ctrl+Shift+M"].map(display);
    vec![
        "À droite, en haut : les alertes écrites, quand il y en a, puis la prochaine heure fixe (le temps qui reste avant elle, son heure, l'écart projeté : coupure ou trou). Dessous, les actions de la playlist en toutes lettres : Heure suivante, Heures… (vider, charger une heure), Recycler (une ligne jouée), Retirer joués.".to_owned(),
        format!("Le cartoucheur est un écran à part (rail, {ctrl_u}), détachable vers le second écran. Ses touches restent actives ici : F1 à F9 et F11 jouent le volet de gauche, {shift_f1} à {shift_f12} celui de droite. Un cart qui joue s'écrit dans la bande d'état, sur tous les écrans."),
        "Les decks : en haut, celui qui est à l'antenne, le repère principal — le grand reste (ambre sous 10 s, rouge sous 3 s), le titre, l'heure de fin et la progression ; « RIEN À L'ANTENNE » quand rien ne joue. Dessous, l'autre deck : le suivant prêt, avec sa durée, son départ prévu et son intro. Les places suivent les rôles, pas les lettres : quand A et B alternent, le grand compteur reste en haut.".to_owned(),
        "À gauche, sur toute la hauteur, la playlist de l'heure : heure, nature, titre et artiste, intro, durée, fin (repliée sur les écrans étroits, la ligne suivante en donne l'heure) et état. Sa barre garde ce qui vaut pour la ligne choisie : PFL, jouer ensuite, ON, monter, descendre, retirer ; le clic droit a tout le reste.".to_owned(),
        "Volume d'écoute : le curseur à côté du bouton PFL règle ce qu'on entend au casque, tout de suite et sans couper l'écoute. Il ne touche ni l'antenne ni le gain des éléments. La pré-écoute a son réglage, l'éditeur de cue et l'éditeur de mix ont le leur ; ce poste les garde d'une session à l'autre. Une seule écoute à la fois au casque : en lancer une arrête la précédente. Le voice track et le bip de test s'entendent à 100 %.".to_owned(),
        format!("Micro à l'antenne (studio local) : le bouton MICRO, à côté des modes, ouvre ou ferme le micro ({ctrl_shift_m}) ; ouvert, il devient le voyant rouge « MICRO OUVERT » avec son vumètre. Le micro part sur la sortie du player A, jamais sur le casque (PFL). En LIVE, PAUSE fige la musique et ouvre le micro : on n'entend plus que lui ; REPRENDRE relance la musique et ne referme le micro que si c'est la pause qui l'avait ouvert. Refusé en AUTO, comme le transport (passer en AUTO referme le micro). Relié à un serveur qui joue l'antenne, le bouton est grisé : le micro passe par la console. En démonstration, le micro est simulé. Micro, canal, traitement et niveau : Paramètres › Micro et voice tracking."),
    ]
}

/// La Programmation en quelques phrases : les voix preparees a l'avance ne se devinent pas.
pub fn programming_description() -> Vec<String> {
    let [ctrl_return, ctrl_p] = ["Ctrl+Return", "Ctrl+P"].map(display);
    vec![
        "Sept onglets dans l'ordre du métier : LOG (la journée heure par heure), GRILLE, HORLOGES, SÉQUENCES, RÈGLES, CAMPAGNES, puis VOICE TRACK. Un compte qui ne peut rien modifier ici n'a que VOICE TRACK ; un onglet qu'il peut lire sans le modifier le dit dans un bandeau.".to_owned(),
        "Voix préparées à l'avance : la programmation place des créneaux « Voice track » dans les horloges (libellé, durée prévue, liste principale seulement). Chaque heure générée porte alors un emplacement « VOICE TRACK À ENREGISTRER », à remplir à l'avance depuis l'onglet VOICE TRACK, ou depuis le LOG (« Enregistrer la voix »).".to_owned(),
        format!("VOICE TRACK liste les voix de la période (1 à 7 jours), groupées par heure : heure prévue, libellé, état, qui et quand, durée, et « fin de A → début de B ». Entrée ouvre l'écran Voice track entre A et B ; sur une voix déjà enregistrée, c'est la réenregistrer (elle se cale sur la fin de A d'avant la prise). {ctrl_return} enregistre la suite : après chaque validation, la voix suivante s'ouvre, avec « 3 / 12 », Passer et Arrêter la suite. Suppr vide une voix, {ctrl_p} l'écoute au casque."),
        "Une heure chargée dans la playlist d'antenne, commencée ou passée est en lecture seule : sa voix se pose dans la playlist. Un emplacement encore vide quand l'heure est chargée est retiré : rien ne passe à sa place, et un incident le signale.".to_owned(),
    ]
}

/// Touches de l'antenne avec les gestes de ce poste (« par défaut : … » quand ils different), carts resumes.
fn antenna_rows(gestures: &Gestures) -> Rows {
    let mut rows = Vec::new();
    for key in catalog::uses_in(ShortcutScope::Antenna) {
        let is = |gesture: &str| same_gesture(key.gesture, gesture);
        rows.push(if is("F1") {
            HelpKeyRow::noted(
                "F1 à F9, F11",
                "Cartoucheur, volet de gauche : cases 1 à 9 et 11",
                "F10 et F12 restent FADE et STOP",
            )
        } else if is("Shift+F1") {
            HelpKeyRow::noted(
                right_carts(),
                "Cartoucheur, volet de droite : cases 1 à 12",
                "une station d'une seule page : ses cases 13 à 24",
            )
        } else if ["F2", "F5", "Escape"].into_iter().any(is) {
            // Les autres carts sont deja dits, et le poste n'a pas le tiroir du cartwall de l'ancien client Windows.
            continue;
        } else if is("Ctrl+K") {
            HelpKeyRow::key(key.display(), "Palette de commandes : toutes les actions et leurs raccourcis")
        } else if is("Ctrl+F1") {
            HelpKeyRow::key(key.display(), "Aide : cet écran, ouvert sur les touches de l'écran courant")
        } else if let Some(definition) = catalog::ALL.iter().find(|d| same_gesture(d.default_gesture, key.gesture)) {
            let effective = gestures
                .get(definition.key)
                .map(String::as_str)
                .filter(|gesture| !gesture.trim().is_empty());
            match effective.filter(|gesture| !same_gesture(gesture, definition.default_gesture)) {
                Some(gesture) => {
                    let default = format!("par défaut : {}", display(definition.default_gesture));
                    HelpKeyRow::noted(display(gesture), key.action_text(), default)
                }
                None => HelpKeyRow::key(display(effective.unwrap_or(definition.default_gesture)), key.action_text()),
            }
        } else {
            HelpKeyRow::key(key.display(), key.action_text())
        });
    }
    rows
}

fn right_carts() -> String {
    format!("{} à {}", display("Shift+F1"), display("Shift+F12"))
}

fn cartwall_rows() -> Rows {
    let choose = format!("{} {}, {}", display("Up"), display("Down"), display("Return"));
    vec![
        HelpKeyRow::noted(
            "F1 à F9, F11",
            "Volet de gauche : cases 1 à 9 et 11",
            "F10 et F12 restent FADE et STOP",
        ),
        HelpKeyRow::noted(
            right_carts(),
            "Volet de droite : cases 1 à 12",
            "une station d'une seule page : ses cases 13 à 24",
        ),
        HelpKeyRow::key(choose, "Choisir un son : la ligne, puis la placer sur la case"),
        HelpKeyRow::key(display("Escape"), "Fermer le choix d'un son"),
    ]
}

fn everywhere_rows() -> Rows {
    let modes = ["Ctrl+D1", "Ctrl+D2", "Ctrl+D3"].map(display).join(" ");
    let mut rows = vec![
        HelpKeyRow::header("Sur tous les écrans"),
        HelpKeyRow::key(display("Ctrl+K"), "Palette de commandes : toutes les actions et leurs raccourcis"),
        HelpKeyRow::key(display("Ctrl+F1"), "Aide : cet écran, sur les touches de l'écran courant"),
        HelpKeyRow::key(display("Ctrl+OemComma"), "Paramètres du poste"),
        HelpKeyRow::key("F10", "FADE : fondu de l'élément à l'antenne (sans effet en AUTO)"),
        HelpKeyRow::key(
            "F12",
            "STOP : arrêt de l'antenne (sans effet en AUTO ; fin de la prise dans le voice track)",
        ),
        HelpKeyRow::key(modes, "Modes AUTO, ASSIST, LIVE"),
    ];
    rows.extend(grouped([(ShortcutScope::Dialog, "Dialogues"), (ShortcutScope::Help, "Cette aide")]));
    rows
}

/// Sens d'une touche dans ce poste : Ctrl+K y ouvre la palette (un seul theme).
pub fn poste_meaning(key: &KeyMeaning) -> String {
    if same_gesture(key.gesture, "Ctrl+K") {
        "Palette de commandes (le poste actuel y change de thème ; ce poste n'en a qu'un).".to_owned()
    } else {
        key.meaning_text()
    }
}
