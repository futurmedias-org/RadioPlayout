using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Input;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using PKeyModifiers = Radio.Client.Presentation.Shortcuts.KeyModifiers;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Clavier global de la coquille, dans cet ordre :
/// <list type="number">
/// <item>dialogue ouvert : Échap = le choix sur ; rien d'autre ne part (une touche d'antenne ne passe jamais sous un dialogue) ;</item>
/// <item>volet de reconnexion ouvert : Échap le ferme ; il ne bloque rien d'autre, l'antenne reste au clavier ;</item>
/// <item>palette ouverte : Échap ferme, ↑ ↓ choisissent, Entrée lance ; le reste va au champ de recherche ;</item>
/// <item>Ctrl+K : palette de commandes ; Ctrl+F1 : l'Aide, ouverte sur les touches de l'ecran courant (lot 4) ;</item>
/// <item>dans un champ de saisie, ou le focus dans le volet de reconnexion, une touche sans Ctrl ni Alt (Espace, Suppr, lettres) reste au champ ou au bouton ; les touches de fonction passent ;</item>
/// <item>raccourcis de l'antenne (<see cref="ShellViewModel.Shortcuts"/>, catalogue commun avec l'ancien client Windows) : Espace = PLAY NEXT, F10 FADE,
/// F12 STOP, carts F1–F9 / F11 / Maj+F1–F12… En AUTO, les touches de transport ne lancent rien et le bandeau ecrit la phrase du verrou.</item>
/// </list>
/// </summary>
public static class KeyRouter
{
    /// <summary>Touche Avalonia → geste du catalogue (nom canonique et modificateurs).</summary>
    public static KeyChord ToChord(Key key, Avalonia.Input.KeyModifiers modifiers)
    {
        var mods = PKeyModifiers.None;
        if (modifiers.HasFlag(Avalonia.Input.KeyModifiers.Control)) mods |= PKeyModifiers.Control;
        if (modifiers.HasFlag(Avalonia.Input.KeyModifiers.Shift)) mods |= PKeyModifiers.Shift;
        if (modifiers.HasFlag(Avalonia.Input.KeyModifiers.Alt)) mods |= PKeyModifiers.Alt;
        // macOS : ⌘ est le modificateur de commande (Ctrl du catalogue) ; ailleurs, la touche Windows reste a part.
        if (modifiers.HasFlag(Avalonia.Input.KeyModifiers.Meta)) mods |= Platform.PlatformChrome.IsMacOS ? PKeyModifiers.Control : PKeyModifiers.Windows;
        return new KeyChord(ShortcutMap.Normalize(key.ToString()), mods);
    }

    /// <summary>Traite une touche ; vrai (et e.Handled) quand la coquille l'a prise.</summary>
    public static bool Handle(ShellViewModel shell, KeyEventArgs e, IInputElement? focused, ScreenViewModel? screen = null)
    {
        // Le controle focalise garde ce qui lui revient : Entrée clique le bouton choisi, les fleches reglent le curseur (sliders de son),
        // la liste deroulante ouverte garde ses fleches et Échap.
        if (focused is Button or ToggleButton && e.Key == Key.Enter && !shell.Palette.IsOpen) return false;
        // Une liste de choix de classe keepsenter (resultats de la recherche d'element des horloges) : Entrée prend la ligne active,
        // l'ecran ne la detourne pas (Entrée sur la liste des creneaux donne le focus au volet).
        if (e.Key == Key.Enter && !shell.Palette.IsOpen && focused is Control inList && inList.FindAncestorOfType<ListBox>(includeSelf: true) is { } list && list.Classes.Contains("keepsenter")) return false;
        // Un selecteur de classe keepskeys (arbre des categories) garde ses touches de navigation sans modificateur : Entrée prend,
        // Suppr ou Inser ne visent pas la liste de l'ecran derriere, Échap ferme le selecteur. Les touches de fonction (FADE, STOP…) passent toujours.
        if (!shell.Palette.IsOpen && shell.Dialogs.Current is null && e.KeyModifiers == Avalonia.Input.KeyModifiers.None && IsNavigationKey(e.Key)
            && focused is Avalonia.Visual kept && kept.GetSelfAndVisualAncestors().OfType<Avalonia.StyledElement>().Any(v => v.Classes.Contains("keepskeys"))) return false;
        if (focused is Slider && e.Key is Key.Left or Key.Right or Key.Up or Key.Down && e.KeyModifiers == Avalonia.Input.KeyModifiers.None) return false;
        if (focused is ComboBox { IsDropDownOpen: true } || (focused is Control c && c.FindAncestorOfType<ComboBox>() is { IsDropDownOpen: true })) return false;
        // Le focus dans le volet de reconnexion (un bouton apres un clic) compte comme un champ : Espace ne lance pas l'antenne depuis un formulaire de connexion.
        bool inForm = focused is TextBox || (shell.IsReconnecting && focused is Control inside && inside.FindAncestorOfType<Connect.ConnectView>(includeSelf: true) is not null);
        bool handled = Route(shell, e.Key, e.KeyModifiers, inForm, screen);
        if (handled) e.Handled = true;
        return handled;
    }

    /// <summary>Touches de navigation et d'edition qu'un selecteur keepskeys garde (jamais les touches de fonction).</summary>
    private static bool IsNavigationKey(Key key) => key is Key.Enter or Key.Escape or Key.Delete or Key.Back or Key.Insert or Key.Space
        or Key.Up or Key.Down or Key.Left or Key.Right or Key.Home or Key.End or Key.PageUp or Key.PageDown;

    /// <summary>
    /// Routage pur (testable sans evenement) : <paramref name="inTextInput"/> = le focus est dans un champ de saisie ; <paramref name="screen"/> = l'ecran de la
    /// fenetre qui a recu la touche (fenetre detachee), l'ecran courant sinon : Espace ne joue que si la fenetre au clavier montre l'Antenne.
    /// </summary>
    public static bool Route(ShellViewModel shell, Key key, Avalonia.Input.KeyModifiers modifiers, bool inTextInput, ScreenViewModel? screen = null)
    {
        var target = screen ?? shell.CurrentScreen;
        if (shell.Dialogs.Current is { } dialog)
        {
            if (key == Key.Escape) { dialog.CancelCommand.Execute(null); return true; }
            return key is not (Key.Enter or Key.Tab or Key.Left or Key.Right or Key.Space);
        }
        if (shell.Reconnection is { } reconnection && key == Key.Escape && !shell.Palette.IsOpen)
        {
            if (reconnection.CancelReconnectCommand.CanExecute(null)) reconnection.CancelReconnectCommand.Execute(null);
            return true;
        }
        if (shell.Palette.IsOpen)
        {
            switch (key)
            {
                case Key.Escape: shell.Palette.Close(); return true;
                case Key.Down: shell.Palette.Move(+1); return true;
                case Key.Up: shell.Palette.Move(-1); return true;
                case Key.Enter: shell.Palette.ExecuteSelected(); return true;
                case Key.K when ToChord(key, modifiers).Modifiers == PKeyModifiers.Control: shell.Palette.Close(); return true;
                default: return false;
            }
        }
        var chord = ToChord(key, modifiers);
        if (chord.Modifiers == PKeyModifiers.Control && key == Key.K) { shell.Palette.Open(); return true; }
        if (chord.Modifiers == PKeyModifiers.Control && key == Key.F1) { shell.OpenHelpFor(target); return true; }

        // L'ecran courant d'abord (mediatheque, editeurs) : ses touches suivent le sens unique du catalogue (regle T6).
        if (target is IScreenKeyHandler handler && handler.HandleKey(chord, inTextInput)) return true;

        bool function = key is >= Key.F1 and <= Key.F24;
        // Modificateurs du geste (ToChord) : ⌘ compte comme Ctrl sous macOS, y compris dans un champ de saisie.
        bool withCommandModifier = (chord.Modifiers & (PKeyModifiers.Control | PKeyModifiers.Alt)) != 0;
        if (inTextInput && !function && !withCommandModifier) return false;

        if (ShortcutMap.Find(shell.Shortcuts, chord) is not { } binding) return false;
        // Hors de l'antenne, seules les touches communes (FADE, STOP, modes, navigation) ; Espace reste a l'ecran Antenne, les carts a l'Antenne et au Cartoucheur, meme detache.
        if (target is { AntennaKeysActive: false } && !binding.IsGlobal && !(target.CartKeysActive && binding.Section == ShortcutMap.SectionCarts)) return false;
        // Geste grise par une garde de la playlist (ligne qui part, heure fixe) : la raison s'ecrit dans le bandeau.
        if (!binding.Command.CanExecute(binding.Parameter)) return shell.Main.ExplainRefused(binding.Command);
        binding.Command.Execute(binding.Parameter);
        return true;
    }
}
