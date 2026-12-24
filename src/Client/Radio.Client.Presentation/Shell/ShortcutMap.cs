using System.Windows.Input;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Shell;

/// <summary>
/// Un raccourci clavier branche : geste lu (<see cref="KeyChord"/>, converti par le client vers sa touche), libelle, commande et parametre.
/// <see cref="Section"/> range l'action dans la palette ; <see cref="IsTransport"/> marque PLAY NEXT, FADE, STOP et ON (verrou AUTO).
/// <see cref="IsGlobal"/> : touche valable sur tous les ecrans (FADE, STOP, modes, navigation) ; les autres (Espace = PLAY NEXT, carts, ON,
/// actions sur la ligne de playlist) n'agissent que sur l'ecran Antenne et les ecrans sans touches propres (<see cref="ScreenViewModel.AntennaKeysActive"/>).
/// </summary>
public sealed record ShortcutBinding(KeyChord Chord, string Gesture, string Label, ICommand Command, object? Parameter, string Section, bool IsTransport = false, bool IsGlobal = false)
{
    /// <summary>Geste ecrit en francais (« Ctrl+Entrée »).</summary>
    public string Display => ShortcutCatalog.Display(Gesture);
}

/// <summary>
/// Clavier global de l'antenne, construit depuis le catalogue :
/// <list type="bullet">
/// <item>raccourcis remappables (<see cref="ShortcutCatalog.All"/>, gestes du poste) liés par <see cref="ShortcutCatalog.Bind"/> : Espace,
/// F10, F12 et Ctrl+Entrée passent par les commandes de touche du ViewModel (en AUTO, rien ne part et la phrase du verrou s'ecrit) ;</item>
/// <item>carts fixes : F1–F9 et F11, Maj+F1–F12 (memes gestes que les KeyBinding de l'ancien client Windows) ; avec deux volets de cartwall a l'ecran
/// (ecran Antenne du poste), la rangee F joue le volet de gauche et Maj+F le volet de droite, sinon les cases 1–9, 11 et 13–24 ;</item>
/// <item>« Thème suivant » (Ctrl+K de l'ancien client Windows) n'existe pas dans le nouveau poste (un seul theme) : Ctrl+K y ouvre la palette de
/// commandes, branchee par la coquille.</item>
/// </list>
/// </summary>
public static class ShortcutMap
{
    public const string SectionTransport = "Antenne";
    public const string SectionPlaylist = "Playlist";
    public const string SectionModes = "Modes";
    public const string SectionWindows = "Écrans et outils";
    public const string SectionCarts = "Cartoucheur";

    private static readonly HashSet<string> TransportKeys = new() { "PlayNext", "Fade", "Stop", "PlaySelectedNow" };

    /// <summary>Touches valables sur tous les ecrans : les touches de securite (FADE, STOP, MICRO), les modes et la navigation.</summary>
    private static readonly HashSet<string> GlobalKeys = new() { "Fade", "Stop", "ModeAuto", "ModeAssist", "ModeLive", "Microphone", "LogEditor", "MediaBrowser", "Airchecks", "Settings", "Cartwall" };

    private static string SectionOf(string key) => key switch
    {
        "PlayNext" or "Fade" or "Stop" or "PlaySelectedNow" or "Pfl" or "Microphone" => SectionTransport,
        "ModeAuto" or "ModeAssist" or "ModeLive" => SectionModes,
        "PlaySelectedNext" or "Recycle" or "Remove" or "AddItem" or "MoveUp" or "MoveDown" => SectionPlaylist,
        _ => SectionWindows,
    };

    /// <summary>
    /// Raccourcis de l'antenne pour ce poste : <paramref name="gestures"/> = gestes resolus (<see cref="ShortcutCatalog.Resolve"/>) ;
    /// <paramref name="withThemeCycle"/> faux quand le client n'a qu'un theme (l'action « Thème suivant » disparait, son geste est libre).
    /// Un geste illisible retombe sur le geste par defaut ; un geste deja pris par une action precedente est ignore (la premiere l'emporte).
    /// </summary>
    public static IReadOnlyList<ShortcutBinding> ForAntenna(MainViewModel main, IReadOnlyDictionary<string, string>? gestures = null, bool withThemeCycle = false)
    {
        var resolved = gestures ?? ShortcutCatalog.Resolve(null);
        var list = new List<ShortcutBinding>();
        var taken = new HashSet<string>(StringComparer.Ordinal);
        foreach (var def in ShortcutCatalog.All)
        {
            if (def.Key == "CycleSkin" && !withThemeCycle) continue;
            if (ShortcutCatalog.Bind(main, def.Key) is not { } bound) continue;
            string gesture = resolved.TryGetValue(def.Key, out var g) && ShortcutCatalog.TryParseApplicable(g) is not null ? g : def.DefaultGesture;
            if (ShortcutCatalog.TryParseApplicable(gesture) is not { } chord) continue;
            if (!taken.Add(ShortcutCatalog.Canonical(gesture)!)) continue;
            list.Add(new ShortcutBinding(chord, gesture, def.Label, bound.Command, bound.Parameter, SectionOf(def.Key), TransportKeys.Contains(def.Key), GlobalKeys.Contains(def.Key)));
        }
        foreach (var (gesture, index) in CartGestures())
        {
            if (!taken.Add(ShortcutCatalog.Canonical(gesture)!)) continue;
            list.Add(new ShortcutBinding(ShortcutCatalog.ParseKeys(gesture)!.Value, gesture, CartLabel(index, main.Cartwall.HasTwoPanes), main.TriggerCartKeyCommand,
                index.ToString(System.Globalization.CultureInfo.InvariantCulture), SectionCarts));
        }
        return list;
    }

    /// <summary>
    /// Touches fixes du cartwall (numero de touche 1–24, F1–F12 puis Maj+F1–F12) : F1–F9 et F11, puis Maj+F1–F12 ; F10 et F12 restent FADE et
    /// STOP. Deux volets a l'ecran : la rangee F joue le cartwall de gauche, Maj+F celui de droite ; un seul : Maj+F joue ses cases 13 a 24.
    /// </summary>
    public static IEnumerable<(string Gesture, int Index)> CartGestures()
    {
        for (int i = 1; i <= 9; i++) yield return ($"F{i}", i);
        yield return ("F11", 11);
        for (int i = 1; i <= 12; i++) yield return ($"Shift+F{i}", 12 + i);
    }

    /// <summary>Nom de l'action d'une touche de cart : « Cart 3 à gauche », « Cart 3 à droite » (deux volets), « Cart 15 » (un seul).</summary>
    public static string CartLabel(int key, bool twoPanes) => !twoPanes ? $"Cart {key}" : key <= 12 ? $"Cart {key} à gauche" : $"Cart {key - 12} à droite";

    /// <summary>Raccourci correspondant a une touche pressee (nom canonique et modificateurs), ou null.</summary>
    public static ShortcutBinding? Find(IReadOnlyList<ShortcutBinding> bindings, KeyChord pressed)
        => bindings.FirstOrDefault(b => b.Chord.Modifiers == pressed.Modifiers && string.Equals(Normalize(b.Chord.Key), Normalize(pressed.Key), StringComparison.OrdinalIgnoreCase));

    /// <summary>Alias d'une meme touche (Enter et Return, Prior et PageUp…) ramenes a un seul nom.</summary>
    public static string Normalize(string key) => key switch
    {
        "Enter" => "Return",
        "Prior" => "PageUp",
        "Next" => "PageDown",
        "Capital" => "CapsLock",
        "PrintScreen" => "Snapshot",
        _ => key,
    };
}
