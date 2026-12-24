using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Automation.Remote;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Settings;

/// <summary>Sections des Paramètres du poste, dans l'ordre de la navigation (Alt+1 a Alt+8).</summary>
public enum PosteSettingsPage { Connection, Updates, Audio, Voice, Shortcuts, Console, Appearance, Files }

/// <summary>Une section de la navigation des Paramètres : nom, icone, ce qu'elle regle, geste (Alt+n).</summary>
public sealed partial class PosteSettingsPageItem : ObservableObject
{
    public PosteSettingsPageItem(PosteSettingsPage page, string label, string iconKey, string summary)
    {
        Page = page;
        Label = label;
        IconKey = iconKey;
        Summary = summary;
        Gesture = ShortcutCatalog.Display($"Alt+D{(int)page + 1}");
    }

    public PosteSettingsPage Page { get; }
    public string Label { get; }
    public string IconKey { get; }
    public string Summary { get; }
    public string Gesture { get; }
    public string ToolTip => $"{Label} · {Summary} ({Gesture})";
    [ObservableProperty] private bool _isSelected;
}

/// <summary>Une ligne de la liste des raccourcis : le titre du groupe s'ecrit au-dessus de sa premiere ligne.</summary>
public sealed record ShortcutLine(ShortcutRowViewModel Row, string? GroupTitle)
{
    public bool HasGroupTitle => GroupTitle is not null;
}

/// <summary>
/// Ecran Paramètres du poste Avalonia (lot 4), en bas du rail et Ctrl+, : uniquement ce qui concerne <b>ce poste</b> — connexion au serveur,
/// mises a jour, sorties audio (antenne, pre-ecoute / PFL, cartwall), micro et voice tracking, raccourcis de l'antenne (consultation et
/// changement par capture a l'appui), console de studio (DHD), apparence et accessibilite, fichiers et diagnostic. Les reglages du serveur
/// (comptes, stations, sorties de diffusion, Stereo Tool) n'y sont pas : ils sont dans l'administration web du serveur (lien en bas de la
/// navigation). Compose <see cref="SettingsViewModel"/> (partage avec l'ancienne fenetre Windows ; ses sections « La station » ne sont pas portees ici)
/// et <see cref="ConsoleSettingsViewModel"/> ; un seul Enregistrer (Ctrl+S) pour tout le poste, « ● » tant que quelque chose attend.
/// </summary>
public sealed partial class PosteSettingsScreenViewModel : ScreenViewModel, IScreenKeyHandler
{
    private static readonly TimeSpan DirtyCheckPeriod = TimeSpan.FromMilliseconds(400);
    private readonly ClientConfig _config;
    private readonly IAudioDeviceCatalog _devices;
    private readonly ISettingsApplier _applier;
    private readonly IDialogService _dialogs;
    private readonly ConsoleService? _console;
    private readonly IFolderLauncher? _folders;
    private readonly StationSession _session;
    private readonly string _dataDir;
    private readonly Func<bool> _systemReducesMotion;
    private readonly AppUpdateService? _updates;
    private TimeSpan _sinceDirtyCheck;

    public PosteSettingsScreenViewModel(ClientConfig config, IAudioDeviceCatalog devices, ISettingsApplier applier, IDialogService dialogs, IUiClock clock,
        StationSession session, string dataDir, ConsoleService? console = null, IFolderLauncher? folders = null, Func<bool>? systemReducesMotion = null,
        Action<IReadOnlyDictionary<string, string>>? applyTheme = null, Func<DateTime>? utcNow = null, AppUpdateService? updates = null)
        : base("parametres", "Paramètres", "Icon.settings")
    {
        _updates = updates;
        _config = config;
        _devices = devices;
        _applier = applier;
        _dialogs = dialogs;
        _console = console;
        _folders = folders;
        _session = session;
        _dataDir = dataDir;
        _systemReducesMotion = systemReducesMotion ?? (() => false);
        ThemeDesigner = new ThemeDesignerViewModel(config, dialogs, applyTheme, utcNow);
        Pages = new[]
        {
            new PosteSettingsPageItem(PosteSettingsPage.Connection, "Connexion au serveur", "Icon.server", "adresse du serveur, nom du poste, certificat"),
            new PosteSettingsPageItem(PosteSettingsPage.Updates, "Mises à jour", "Icon.refresh-cw", "version du poste et flux des mises à jour"),
            new PosteSettingsPageItem(PosteSettingsPage.Audio, "Sorties audio", "Icon.volume-2", "antenne, pré-écoute (PFL), cartoucheur"),
            new PosteSettingsPageItem(PosteSettingsPage.Voice, "Micro et voice tracking", "Icon.mic", "entrée micro et canal, micro à l'antenne, traitement de la voix"),
            new PosteSettingsPageItem(PosteSettingsPage.Shortcuts, "Raccourcis", "Icon.keyboard", "touches de l'antenne, changées à l'appui"),
            new PosteSettingsPageItem(PosteSettingsPage.Console, "Console de studio", "Icon.sliders-horizontal", "table de mixage DHD : liaison, faders, touches, test"),
            new PosteSettingsPageItem(PosteSettingsPage.Appearance, "Apparence et accessibilité", "Icon.eye", "thème sur mesure, animations, lisibilité"),
            new PosteSettingsPageItem(PosteSettingsPage.Files, "Fichiers et diagnostic", "Icon.hard-drive", "cache, chemins de la médiathèque, journal"),
        };
        Pages[0].IsSelected = true;
        _settings = Build();
        clock.Tick += OnTick;
    }

    public IReadOnlyList<PosteSettingsPageItem> Pages { get; }
    public override bool AntennaKeysActive => false;

    /// <summary>Theme sur mesure (section Apparence) : hors du brouillon, un theme garde s'enregistre tout de suite.</summary>
    public ThemeDesignerViewModel ThemeDesigner { get; }

    /// <summary>Navigation de la coquille : Échap revient a l'antenne, « Toutes les touches » ouvre l'Aide.</summary>
    public Action<string>? Navigate { get; set; }
    /// <summary>Administration du serveur dans le navigateur (posee par la coquille) : les reglages de la station.</summary>
    public Action? OpenServerAdmin { get; set; }
    public bool CanOpenServerAdmin => _session.CanOpenAdmin && _session.ApiBase is not null;
    public string ServerAdminHint => CanOpenServerAdmin ? "Comptes, stations, sorties de diffusion, Stereo Tool : réglés sur le serveur, dans le navigateur."
        : _session.IsDemo ? "Comptes, stations, sorties de diffusion, Stereo Tool : réglés dans l'administration du serveur (indisponible en démonstration)."
        : "Comptes, stations, sorties de diffusion, Stereo Tool : réglés dans l'administration du serveur, avec le droit de le faire.";

    [RelayCommand]
    private void OpenAdmin() => OpenServerAdmin?.Invoke();

    // ------------------------------------------------------------------ ordre des stations (Connexion au serveur)

    /// <summary>
    /// Les stations du compte, dans l'ordre de ce poste (posees par la coquille d'un poste relie ; null en demonstration). Hors du brouillon : comme un theme garde, un rangement
    /// s'enregistre tout de suite, et la barre de titre le suit.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StationOrderHint))] private AntennaSwitcherViewModel? _stations;

    /// <summary>Ce que dit la section quand il n'y a rien a ranger, ou comment ranger.</summary>
    public string StationOrderHint => Stations is null
        ? "Relié à un serveur, ce poste range ici les stations de votre compte. En démonstration, il n'y en a qu'une."
        : !Stations.HasChoice ? "Une seule station sur ce compte : rien à ranger."
        : "Glissez une station, ou utilisez les flèches. La première est proposée à la connexion quand ce poste n'a pas de dernière station. Enregistré tout de suite, sur ce poste seulement.";

    // ------------------------------------------------------------------ brouillon (ViewModel partage)

    [ObservableProperty][NotifyPropertyChangedFor(nameof(Console), nameof(ShortcutLines))] private SettingsViewModel _settings;
    public ConsoleSettingsViewModel Console => Settings.Console;

    private SettingsViewModel Build()
    {
        var mapping = _console?.Mapping.Clone() ?? ConsoleMapping.Load(Path.Combine(_dataDir, "console.json"));
        mapping.StoragePath ??= Path.Combine(_dataDir, "console.json");
        var vm = new SettingsViewModel(_config, _devices, _applier, _dialogs, ShortcutCatalog.IsValidGesture, ClientVersion.Current, _updates, account: null,
            mapping, _console, serverAdmin: null, reservedGesture: Reserved);
        vm.PropertyChanged += (_, e) => { if (e.PropertyName is nameof(SettingsViewModel.Status) or nameof(SettingsViewModel.HasError)) OnPropertyChanged(nameof(StatusText)); };
        return vm;
    }

    partial void OnSettingsChanged(SettingsViewModel? oldValue, SettingsViewModel newValue)
    {
        oldValue?.Console.Dispose();
        CaptureRow = null;
        SelectedShortcut = null;
    }

    /// <summary>
    /// Gestes que le poste se reserve : Ctrl+K (palette de commandes), Ctrl+F1 (aide), les touches des carts (F1–F9, F11, Maj+F1–F12). L'action
    /// « Thème suivant » du poste actuel n'existe pas ici (un seul theme) : sa ligne n'est pas proposee.
    /// </summary>
    public static string? Reserved(ShortcutDefinition def, string gesture)
    {
        if (def.Key == "CycleSkin") return null;
        if (ShortcutCatalog.SameGesture(gesture, "Ctrl+K")) return $"Réservée au poste : {ShortcutCatalog.Display("Ctrl+K")} ouvre la palette de commandes";
        if (ShortcutCatalog.SameGesture(gesture, "Ctrl+F1")) return $"Réservée au poste : {ShortcutCatalog.Display("Ctrl+F1")} ouvre l'aide";
        if (ShortcutCatalog.FixedAntennaGestures.Any(f => ShortcutCatalog.SameGesture(f, gesture))) return $"Réservée aux carts : {ShortcutCatalog.Display(gesture)} déclenche un cart à l'antenne";
        return null;
    }

    /// <summary>Raccourcis proposes (sans « Thème suivant »), groupes comme l'aide : Antenne, Modes, Ligne de la playlist, Fenêtres et outils.</summary>
    public IReadOnlyList<ShortcutLine> ShortcutLines => Settings.ShortcutGroups
        .SelectMany(g => g.Rows.Where(r => r.Definition.Key != "CycleSkin").Select((r, i) => new ShortcutLine(r, i == 0 ? g.Title : null)))
        .ToList();

    [ObservableProperty] private ShortcutLine? _selectedShortcut;

    // ------------------------------------------------------------------ sections

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(PageTitle), nameof(PageSubtitle), nameof(IsConnection), nameof(IsUpdates), nameof(IsAudio), nameof(IsVoice), nameof(IsShortcuts), nameof(IsConsole), nameof(IsAppearance), nameof(IsFiles))]
    private PosteSettingsPage _selectedPage;

    partial void OnSelectedPageChanged(PosteSettingsPage value)
    {
        foreach (var p in Pages) p.IsSelected = p.Page == value;
        if (value != PosteSettingsPage.Shortcuts) CaptureRow = null;
    }

    public bool IsConnection => SelectedPage == PosteSettingsPage.Connection;
    public bool IsUpdates => SelectedPage == PosteSettingsPage.Updates;
    public bool IsAudio => SelectedPage == PosteSettingsPage.Audio;
    public bool IsVoice => SelectedPage == PosteSettingsPage.Voice;
    public bool IsShortcuts => SelectedPage == PosteSettingsPage.Shortcuts;
    public bool IsConsole => SelectedPage == PosteSettingsPage.Console;
    public bool IsAppearance => SelectedPage == PosteSettingsPage.Appearance;
    public bool IsFiles => SelectedPage == PosteSettingsPage.Files;
    public string PageTitle => Pages[(int)SelectedPage].Label;
    public string PageSubtitle => SelectedPage switch
    {
        PosteSettingsPage.Connection => "Le serveur d'antenne que ce poste rejoint à la connexion, et le nom sous lequel il s'annonce.",
        PosteSettingsPage.Updates => "Le poste se met à jour depuis le flux de son serveur ; aucune mise à jour pendant l'antenne.",
        PosteSettingsPage.Audio => "Une carte son par bus de ce poste, testée d'un bip. La pré-écoute (PFL) ne part jamais à l'antenne.",
        PosteSettingsPage.Voice => "L'entrée micro et son canal, le micro à l'antenne du studio local, le traitement de la voix (prises et antenne).",
        PosteSettingsPage.Shortcuts => $"Touches de l'antenne de ce poste. Les autres écrans gardent leurs touches (Aide, {ShortcutCatalog.Display("Ctrl+F1")}).",
        PosteSettingsPage.Console => "La table de mixage du studio reliée en réseau : ses faders et ses touches déclenchent les actions de l'antenne.",
        PosteSettingsPage.Appearance => "Le thème, le confort de lecture et le mouvement à l'écran, pour ce poste.",
        _ => "Accès direct aux fichiers de la médiathèque, cache local, journal du poste.",
    };

    [RelayCommand] private void SelectPage(PosteSettingsPageItem? page) { if (page is not null) SelectedPage = page.Page; }

    private void StepPage(int delta)
    {
        int n = Pages.Count;
        SelectedPage = (PosteSettingsPage)((((int)SelectedPage + delta) % n + n) % n);
    }

    // ------------------------------------------------------------------ connexion, mises a jour, apparence, fichiers

    /// <summary>En-tete : ce poste, et le rappel que rien ici ne change le serveur.</summary>
    public string PosteText => $"Ce poste « {_config.ClientName} » · rien ici ne change le serveur ni les autres postes";

    public string SessionText => _session.IsDemo
        ? "En ce moment : démonstration, aucun serveur relié. L'adresse ci-dessous sert à la prochaine connexion."
        : $"En ce moment : relié à {_session.ApiBase} · {_session.UserLabel}. Une nouvelle adresse sert à la prochaine connexion.";
    public string VersionText => $"Version installée : {ClientVersion.Current} · contrat d'API {Radio.Contracts.ContractVersion.Full}";
    public string UpdatesText => "Le serveur propose la version du poste qui va avec lui : elle se télécharge toute seule et s'applique à la sortie du poste, ou au redémarrage proposé sur l'écran de connexion, jamais pendant l'antenne.";
    public string SystemMotionText => _systemReducesMotion()
        ? "Le système demande déjà de réduire les animations : le poste n'en fait aucune."
        : "Le système autorise les animations : le poste en fait de courtes (survols, apparition des volets), jamais sur le chemin d'antenne.";
    public string SettingsDir => _dataDir;
    public bool IsAirHeld => _applier.IsAirHeld;

    [RelayCommand]
    private void OpenSettingsFolder()
    {
        if (_folders is null || !_folders.OpenFolder(_dataDir)) Settings.Status = $"Dossier impossible à ouvrir : {_dataDir}";
    }

    [RelayCommand]
    private void OpenCaptureFolder()
    {
        try { Directory.CreateDirectory(Console.CaptureDirectory); } catch (Exception) { }
        if (_folders is null || !_folders.OpenFolder(Console.CaptureDirectory)) Settings.Status = $"Dossier impossible à ouvrir : {Console.CaptureDirectory}";
    }

    [RelayCommand] private void ShowAllKeys() => Navigate?.Invoke("aide");

    // ------------------------------------------------------------------ enregistrer, annuler, garde

    [ObservableProperty][NotifyPropertyChangedFor(nameof(UnsavedText))] private bool _isDirty;
    public string UnsavedText => IsDirty ? "Réglages du poste non enregistrés" : "";
    /// <summary>Pied : l'etat du dernier enregistrement (ou l'erreur de validation).</summary>
    public string StatusText => Settings.Status;

    /// <summary>Recalcule « non enregistré » (badge « ● » du rail) ; appele sur l'horloge quand l'ecran est visible, et en le quittant.</summary>
    public void RefreshDirty()
    {
        IsDirty = Settings.IsDirty;
        Badge = IsDirty ? "●" : "";
        BadgeTone = "warning";
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        if (!IsActive) return;
        _sinceDirtyCheck += delta;
        if (_sinceDirtyCheck < DirtyCheckPeriod) return;
        _sinceDirtyCheck = TimeSpan.Zero;
        RefreshDirty();
    }

    public override void OnActivated() => RefreshDirty();

    public override void OnDeactivated()
    {
        CaptureRow = null;
        if (Console.IsLearning) Console.CancelLearnCommand.Execute(null);
        RefreshDirty();
    }

    /// <summary>Enregistrer (Ctrl+S) : valide, applique ce qui peut l'etre tout de suite, ecrit client.json et console.json du poste.</summary>
    [RelayCommand]
    private async Task SaveAsync()
    {
        CaptureRow = null;
        await Settings.ApplyCommand.ExecuteAsync(null);
        RefreshDirty();
        OnPropertyChanged(nameof(StatusText));
    }

    /// <summary>Annuler les modifications : confirmation dans la fenetre (rien n'est perdu sans le dire), puis le brouillon repart du poste.</summary>
    [RelayCommand]
    private async Task RevertAsync()
    {
        RefreshDirty();
        if (!IsDirty) return;
        if (!await _dialogs.ConfirmAsync("Abandonner les modifications de ce poste ?", "Les réglages changés depuis le dernier enregistrement reprennent leur valeur enregistrée.",
                "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition")) return;
        Settings = Build();
        RefreshDirty();
        Settings.Status = "Modifications abandonnées : les réglages enregistrés sont rétablis.";
    }

    /// <summary>Fermeture du poste avec des reglages non enregistres : confirmation qui le dit.</summary>
    public Task<bool> ConfirmDiscardAsync()
    {
        RefreshDirty();
        return !IsDirty ? Task.FromResult(true)
            : _dialogs.ConfirmAsync("Quitter sans enregistrer les paramètres ?", "Les réglages de ce poste changés depuis le dernier enregistrement seront perdus.",
                "Quitter sans enregistrer", ConfirmSeverity.Destructive, "Continuer l'édition");
    }

    // ------------------------------------------------------------------ capture d'une touche (Raccourcis)

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsCapturing), nameof(CaptureText))] private ShortcutRowViewModel? _captureRow;
    public bool IsCapturing => CaptureRow is not null;
    public string CaptureText => CaptureRow is { } r ? $"Appuyez sur la nouvelle touche pour « {r.Label} » ({ShortcutCatalog.Display("Escape")} : abandonner)" : "";

    /// <summary>« Changer » : la prochaine touche appuyee (avec ses modificateurs) devient le geste de la ligne.</summary>
    [RelayCommand]
    private void StartCapture(ShortcutRowViewModel? row)
    {
        if (row is null) return;
        CaptureRow = row;
        Settings.Status = "";
    }

    [RelayCommand] private void CancelCapture() => CaptureRow = null;

    /// <summary>Geste du fichier de reglages pour une touche appuyee (« Ctrl+Shift+D4 », « F7 ») ; null pour un modificateur seul.</summary>
    public static string? GestureOf(KeyChord chord)
    {
        if (chord.Key is "LeftCtrl" or "RightCtrl" or "LeftShift" or "RightShift" or "LeftAlt" or "RightAlt" or "LWin" or "RWin" or "None" or "") return null;
        var parts = new List<string>(4);
        if (chord.Has(KeyModifiers.Control)) parts.Add("Ctrl");
        if (chord.Has(KeyModifiers.Shift)) parts.Add("Shift");
        if (chord.Has(KeyModifiers.Alt)) parts.Add("Alt");
        parts.Add(chord.Key);
        return string.Join("+", parts);
    }

    private bool Capture(KeyChord chord)
    {
        if (CaptureRow is not { } row) return false;
        if (chord.Modifiers == KeyModifiers.None && ShortcutMap.Normalize(chord.Key) == "Escape") { CaptureRow = null; return true; }
        if (GestureOf(chord) is not { } gesture) return true; // modificateur seul : on attend la touche
        if (ShortcutCatalog.TryParseApplicable(gesture) is null)
        {
            Settings.Status = $"« {ShortcutCatalog.Display(gesture)} » seule n'est pas un raccourci (ce serait de la saisie) : ajoutez {ShortcutCatalog.CommandKeyName} ou {ShortcutCatalog.ModifierName(KeyModifiers.Alt)}, ou une touche de fonction.";
            return true;
        }
        row.Gesture = gesture;
        CaptureRow = null;
        Settings.Status = row.HasConflict ? $"« {row.Label} » : {row.Conflict}" : $"« {row.Label} » : {ShortcutCatalog.Display(gesture)} (à enregistrer).";
        RefreshDirty();
        return true;
    }

    // ------------------------------------------------------------------ touches (F1) et clavier

    [ObservableProperty] private bool _showKeys;
    [RelayCommand] private void ToggleKeys() => ShowKeys = !ShowKeys;
    public IReadOnlyList<KeyUse> Keys => ShortcutCatalog.UsesIn(ShortcutScope.PosteSettings);
    public string KeysTitle => "Touches · Paramètres";

    public bool HandleKey(KeyChord chord, bool inTextInput)
    {
        if (Capture(chord)) return true;
        var mods = chord.Modifiers;
        string key = ShortcutMap.Normalize(chord.Key);
        bool plain = mods == KeyModifiers.None, ctrl = mods == KeyModifiers.Control, alt = mods == KeyModifiers.Alt;
        if (ShowKeys && plain && key is "Escape" or "F1") { ShowKeys = false; return true; }
        if (plain && key == "F1") { ShowKeys = true; return true; }
        if (ctrl && key == "S") { _ = SaveAsync(); return true; }
        if (alt && key.Length == 2 && key[0] == 'D' && key[1] is >= '1' and <= '8') { SelectedPage = (PosteSettingsPage)(key[1] - '1'); return true; }
        if (ctrl && key == "PageDown") { StepPage(+1); return true; }
        if (ctrl && key == "PageUp") { StepPage(-1); return true; }
        if (inTextInput) return false;
        if (plain && key == "Return" && IsShortcuts && SelectedShortcut is { } line) { StartCapture(line.Row); return true; }
        if (plain && key == "Escape")
        {
            if (Console.IsLearning) { Console.CancelLearnCommand.Execute(null); return true; }
            Navigate?.Invoke("antenne");
            return true;
        }
        return false;
    }
}
