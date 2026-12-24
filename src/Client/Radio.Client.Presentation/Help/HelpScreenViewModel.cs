using System.Runtime.CompilerServices;
using System.Runtime.InteropServices;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.Help;

/// <summary>Une ligne de l'aide : geste ecrit (« Ctrl+Maj+G »), action, precision (« par défaut : Ctrl+1 ») ; ou un intertitre (onglet, ecran).</summary>
public sealed record HelpKeyRow(string Gesture, string Action, string Note = "", string? Header = null)
{
    public bool IsHeader => Header is not null;
    public bool IsKey => Header is null;
    public bool HasNote => Note.Length > 0;
}

/// <summary>Une section de l'aide (un ecran du poste) : titre, sous-titre, icone, touches ; ou « À propos ».</summary>
public sealed partial class HelpSection : ObservableObject
{
    public HelpSection(string key, string title, string subtitle, string iconKey, IReadOnlyList<HelpKeyRow> rows, bool isAbout = false, IReadOnlyList<string>? description = null)
    {
        Key = key;
        Title = title;
        Subtitle = subtitle;
        IconKey = iconKey;
        Rows = rows;
        IsAbout = isAbout;
        Description = description ?? Array.Empty<string>();
        int n = rows.Count(r => r.IsKey);
        CountText = isAbout ? "" : n.ToString(System.Globalization.CultureInfo.InvariantCulture);
    }

    public string Key { get; }
    public string Title { get; }
    public string Subtitle { get; }
    public string IconKey { get; }
    public IReadOnlyList<HelpKeyRow> Rows { get; }
    public bool IsAbout { get; }
    /// <summary>Ce que fait l'ecran, en quelques paragraphes, avant ses touches (ecrans dont l'usage ne se devine pas).</summary>
    public IReadOnlyList<string> Description { get; }
    public bool HasDescription => Description.Count > 0;
    public string CountText { get; }
    [ObservableProperty] private bool _isSelected;
}

/// <summary>Resultats d'une recherche, groupes par section.</summary>
public sealed record HelpResultGroup(string Title, IReadOnlyList<HelpKeyRow> Rows);

/// <summary>Une bibliotheque ou une ressource tierce embarquee par le poste, et sa licence.</summary>
public sealed record ThirdPartyLicense(string Name, string Version, string License, string Use);

/// <summary>
/// Ecran Aide du poste Avalonia (lot 4), en bas du rail et Ctrl+F1 (sur l'ecran courant) : les touches de chaque ecran du poste, tirees du
/// catalogue unique (<see cref="ShortcutCatalog.UsesIn"/>, comme le volet F1 des editeurs), avec les gestes de l'antenne tels que ce poste les a
/// regles, le sens commun de chaque touche (regle T6), une recherche dans tous les ecrans (accents et casse ignores) et « À propos » (version
/// du poste, contrat d'API, serveur relie, licences tierces). Quelques lignes du catalogue partage disent autre chose dans ce poste (Ctrl+K
/// y ouvre la palette : il n'y a qu'un theme) : elles sont recrites ici, pas dans le catalogue du poste actuel.
/// </summary>
public sealed partial class HelpScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    private readonly StationSession _session;
    private readonly IFolderLauncher? _folders;
    private readonly Func<IReadOnlyDictionary<string, string>> _gestures;
    private Task? _serverInfo;

    public HelpScreenViewModel(StationSession session, Func<IReadOnlyDictionary<string, string>> gestures, IFolderLauncher? folders = null)
        : base("aide", "Aide", "Icon.info")
    {
        _session = session;
        _gestures = gestures;
        _folders = folders;
        _sections = BuildSections();
        _selected = _sections[0];
        _selected.IsSelected = true;
        ServerText = session.IsDemo ? "Démonstration : aucun serveur relié." : "Serveur : lecture de sa version…";
    }

    public override bool AntennaKeysActive => false;

    /// <summary>Navigation de la coquille : Échap revient a l'ecran d'origine.</summary>
    public Action<string>? Navigate { get; set; }
    /// <summary>Ecran d'ou l'aide a ete ouverte (Échap y revient) ; « antenne » par defaut.</summary>
    public string ReturnTo { get; private set; } = "antenne";

    private IReadOnlyList<HelpSection> _sections;
    public IReadOnlyList<HelpSection> Sections => _sections;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsAboutShown), nameof(IsKeysShown))] private HelpSection _selected;

    partial void OnSelectedChanged(HelpSection value)
    {
        foreach (var s in Sections) s.IsSelected = ReferenceEquals(s, value);
        if (value.IsAbout) _ = EnsureServerInfoAsync();
    }

    [RelayCommand] private void Select(HelpSection? section) { if (section is not null) { Query = ""; Selected = section; } }

    public bool IsSearching => Query.Trim().Length > 0;
    public bool IsAboutShown => !IsSearching && Selected.IsAbout;
    public bool IsKeysShown => !IsSearching && !Selected.IsAbout;

    /// <summary>Ouvre l'aide sur la section d'un ecran (Ctrl+F1 depuis cet ecran) ; les gestes de l'antenne sont relus (Parametres a pu les changer).</summary>
    public void ShowFor(string? screenKey)
    {
        if (screenKey is { Length: > 0 } k && k != Key) ReturnTo = k;
        _sections = BuildSections();
        OnPropertyChanged(nameof(Sections));
        string section = screenKey switch
        {
            "programmation" => "programmation",
            "mediatheque" => "mediatheque",
            "cartoucheur" => "cartoucheur",
            "cue" or "mix" or "voicetrack" => "editeurs",
            "piges" => "piges",
            "parametres" => "parametres",
            "aide" => Selected.Key,
            _ => "antenne",
        };
        Query = "";
        Selected = Sections.FirstOrDefault(s => s.Key == section) ?? Sections[0];
    }

    // ------------------------------------------------------------------ sections (catalogue)

    private IReadOnlyList<HelpSection> BuildSections()
    {
        static IEnumerable<HelpKeyRow> Uses(ShortcutScope scope, string? header = null)
        {
            if (header is not null) yield return new HelpKeyRow("", "", Header: header);
            foreach (var u in ShortcutCatalog.UsesIn(scope)) yield return new HelpKeyRow(u.Display, u.ActionText);
        }
        return new[]
        {
            new HelpSection("antenne", "Antenne", $"Touches modifiables dans Paramètres › Raccourcis ; les carts gardent F1 à F9, F11 (volet de gauche) et {ShortcutCatalog.Display("Shift+F1")} à {ShortcutCatalog.Display("Shift+F12")} (volet de droite).", "Icon.radio-tower", AntennaRows(),
                description: AntenneDescription()),
            new HelpSection("cartoucheur", "Cartoucheur", "Les carts en grand, détachables vers le second écran ; leurs touches valent ici et sur l'Antenne.", "Icon.layout-grid", CartwallRows(),
                description: CartwallDescription()),
            new HelpSection("programmation", "Programmation", "Touches communes aux sept onglets, puis celles de chaque onglet et du dialogue Générer.", "Icon.calendar-clock",
                Uses(ShortcutScope.Programming, "Tous les onglets").Concat(Uses(ShortcutScope.Log, "LOG")).Concat(Uses(ShortcutScope.Grid, "GRILLE"))
                    .Concat(Uses(ShortcutScope.Clocks, "HORLOGES")).Concat(Uses(ShortcutScope.Sequences, "SÉQUENCES")).Concat(Uses(ShortcutScope.Rules, "RÈGLES"))
                    .Concat(Uses(ShortcutScope.Campaigns, "CAMPAGNES")).Concat(Uses(ShortcutScope.VoiceTracks, "VOICE TRACK")).Concat(Uses(ShortcutScope.Generate, "Générer / Régénérer")).ToList(),
                description: ProgrammingDescription()),
            new HelpSection("mediatheque", "Médiathèque", "La liste, la recherche, les ajouts et la fiche d'un élément.", "Icon.library-big",
                Uses(ShortcutScope.MediaLibrary).Concat(Uses(ShortcutScope.MediaDetail, "Fiche d'un élément")).ToList()),
            new HelpSection("editeurs", "Cue · Mix · Voice track", $"Écrans d'écoute : Espace écoute, les flèches calent ({ShortcutCatalog.ModifierName(KeyModifiers.Shift)} ×10, {ShortcutCatalog.CommandKeyName} ÷10).", "Icon.audio-waveform",
                Uses(ShortcutScope.CueEditor, "Éditeur de cue").Concat(Uses(ShortcutScope.MixEditor, "Éditeur de mix")).Concat(Uses(ShortcutScope.VoiceTrack, "Voice track entre deux éléments"))
                    .Concat(Uses(ShortcutScope.VoiceOver, "Voice track pendant un élément")).ToList()),
            new HelpSection("piges", "Piges", "Écoute au casque (jamais à l'antenne), extrait, téléchargements.", "Icon.archive", Uses(ShortcutScope.AircheckScreen).ToList()),
            new HelpSection("parametres", "Paramètres", "Réglages de ce poste ; ceux de la station sont dans l'administration du serveur.", "Icon.settings", Uses(ShortcutScope.PosteSettings).ToList()),
            new HelpSection("partout", "Partout et dialogues", "Ce qui vaut sur tous les écrans, dans les dialogues et dans cette aide.", "Icon.command", EverywhereRows()),
            new HelpSection("sens", "Sens des touches", "Une touche garde ce sens dans tous les écrans ; un écran peut ne pas s'en servir, jamais lui en donner un autre.", "Icon.keyboard",
                ShortcutCatalog.Meanings.Select(m => new HelpKeyRow(m.Display, PosteMeaning(m))).ToList()),
            new HelpSection("apropos", "À propos", "Version du poste, contrat avec le serveur, licences tierces.", "Icon.info", Array.Empty<HelpKeyRow>(), isAbout: true),
        };
    }

    /// <summary>Le Cartoucheur en quelques phrases (Aide › Cartoucheur).</summary>
    public static IReadOnlyList<string> CartwallDescription() => new[]
    {
        "Deux volets côte à côte : la page 1 à gauche, la page 2 à droite. Chacun a ses onglets de pages ; choisir dans l'un la page de l'autre échange les deux. Une station d'une seule page la montre sur toute la largeur.",
        "Remplir une case : cliquez une case vide et cherchez un élément, ou glissez une ligne de la Médiathèque jusqu'à Cartoucheur sur le rail, puis sur la case. Plusieurs lignes remplissent les cases vides qui suivent.",
        "Remplacer ou retirer : clic droit sur la case. Un cart qui joue se change une fois arrêté. Tout s'enregistre tout de suite, pour tous les postes de la station ; il faut le droit « Modifier le cartwall », le mode AUTO n'y change rien.",
        "Jouer : un clic, ou sa touche, écrite sur la case ; un second appui l'arrête en fondu. SOLO : un cart coupe le précédent. MIX : ils se superposent. Le choix s'enregistre aussi.",
    };

    /// <summary>L'ecran Antenne en quelques phrases (Aide › Antenne), au-dessus de ses touches ; les gestes suivent le systeme.</summary>
    public static IReadOnlyList<string> AntenneDescription() => new[]
    {
        "À droite, en haut : les alertes écrites, quand il y en a, puis la prochaine heure fixe (le temps qui reste avant elle, son heure, l'écart projeté : coupure ou trou). Dessous, les actions de la playlist en toutes lettres : Heure suivante, Heures… (vider, charger une heure), Recycler (une ligne jouée), Retirer joués.",
        $"Le cartoucheur est un écran à part (rail, {ShortcutCatalog.Display("Ctrl+U")}), détachable vers le second écran. Ses touches restent actives ici : F1 à F9 et F11 jouent le volet de gauche, {ShortcutCatalog.Display("Shift+F1")} à {ShortcutCatalog.Display("Shift+F12")} celui de droite. Un cart qui joue s'écrit dans la bande d'état, sur tous les écrans.",
        "Les decks : en haut, celui qui est à l'antenne, le repère principal — le grand reste (ambre sous 10 s, rouge sous 3 s), le titre, l'heure de fin et la progression ; « RIEN À L'ANTENNE » quand rien ne joue. Dessous, l'autre deck : le suivant prêt, avec sa durée, son départ prévu et son intro. Les places suivent les rôles, pas les lettres : quand A et B alternent, le grand compteur reste en haut.",
        "À gauche, sur toute la hauteur, la playlist de l'heure : heure, nature, titre et artiste, intro, durée, fin (repliée sur les écrans étroits, la ligne suivante en donne l'heure) et état. Sa barre garde ce qui vaut pour la ligne choisie : PFL, jouer ensuite, ON, monter, descendre, retirer ; le clic droit a tout le reste.",
        "Volume d'écoute : le curseur à côté du bouton PFL règle ce qu'on entend au casque, tout de suite et sans couper l'écoute. Il ne touche ni l'antenne ni le gain des éléments. La pré-écoute a son réglage, l'éditeur de cue et l'éditeur de mix ont le leur ; ce poste les garde d'une session à l'autre. Une seule écoute à la fois au casque : en lancer une arrête la précédente. Le voice track et le bip de test s'entendent à 100 %.",
        $"Micro à l'antenne (studio local) : le bouton MICRO, à côté des modes, ouvre ou ferme le micro ({ShortcutCatalog.Display("Ctrl+Shift+M")}) ; ouvert, il devient le voyant rouge « MICRO OUVERT » avec son vumètre. Le micro part sur la sortie du player A, jamais sur le casque (PFL). En LIVE, PAUSE fige la musique et ouvre le micro : on n'entend plus que lui ; REPRENDRE relance la musique et ne referme le micro que si c'est la pause qui l'avait ouvert. Refusé en AUTO, comme le transport (passer en AUTO referme le micro). Relié à un serveur qui joue l'antenne, le bouton est grisé : le micro passe par la console. En démonstration, le micro est simulé. Micro, canal, traitement et niveau : Paramètres › Micro et voice tracking.",
    };

    /// <summary>
    /// La Programmation en quelques phrases (Aide › Programmation), au-dessus de ses touches : les voix preparees a l'avance (onglet VOICE TRACK,
    /// contrat 1.13), dont l'usage ne se devine pas ; les gestes suivent le systeme.
    /// </summary>
    public static IReadOnlyList<string> ProgrammingDescription() => new[]
    {
        "Sept onglets dans l'ordre du métier : LOG (la journée heure par heure), GRILLE, HORLOGES, SÉQUENCES, RÈGLES, CAMPAGNES, puis VOICE TRACK. Un compte qui ne peut rien modifier ici n'a que VOICE TRACK ; un onglet qu'il peut lire sans le modifier le dit dans un bandeau.",
        "Voix préparées à l'avance : la programmation place des créneaux « Voice track » dans les horloges (libellé, durée prévue, liste principale seulement). Chaque heure générée porte alors un emplacement « VOICE TRACK À ENREGISTRER », à remplir à l'avance depuis l'onglet VOICE TRACK, ou depuis le LOG (« Enregistrer la voix »).",
        $"VOICE TRACK liste les voix de la période (1 à 7 jours), groupées par heure : heure prévue, libellé, état, qui et quand, durée, et « fin de A → début de B ». Entrée ouvre l'écran Voice track entre A et B ; sur une voix déjà enregistrée, c'est la réenregistrer (elle se cale sur la fin de A d'avant la prise). {ShortcutCatalog.Display("Ctrl+Return")} enregistre la suite : après chaque validation, la voix suivante s'ouvre, avec « 3 / 12 », Passer et Arrêter la suite. Suppr vide une voix, {ShortcutCatalog.Display("Ctrl+P")} l'écoute au casque.",
        "Une heure chargée dans la playlist d'antenne, commencée ou passée est en lecture seule : sa voix se pose dans la playlist. Un emplacement encore vide quand l'heure est chargée est retiré : rien ne passe à sa place, et un incident le signale.",
    };

    /// <summary>Touches de l'antenne avec les gestes de ce poste (« par défaut : … » quand ils different), carts resumes, ecarts du nouveau poste recrits.</summary>
    private List<HelpKeyRow> AntennaRows()
    {
        var gestures = _gestures();
        var rows = new List<HelpKeyRow>();
        foreach (var use in ShortcutCatalog.UsesIn(ShortcutScope.Antenna))
        {
            if (ShortcutCatalog.SameGesture(use.Gesture, "F1")) { rows.Add(new HelpKeyRow("F1 à F9, F11", "Cartoucheur, volet de gauche : cases 1 à 9 et 11", "F10 et F12 restent FADE et STOP")); continue; }
            if (ShortcutCatalog.SameGesture(use.Gesture, "Shift+F1")) { rows.Add(new HelpKeyRow(ShortcutCatalog.Display("Shift+F1") + " à " + ShortcutCatalog.Display("Shift+F12"), "Cartoucheur, volet de droite : cases 1 à 12", "une station d'une seule page : ses cases 13 à 24")); continue; }
            if (ShortcutCatalog.SameGesture(use.Gesture, "F2") || ShortcutCatalog.SameGesture(use.Gesture, "F5")) continue;
            // Le tiroir du cartwall est celui de l'ancien client Windows : le poste n'en a pas.
            if (ShortcutCatalog.SameGesture(use.Gesture, "Escape")) continue;
            if (ShortcutCatalog.SameGesture(use.Gesture, "Ctrl+K")) { rows.Add(new HelpKeyRow(use.Display, "Palette de commandes : toutes les actions et leurs raccourcis")); continue; }
            if (ShortcutCatalog.SameGesture(use.Gesture, "Ctrl+F1")) { rows.Add(new HelpKeyRow(use.Display, "Aide : cet écran, ouvert sur les touches de l'écran courant")); continue; }
            var def = ShortcutCatalog.All.FirstOrDefault(d => ShortcutCatalog.SameGesture(d.DefaultGesture, use.Gesture));
            if (def is null) { rows.Add(new HelpKeyRow(use.Display, use.ActionText)); continue; }
            string effective = gestures.TryGetValue(def.Key, out var g) && !string.IsNullOrWhiteSpace(g) ? g : def.DefaultGesture;
            bool remapped = !ShortcutCatalog.SameGesture(effective, def.DefaultGesture);
            rows.Add(new HelpKeyRow(ShortcutCatalog.Display(effective), use.ActionText, remapped ? "par défaut : " + ShortcutCatalog.Display(def.DefaultGesture) : ""));
        }
        return rows;
    }

    private static List<HelpKeyRow> CartwallRows() => new()
    {
        new("F1 à F9, F11", "Volet de gauche : cases 1 à 9 et 11", "F10 et F12 restent FADE et STOP"),
        new(ShortcutCatalog.Display("Shift+F1") + " à " + ShortcutCatalog.Display("Shift+F12"), "Volet de droite : cases 1 à 12", "une station d'une seule page : ses cases 13 à 24"),
        new(ShortcutCatalog.Display("Up") + " " + ShortcutCatalog.Display("Down") + ", " + ShortcutCatalog.Display("Return"), "Choisir un son : la ligne, puis la placer sur la case", ""),
        new(ShortcutCatalog.Display("Escape"), "Fermer le choix d'un son", ""),
    };

    private static List<HelpKeyRow> EverywhereRows()
    {
        var rows = new List<HelpKeyRow>
        {
            new("", "", Header: "Sur tous les écrans"),
            new(ShortcutCatalog.Display("Ctrl+K"), "Palette de commandes : toutes les actions et leurs raccourcis"),
            new(ShortcutCatalog.Display("Ctrl+F1"), "Aide : cet écran, sur les touches de l'écran courant"),
            new(ShortcutCatalog.Display("Ctrl+OemComma"), "Paramètres du poste"),
            new("F10", "FADE : fondu de l'élément à l'antenne (sans effet en AUTO)"),
            new("F12", "STOP : arrêt de l'antenne (sans effet en AUTO ; fin de la prise dans le voice track)"),
            new(ShortcutCatalog.Display("Ctrl+D1") + " " + ShortcutCatalog.Display("Ctrl+D2") + " " + ShortcutCatalog.Display("Ctrl+D3"), "Modes AUTO, ASSIST, LIVE"),
            new("", "", Header: "Dialogues"),
        };
        rows.AddRange(ShortcutCatalog.UsesIn(ShortcutScope.Dialog).Select(u => new HelpKeyRow(u.Display, u.ActionText)));
        rows.Add(new HelpKeyRow("", "", Header: "Cette aide"));
        rows.AddRange(ShortcutCatalog.UsesIn(ShortcutScope.Help).Select(u => new HelpKeyRow(u.Display, u.ActionText)));
        return rows;
    }

    /// <summary>Sens d'une touche tel que dans ce poste : Ctrl+K y ouvre la palette (un seul theme).</summary>
    public static string PosteMeaning(KeyMeaning m)
        => ShortcutCatalog.SameGesture(m.Gesture, "Ctrl+K") ? "Palette de commandes (le poste actuel y change de thème ; ce poste n'en a qu'un)." : m.MeaningText;

    // ------------------------------------------------------------------ recherche

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsSearching), nameof(IsAboutShown), nameof(IsKeysShown), nameof(Results), nameof(ResultText), nameof(HasNoResult))]
    private string _query = "";

    /// <summary>Touches de toutes les sections qui contiennent chaque mot cherche (geste, action, precision ; accents et casse ignores).</summary>
    public IReadOnlyList<HelpResultGroup> Results
    {
        get
        {
            var words = CommandPaletteViewModel.Fold(Query).Split(' ', StringSplitOptions.RemoveEmptyEntries);
            if (words.Length == 0) return Array.Empty<HelpResultGroup>();
            var groups = new List<HelpResultGroup>();
            foreach (var s in Sections.Where(s => !s.IsAbout))
            {
                var found = new List<HelpKeyRow>();
                string? header = null;
                foreach (var r in s.Rows)
                {
                    if (r.IsHeader) { header = r.Header; continue; }
                    string text = CommandPaletteViewModel.Fold($"{r.Gesture} {r.Action} {r.Note} {header} {s.Title}");
                    if (words.All(w => text.Contains(w, StringComparison.Ordinal))) found.Add(header is null ? r : r with { Note = r.Note.Length > 0 ? $"{header} · {r.Note}" : header });
                }
                if (found.Count > 0) groups.Add(new HelpResultGroup(s.Title, found));
            }
            return groups;
        }
    }

    public int ResultCount => Results.Sum(g => g.Rows.Count);
    public string ResultText => !IsSearching ? "" : ResultCount switch { 0 => $"Aucune touche ne correspond à « {Query.Trim()} »", 1 => "1 touche", var n => $"{n} touches" };
    public bool HasNoResult => IsSearching && ResultCount == 0;

    /// <summary>La vue donne le focus au champ de recherche (Ctrl+F).</summary>
    public event Action? FocusSearchRequested;

    // ------------------------------------------------------------------ a propos

    public string ProductName => "Radio Playout";
    public string AppVersion => ClientVersion.Current;
    public string VersionText => $"Poste d'antenne {ClientVersion.Current}";
    public string ContractText => $"Contrat d'API du poste : {ContractVersion.Full}";
    [ObservableProperty] private string _serverText;
    public string PlatformText => $"{RuntimeInformation.OSDescription.Trim()} · {RuntimeInformation.ProcessArchitecture} · .NET {Environment.Version}{(RuntimeFeature.IsDynamicCodeSupported ? "" : " · exécutable natif (AOT)")}";
    public string SettingsDirText => $"Réglages de ce poste : {ClientFolders.SettingsDir}";
    public string LicensesFolder => LicensesFolderFor(AppContext.BaseDirectory);

    /// <summary>
    /// Dossier des textes de licence : a cote de l'executable, sauf dans l'application macOS signee, ou Contents/MacOS ne doit contenir que du code
    /// (la signature et la notarisation refusent un .txt) : tools/package-macos.sh les range dans Contents/Resources/Licences.
    /// </summary>
    internal static string LicensesFolderFor(string baseDirectory)
    {
        var bundled = Path.GetFullPath(Path.Combine(baseDirectory, "..", "Resources", "Licences"));
        return Directory.Exists(bundled) ? bundled : baseDirectory;
    }

    public static readonly IReadOnlyList<ThirdPartyLicense> Licenses = new ThirdPartyLicense[]
    {
        new("Avalonia", "11.3.22", "MIT", "interface du poste"),
        new("Avalonia.Controls.DataGrid", "11.3.13", "MIT", "grille de la médiathèque"),
        new("SkiaSharp, HarfBuzzSharp", "avec Avalonia", "MIT", "dessin et texte"),
        new("CommunityToolkit.Mvvm", "8.3.2", "MIT", "ViewModels"),
        new("Microsoft.Extensions.DependencyInjection", "8.0.1", "MIT", "composition du poste"),
        new(".NET", "8", "MIT", "environnement d'exécution"),
        new("miniaudio", "0.11.26", "domaine public ou MIT-0", "sorties et micro (WASAPI, Core Audio) par la bibliothèque radioaudio (LICENSE-miniaudio.txt)"),
        new("NAudio", "2.2.1", "MIT", "ASIO et décodeur de secours sous Windows"),
        new("Inter", "4.1", "SIL OFL 1.1", "police de l'interface (OFL-Inter.txt)"),
        new("JetBrains Mono", "2.304", "SIL OFL 1.1", "chiffres à chasse fixe (OFL-JetBrainsMono.txt)"),
        new("Lucide", "icônes", "ISC", "icônes (LICENSE-Lucide.txt)"),
        new("FFmpeg", "outil séparé", "LGPL 2.1 ou ultérieure (GPL selon la construction)", "décodage, lancé à part, jamais lié au poste"),
    };

    private Task EnsureServerInfoAsync() => _serverInfo ??= LoadServerInfoAsync();

    private async Task LoadServerInfoAsync()
    {
        if (_session.IsDemo || _session.ServerInfo is not { } read) { ServerText = _session.IsDemo ? "Démonstration : aucun serveur relié." : "Serveur : version inconnue."; return; }
        try
        {
            var info = await read(CancellationToken.None);
            bool sameMajor = info.Contract.Split('.')[0] == ContractVersion.Full.Split('.')[0];
            ServerText = $"Serveur {info.Version} · contrat {info.Contract}{(sameMajor ? "" : " · INCOMPATIBLE avec ce poste")} · {_session.ApiBase}";
        }
        catch (Exception ex) { ServerText = "Serveur : version illisible (" + ex.Message + ")"; _serverInfo = null; }
    }

    [ObservableProperty] private string _aboutStatus = "";

    /// <summary>Les textes des licences (OFL-Inter.txt, OFL-JetBrainsMono.txt, LICENSE-Lucide.txt, LICENSE-miniaudio.txt) : voir <see cref="LicensesFolderFor"/>.</summary>
    [RelayCommand]
    private void OpenLicensesFolder()
        => AboutStatus = _folders is not null && _folders.OpenFolder(LicensesFolder) ? "" : $"Dossier impossible à ouvrir : {LicensesFolder}";

    // ------------------------------------------------------------------ clavier

    public override void OnActivated() { if (Selected.IsAbout) _ = EnsureServerInfoAsync(); }

    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        var mods = chord.Modifiers;
        string key = ShortcutMap.Normalize(chord.Key);
        bool plain = mods == KeyModifiers.None, ctrl = mods == KeyModifiers.Control;
        if (ctrl && key == "F") { FocusSearchRequested?.Invoke(); return true; }
        if (ctrl && key is "PageDown" or "PageUp")
        {
            int n = Sections.Count, i = Sections.ToList().IndexOf(Selected);
            Query = "";
            Selected = Sections[((i + (key == "PageDown" ? 1 : -1)) % n + n) % n];
            return true;
        }
        if (plain && key == "Escape")
        {
            if (IsSearching) { Query = ""; return true; }
            Navigate?.Invoke(ReturnTo);
            return true;
        }
        if (plain && key == "F1") return true; // deja dans l'aide
        return false;
    }
}
