using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Shortcuts;

/// <summary>Un raccourci remappable : cle stable (fichier de configuration), libelle, geste par defaut.</summary>
public sealed record ShortcutDefinition(string Key, string Label, string DefaultGesture);

/// <summary>Fenetre (ou partie de fenetre) ou une touche agit : sert a l'aide par fenetre et au releve des contradictions.</summary>
public enum ShortcutScope
{
    /// <summary>Toutes les fenetres (regle commune).</summary>
    Everywhere,
    Antenna,
    Log,
    Grid,
    Clocks,
    Generate,
    MediaLibrary,
    MediaDetail,
    CueEditor,
    MixEditor,
    VoiceTrack,
    /// <summary>Voice track pendant un élément (complément ADR-0014 du 2026-10-01).</summary>
    VoiceOver,
    Airchecks,
    Settings,
    Dialog,
    /// <summary>Programmation · SÉQUENCES (lot B).</summary>
    Sequences,
    /// <summary>Programmation · RÈGLES (lot B).</summary>
    Rules,
    /// <summary>Programmation · CAMPAGNES (lot B).</summary>
    Campaigns,
    /// <summary>Programmation : touches communes aux six onglets (poste Avalonia, lot 3 : onglets, aide).</summary>
    Programming,
    /// <summary>Écran Piges du poste Avalonia (lot 4) : liste, écoute (position, avance, recul), extrait, téléchargements.</summary>
    AircheckScreen,
    /// <summary>Écran Paramètres du poste Avalonia (lot 4) : réglages de ce poste seulement (sections, capture d'une touche, console).</summary>
    PosteSettings,
    /// <summary>Écran Aide du poste Avalonia (lot 4) : touches par écran, recherche, à propos.</summary>
    Help,
    /// <summary>Programmation · VOICE TRACK (contrat 1.13) : les voix à préparer à l'avance (enregistrer, enchaîner, écouter, vider).</summary>
    VoiceTracks,
}

/// <summary>
/// Ce que fait aujourd'hui une touche dans une fenetre (inventaire). <paramref name="Deviation"/> non nul : la touche contredit son
/// sens unique (<see cref="KeyMeaning"/>, regle T6) ; le texte dit pourquoi et ce que le lot proprietaire de la fenetre doit faire.
/// </summary>
public sealed record KeyUse(string Gesture, ShortcutScope Scope, string Action, string? Deviation = null)
{
    /// <summary>Geste affiche en francais (« Ctrl+Entrée », « ⌘↩ » sous macOS).</summary>
    public string Display => ShortcutCatalog.Display(Gesture);
    /// <summary>Action ecrite pour l'ecran : les gestes cites dans la phrase suivent la plateforme (<see cref="ShortcutCatalog.DisplayText"/>).</summary>
    public string ActionText => ShortcutCatalog.DisplayText(Action);
    public bool IsContradiction => Deviation is not null;
}

/// <summary>Sens unique d'une touche dans tout le poste (regle T6) : ce qu'un operateur doit pouvoir attendre d'elle, quelle que soit la fenetre.</summary>
public sealed record KeyMeaning(string Gesture, string Meaning)
{
    public string Display => ShortcutCatalog.Display(Gesture);
    /// <summary>Sens ecrit pour l'ecran : les gestes cites dans la phrase suivent la plateforme (<see cref="ShortcutCatalog.DisplayText"/>).</summary>
    public string MeaningText => ShortcutCatalog.DisplayText(Meaning);
}

/// <summary>
/// Conventions d'ecriture des gestes a l'ecran : <see cref="Windows"/> (« Ctrl+Maj+G », defaut) ou <see cref="MacOS"/> (conventions d'Apple :
/// « ⇧⌘G », la touche Commande tenant le role de Ctrl). Le format du fichier de reglages (« Ctrl+Shift+G ») ne change pas.
/// </summary>
public enum ShortcutPlatform
{
    Windows,
    MacOS,
}

/// <summary>Modificateurs d'un geste, sans dependance a un framework d'interface (memes valeurs logiques que WPF et Avalonia).</summary>
[Flags]
public enum KeyModifiers
{
    None = 0,
    Control = 1,
    Shift = 2,
    Alt = 4,
    Windows = 8,
}

/// <summary>
/// Un geste lu : <see cref="Key"/> est le nom canonique de la touche, celui des enumerations Key de WPF et d'Avalonia (« Space »,
/// « Return », « D1 », « F10 », « OemComma », « Up »…) : chaque client le convertit par Enum.TryParse vers sa propre touche.
/// </summary>
public readonly record struct KeyChord(string Key, KeyModifiers Modifiers)
{
    public bool Has(KeyModifiers m) => (Modifiers & m) == m;
}

/// <summary>
/// Catalogue des raccourcis du poste, sans framework d'interface (portage du catalogue WPF : meme contenu, memes regles ; l'ancien client Windows
/// lit ses tables ici). Il sert au client Avalonia : clavier global de la coquille, palette de commandes, aide et Parametres › Raccourcis.
/// <list type="bullet">
/// <item><see cref="All"/> : raccourcis remappables de la fenetre d'antenne ; <see cref="Resolve"/>, <see cref="Conflicts"/> et
/// <see cref="Bind"/> les appliquent. Les touches de cartwall (F1–F9, F11, Maj+F1–F12) restent fixes (<see cref="FixedAntennaGestures"/>).</item>
/// <item><see cref="Display(string)"/> : un geste ecrit en francais (« Ctrl+1 », « Espace », « Entrée », « Suppr », « Ctrl+↑ ») ou, sous
/// macOS (<see cref="Platform"/>), selon les conventions d'Apple (« ⌘1 », « Espace », « ↩ », « ⌦ », « ⌘↑ ») ; <see cref="DisplayText"/> recrit
/// les gestes d'une phrase.</item>
/// <item><see cref="Meanings"/> : la table « sens d'une touche », unique (T6) ; <see cref="Uses"/> : l'inventaire par fenetre.</item>
/// </list>
/// </summary>
public static class ShortcutCatalog
{
    public static readonly IReadOnlyList<ShortcutDefinition> All = new[]
    {
        new ShortcutDefinition("PlayNext", "PLAY NEXT", "Space"),
        new ShortcutDefinition("Fade", "FADE", "F10"),
        new ShortcutDefinition("Stop", "STOP", "F12"),
        new ShortcutDefinition("ModeAuto", "Mode AUTO", "Ctrl+D1"),
        new ShortcutDefinition("ModeAssist", "Mode ASSIST", "Ctrl+D2"),
        new ShortcutDefinition("ModeLive", "Mode LIVE", "Ctrl+D3"),
        new ShortcutDefinition("Microphone", "MICRO (ouvrir ou fermer)", "Ctrl+Shift+M"),
        new ShortcutDefinition("PlaySelectedNext", "Jouer ensuite", "Ctrl+N"),
        new ShortcutDefinition("PlaySelectedNow", "ON (jouer maintenant)", "Ctrl+Return"),
        new ShortcutDefinition("Pfl", "PFL (pré-écoute)", "Ctrl+P"),
        new ShortcutDefinition("Recycle", "Recycler", "Ctrl+R"),
        new ShortcutDefinition("Remove", "Retirer", "Delete"),
        new ShortcutDefinition("AddItem", "Ajouter un élément…", "Insert"),
        new ShortcutDefinition("MoveUp", "Monter la ligne", "Ctrl+Up"),
        new ShortcutDefinition("MoveDown", "Descendre la ligne", "Ctrl+Down"),
        new ShortcutDefinition("CueEditor", "Éditeur de cue", "Ctrl+E"),
        new ShortcutDefinition("LogEditor", "Programmation", "Ctrl+L"),
        new ShortcutDefinition("VoiceTrack", "Voice track", "Ctrl+T"),
        new ShortcutDefinition("MixEditor", "Éditeur de mix", "Ctrl+Shift+X"),
        new ShortcutDefinition("MediaBrowser", "Médiathèque", "Ctrl+M"),
        new ShortcutDefinition("Airchecks", "Piges", "Ctrl+G"),
        new ShortcutDefinition("Settings", "Paramètres", "Ctrl+OemComma"),
        new ShortcutDefinition("Cartwall", "Cartoucheur", "Ctrl+U"),
        new ShortcutDefinition("CycleSkin", "Thème suivant", "Ctrl+K"),
    };

    /// <summary>Gestes fixes de la fenetre d'antenne (cartwall, aide) : un raccourci remappable ne peut pas les prendre.</summary>
    public static readonly IReadOnlyList<string> FixedAntennaGestures = new[]
    {
        "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F11",
        "Shift+F1", "Shift+F2", "Shift+F3", "Shift+F4", "Shift+F5", "Shift+F6", "Shift+F7", "Shift+F8", "Shift+F9", "Shift+F10", "Shift+F11", "Shift+F12",
        "Ctrl+F1",
    };

    /// <summary>Gestes effectifs : defaut, puis surcharges du fichier de configuration (cles inconnues ignorees).</summary>
    public static IReadOnlyDictionary<string, string> Resolve(IReadOnlyDictionary<string, string>? overrides)
    {
        var map = All.ToDictionary(d => d.Key, d => d.DefaultGesture, StringComparer.OrdinalIgnoreCase);
        if (overrides is not null)
            foreach (var kv in overrides)
                if (map.ContainsKey(kv.Key) && !string.IsNullOrWhiteSpace(kv.Value)) map[kv.Key] = kv.Value.Trim();
        return map;
    }

    /// <summary>
    /// Un geste est applicable : il se lit et porte une touche, avec les regles de WPF (une lettre ou un chiffre seul, ou avec Maj seule,
    /// n'est pas un raccourci : ce serait de la saisie de texte ; les touches de fonction et du pave numerique sont libres).
    /// </summary>
    public static bool IsValidGesture(string gesture) => TryParseApplicable(gesture) is not null;

    /// <summary>Geste applicable (voir <see cref="IsValidGesture"/>), null sinon.</summary>
    public static KeyChord? TryParseApplicable(string? gesture)
    {
        if (ParseKeys(gesture) is not { } chord) return null;
        if (IsModifierKey(chord.Key)) return null;
        bool functionOrPad = IsFunctionKey(chord.Key) || chord.Key.StartsWith("NumPad", StringComparison.Ordinal)
            || chord.Key is "Multiply" or "Add" or "Separator" or "Subtract" or "Decimal" or "Divide";
        if (functionOrPad) return chord;
        if ((chord.Modifiers & (KeyModifiers.Control | KeyModifiers.Alt | KeyModifiers.Windows)) != 0) return chord;
        return IsLetterOrDigit(chord.Key) ? null : chord;
    }

    /// <summary>Gestes en double (deux commandes sur la meme touche) : la premiere l'emporte, les autres sont listees.</summary>
    public static IReadOnlyList<string> Conflicts(IReadOnlyDictionary<string, string> gestures)
    {
        var seen = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var conflicts = new List<string>();
        foreach (var def in All)
        {
            if (!gestures.TryGetValue(def.Key, out var g)) continue;
            string norm = Canonical(g) ?? g.Trim().ToUpperInvariant();
            if (seen.TryGetValue(norm, out var other)) conflicts.Add($"{def.Label} et {other} partagent {Display(g)}");
            else seen[norm] = def.Label;
        }
        return conflicts;
    }

    /// <summary>
    /// Commande et parametre correspondant a une cle du catalogue. Les touches de transport (PLAY NEXT, FADE, STOP, ON) passent par les
    /// commandes de touche du ViewModel : en AUTO elles ne font rien et ecrivent la phrase du verrou (complement ADR-0008 du 2026-10).
    /// </summary>
    public static (System.Windows.Input.ICommand Command, object? Parameter)? Bind(MainViewModel vm, string key) => key switch
    {
        "PlayNext" => (vm.PlayNextKeyCommand, null),
        "Fade" => (vm.FadeKeyCommand, null),
        "Stop" => (vm.StopKeyCommand, null),
        "ModeAuto" => (vm.SetModeCommand, PlayoutMode.Auto),
        "ModeAssist" => (vm.SetModeCommand, PlayoutMode.Assist),
        "ModeLive" => (vm.SetModeCommand, PlayoutMode.Live),
        "Microphone" => (vm.ToggleMicKeyCommand, null),
        "PlaySelectedNext" => (vm.PlaySelectedNextCommand, null),
        "PlaySelectedNow" => (vm.PlaySelectedNowKeyCommand, null),
        "Pfl" => (vm.PflSelectedCommand, null),
        "Recycle" => (vm.RecycleSelectedCommand, null),
        "Remove" => (vm.RemoveSelectedCommand, null),
        "AddItem" => (vm.OpenAddItemCommand, null),
        "MoveUp" => (vm.MoveSelectedUpCommand, null),
        "MoveDown" => (vm.MoveSelectedDownCommand, null),
        "CueEditor" => (vm.OpenCueEditorCommand, null),
        "LogEditor" => (vm.OpenLogEditorCommand, null),
        "VoiceTrack" => (vm.OpenVoiceTrackCommand, null),
        "MixEditor" => (vm.OpenMixEditorCommand, null),
        "MediaBrowser" => (vm.OpenMediaBrowserCommand, null),
        "Airchecks" => (vm.OpenAirchecksCommand, null),
        "Settings" => (vm.OpenSettingsCommand, null),
        "Cartwall" => (vm.OpenCartwallCommand, null),
        "CycleSkin" => (vm.CycleSkinCommand, null),
        _ => null,
    };

    // ------------------------------------------------------------------ affichage en francais

    /// <summary>
    /// Caractere d'une touche de ponctuation dans la disposition du clavier du poste (AZERTY : « $ », « ù »), fourni par le client
    /// (Windows : MapVirtualKey) ; sans lui, le nom de la touche sans « Oem ».
    /// </summary>
    public static Func<string, string?>? OemCharResolver { get; set; }

    /// <summary>
    /// Conventions d'ecriture des gestes, posees par le client au lancement (<see cref="ShortcutPlatform"/>) ; les tests la fixent. Windows par
    /// defaut : l'ancien client Windows et le format du fichier de reglages (« Ctrl+Return ») n'en dependent pas.
    /// </summary>
    public static ShortcutPlatform Platform { get; set; } = ShortcutPlatform.Windows;

    /// <summary>Les gestes s'ecrivent selon les conventions d'Apple (« ⇧⌘G »).</summary>
    public static bool IsMacOS => Platform == ShortcutPlatform.MacOS;

    /// <summary>
    /// Nom ecrit du modificateur de commande : « Ctrl » (Windows), « ⌘ » sur macOS (le client y fait de ⌘ le Ctrl du catalogue). Les touches
    /// d'antenne (Espace, F10, F12, carts) ne changent pas ; seuls les raccourcis d'application suivent la convention du systeme.
    /// </summary>
    public static string CommandKeyName => ModifierName(KeyModifiers.Control);

    /// <summary>
    /// Nom ecrit d'un modificateur seul (« Ctrl », « Maj », « Alt », « Windows » ; sous macOS « ⌘ », « ⇧ », « ⌥ », « ⌃ ») : pour les phrases
    /// comme « Maj ×10, Ctrl ÷10 ». Plusieurs drapeaux : ecrits comme un geste sans touche.
    /// </summary>
    public static string ModifierName(KeyModifiers modifier) => modifier switch
    {
        KeyModifiers.Control => IsMacOS ? "⌘" : "Ctrl",
        KeyModifiers.Shift => IsMacOS ? "⇧" : "Maj",
        KeyModifiers.Alt => IsMacOS ? "⌥" : "Alt",
        KeyModifiers.Windows => IsMacOS ? "⌃" : "Windows",
        _ => Display("None", modifier),
    };

    /// <summary>
    /// Geste ecrit pour l'ecran : sous Windows « Ctrl+Entrée », « Espace », « Suppr », « Ctrl+1 », « Ctrl+Maj+G », « Ctrl+↑ », « Maj+F1 » ;
    /// sous macOS « ⌘↩ », « Espace », « ⌦ », « ⌘1 », « ⇧⌘G », « ⌘↑ », « ⇧F1 ». Accepte le format du fichier de reglages (« Ctrl+Return »,
    /// « Ctrl+D1 »), les touches seules et les noms deja francais ; un texte illisible est rendu tel quel (« F1 à F9 » : voir
    /// <see cref="DisplayText"/> pour une phrase).
    /// </summary>
    public static string Display(string gesture)
    {
        if (ParseKeys(gesture) is not { } parsed) return gesture;
        return Display(parsed.Key, parsed.Modifiers);
    }

    /// <summary>
    /// Geste ecrit depuis une touche canonique et ses modificateurs. Windows : « Ctrl+Maj+Alt+Windows+touche », separes par « + ». macOS
    /// (conventions d'Apple) : symboles sans « + », dans l'ordre ⌃ ⌥ ⇧ ⌘ (⌃ = le modificateur secondaire, Windows du catalogue), puis la touche.
    /// Sans touche (<c>"None"</c> ou vide) : les modificateurs seuls (« Ctrl+Maj », « ⇧⌘ »).
    /// </summary>
    public static string Display(string key, KeyModifiers modifiers)
    {
        bool hasKey = !string.IsNullOrEmpty(key) && key != "None";
        if (IsMacOS)
        {
            var sb = new System.Text.StringBuilder(8);
            if (modifiers.HasFlag(KeyModifiers.Windows)) sb.Append('⌃');
            if (modifiers.HasFlag(KeyModifiers.Alt)) sb.Append('⌥');
            if (modifiers.HasFlag(KeyModifiers.Shift)) sb.Append('⇧');
            if (modifiers.HasFlag(KeyModifiers.Control)) sb.Append('⌘');
            if (hasKey) sb.Append(KeyName(key));
            return sb.ToString();
        }
        var parts = new List<string>(5);
        if (modifiers.HasFlag(KeyModifiers.Control)) parts.Add("Ctrl");
        if (modifiers.HasFlag(KeyModifiers.Shift)) parts.Add("Maj");
        if (modifiers.HasFlag(KeyModifiers.Alt)) parts.Add("Alt");
        if (modifiers.HasFlag(KeyModifiers.Windows)) parts.Add("Windows");
        if (hasKey) parts.Add(KeyName(key));
        return string.Join("+", parts);
    }

    /// <summary>
    /// Une phrase dont les gestes sont recrits pour l'ecran (<see cref="Display(string)"/>) : « Jour précédent (Alt+←) » devient « Jour
    /// précédent (⌥←) » sous macOS. Sont reconnus les gestes avec modificateurs ecrits en francais ou au format des reglages (« Ctrl+Maj+G »,
    /// « Maj+F1 à Maj+F12 », « Ctrl+↑ / ↓ » : seul le premier geste porte les modificateurs, comme a l'ecran), un modificateur devant un geste
    /// de souris (« Ctrl+clic », « Maj+molette » : « ⌘-clic », « ⇧-molette »), un modificateur de pas (« Maj ×10, Ctrl ÷10 » : « ⇧ ×10,
    /// ⌘ ÷10 ») et, sous macOS, les touches seules au nom sans ambiguite (Entrée, Échap, Suppr, Retour arrière). Sous Windows, la phrase est
    /// rendue telle quelle.
    /// </summary>
    public static string DisplayText(string text)
    {
        if (!IsMacOS || string.IsNullOrEmpty(text)) return text;
        return GestureInText.Replace(text, m =>
        {
            if (m.Groups["bare"].Success) return KeyName(KeyFromToken(m.Groups["bare"].Value) ?? m.Groups["bare"].Value);
            if (m.Groups["step"].Success) return ParseKeys(m.Groups["step"].Value + "+A") is { } step ? ModifierName(step.Modifiers) : m.Value;
            string mods = m.Groups["mods"].Value;
            string key = m.Groups["key"].Value;
            if (ParseKeys(mods + key) is { } chord) return Display(chord.Key, chord.Modifiers);
            // Modificateurs devant un mot qui n'est pas une touche (« clic », « molette », « flèches ») ou devant « … » (touche attendue).
            if (ParseKeys(mods + "A") is not { } modsOnly) return m.Value;
            string symbols = Display("None", modsOnly.Modifiers);
            return key.Length == 0 ? symbols : symbols + "-" + key;
        });
    }

    /// <summary>
    /// Gestes dans une phrase : modificateurs (« Ctrl+ », « Maj+ »…) puis une touche ou un mot (lettre, chiffre, F1–F24, flèche, nom francais),
    /// ou rien devant « … » ; un modificateur seul devant un pas (« Maj ×10 ») ; ou une touche seule au nom sans ambiguite. Pas au milieu
    /// d'un mot.
    /// </summary>
    private static readonly System.Text.RegularExpressions.Regex GestureInText = new(
        @"(?<![\p{L}\p{N}])(?:(?<mods>(?:(?:Ctrl|Control|Maj|Shift|Alt|Windows|Win)\+)+)(?<key>Retour arrière|Page préc\.|Page suiv\.|Pavé \d|[\p{L}\p{N}]+|[←→↑↓,.=+\-−]|(?=…))|(?<step>Ctrl|Maj|Alt)(?= [×÷])|(?<bare>Entrée|Échap|Suppr|Retour arrière)(?![\p{L}\p{N}]))",
        System.Text.RegularExpressions.RegexOptions.CultureInvariant);

    /// <summary>
    /// Nom d'une touche comme sur un clavier francais : « Entrée », « Espace », « Échap », « Suppr », « Inser », « Origine », « ↑ », « 1 ». Sous
    /// macOS, les symboles d'Apple pour les touches qui en ont un (↩ ⌫ ⌦ ⎋ ⇥ ↖ ↘ ⇞ ⇟ et les modificateurs) ; « Espace » et F1 ne changent pas.
    /// </summary>
    public static string KeyName(string key) => IsMacOS ? MacKeyName(key) ?? PcKeyName(key) : PcKeyName(key);

    private static string? MacKeyName(string key) => key switch
    {
        "Return" or "Enter" => "↩",
        "Back" => "⌫",
        "Delete" => "⌦",
        "Escape" => "⎋",
        "Tab" => "⇥",
        "Home" => "↖",
        "End" => "↘",
        "PageUp" or "Prior" => "⇞",
        "PageDown" or "Next" => "⇟",
        "CapsLock" or "Capital" => "⇪",
        "LeftCtrl" or "RightCtrl" => "⌃",
        "LeftShift" or "RightShift" => "⇧",
        "LeftAlt" or "RightAlt" => "⌥",
        "LWin" or "RWin" => "⌘",
        _ => null,
    };

    private static string PcKeyName(string key) => key switch
    {
        "Return" or "Enter" => "Entrée",
        "Space" => "Espace",
        "Escape" => "Échap",
        "Delete" => "Suppr",
        "Insert" => "Inser",
        "Back" => "Retour arrière",
        "Tab" => "Tab",
        "Home" => "Origine",
        "End" => "Fin",
        "PageUp" or "Prior" => "Page préc.",
        "PageDown" or "Next" => "Page suiv.",
        "Up" => "↑",
        "Down" => "↓",
        "Left" => "←",
        "Right" => "→",
        "Add" => "+",
        "Subtract" => "−",
        "Multiply" => "×",
        "Divide" => "÷",
        "Decimal" => "Pavé ,",
        "OemComma" => ",",
        "OemPeriod" => ".",
        "OemMinus" => "-",
        "OemPlus" => "=",
        "Pause" => "Pause",
        "Snapshot" or "PrintScreen" => "Impr. écran",
        "CapsLock" or "Capital" => "Verr. maj",
        "Apps" => "Menu",
        "LeftCtrl" or "RightCtrl" => "Ctrl",
        "LeftShift" or "RightShift" => "Maj",
        "LeftAlt" or "RightAlt" => "Alt",
        "LWin" or "RWin" => "Windows",
        _ when key.Length == 2 && key[0] == 'D' && char.IsDigit(key[1]) => key[1].ToString(),
        _ when key.StartsWith("NumPad", StringComparison.Ordinal) && key.Length == 7 && char.IsDigit(key[6]) => "Pavé " + key[6],
        _ when key.StartsWith("Oem", StringComparison.Ordinal) => OemCharResolver?.Invoke(key) ?? key[3..],
        _ => key,
    };

    /// <summary>
    /// Lit un geste ecrit (format du fichier de reglages, noms francais, touche seule). Accepte aussi les gestes qu'un raccourci refuse
    /// (« P », « 1 », « Shift+Left ») : sert a l'affichage et a l'inventaire ; <see cref="TryParseApplicable"/> filtre pour l'application.
    /// </summary>
    public static KeyChord? ParseKeys(string? gesture)
    {
        if (string.IsNullOrWhiteSpace(gesture)) return null;
        string g = gesture.Trim();
        string keyToken;
        string[] modTokens;
        if (g == "+") { keyToken = "+"; modTokens = Array.Empty<string>(); }
        else if (g.EndsWith("++", StringComparison.Ordinal)) { keyToken = "+"; modTokens = g[..^2].Split('+', StringSplitOptions.RemoveEmptyEntries); }
        else
        {
            var tokens = g.Split('+');
            if (tokens.Any(t => t.Trim().Length == 0)) return null;
            keyToken = tokens[^1].Trim();
            modTokens = tokens[..^1];
        }
        var mods = KeyModifiers.None;
        foreach (var raw in modTokens)
        {
            switch (raw.Trim().ToLowerInvariant())
            {
                case "ctrl": case "control": case "ctl": mods |= KeyModifiers.Control; break;
                case "shift": case "maj": mods |= KeyModifiers.Shift; break;
                case "alt": mods |= KeyModifiers.Alt; break;
                case "win": case "windows": case "meta": mods |= KeyModifiers.Windows; break;
                default: return null;
            }
        }
        return KeyFromToken(keyToken) is { } key ? new KeyChord(key, mods) : null;
    }

    /// <summary>Noms de touches reconnus (communs aux enumerations Key de WPF et d'Avalonia), en plus des lettres, chiffres, F1–F24 et pave.</summary>
    private static readonly string[] NamedKeys =
    {
        "Back", "Tab", "Clear", "Return", "Pause", "Capital", "CapsLock", "Escape", "Space", "Prior", "PageUp", "Next", "PageDown", "End", "Home",
        "Left", "Up", "Right", "Down", "Select", "Print", "Execute", "Snapshot", "PrintScreen", "Insert", "Delete", "Help", "LWin", "RWin", "Apps", "Sleep",
        "Multiply", "Add", "Separator", "Subtract", "Decimal", "Divide", "NumLock", "Scroll", "LeftShift", "RightShift", "LeftCtrl", "RightCtrl", "LeftAlt", "RightAlt",
        "OemSemicolon", "Oem1", "OemPlus", "OemComma", "OemMinus", "OemPeriod", "OemQuestion", "Oem2", "OemTilde", "Oem3", "OemOpenBrackets", "Oem4", "OemPipe", "Oem5",
        "OemCloseBrackets", "Oem6", "OemQuotes", "Oem7", "Oem8", "OemBackslash", "Oem102",
        "VolumeMute", "VolumeDown", "VolumeUp", "MediaNextTrack", "MediaPreviousTrack", "MediaStop", "MediaPlayPause",
    };

    /// <summary>Nom canonique (casse des enumerations Key) d'un nom reconnu, insensible a la casse.</summary>
    private static readonly Dictionary<string, string> CanonicalNames = NamedKeys.ToDictionary(k => k, k => k switch
    {
        "Prior" => "PageUp",
        "Next" => "PageDown",
        "Capital" => "CapsLock",
        "PrintScreen" => "Snapshot",
        _ => k,
    }, StringComparer.OrdinalIgnoreCase);

    private static string? KeyFromToken(string token)
    {
        if (token.Length == 1 && token[0] is >= '0' and <= '9') return "D" + token[0];
        string t = token.ToLowerInvariant();
        string? alias = t switch
        {
            "entrée" or "entree" or "enter" => "Return",
            "espace" => "Space",
            "échap" or "echap" or "esc" => "Escape",
            "suppr" or "del" => "Delete",
            "inser" or "ins" => "Insert",
            "retour arrière" or "backspace" => "Back",
            "origine" => "Home",
            "fin" => "End",
            "↑" => "Up",
            "↓" => "Down",
            "←" => "Left",
            "→" => "Right",
            "+" => "Add",
            "-" or "−" => "Subtract",
            "," => "OemComma",
            "." => "OemPeriod",
            _ => null,
        };
        if (alias is not null) return alias;
        if (token.All(char.IsDigit)) return null; // « 13 » n'est pas une touche
        if (token.Length == 1 && char.IsAsciiLetter(token[0])) return char.ToUpperInvariant(token[0]).ToString();
        if (token.Length == 2 && token[0] is 'D' or 'd' && char.IsDigit(token[1])) return "D" + token[1];
        if (token.Length is 2 or 3 && token[0] is 'F' or 'f' && int.TryParse(token[1..], out int f) && f is >= 1 and <= 24) return "F" + f;
        if (token.StartsWith("numpad", StringComparison.OrdinalIgnoreCase) && token.Length == 7 && char.IsDigit(token[6])) return "NumPad" + token[6];
        return CanonicalNames.TryGetValue(token, out var name) ? name : null;
    }

    private static bool IsModifierKey(string key) => key is "LeftCtrl" or "RightCtrl" or "LeftShift" or "RightShift" or "LeftAlt" or "RightAlt" or "LWin" or "RWin";
    private static bool IsFunctionKey(string key) => key.Length is 2 or 3 && key[0] == 'F' && int.TryParse(key[1..], out int f) && f is >= 1 and <= 24;
    private static bool IsLetterOrDigit(string key) => (key.Length == 1 && char.IsAsciiLetterUpper(key[0])) || (key.Length == 2 && key[0] == 'D' && char.IsDigit(key[1]));

    /// <summary>Forme canonique d'un geste pour comparer (« Ctrl+Shift+G », « Space », « D1 ») ; null si illisible.</summary>
    public static string? Canonical(string? gesture)
    {
        if (ParseKeys(gesture) is not { } p) return null;
        var parts = new List<string>(5);
        if (p.Has(KeyModifiers.Control)) parts.Add("Ctrl");
        if (p.Has(KeyModifiers.Shift)) parts.Add("Shift");
        if (p.Has(KeyModifiers.Alt)) parts.Add("Alt");
        if (p.Has(KeyModifiers.Windows)) parts.Add("Windows");
        parts.Add(p.Key);
        return string.Join("+", parts);
    }

    /// <summary>Deux gestes designent la meme combinaison (« Ctrl+Return » et « ctrl+entrée »).</summary>
    public static bool SameGesture(string? a, string? b) => Canonical(a) is { } ca && ca == Canonical(b);

    // ------------------------------------------------------------------ sens d'une touche (T6)

    /// <summary>Nom d'une fenetre dans l'aide et les Parametres.</summary>
    public static string ScopeName(ShortcutScope scope) => scope switch
    {
        ShortcutScope.Everywhere => "Partout",
        ShortcutScope.Antenna => "Antenne",
        ShortcutScope.Log => "Programmation · LOG",
        ShortcutScope.Grid => "Programmation · GRILLE",
        ShortcutScope.Clocks => "Programmation · HORLOGES",
        ShortcutScope.Generate => "Régénérer",
        ShortcutScope.Sequences => "Programmation · SÉQUENCES",
        ShortcutScope.Rules => "Programmation · RÈGLES",
        ShortcutScope.Campaigns => "Programmation · CAMPAGNES",
        ShortcutScope.VoiceTracks => "Programmation · VOICE TRACK",
        ShortcutScope.Programming => "Programmation (tous les onglets)",
        ShortcutScope.MediaLibrary => "Médiathèque",
        ShortcutScope.MediaDetail => "Fiche élément",
        ShortcutScope.CueEditor => "Éditeur de cue",
        ShortcutScope.MixEditor => "Éditeur de mix",
        ShortcutScope.VoiceTrack => "Voice track",
        ShortcutScope.VoiceOver => "Voice track pendant un élément",
        ShortcutScope.Airchecks => "Piges",
        ShortcutScope.Settings => "Paramètres",
        ShortcutScope.Dialog => "Dialogues",
        ShortcutScope.AircheckScreen => "Piges (nouveau poste)",
        ShortcutScope.PosteSettings => "Paramètres du poste (nouveau poste)",
        ShortcutScope.Help => "Aide (nouveau poste)",
        _ => scope.ToString(),
    };

    /// <summary>
    /// Table unique « sens d'une touche » (regle T6) : une touche, un sens, dans toutes les fenetres. Une fenetre peut ne pas utiliser une
    /// touche ; elle ne lui donne jamais un autre sens. L'aide F1 et Parametres › Raccourcis l'affichent a cote du geste.
    /// </summary>
    public static readonly IReadOnlyList<KeyMeaning> Meanings = new KeyMeaning[]
    {
        new("Space", "Jouer : PLAY NEXT à l'antenne (sans effet en AUTO : passez en ASSIST ou LIVE) ; écouter / pause dans une fenêtre d'écoute (cue, mix, voice track, piges). Jamais dans une liste (médiathèque, log)."),
        new("Return", "Valider : l'action principale sur la sélection (insérer, affecter, enregistrer le formulaire ouvert, choix sélectionné d'un dialogue)."),
        new("Ctrl+Return", "Maintenant : ON à l'antenne (la sélection part tout de suite ; sans effet en AUTO) ; lancer l'action primaire d'un dialogue, d'un formulaire ou d'un onglet (Générer, Envoyer, Enregistrer la suite des voix). Jamais « en fin »."),
        new("Shift+Return", "En fin : insérer la sélection en fin de playlist ou d'heure."),
        new("Escape", "Sortir : fermer la bulle, le volet ou le tiroir ouvert, abandonner la saisie en cours, sinon fermer la fenêtre secondaire. Dans un dialogue : le choix sûr."),
        new("Delete", "Retirer ou supprimer la sélection (confirmé quand c'est destructif). Dans un champ de saisie, efface un caractère."),
        new("Insert", "Ajouter : insérer un élément après la sélection (ligne de la playlist, créneau, compte…)."),
        new("Ctrl+F1", "Aide de la fenêtre (partout ; F1 aussi hors de l'antenne, où F1 à F12 sont les carts)."),
        new("F1", "Aide de la fenêtre, sauf à l'antenne où F1 à F9 et F11 déclenchent les carts."),
        new("F2", "Modifier la sélection : renommer, ouvrir sa fiche (cart 2 à l'antenne)."),
        new("F5", "Actualiser (dans Générer : recalculer l'aperçu) ; cart 5 à l'antenne."),
        new("F6", "Déplacer la sélection (médiathèque) ; cart 6 à l'antenne."),
        new("F10", "FADE : fondu de l'élément à l'antenne (sans effet en AUTO : passez en ASSIST ou LIVE)."),
        new("F12", "STOP : arrêt de l'antenne (sans effet en AUTO : passez en ASSIST ou LIVE) ; dans le voice track, fin de la prise (le bouton ■ STOP)."),
        new("Ctrl+D1", "Mode AUTO."),
        new("Ctrl+D2", "Mode ASSIST."),
        new("Ctrl+D3", "Mode LIVE."),
        new("Ctrl+A", "Tout sélectionner (ou tout cocher)."),
        new("Ctrl+B", "Pinceau de la grille."),
        new("Ctrl+C", "Copier (la journée, le chemin)."),
        new("Ctrl+V", "Coller."),
        new("Ctrl+D", "Dupliquer la sélection."),
        new("Ctrl+E", "Éditeur de cue de la sélection."),
        new("Ctrl+F", "Rechercher."),
        new("Ctrl+G", "Piges."),
        new("Ctrl+I", "Importer un fichier."),
        new("Ctrl+K", "Thème suivant."),
        new("Ctrl+L", "Programmation."),
        new("Ctrl+M", "Médiathèque (ouvrir, ou déplier le volet)."),
        new("Ctrl+N", "Jouer ensuite : la sélection passe en suivant."),
        new("Ctrl+O", "Ouvrir (un dossier, un fichier)."),
        new("Ctrl+P", "Pré-écoute (PFL) de la sélection."),
        new("Ctrl+R", "Recycler : un élément passé revient en suivant."),
        new("Ctrl+S", "Enregistrer, appliquer ou valider l'édition en cours."),
        new("Ctrl+Shift+S", "Enregistrer sous : une copie sur ce poste (télécharger les piges cochées)."),
        new("Ctrl+Shift+E", "Exporter : un fichier sur ce poste (l'heure du LOG, l'extrait d'une pige)."),
        new("Ctrl+T", "Voice track."),
        new("Ctrl+U", "Cartoucheur."),
        new("Ctrl+Shift+M", "Micro à l'antenne : ouvrir ou fermer (studio local ; sans effet en AUTO, grisé quand le serveur joue l'antenne)."),
        new("Ctrl+X", "Couper (texte d'un champ de saisie), comme dans toutes les applications."),
        new("Ctrl+Shift+X", "Éditeur de mix : la transition entre la sélection et le suivant (à l'antenne)."),
        new("Ctrl+Z", "Annuler la dernière modification."),
        new("Ctrl+OemComma", "Paramètres."),
        new("Ctrl+Up", "Monter la sélection d'un rang."),
        new("Ctrl+Down", "Descendre la sélection d'un rang."),
        new("Alt+Up", "Précédent : heure précédente (LOG)."),
        new("Alt+Down", "Suivant : heure suivante (LOG)."),
        new("Alt+Left", "Jour précédent."),
        new("Alt+Right", "Jour suivant."),
        new("Alt+Home", "Aujourd'hui : revenir au jour courant (LOG, VOICE TRACK)."),
        new("Alt+D1", "Onglet n de l'écran (Programmation : 1 LOG, 2 GRILLE, 3 HORLOGES, 4 SÉQUENCES, 5 RÈGLES, 6 CAMPAGNES, 7 VOICE TRACK)."),
        new("Ctrl+PageDown", "Onglet suivant."),
        new("Ctrl+PageUp", "Onglet précédent."),
        new("Left", "Reculer d'un pas (curseur, case, calage)."),
        new("Right", "Avancer d'un pas (curseur, case, calage)."),
        new("Shift+Left", "Reculer d'un grand pas (×10) ; dans la grille, étendre la sélection."),
        new("Shift+Right", "Avancer d'un grand pas (×10) ; dans la grille, étendre la sélection."),
        new("Ctrl+Left", "Reculer d'un pas fin (÷10)."),
        new("Ctrl+Right", "Avancer d'un pas fin (÷10)."),
        new("Add", "Zoom avant."),
        new("Subtract", "Zoom arrière."),
        new("D0", "Ajuster le zoom (tout voir)."),
        new("D1", "Choisir le marqueur ou la poignée n (1 à 5) dans une fenêtre d'écoute (cue, mix, voice track)."),
        new("S", "Enchaînement : poser à la tête de lecture le point où le suivant démarre (éditeur de cue, éditeur de mix)."),
        new("Home", "Au début : le curseur sur le début (cue), l'écoute au début de l'heure (piges)."),
        new("I", "Début : poser le début au curseur (cue) ou le début de l'extrait à la position d'écoute (piges)."),
        new("O", "Fin : poser la fin au curseur (cue) ou la fin de l'extrait à la position d'écoute (piges)."),
        new("Back", "Défaire ce qu'on a posé : le marqueur choisi est supprimé (cue), la prise s'efface pour en refaire une (voice track). Dans un champ, le caractère précédent."),
        new("P", "Écouter (la sélection, la transition, la prise) dans une fenêtre d'écoute."),
        new("Shift+P", "Écouter exactement depuis le marqueur ou la poignée choisis (cue, mix)."),
        new("M", "Micro : ouvrir le micro dans un voice track (la prise démarre tout de suite)."),
    };

    /// <summary>Sens unique d'un geste, ou null si la table ne le fixe pas (touche propre a une fenetre d'edition : lettres du cue…).</summary>
    public static KeyMeaning? MeaningOf(string gesture) => Meanings.FirstOrDefault(m => SameGesture(m.Gesture, gesture));

    /// <summary>
    /// Inventaire des touches effectives de chaque fenetre (releve du socle, 2026-10-01). Les lignes avec un ecart contredisent la table
    /// <see cref="Meanings"/> : le lot proprietaire de la fenetre les remet a plat et met cette liste a jour. Les touches remappables de
    /// l'antenne sont listees avec leur geste par defaut.
    /// </summary>
    public static readonly IReadOnlyList<KeyUse> Uses = new KeyUse[]
    {
        // ---- Antenne (MainWindow ; remappables : All ; refonte 2026-10, lot A : l'éditeur de mix passe de Ctrl+X, « couper », à Ctrl+Maj+X)
        new("Space", ShortcutScope.Antenna, "PLAY NEXT (sans effet en AUTO)"),
        new("F10", ShortcutScope.Antenna, "FADE (sans effet en AUTO)"),
        new("F12", ShortcutScope.Antenna, "STOP (sans effet en AUTO)"),
        new("Ctrl+D1", ShortcutScope.Antenna, "Mode AUTO"),
        new("Ctrl+D2", ShortcutScope.Antenna, "Mode ASSIST"),
        new("Ctrl+D3", ShortcutScope.Antenna, "Mode LIVE"),
        new("Ctrl+Shift+M", ShortcutScope.Antenna, "MICRO : ouvrir ou fermer le micro à l'antenne (studio local ; sans effet en AUTO ; en LIVE, PAUSE l'ouvre aussi)"),
        new("Ctrl+N", ShortcutScope.Antenna, "Jouer ensuite"),
        new("Ctrl+Return", ShortcutScope.Antenna, "ON : jouer la sélection maintenant (sans effet en AUTO)"),
        new("Ctrl+P", ShortcutScope.Antenna, "PFL (pré-écoute)"),
        new("Ctrl+R", ShortcutScope.Antenna, "Recycler"),
        new("Delete", ShortcutScope.Antenna, "Retirer la ligne (confirmation)"),
        new("Insert", ShortcutScope.Antenna, "Ajouter un élément : chercher dans la médiathèque, insérer après la ligne choisie (en fin sans ligne choisie)"),
        new("Ctrl+Up", ShortcutScope.Antenna, "Monter la ligne"),
        new("Ctrl+Down", ShortcutScope.Antenna, "Descendre la ligne"),
        new("Ctrl+E", ShortcutScope.Antenna, "Éditeur de cue de la ligne : ses repères dans la playlist (la médiathèque seulement si la case est cochée)"),
        new("Ctrl+L", ShortcutScope.Antenna, "Programmation"),
        new("Ctrl+T", ShortcutScope.Antenna, "Voice track"),
        new("Ctrl+M", ShortcutScope.Antenna, "Médiathèque"),
        new("Ctrl+G", ShortcutScope.Antenna, "Piges"),
        new("Ctrl+Shift+X", ShortcutScope.Antenna, "Éditeur de mix (transition entre la sélection et le suivant)"),
        new("Ctrl+OemComma", ShortcutScope.Antenna, "Paramètres"),
        new("Ctrl+U", ShortcutScope.Antenna, "Cartoucheur"),
        new("Ctrl+K", ShortcutScope.Antenna, "Thème suivant"),
        new("Ctrl+F1", ShortcutScope.Antenna, "Aide des raccourcis"),
        new("F1", ShortcutScope.Antenna, "Cart 1 du volet de gauche (F1 à F9 et F11 : ses cases 1 à 9 et 11), sur l'Antenne et le Cartoucheur"),
        new("F2", ShortcutScope.Antenna, "Cart 2 du volet de gauche"),
        new("F5", ShortcutScope.Antenna, "Cart 5 du volet de gauche"),
        new("Shift+F1", ShortcutScope.Antenna, "Cart 1 du volet de droite (Maj+F1 à Maj+F12 : ses cases 1 à 12 ; une station d'une seule page : ses cases 13 à 24)"),
        new("Escape", ShortcutScope.Antenna, "Fermer le tiroir du cartwall"),

        // ---- Programmation · LOG (LogEditorWindow, onglet LOG ; refonte lot B : touches actives dans l'onglet LOG seulement)
        new("Alt+Left", ShortcutScope.Log, "Jour précédent"),
        new("Alt+Right", ShortcutScope.Log, "Jour suivant"),
        new("Alt+Home", ShortcutScope.Log, "Aujourd'hui"),
        new("F5", ShortcutScope.Log, "Actualiser"),
        new("Alt+Up", ShortcutScope.Log, "Heure précédente"),
        new("Alt+Down", ShortcutScope.Log, "Heure suivante"),
        new("Ctrl+Shift+N", ShortcutScope.Log, "Aller à l'heure en cours"),
        new("Ctrl+Shift+G", ShortcutScope.Log, "Régénérer… (aperçu obligatoire)"),
        new("Ctrl+Shift+E", ShortcutScope.Log, "Exporter l'heure (XML)"),
        new("Ctrl+I", ShortcutScope.Log, "Importer une heure"),
        new("Ctrl+Up", ShortcutScope.Log, "Monter la ligne (un écran pub se saute en entier) ; sur un écran pub (en-tête ou ligne) : monter l'écran entier"),
        new("Ctrl+Down", ShortcutScope.Log, "Descendre la ligne (un écran pub se saute en entier) ; sur un écran pub (en-tête ou ligne) : descendre l'écran entier"),
        new("Ctrl+M", ShortcutScope.Log, "Déplier ou replier la médiathèque"),
        new("Ctrl+F", ShortcutScope.Log, "Rechercher dans le volet Médiathèque (il s'ouvre au besoin)"),
        new("Insert", ShortcutScope.Log, "Ajouter des éléments : chercher dans la médiathèque, insérer après la ligne choisie (Entrée) ou en fin d'heure (Maj+Entrée) ; la fenêtre reste ouverte pour composer l'heure, Échap la ferme"),
        new("Return", ShortcutScope.Log, "Volet Médiathèque : insérer l'élément choisi après la ligne choisie ; sur un en-tête d'heure : déplier ou replier"),
        new("Shift+Return", ShortcutScope.Log, "Volet Médiathèque : insérer l'élément choisi en fin d'heure"),
        new("F2", ShortcutScope.Log, "Volet Médiathèque : ouvrir la fiche de l'élément choisi, dans la Médiathèque (double-clic sur l'élément aussi)"),
        new("R", ShortcutScope.Log, "Remplacer la ligne par un nouveau tirage (liste des lignes seulement, écrit sur le bouton Remplacer)"),
        new("Delete", ShortcutScope.Log, "Retirer la ligne, ou les lignes choisies (liste des lignes, confirmation qui dit lesquelles restent et pourquoi) ; ligne d'un écran pub : la retirer de l'écran pour cette heure ; en-tête d'écran : retirer l'écran de cette heure"),
        new("Shift+Up", ShortcutScope.Log, "Étendre la sélection à la ligne précédente (Maj+clic : jusqu'à la ligne cliquée)"),
        new("Shift+Down", ShortcutScope.Log, "Étendre la sélection à la ligne suivante"),
        new("Ctrl+A", ShortcutScope.Log, "Choisir toutes les lignes de l'heure (Ctrl+clic : ajouter ou enlever une ligne)"),
        new("Escape", ShortcutScope.Log, "Fermer le volet ouvert, revenir à une seule ligne quand plusieurs sont choisies, sinon quitter la Programmation (confirmation s'il reste des modifications qui seraient perdues)"),

        // ---- Programmation · SÉQUENCES, RÈGLES, CAMPAGNES (panneaux du lot B)
        new("Ctrl+S", ShortcutScope.Sequences, "Enregistrer la séquence"),
        new("Ctrl+Up", ShortcutScope.Sequences, "Monter la catégorie dans son bloc"),
        new("Ctrl+Down", ShortcutScope.Sequences, "Descendre la catégorie dans son bloc"),
        new("Delete", ShortcutScope.Sequences, "Retirer la catégorie du bloc"),
        new("Insert", ShortcutScope.Sequences, "Ajouter une catégorie après celle choisie (fenêtre d'ajout : recherche, ↓ puis Entrée)"),
        new("Return", ShortcutScope.Sequences, "Dans l'arbre des catégories : ajouter la catégorie active (double-clic aussi)"),
        new("Right", ShortcutScope.Sequences, "Dans l'arbre des catégories : déplier le dossier actif"),
        new("Left", ShortcutScope.Sequences, "Dans l'arbre des catégories : replier le dossier actif, ou remonter au parent"),
        new("Escape", ShortcutScope.Sequences, "Fermer la fenêtre d'ajout sans rien ajouter"),
        new("Ctrl+S", ShortcutScope.Rules, "Enregistrer les règles"),
        new("Ctrl+S", ShortcutScope.Campaigns, "Enregistrer la campagne"),

        // ---- Programmation, tous les onglets (poste Avalonia, lot 3)
        new("Alt+D1", ShortcutScope.Programming, "Aller à l'onglet n : 1 LOG, 2 GRILLE, 3 HORLOGES, 4 SÉQUENCES, 5 RÈGLES, 6 CAMPAGNES, 7 VOICE TRACK (un compte qui ne peut rien y modifier n'a que VOICE TRACK)"),
        new("Ctrl+PageDown", ShortcutScope.Programming, "Onglet suivant"),
        new("Ctrl+PageUp", ShortcutScope.Programming, "Onglet précédent"),
        new("F1", ShortcutScope.Programming, "Touches de l'onglet (aide)"),

        // ---- Programmation · VOICE TRACK (contrat 1.13, voix préparées à l'avance) : la liste des voix ; Entrée valide (enregistre la voix
        //      choisie), Ctrl+Entrée lance l'action primaire de l'onglet (la suite), Suppr retire (vide, confirmé), Ctrl+P pré-écoute comme
        //      partout ; Espace ne joue rien dans une liste.
        new("Return", ShortcutScope.VoiceTracks, "Enregistrer la voix choisie dans l'écran Voice track (sur une voix déjà enregistrée : la réenregistrer)"),
        new("Ctrl+Return", ShortcutScope.VoiceTracks, "Enregistrer la suite : la première voix à faire, puis la suivante après chaque validation"),
        new("Delete", ShortcutScope.VoiceTracks, "Vider la voix choisie : l'emplacement redevient à enregistrer (confirmation)"),
        new("Ctrl+P", ShortcutScope.VoiceTracks, "Écouter la voix enregistrée au casque, ou arrêter"),
        new("Alt+Left", ShortcutScope.VoiceTracks, "Jour précédent"),
        new("Alt+Right", ShortcutScope.VoiceTracks, "Jour suivant"),
        new("Alt+Home", ShortcutScope.VoiceTracks, "Aujourd'hui"),
        new("F5", ShortcutScope.VoiceTracks, "Actualiser la liste des voix"),
        new("Escape", ShortcutScope.VoiceTracks, "Arrêter l'écoute, sinon revenir à l'antenne"),

        // ---- Programmation · GRILLE (GridEditorPanel)
        new("Ctrl+S", ShortcutScope.Grid, "Enregistrer la grille"),
        new("Ctrl+B", ShortcutScope.Grid, "Pinceau (marche / arrêt)"),
        new("Delete", ShortcutScope.Grid, "Effacer les cases sélectionnées"),
        new("Escape", ShortcutScope.Grid, "Arrêter le pinceau, sinon désélectionner"),
        new("Ctrl+A", ShortcutScope.Grid, "Tout sélectionner"),
        new("Ctrl+C", ShortcutScope.Grid, "Copier la journée de la case courante"),
        new("Ctrl+V", ShortcutScope.Grid, "Coller la journée sur le jour de la case courante"),
        new("Left", ShortcutScope.Grid, "Case précédente (flèches : déplacer la case courante)"),
        new("Shift+Left", ShortcutScope.Grid, "Étendre la sélection (Maj+flèches)"),
        new("Return", ShortcutScope.Grid, "Affecter l'horloge et la séquence aux cases sélectionnées"),

        // ---- Programmation · HORLOGES (ClockEditorPanel ; refonte 2026-10 : Ctrl+↑/↓ remplace Alt+↑/↓, laissé au LOG)
        new("Ctrl+D", ShortcutScope.Clocks, "Dupliquer le créneau"),
        new("Ctrl+S", ShortcutScope.Clocks, "Enregistrer l'horloge"),
        new("F2", ShortcutScope.Clocks, "Renommer l'horloge"),
        new("Delete", ShortcutScope.Clocks, "Retirer le créneau (liste des créneaux)"),
        new("Insert", ShortcutScope.Clocks, "Ajouter un titre tiré après le créneau choisi"),
        new("Ctrl+Up", ShortcutScope.Clocks, "Monter le créneau"),
        new("Ctrl+Down", ShortcutScope.Clocks, "Descendre le créneau"),
        new("Return", ShortcutScope.Clocks, "Modifier le créneau choisi (le volet prend le focus) ; dans la recherche d'élément : prendre le résultat actif, à défaut le premier"),
        new("Down", ShortcutScope.Clocks, "Recherche d'élément : descendre du champ dans les résultats, puis les parcourir"),
        new("Escape", ShortcutScope.Clocks, "Revenir du volet à la liste des créneaux ; fermer la recherche d'élément"),

        // ---- Régénérer (GenerateWindow)
        new("F5", ShortcutScope.Generate, "Recalculer l'aperçu"),
        new("Ctrl+Return", ShortcutScope.Generate, "Écrire les heures de l'aperçu (le bouton dit combien)"),
        new("Escape", ShortcutScope.Generate, "Fermer le dialogue"),

        // ---- Médiathèque (MediaBrowserPanel, fenêtre et volet du LOG ; refonte 2026-10, lot D : Espace ne joue rien dans une liste, la
        //      pré-écoute est Ctrl+P comme à l'antenne ; « en fin » = Maj+Entrée seulement, Ctrl+Entrée garde son sens « maintenant »)
        new("Ctrl+F", ShortcutScope.MediaLibrary, "Rechercher"),
        new("Down", ShortcutScope.MediaLibrary, "De la recherche aux résultats (↑ sur la première ligne revient à la recherche)"),
        new("F5", ShortcutScope.MediaLibrary, "Actualiser"),
        new("F1", ShortcutScope.MediaLibrary, "Aide des raccourcis (fenêtre Médiathèque)"),
        new("Ctrl+Shift+A", ShortcutScope.MediaLibrary, "Ajouter des fichiers"),
        new("Ctrl+Z", ShortcutScope.MediaLibrary, "Annuler le dernier déplacement"),
        new("Escape", ShortcutScope.MediaLibrary, "Refermer le tiroir des filtres, effacer la recherche, puis fermer"),
        new("Return", ShortcutScope.MediaLibrary, "Insérer la sélection en suivant"),
        new("Shift+Return", ShortcutScope.MediaLibrary, "Insérer la sélection en fin"),
        new("Ctrl+P", ShortcutScope.MediaLibrary, "Pré-écoute (PFL) de la ligne, ou l'arrêter"),
        new("F2", ShortcutScope.MediaLibrary, "Ouvrir la fiche (double-clic sur la ligne aussi)"),
        new("F6", ShortcutScope.MediaLibrary, "Déplacer la sélection vers une catégorie ou un dossier (le fichier ne bouge pas)"),
        new("Ctrl+E", ShortcutScope.MediaLibrary, "Éditeur de cue"),
        new("Ctrl+C", ShortcutScope.MediaLibrary, "Copier le chemin du fichier"),
        new("Delete", ShortcutScope.MediaLibrary, "Supprimer la sélection, fiche et fichier (confirmation, définitif)"),

        // ---- Fiche élément (MediaDetailWindow)
        new("Ctrl+S", ShortcutScope.MediaDetail, "Enregistrer la fiche"),
        new("F1", ShortcutScope.MediaDetail, "Aide des raccourcis"),
        new("Escape", ShortcutScope.MediaDetail, "Fermer la fiche (confirmation si des modifications seraient perdues)"),

        // ---- Éditeur de cue (CueEditorViewModel.HandleKey ; refonte 2026-10, lot D : pas du curseur alignés sur le mix — ← 100 ms,
        //      Maj ×10, Ctrl ÷10 — ; écoutes sur Maj + la lettre du marqueur au lieu de Ctrl+I / Ctrl+O / Ctrl+E)
        new("Space", ShortcutScope.CueEditor, "Écouter / pause depuis le curseur"),
        new("Escape", ShortcutScope.CueEditor, "Fermer (la pré-écoute s'arrête ; confirmation si des marqueurs ne sont pas enregistrés)"),
        new("Return", ShortcutScope.CueEditor, "Enregistrer et fermer"),
        new("Ctrl+S", ShortcutScope.CueEditor, "Enregistrer"),
        new("Ctrl+Z", ShortcutScope.CueEditor, "Annuler la dernière modification"),
        new("F1", ShortcutScope.CueEditor, "Aide des raccourcis"),
        new("Left", ShortcutScope.CueEditor, "Curseur −100 ms (→ : +100 ms)"),
        new("Shift+Left", ShortcutScope.CueEditor, "Curseur −1 s (Maj+→ : +1 s)"),
        new("Ctrl+Left", ShortcutScope.CueEditor, "Curseur −10 ms (Ctrl+→ : +10 ms)"),
        new("Home", ShortcutScope.CueEditor, "Curseur sur le début"),
        new("End", ShortcutScope.CueEditor, "Curseur sur la fin"),
        new("Ctrl+Home", ShortcutScope.CueEditor, "Curseur au début du fichier"),
        new("Ctrl+End", ShortcutScope.CueEditor, "Curseur à la fin du fichier"),
        new("Up", ShortcutScope.CueEditor, "Marqueur précédent (↓ : suivant)"),
        new("D1", ShortcutScope.CueEditor, "Choisir Début, Intro, Outro, Enchaînement ou Fin (1 à 5)"),
        new("I", ShortcutScope.CueEditor, "Poser le début au curseur"),
        new("N", ShortcutScope.CueEditor, "Poser la fin d'intro au curseur (puis Intro 2, Intro 3)"),
        new("R", ShortcutScope.CueEditor, "Poser le début d'outro au curseur"),
        new("S", ShortcutScope.CueEditor, "Poser l'enchaînement au curseur"),
        new("O", ShortcutScope.CueEditor, "Poser la fin au curseur"),
        new("H", ShortcutScope.CueEditor, "Poser le début d'extrait au curseur"),
        new("J", ShortcutScope.CueEditor, "Poser la fin d'extrait au curseur"),
        new("L", ShortcutScope.CueEditor, "Poser le début, puis la fin de boucle au curseur"),
        new("A", ShortcutScope.CueEditor, "Poser l'ancre au curseur"),
        new("F", ShortcutScope.CueEditor, "Poser la fin du fondu de sortie au curseur"),
        new("Delete", ShortcutScope.CueEditor, "Supprimer le marqueur choisi, même si l'analyse en propose un"),
        new("Shift+Delete", ShortcutScope.CueEditor, "Rendre au marqueur choisi sa valeur automatique"),
        new("Back", ShortcutScope.CueEditor, "Comme Suppr : supprimer le marqueur choisi"),
        new("Shift+Back", ShortcutScope.CueEditor, "Comme Maj+Suppr : revenir à l'automatique"),
        new("P", ShortcutScope.CueEditor, "Écouter autour du marqueur choisi"),
        new("Shift+P", ShortcutScope.CueEditor, "Écouter exactement depuis le marqueur choisi, sans avance"),
        new("Shift+N", ShortcutScope.CueEditor, "Écouter l'intro (du début à la fin d'intro)"),
        new("Shift+S", ShortcutScope.CueEditor, "Écouter l'enchaînement (3 s avant, jusqu'à la fin)"),
        new("Shift+O", ShortcutScope.CueEditor, "Écouter la fin (les 5 dernières secondes)"),
        new("Add", ShortcutScope.CueEditor, "Zoom avant autour du curseur"),
        new("Subtract", ShortcutScope.CueEditor, "Zoom arrière"),
        new("D0", ShortcutScope.CueEditor, "Ajuster : tout le fichier"),
        new("Z", ShortcutScope.CueEditor, "Zoom sur le marqueur choisi (20 s)"),

        // ---- Éditeur de mix (MixEditorWindow ; refonte 2026-10, lot D : S pose l'enchaînement comme dans le cue, Entrée applique et ferme)
        new("Space", ShortcutScope.MixEditor, "Écouter la transition / arrêter"),
        new("P", ShortcutScope.MixEditor, "Écouter la transition"),
        new("Shift+P", ShortcutScope.MixEditor, "Écouter depuis l'enchaînement : le suivant démarre aussitôt, sans les 10 s d'avance"),
        new("D1", ShortcutScope.MixEditor, "Choisir la poignée 1 à 5"),
        new("Left", ShortcutScope.MixEditor, "Poignée −100 ms (→ : +100 ms)"),
        new("Shift+Left", ShortcutScope.MixEditor, "Poignée −1 s (Maj+→ : +1 s)"),
        new("Ctrl+Left", ShortcutScope.MixEditor, "Poignée −10 ms (Ctrl+→ : +10 ms)"),
        new("S", ShortcutScope.MixEditor, "Poser l'enchaînement à la tête de lecture (le suivant part ici)"),
        new("Return", ShortcutScope.MixEditor, "Appliquer à cette transition et fermer"),
        new("Ctrl+S", ShortcutScope.MixEditor, "Appliquer à cette transition"),
        new("Ctrl+Z", ShortcutScope.MixEditor, "Revenir à la transition d'origine"),
        new("Add", ShortcutScope.MixEditor, "Zoom avant"),
        new("Subtract", ShortcutScope.MixEditor, "Zoom arrière"),
        new("D0", ShortcutScope.MixEditor, "Recadrer sur la transition (30 s de chaque côté)"),
        new("F1", ShortcutScope.MixEditor, "Aide des raccourcis"),
        new("Escape", ShortcutScope.MixEditor, "Fermer (confirmation si la transition n'est pas appliquée)"),

        // ---- Voice track (VoiceTrackWindow ; refonte 2026-10, lot D : M ouvre le micro, F12 arrête la prise comme STOP à l'antenne,
        //      Retour arrière efface la prise pour en refaire une ; ← → calent la poignée choisie (1 voix, 2 départ de B), Maj ×10, Ctrl ÷10)
        new("Space", ShortcutScope.VoiceTrack, "Étape suivante du déroulé (puis réécouter le résultat)"),
        new("P", ShortcutScope.VoiceTrack, "Écouter la fin de A"),
        new("M", ShortcutScope.VoiceTrack, "Micro : la prise démarre tout de suite, sans écouter A"),
        new("F12", ShortcutScope.VoiceTrack, "STOP : fin de la prise (ou de l'écoute)"),
        new("Back", ShortcutScope.VoiceTrack, "Effacer la prise et en refaire une"),
        new("Ctrl+S", ShortcutScope.VoiceTrack, "Valider la prise : l'insérer dans la playlist, dans l'heure planifiée, ou remplir l'emplacement prévu (dans une suite, la voix suivante s'ouvre)"),
        new("Escape", ShortcutScope.VoiceTrack, "Abandonner le voice track (confirmation si une prise serait perdue)"),
        new("D1", ShortcutScope.VoiceTrack, "Choisir la poignée à caler : 1 la voix, 2 le départ de B"),
        new("Left", ShortcutScope.VoiceTrack, "Caler la poignée choisie 0,1 s plus tôt (→ : plus tard)"),
        new("Shift+Left", ShortcutScope.VoiceTrack, "Caler la poignée choisie 1 s plus tôt (Maj+→ : plus tard)"),
        new("Ctrl+Left", ShortcutScope.VoiceTrack, "Caler la poignée choisie 0,01 s plus tôt (Ctrl+→ : plus tard)"),
        new("F1", ShortcutScope.VoiceTrack, "Aide des raccourcis"),

        // ---- Voice track pendant un élément (VoiceOverWindow, complément ADR-0014 du 2026-10-01) : mêmes touches que le voice track,
        //      les flèches calent la voix sur l'élément, Ctrl+I importe un fichier au lieu d'enregistrer
        new("Space", ShortcutScope.VoiceOver, "Étape suivante : écouter l'élément, parler, stop, puis réécouter le résultat"),
        new("P", ShortcutScope.VoiceOver, "Écouter l'élément depuis 5 s avant le début de la voix"),
        new("M", ShortcutScope.VoiceOver, "Micro : la prise démarre tout de suite, la voix part à l'endroit choisi"),
        new("F12", ShortcutScope.VoiceOver, "STOP : fin de la prise (ou de l'écoute)"),
        new("Back", ShortcutScope.VoiceOver, "Effacer la prise et en refaire une"),
        new("Ctrl+I", ShortcutScope.VoiceOver, "Importer un fichier WAV au lieu d'enregistrer"),
        new("Ctrl+S", ShortcutScope.VoiceOver, "Valider : poser la voix sur l'élément"),
        new("Escape", ShortcutScope.VoiceOver, "Abandonner (confirmation si une prise serait perdue)"),
        new("Left", ShortcutScope.VoiceOver, "Caler la voix 0,1 s plus tôt (→ : plus tard)"),
        new("Shift+Left", ShortcutScope.VoiceOver, "Caler la voix 1 s plus tôt (Maj+→ : plus tard)"),
        new("Ctrl+Left", ShortcutScope.VoiceOver, "Caler la voix 0,01 s plus tôt (Ctrl+→ : plus tard)"),
        new("F1", ShortcutScope.VoiceOver, "Aide des raccourcis"),

        // ---- Piges (AircheckWindow ; lot E 2026-10 : Ctrl+D rendu à « dupliquer », la journée = Ctrl+A puis Ctrl+Maj+S)
        new("F5", ShortcutScope.Airchecks, "Actualiser"),
        new("Ctrl+Shift+S", ShortcutScope.Airchecks, "Télécharger les heures cochées (une copie sur ce poste)"),
        new("Ctrl+A", ShortcutScope.Airchecks, "Cocher toutes les heures de la journée"),
        new("Ctrl+O", ShortcutScope.Airchecks, "Ouvrir le dossier des téléchargements"),
        new("F1", ShortcutScope.Airchecks, "Aide des raccourcis"),
        new("Escape", ShortcutScope.Airchecks, "Fermer la fenêtre"),

        // ---- Piges, écran du nouveau poste (lot 4) : l'écoute au casque (jamais à l'antenne) prend Espace et les flèches comme le cue
        //      (← → 30 s, Maj ×10, Ctrl ÷10) ; I / O posent l'extrait comme le début / la fin du cue ; Alt+flèches : jour et heure.
        new("Space", ShortcutScope.AircheckScreen, "Écouter / pause : la pige choisie, au casque (jamais à l'antenne)"),
        new("Left", ShortcutScope.AircheckScreen, "Reculer de 30 s (→ : avancer)"),
        new("Shift+Left", ShortcutScope.AircheckScreen, "Reculer de 5 min (Maj+→ : avancer)"),
        new("Ctrl+Left", ShortcutScope.AircheckScreen, "Reculer de 3 s (Ctrl+→ : avancer)"),
        new("Home", ShortcutScope.AircheckScreen, "Revenir au début de l'heure"),
        new("Alt+Up", ShortcutScope.AircheckScreen, "Heure précédente (écoutée depuis son début)"),
        new("Alt+Down", ShortcutScope.AircheckScreen, "Heure suivante"),
        new("Alt+Left", ShortcutScope.AircheckScreen, "Jour précédent"),
        new("Alt+Right", ShortcutScope.AircheckScreen, "Jour suivant"),
        new("I", ShortcutScope.AircheckScreen, "Début de l'extrait à la position d'écoute"),
        new("O", ShortcutScope.AircheckScreen, "Fin de l'extrait à la position d'écoute"),
        new("Ctrl+Shift+E", ShortcutScope.AircheckScreen, "Exporter l'extrait (un fichier sur ce poste, emplacement choisi)"),
        new("Ctrl+Shift+S", ShortcutScope.AircheckScreen, "Télécharger les heures cochées (une copie sur ce poste)"),
        new("Ctrl+A", ShortcutScope.AircheckScreen, "Cocher toutes les heures de la journée"),
        new("Ctrl+O", ShortcutScope.AircheckScreen, "Ouvrir le dossier des téléchargements"),
        new("F5", ShortcutScope.AircheckScreen, "Actualiser la liste"),
        new("F1", ShortcutScope.AircheckScreen, "Touches de l'écran (aide)"),
        new("Escape", ShortcutScope.AircheckScreen, "Fermer le volet des touches, sinon revenir à l'antenne (l'écoute s'arrête, les téléchargements continuent)"),

        // ---- Paramètres du poste, écran du nouveau poste (lot 4) : réglages de ce poste seulement ; ceux de la station sont dans
        //      l'administration web du serveur. Les sections se choisissent comme des onglets.
        new("Ctrl+S", ShortcutScope.PosteSettings, "Enregistrer les réglages du poste"),
        new("Alt+D1", ShortcutScope.PosteSettings, "Aller à la section n (1 Connexion … 8 Fichiers et diagnostic)"),
        new("Ctrl+PageDown", ShortcutScope.PosteSettings, "Section suivante"),
        new("Ctrl+PageUp", ShortcutScope.PosteSettings, "Section précédente"),
        new("Return", ShortcutScope.PosteSettings, "Raccourcis : changer la touche de la ligne choisie (la prochaine touche appuyée est retenue)"),
        new("F1", ShortcutScope.PosteSettings, "Touches de l'écran (aide)"),
        new("Escape", ShortcutScope.PosteSettings, "Abandonner la saisie en cours (touche à capturer, écoute de la console), sinon revenir à l'antenne (les modifications restent en attente)"),

        // ---- Aide, écran du nouveau poste (lot 4)
        new("Ctrl+F", ShortcutScope.Help, "Rechercher une touche ou une action, dans tous les écrans"),
        new("Ctrl+PageDown", ShortcutScope.Help, "Écran suivant de l'aide"),
        new("Ctrl+PageUp", ShortcutScope.Help, "Écran précédent de l'aide"),
        new("Escape", ShortcutScope.Help, "Effacer la recherche, sinon revenir à l'écran d'où l'aide a été ouverte"),

        // ---- Paramètres (SettingsWindow ; touches des comptes : seulement quand la section Comptes est affichée)
        new("Ctrl+S", ShortcutScope.Settings, "Enregistrer les réglages du poste (dans Comptes : le compte ouvert)"),
        new("Escape", ShortcutScope.Settings, "Abandonner la saisie en cours, sinon Annuler"),
        new("F1", ShortcutScope.Settings, "Aide des raccourcis"),
        new("Insert", ShortcutScope.Settings, "Ajouter un compte"),
        new("Delete", ShortcutScope.Settings, "Supprimer le compte (confirmation)"),
        new("F5", ShortcutScope.Settings, "Actualiser les comptes"),
        new("Return", ShortcutScope.Settings, "Enregistrer le compte ouvert"),

        // ---- Dialogues (DialogWindow)
        new("Return", ShortcutScope.Dialog, "Le choix sélectionné (le choix sûr d'une confirmation destructive)"),
        new("Escape", ShortcutScope.Dialog, "Le choix sûr (Annuler)"),
    };

    /// <summary>Touches d'une fenetre, dans l'ordre de l'inventaire (aide F1 par fenetre).</summary>
    public static IReadOnlyList<KeyUse> UsesIn(ShortcutScope scope) => Uses.Where(u => u.Scope == scope).ToList();

    /// <summary>Touches qui contredisent leur sens unique, relevees par le socle et a remettre a plat par les lots.</summary>
    public static IReadOnlyList<KeyUse> Contradictions() => Uses.Where(u => u.IsContradiction).ToList();
}
