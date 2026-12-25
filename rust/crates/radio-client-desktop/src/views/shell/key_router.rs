//! Clavier global de la coquille, dans cet ordre :
//!
//! 1. dialogue ouvert : Échap = le choix sur ; rien d'autre ne part (une touche d'antenne ne passe jamais sous un dialogue) ;
//! 2. volet de reconnexion ouvert : Échap le ferme ; il ne bloque rien d'autre, l'antenne reste au clavier ;
//! 3. palette ouverte : Échap ferme, ↑ ↓ choisissent, Entrée lance ; le reste va au champ de recherche ;
//! 4. Ctrl+K : palette de commandes ; Ctrl+F1 : l'Aide, ouverte sur les touches de l'ecran courant ;
//! 5. dans un champ de saisie, ou dans le volet de reconnexion, une touche sans Ctrl ni Alt reste au champ ou au bouton ; les touches de fonction passent ;
//! 6. raccourcis de l'antenne. En AUTO, les touches de transport ne lancent rien et le bandeau ecrit la phrase du verrou.

use radio_client_presentation::{
    shell::{ScreenRef, ShellViewModel, shortcut_map},
    shortcuts::{KeyChord, KeyModifiers},
};
use radio_ui::{
    input::{Event, Key, Modifiers},
    registry::{properties as p, types as t},
    tree::{ElementId, Tree},
    value::Value,
};

/// Touche de la fenetre → geste du catalogue.
pub fn to_chord(key: Key, modifiers: Modifiers) -> KeyChord {
    let mut held = KeyModifiers::NONE;
    for (modifier, name) in [
        (Modifiers::CONTROL, KeyModifiers::CONTROL),
        (Modifiers::SHIFT, KeyModifiers::SHIFT),
        (Modifiers::ALT, KeyModifiers::ALT),
        // macOS : ⌘ est le modificateur de commande ; ailleurs, la touche Windows reste a part.
        (
            Modifiers::META,
            if cfg!(target_os = "macos") {
                KeyModifiers::CONTROL
            } else {
                KeyModifiers::WINDOWS
            },
        ),
    ] {
        if modifiers.contains(modifier) {
            held |= name;
        }
    }
    KeyChord::new(shortcut_map::normalize(key.name()), held)
}

/// Traite une touche avant l'element qui a le clavier. `screen` : l'ecran d'une fenetre detachee.
pub fn handle(tree: &Tree, shell: &ShellViewModel, event: &mut Event, screen: Option<&ScreenRef>) {
    if stays_with_control(tree, shell, event.key, event.modifiers) {
        return;
    }
    // Le focus dans le volet de reconnexion compte comme un champ : Espace ne lance pas l'antenne depuis un formulaire de connexion.
    let in_form = tree.focused().is_some_and(|focused| {
        tree.is_a(focused, t::TEXT_BOX) || (shell.is_reconnecting() && is_inside_view(tree, focused, "ConnectView"))
    });
    event.handled |= route(shell, event.key, event.modifiers, in_form, screen);
}

/// Le controle qui a le clavier garde ce qui lui revient.
fn stays_with_control(tree: &Tree, shell: &ShellViewModel, key: Key, modifiers: Modifiers) -> bool {
    let Some(focused) = tree.focused() else { return false };
    let is_palette_open = shell.palette.is_open.get();
    // Entrée clique le bouton choisi, ou prend la ligne active d'une liste de classe keepsenter.
    if key == Key::Enter && !is_palette_open {
        let list = tree.closest(focused, t::LIST_BOX);
        if tree.is_a(focused, t::BUTTON) || list.is_some_and(|list| tree.has_class(list, "keepsenter")) {
            return true;
        }
    }
    // Un selecteur de classe keepskeys (arbre des categories) garde ses touches de navigation ; les touches de fonction passent toujours.
    if !is_palette_open && shell.dialogs.current.get().is_none() && modifiers.is_empty() && is_navigation_key(key) {
        let mut line = std::iter::once(focused).chain(tree.visual_ancestors(focused));
        if line.any(|id| tree.has_class(id, "keepskeys")) {
            return true;
        }
    }
    // Les fleches reglent le curseur (niveaux) ; une liste deroulante ouverte garde ses fleches et Échap.
    let is_arrow = matches!(key, Key::Left | Key::Right | Key::Up | Key::Down);
    (tree.is_a(focused, t::SLIDER) && is_arrow && modifiers.is_empty())
        || tree
            .closest(focused, t::COMBO_BOX)
            .is_some_and(|combo| tree.bool(combo, p::IS_DROP_DOWN_OPEN))
}

/// L'element est dans une vue de cette classe.
fn is_inside_view(tree: &Tree, id: ElementId, view: &str) -> bool {
    let mut line = std::iter::once(id).chain(tree.visual_ancestors(id));
    line.any(|id| &*tree.registry().type_info(tree.element(id).type_id).name == view)
}

/// Touches de navigation et d'edition qu'un selecteur keepskeys garde.
fn is_navigation_key(key: Key) -> bool {
    matches!(
        key,
        Key::Enter
            | Key::Escape
            | Key::Delete
            | Key::Back
            | Key::Insert
            | Key::Space
            | Key::Up
            | Key::Down
            | Key::Left
            | Key::Right
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    )
}

/// Donne une touche a la coquille ; vrai si elle est prise. `in_text_input` : le focus est dans un champ de saisie. `screen` : l'ecran de la fenetre detachee
/// qui a recu la touche ; Espace ne joue que si la fenetre au clavier montre l'Antenne.
pub fn route(shell: &ShellViewModel, key: Key, modifiers: Modifiers, in_text_input: bool, screen: Option<&ScreenRef>) -> bool {
    let target = screen.cloned().or_else(|| shell.current_screen());
    if let Some(dialog) = shell.dialogs.current.get() {
        if key == Key::Escape {
            dialog.cancel_command.execute(&Value::Null);
            return true;
        }
        return !matches!(key, Key::Enter | Key::Tab | Key::Left | Key::Right | Key::Space);
    }
    let palette = &shell.palette;
    if let Some(reconnection) = shell.reconnection.get()
        && key == Key::Escape
        && !palette.is_open.get()
    {
        // Une commande grisee ne fait rien.
        reconnection.cancel_reconnect_command.execute(&Value::Null);
        return true;
    }
    let chord = to_chord(key, modifiers);
    let is_control = chord.modifiers == KeyModifiers::CONTROL;
    if palette.is_open.get() {
        match key {
            Key::Escape => palette.close(),
            Key::Down => palette.move_selection(1),
            Key::Up => palette.move_selection(-1),
            Key::Enter => palette.execute_selected(),
            Key::K if is_control => palette.close(),
            _ => return false,
        }
        return true;
    }
    if is_control && key == Key::K {
        palette.open();
        return true;
    }
    if is_control && key == Key::F1 {
        shell.open_help_for(target.as_ref());
        return true;
    }

    // L'ecran d'abord : ses touches suivent le sens unique du catalogue.
    if target.as_ref().is_some_and(|screen| screen.handle_key(&chord, in_text_input)) {
        return true;
    }

    let is_function = (Key::F1..=Key::F24).contains(&key);
    // ⌘ compte comme Ctrl sous macOS, y compris dans un champ de saisie.
    let has_command_modifier = chord.has(KeyModifiers::CONTROL) || chord.has(KeyModifiers::ALT);
    if in_text_input && !is_function && !has_command_modifier {
        return false;
    }

    let shortcuts = shell.shortcuts();
    let Some(binding) = shortcut_map::find(&shortcuts, &chord) else {
        return false;
    };
    // Hors de l'antenne, seules les touches communes ; Espace reste a l'ecran Antenne, les carts a l'Antenne et au Cartoucheur, meme detache.
    if let Some(screen) = &target
        && !screen.antenna_keys_active()
        && !binding.is_global
        && !(screen.cart_keys_active() && binding.section == shortcut_map::SECTION_CARTS)
    {
        return false;
    }
    // Geste grise par une garde de la playlist (ligne qui part, heure fixe) : la raison s'ecrit dans le bandeau.
    if !binding.command.can_execute(&binding.parameter) {
        return shell.main().explain_refused(&binding.command);
    }
    binding.command.execute(&binding.parameter);
    true
}
