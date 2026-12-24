using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Abstractions;
using Radio.Contracts;
using Radio.Client.Core;
using Radio.Client.Presentation.Airchecks;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Help;
using Radio.Client.Presentation.Settings;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Session;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Shell;

/// <summary>Une entree du rail de navigation : ecran interne, ou lien externe (Administration dans le navigateur).</summary>
public sealed partial class NavigationItem : ObservableObject
{
    public NavigationItem(string key, string label, string iconKey, string gesture, ScreenViewModel? screen, bool isExternal = false)
    {
        Key = key;
        Label = label;
        IconKey = iconKey;
        _gesture = gesture;
        Screen = screen;
        IsExternal = isExternal;
    }

    public string Key { get; }
    public string Label { get; }
    public string IconKey { get; }
    /// <summary>Raccourci ecrit (« Ctrl+M ») ; vide sans raccourci. Suit les raccourcis du poste (Parametres › Raccourcis).</summary>
    [ObservableProperty] private string _gesture;
    public ScreenViewModel? Screen { get; }
    /// <summary>Ouvre une page du navigateur (icone « lien externe ») au lieu d'un ecran.</summary>
    public bool IsExternal { get; }

    /// <summary>Commande du rail (naviguer, ou ouvrir le navigateur) ; parametre : <see cref="Key"/>.</summary>
    public System.Windows.Input.ICommand? Command { get; internal set; }

    [ObservableProperty] private bool _isSelected;
    [ObservableProperty] private bool _isEnabled = true;
    /// <summary>Premiere entree d'un groupe (editeurs, administration) : un filet la separe des precedentes.</summary>
    public bool IsGroupStart { get; init; }
    /// <summary>Infobulle : le raccourci, ou pourquoi l'entree est inactive.</summary>
    [ObservableProperty] private string _toolTip = "";

    /// <summary>L'ecran s'affiche dans sa propre fenetre (petite icone sur le rail ; le clic amene cette fenetre devant).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DetachLabel))] private bool _isDetached;
    /// <summary>Tout ecran du rail se detache, sauf les editeurs : ils s'ouvrent sur un element et reviennent d'ou ils viennent.</summary>
    public bool CanDetach => Screen is not null and not EditorScreenViewModel && !IsExternal;
    public string DetachLabel => IsDetached ? "Ramener dans la fenêtre principale" : "Détacher vers le second écran";
    /// <summary>Clic droit sur le rail : detacher ou ramener ; parametre : <see cref="Key"/>.</summary>
    public System.Windows.Input.ICommand? DetachCommand { get; internal set; }
}

/// <summary>
/// Coquille du nouveau poste : barre de titre (station, mode, horloge, liaison), rail de navigation, ecran courant, bande d'etat, palette de
/// commandes (Ctrl+K), bandeaux et dialogues. Construite sur une <see cref="StationSession"/> (demonstration ou serveur) ; aucune logique
/// d'antenne ici : elle est dans <see cref="MainViewModel"/>. Les demandes d'ouverture de fenetre du ViewModel d'antenne (mediatheque,
/// programmation, piges…) deviennent des navigations ; ce qui n'existe pas encore dans le nouveau poste le dit par un bandeau.
/// </summary>
public sealed partial class ShellViewModel : ObservableObject
{
    private readonly IBrowserLauncher _browser;
    private readonly Dictionary<string, NavigationItem> _nav = new();
    private readonly IDialogService _dialogService;
    internal IDialogService DialogService => _dialogService;
    private IReadOnlyDictionary<string, string> _gestures;

    public ShellViewModel(StationSession session, IUiClock clock, ToastService toasts, DialogHostViewModel dialogs, IBrowserLauncher browser,
        IReadOnlyDictionary<string, string>? gestureOverrides = null, ShellOptions? options = null)
    {
        Session = session;
        Toasts = toasts;
        Dialogs = dialogs;
        _browser = browser;
        options ??= new ShellOptions();
        var dialogService = options.Dialogs ?? new HostDialogService(dialogs);
        string? dataDir = options.DataDir;
        string settingsDir = dataDir ?? ClientFolders.SettingsDir;
        var config = options.Config ?? ClientConfig.Load(Path.Combine(settingsDir, "client.json"));
        // Volumes d'ecoute : avant les ecrans qui les montrent.
        session.Listening = new ListenVolumesViewModel(session.Studio?.Listen ?? new ListenVolumes(), config, clock);
        Status = new StatusBandViewModel(Main, session.IsDemo);
        // Antenne absente du serveur (contrat 1.15) : l'etat vide de l'ecran Antenne nomme la station et, pour un administrateur relie, ouvre
        // la page Stations de l'administration.
        Antenne = new AntenneScreenViewModel(Main, clock)
        {
            StationCode = session.IsDemo ? "" : session.StationCode,
            OpenServerAdmin = session.CanOpenAdmin && session.ApiBase is not null ? OpenAdminStations : null,
            PflVolume = session.Listening.Pfl,
        };
        Cartwall = new CartwallScreenViewModel(Main.Cartwall) { OpenLibrary = () => Navigate("mediatheque") };
        // Refus et resultats des gestes du cartoucheur, quel que soit l'ecran : un bandeau, jamais un silence.
        Main.Cartwall.Notify = (message, severity, detail) => Toasts.Show(message, severity, detail);
        Library = new MediaLibraryScreenViewModel(session, clock, dialogService,
            MediaBrowserSettings.Load(dataDir is null ? null : Path.Combine(dataDir, "media-browser.json")), options.Files, options.Clipboard);
        CueEditor = new CueEditorScreenViewModel(session, clock, dialogService, CueEditorSettings.Load(dataDir is null ? null : Path.Combine(dataDir, "cue-editor.json"))) { Navigate = k => Navigate(k) };
        MixEditor = new MixEditorScreenViewModel(session, clock, dialogService) { Navigate = k => Navigate(k) };
        VoiceTrack = new VoiceTrackScreenViewModel(session, clock, dialogService, options.Files) { Navigate = k => Navigate(k) };
        Programming = new ProgrammingScreenViewModel(session, clock, dialogService) { Navigate = k => Navigate(k) };
        Programming.OpenVoiceTrack = OpenLogVoiceTrackAsync;
        Programming.OpenSlotRecording = OpenSlotRecordingAsync;
        // Fiche demandee depuis le volet Médiathèque du LOG (double-clic, F2) : l'ecran Médiathèque s'ouvre sur elle.
        Programming.OpenMediaSheet = id =>
        {
            Navigate("mediatheque");
            _ = Library.OpenSheetAsync(id);
        };
        _dialogService = dialogService;
        _gestures = ShortcutCatalog.Resolve(gestureOverrides);
        _shortcuts = ShortcutMap.ForAntenna(Main, _gestures, withThemeCycle: false);

        // Lot 4 : Piges, Paramètres du poste, Aide.
        IAircheckListenSource listen = session.IsDemo
            ? new DemoAircheckListenSource(Path.Combine(settingsDir, "demo-media"))
            : new CachedAircheckListenSource(session.Airchecks, Path.Combine(settingsDir, "cache", "piges"));
        Airchecks = new AircheckScreenViewModel(session, clock, dialogService, listen, session.Studio?.PflAudition, options.Folders,
            Path.Combine(settingsDir, "airchecks.json"))
        { Navigate = k => Navigate(k), OpenServerAdmin = OpenAdmin };
        var applier = new PosteSettingsApplier(() => session.HoldsAir(), options.AudioOutputs, ApplyShortcuts, () => session.Studio?.VoiceSettingsChanged(), options.ApplyMotion,
            next => session.Main.Microphone?.Apply(next.Microphone, next.VoiceTracking));
        Settings = new PosteSettingsScreenViewModel(config, options.Devices ?? new EmptyAudioDeviceCatalog(), applier, dialogService, clock, session, settingsDir,
            options.Console, options.Folders, options.SystemReducesMotion, options.ApplyTheme, options.UtcNow, options.Updates)
        { Navigate = k => Navigate(k), OpenServerAdmin = OpenAdmin };
        Help = new HelpScreenViewModel(session, () => _gestures, options.Folders) { Navigate = k => Navigate(k) };
        if (options.Console is { } console) BindConsole(console, options.Log);

        AddNav(new NavigationItem("antenne", "Antenne", "Icon.radio-tower", "", Antenne));
        AddNav(new NavigationItem("cartoucheur", "Cartoucheur", "Icon.layout-grid", "", Cartwall));
        AddNav(new NavigationItem("programmation", "Programmation", "Icon.calendar-clock", "", Programming));
        AddNav(new NavigationItem("mediatheque", "Médiathèque", "Icon.library-big", "", Library));
        AddNav(new NavigationItem("piges", "Piges", "Icon.archive", "", Airchecks));
        // Editeurs : ouverts sur un element (playlist, mediatheque) ; sans element, un etat vide dit comment les ouvrir.
        AddNav(new NavigationItem("cue", "Cue", "Icon.audio-waveform", "", CueEditor) { IsGroupStart = true });
        AddNav(new NavigationItem("mix", "Mix", "Icon.blend", "", MixEditor));
        AddNav(new NavigationItem("voicetrack", "Voice track", "Icon.mic", "", VoiceTrack));
        var admin = AddNav(new NavigationItem("administration", "Administration", "Icon.shield-check", "", null, isExternal: true) { IsGroupStart = true });
        admin.IsEnabled = session.CanOpenAdmin && session.ApiBase is not null;
        // Droits changes pendant la session (contrat 1.21) : ce qui decide a l'instant du geste suit, et on le dit. Le son et la session ne bougent pas.
        session.AccessChanged += () =>
        {
            admin.IsEnabled = session.CanOpenAdmin && session.ApiBase is not null;
            Antenne.OpenServerAdmin = session.CanOpenAdmin && session.ApiBase is not null ? OpenAdminStations : null;
            Main.Cartwall.CanPrepare = session.Can(Perm.CartwallModifier);
            Airchecks.Airchecks.MayDownload = session.Can(Perm.PigesTelecharger);
            Toasts.Show("Les droits de votre compte ont changé", Severity.Info, "Ce que vous ne pouvez plus faire se grise ou est refusé, avec sa raison. Le son et la session continuent.");
        };
        // Bas du rail : ce qui concerne le poste lui-meme (comme les reglages et l'aide d'une application de bureau).
        AddNav(new NavigationItem("parametres", "Paramètres", "Icon.settings", "", Settings), utility: true);
        AddNav(new NavigationItem("aide", "Aide", "Icon.info", ShortcutCatalog.Display("Ctrl+F1"), Help), utility: true);
        RefreshNavigationText();

        if (options.Antenna is { } antenna)
        {
            Antenna = new AntennaSwitcherViewModel(this, session, antenna, clock, config);
            session.Own((IDisposable)Antenna);
            // Paramètres › Connexion au serveur range les memes stations que la barre de titre.
            Settings.Stations = Antenna;
        }
        BindReconnection(options.Updates, clock, options.UtcNow);
        BuildPalette();
        // Le cartwall passe a deux volets (ou revient a un seul) quand ses pages arrivent : le nom des touches de cart suit (palette, aide).
        _cartPanes = Main.Cartwall.HasTwoPanes;
        Main.Cartwall.PropertyChanged += (_, e) =>
        {
            if (e.PropertyName != nameof(CartwallViewModel.HasTwoPanes) || Main.Cartwall.HasTwoPanes == _cartPanes) return;
            _cartPanes = Main.Cartwall.HasTwoPanes;
            ApplyShortcuts(_gestures);
        };
        Main.PropertyChanged += OnMainChanged;
        Main.MediaBrowserRequested += () => Navigate("mediatheque");
        Main.LogEditorRequested += () => Navigate("programmation");
        Main.AirchecksRequested += () => Navigate("piges");
        Main.SettingsRequested += () => Navigate("parametres");
        Main.CartwallRequested += () => Navigate("cartoucheur");
        Main.CueEditorRequested += id => _ = OpenCueEditorAsync(Session.Cues, id);
        // Ctrl+E depuis l'Antenne : les reperes de la ligne, enregistres sur la ligne ; la mediatheque seulement sur demande.
        Main.LineCueEditorRequested += line => _ = OpenCueEditorAsync(new PlaylistLineCueStore(Main, line, Session.Cues, Session.MediaCues), line.Id);
        Library.CueEditorRequested += id => _ = OpenCueEditorAsync(Session.MediaCues, id);
        Main.MixEditorRequested += (p, n) => _ = OpenMixEditorAsync(p, n);
        Main.VoiceTrackRequested += (p, n) => _ = OpenVoiceTrackAsync(p, n);
        Main.VoiceOverRequested += h => _ = OpenVoiceOverAsync(h);
        Navigate("antenne");
    }

    public AircheckScreenViewModel Airchecks { get; }
    public PosteSettingsScreenViewModel Settings { get; }
    public HelpScreenViewModel Help { get; }
    public MediaLibraryScreenViewModel Library { get; }
    public CueEditorScreenViewModel CueEditor { get; }
    public MixEditorScreenViewModel MixEditor { get; }
    public VoiceTrackScreenViewModel VoiceTrack { get; }
    public ProgrammingScreenViewModel Programming { get; }

    /// <summary>Ecran courant (cle et titre) : l'editeur ouvert y reviendra a sa fermeture.</summary>
    private (string? Key, string? Title) Origin() => CurrentScreen is EditorScreenViewModel or null ? (null, null) : (CurrentScreen.Key, CurrentScreen.Title);

    /// <summary>Editeur de cue sur un element (magasin des lignes ou des medias) ; l'ecran s'affiche, l'antenne continue.</summary>
    public async Task OpenCueEditorAsync(ICueStore store, long id)
    {
        var (key, title) = Origin();
        Navigate("cue");
        await CueEditor.OpenAsync(store, id, key, title);
    }

    public async Task OpenMixEditorAsync(PlaylistItemViewModel previous, PlaylistItemViewModel next)
    {
        var (key, title) = Origin();
        Navigate("mix");
        await MixEditor.OpenAsync(previous, next, key, title);
    }

    public async Task OpenVoiceTrackAsync(PlaylistItemViewModel? previous, PlaylistItemViewModel? next)
    {
        var (key, title) = Origin();
        if (VoiceTrack.IsBusyWithTake) { Navigate("voicetrack"); Toasts.Show("Une prise est déjà en cours", Severity.Info, "Validez-la ou abandonnez-la avant d'en commencer une autre."); return; }
        if (await VoiceTrack.OpenBetweenAsync(previous, next, key, title)) Navigate("voicetrack");
    }

    public async Task OpenVoiceOverAsync(PlaylistItemViewModel host)
    {
        var (key, title) = Origin();
        if (VoiceTrack.IsBusyWithTake) { Navigate("voicetrack"); Toasts.Show("Une prise est déjà en cours", Severity.Info, "Validez-la ou abandonnez-la avant d'en commencer une autre."); return; }
        if (await VoiceTrack.OpenOverAsync(host, key, title)) Navigate("voicetrack");
    }

    /// <summary>
    /// Voice track dans une heure planifiee (Programmation › LOG : avant, apres ou pendant une ligne) : l'ecran Voice track s'ouvre sur la ligne,
    /// la validation modifie l'heure, Fermer revient a la Programmation. Une prise deja en cours est ramenee a l'ecran (une prise a la fois).
    /// </summary>
    public async Task<bool> OpenLogVoiceTrackAsync(LogVoiceTrackRequest request, Action<LogHourDto, string> applied, Action<string>? failed)
    {
        var (key, title) = Origin();
        if (VoiceTrack.IsBusyWithTake) { Navigate("voicetrack"); Toasts.Show("Une prise est déjà en cours", Severity.Info, "Validez-la ou abandonnez-la avant d'en commencer une autre."); return false; }
        if (!await VoiceTrack.OpenLogAsync(request, applied, failed, key, title)) return false;
        Navigate("voicetrack");
        return true;
    }

    /// <summary>
    /// Voix d'un emplacement prevu par l'horloge (Programmation › VOICE TRACK ou LOG, contrat 1.13) : l'ecran Voice track s'ouvre sur une voix,
    /// ou sur la suite (la voix suivante apres chaque validation) ; Fermer revient a la Programmation, le bilan d'une suite s'ecrit en bandeau.
    /// </summary>
    public async Task<bool> OpenSlotRecordingAsync(VoiceSlotRecording recording)
    {
        var (key, title) = Origin();
        if (VoiceTrack.IsBusyWithTake) { Navigate("voicetrack"); Toasts.Show("Une prise est déjà en cours", Severity.Info, "Validez-la ou abandonnez-la avant d'en commencer une autre."); return false; }
        var wrapped = recording with
        {
            Failed = reason => { recording.Failed?.Invoke(reason); Toasts.Show("Voice track impossible", Severity.Warning, reason); },
            Finished = summary => { recording.Finished?.Invoke(summary); Toasts.Show(summary, Severity.Info); },
        };
        if (!await VoiceTrack.OpenSlotAsync(wrapped, key, title)) return false;
        Navigate("voicetrack");
        return true;
    }

    /// <summary>Hors de l'ecran Antenne, la barre de titre garde ce qui est a l'antenne et son reste (l'antenne ne se perd jamais de vue).</summary>
    public bool ShowOnAirStrip => CurrentScreen is not null && !ReferenceEquals(CurrentScreen, Antenne) && IsOnAir;

    /// <summary>Quelque chose est a l'antenne, sur une antenne que le serveur tient (rappel des barres de titre).</summary>
    public bool IsOnAir => Main.HasCurrent && !Main.IsAirNotHosted;

    partial void OnCurrentScreenChanged(ScreenViewModel? value)
    {
        OnPropertyChanged(nameof(ShowOnAirStrip));
        OnPropertyChanged(nameof(CanDetachCurrent));
    }

    public StationSession Session { get; }
    public MainViewModel Main => Session.Main;
    public ToastService Toasts { get; }
    public DialogHostViewModel Dialogs { get; }
    public StatusBandViewModel Status { get; }
    public CommandPaletteViewModel Palette { get; } = new();
    /// <summary>Changer de station et de mode depuis la barre de titre ; null en demonstration.</summary>
    public AntennaSwitcherViewModel? Antenna { get; }
    public AntenneScreenViewModel Antenne { get; }
    public CartwallScreenViewModel Cartwall { get; }
    public ObservableCollection<NavigationItem> Navigation { get; } = new();
    /// <summary>Bas du rail : Paramètres du poste et Aide.</summary>
    public ObservableCollection<NavigationItem> UtilityNavigation { get; } = new();

    /// <summary>Raccourcis clavier de l'antenne (le client les branche sur la fenetre, voir docs/ux/poste-avalonia.md) ; refaits quand Parametres les change.</summary>
    [ObservableProperty] private IReadOnlyList<ShortcutBinding> _shortcuts;

    /// <summary>Gestes effectifs du poste (cle du catalogue → geste), tels qu'enregistres dans Parametres › Raccourcis.</summary>
    public IReadOnlyDictionary<string, string> Gestures => _gestures;

    /// <summary>Le cartwall montrait deux volets au dernier calcul des raccourcis.</summary>
    private bool _cartPanes;

    /// <summary>
    /// Nouveaux raccourcis de l'antenne (Parametres › Raccourcis, enregistres) : le clavier, la palette, le rail et l'aide les suivent tout de
    /// suite, sans relancer le poste.
    /// </summary>
    public void ApplyShortcuts(IReadOnlyDictionary<string, string> gestures)
    {
        _gestures = gestures;
        Shortcuts = ShortcutMap.ForAntenna(Main, gestures, withThemeCycle: false);
        Main.MicKeyGesture = Shortcuts.FirstOrDefault(s => ReferenceEquals(s.Command, Main.ToggleMicKeyCommand))?.Gesture ?? ShortcutCatalog.All.First(d => d.Key == "Microphone").DefaultGesture;
        RefreshNavigationText();
        Palette.Clear();
        BuildPalette();
    }

    private string G(string key) => Shortcuts.FirstOrDefault(s => ReferenceEquals(s.Command, ShortcutCatalog.Bind(Main, key)?.Command))?.Display ?? "";

    /// <summary>Gestes et infobulles du rail, d'apres les raccourcis effectifs.</summary>
    private void RefreshNavigationText()
    {
        foreach (var n in Navigation.Concat(UtilityNavigation))
        {
            n.Gesture = n.Key switch
            {
                "programmation" => G("LogEditor"),
                "mediatheque" => G("MediaBrowser"),
                "piges" => G("Airchecks"),
                "cue" => G("CueEditor"),
                "mix" => G("MixEditor"),
                "voicetrack" => G("VoiceTrack"),
                "parametres" => G("Settings"),
                "cartoucheur" => G("Cartwall"),
                _ => n.Gesture,
            };
            n.ToolTip = n.Key switch
            {
                "cue" => $"Éditeur de cue ({n.Gesture} sur une ligne de la playlist ou de la médiathèque)",
                "mix" => $"Éditeur de mix ({n.Gesture} : la transition entre la ligne choisie et la suivante)",
                "voicetrack" => $"Voice track ({n.Gesture} : entre la ligne choisie et la suivante ; pendant une ligne par son menu)",
                "parametres" => $"Paramètres de ce poste ({n.Gesture}) : connexion, audio, micro, raccourcis, console, apparence",
                "aide" => $"Aide : les touches de chaque écran, à propos ({n.Gesture} : sur l'écran courant)",
                "cartoucheur" => $"Cartoucheur ({n.Gesture}) : remplir et jouer les carts en grand, détachable. F1 à F9, F11 et {ShortcutCatalog.Display("Shift+F1")} à {ShortcutCatalog.Display("Shift+F12")} jouent aussi depuis l'Antenne",
                "administration" => !Session.CanOpenAdmin ? "Votre compte n'a rien à y régler : les droits s'accordent dans l'administration web"
                    : Session.ApiBase is null ? "Administration : disponible quand le poste est relié à un serveur (pas en démonstration)"
                    : $"Ouvre {AdminUri} dans le navigateur",
                _ => n.Gesture.Length > 0 ? $"{n.Label} ({n.Gesture})" : n.Label,
            };
        }
    }

    /// <summary>Ctrl+F1 : l'Aide, ouverte sur les touches de l'ecran courant (Échap y revient).</summary>
    [RelayCommand]
    public void OpenHelp() => OpenHelpFor(CurrentScreen);

    /// <summary>L'Aide, ouverte sur les touches de cet ecran (celui de la fenetre detachee d'ou vient le Ctrl+F1).</summary>
    public void OpenHelpFor(ScreenViewModel? screen)
    {
        Help.ShowFor(screen?.Key);
        Navigate("aide");
    }

    // ------------------------------------------------------------------ console de studio (DHD)

    private void BindConsole(ConsoleService console, Action<string>? log)
    {
        // Les regles agissent sur l'antenne de ce poste par ses commandes ; la puce CONSOLE de la bande d'etat suit la liaison (ADR-0038).
        console.Actions = new MainViewModelConsoleActions(Main, Session.ServerTrigger, log ?? (_ => { }));
        console.IsStationOpen = () => true;
        void Sync()
        {
            Main.ConsoleLabel = console.IsConfigured ? console.StatusLabel : null;
            Main.ConsoleConnected = console.IsConnected;
            Main.ConsoleTooltip = console.Tooltip;
        }
        console.PropertyChanged += (_, _) => Sync();
        Sync();
    }

    // ------------------------------------------------------------------ fermeture du poste

    /// <summary>
    /// Avant de demander s'il y a des modifications (fermeture) : la saisie d'une heure en cours dans l'onglet HORLOGES s'applique, pour que la
    /// confirmation la compte et la nomme. Rend la raison d'un refus (la saisie n'a pas ete appliquee) ; null sinon.
    /// </summary>
    public string? ApplyPendingInput() => Programming.Clocks.ApplyPendingInput();

    /// <summary>Quelque chose serait perdu ou interrompu a la fermeture : programmation ou parametres non enregistres, telechargements de piges.</summary>
    public bool NeedsCloseConfirmation
    {
        get
        {
            Settings.RefreshDirty();
            return Programming.HasUnsavedChanges || Settings.IsDirty || Airchecks.HasActiveDownloads;
        }
    }

    /// <summary>
    /// Fermeture du poste : une confirmation dans la fenetre par chose qui serait perdue (« Continuer l'édition » a le focus et ramene a
    /// l'ecran concerne). Vrai si le poste peut se fermer.
    /// </summary>
    public async Task<bool> ConfirmCloseAsync()
    {
        if (Programming.HasUnsavedChanges && !await Programming.ConfirmDiscardAllAsync())
        {
            Navigate("programmation");
            Programming.ShowUnsavedCommand.Execute(null);
            return false;
        }
        if (!await Settings.ConfirmDiscardAsync()) { Navigate("parametres"); return false; }
        if (Airchecks.HasActiveDownloads)
        {
            if (!await _dialogService.ConfirmAsync("Fermer le poste et annuler les téléchargements de piges ?",
                    "Les téléchargements en cours ou en attente s'arrêtent ; les fichiers partiels restent sur le poste et reprennent au prochain téléchargement.",
                    "Fermer et annuler", ConfirmSeverity.Normal, "Continuer les téléchargements"))
            {
                Navigate("piges");
                return false;
            }
            Airchecks.Airchecks.CancelAllDownloadsCommand.Execute(null);
        }
        return true;
    }

    [ObservableProperty] private ScreenViewModel? _currentScreen;

    // ------------------------------------------------------------------ barre de titre

    public bool IsDemo => Session.IsDemo;
    /// <summary>Indication permanente du mode démonstration (barre de titre).</summary>
    public string DemoLabel => "MODE DÉMONSTRATION";
    public string DemoDetail => "Aucun serveur relié : l'antenne est simulée sur ce poste, rien n'est diffusé. Pré-écoute et cartoucheur jouent les sons de démonstration.";
    public string UserLabel => Session.UserLabel;
    /// <summary>Le compte sans son role (barre de titre etroite ; le role reste dans l'infobulle).</summary>
    public string UserName => Session.UserName;

    /// <summary>Etat de la liaison ecrit dans la barre de titre (« DÉMONSTRATION », « SERVEUR OK · CHIFFRÉ », « SERVEUR PERDU »).</summary>
    public string ConnectionLabel => IsDemo ? "SANS SERVEUR" : Main.ServerLabel;
    public Severity ConnectionSeverity => IsDemo ? Severity.Info
        : IsAirNotHostedOnly && StationHostingText.SeverityOf(Main.AirHostingState) == Severity.Error ? Severity.Error
        : Main.IsServerChipAlert ? Severity.Warning : Severity.Ok;
    /// <summary>Antenne absente du serveur (contrat 1.15) : l'icone de l'etat (le serveur repond), pas celle d'une liaison coupee.</summary>
    public string ConnectionIconKey => IsDemo ? "Icon.cloud-off" : IsAirNotHostedOnly ? StationHostingText.IconOf(Main.AirHostingState) : Main.IsServerChipAlert ? "Icon.wifi-off" : "Icon.wifi";
    /// <summary>Infobulle de l'etat de la liaison : l'antenne absente du serveur et sa raison, sinon le detail technique.</summary>
    public string ConnectionDetail => !IsDemo && IsAirNotHostedOnly ? Main.AirHostingDetail : Main.TechnicalDetail;
    /// <summary>
    /// Barre de titre sous 1900 px : quand tout va bien, la liaison se dit par son icone seule (la bande d'etat ecrit « TECHNIQUE OK », l'infobulle le detail) ; toute
    /// alerte, et une liaison non chiffree, gardent leur libelle.
    /// </summary>
    public bool IsConnectionQuiet => !IsDemo && !Main.IsServerChipAlert && Main.ServerEncrypted != false;
    private bool IsAirNotHostedOnly => Main.IsAirNotHosted && Main.ServerConnected && !Main.IsSessionExpired;

    public Uri? AdminUri => Session.ApiBase is { } b ? new Uri(b, "/admin/") : null;

    private NavigationItem AddNav(NavigationItem item, bool utility = false)
    {
        item.Command = item.IsExternal ? OpenAdminCommand : NavigateCommand;
        item.DetachCommand = ToggleDetachCommand;
        (utility ? UtilityNavigation : Navigation).Add(item);
        _nav[item.Key] = item;
        return item;
    }

    /// <summary>Ecran par cle (« antenne », « mediatheque »…) ; Administration ouvre le navigateur.</summary>
    [RelayCommand]
    public void Navigate(string? key)
    {
        if (key is null || !_nav.TryGetValue(key, out var item)) return;
        if (item.IsExternal) { OpenAdmin(); return; }
        if (item.Screen is null) return;
        // Un ecran detache reste dans sa fenetre : elle passe devant (ScreenFocusRequested).
        if (!item.IsDetached && !ReferenceEquals(CurrentScreen, item.Screen)) ShowInMainWindow(item);
        ScreenFocusRequested?.Invoke(item.Screen);
    }

    /// <summary>Administration : {API}/admin/ dans le navigateur, si le compte a de quoi y faire, poste relie.</summary>
    [RelayCommand]
    public void OpenAdmin()
    {
        if (!Session.CanOpenAdmin) { Toasts.Show("Votre compte n'a rien à régler dans l'administration", Severity.Warning); return; }
        if (AdminUri is not { } uri) { Toasts.Show("Administration indisponible en démonstration", Severity.Info, "Elle s'ouvre dans le navigateur quand le poste est relié à un serveur."); return; }
        if (!_browser.Open(uri)) Toasts.Show("Navigateur introuvable", Severity.Warning, uri.ToString());
    }

    /// <summary>Page Stations de l'administration ({API}/admin/stations : démarrer, réessayer une station) ; poste relie.</summary>
    public void OpenAdminStations()
    {
        if (!Session.CanOpenAdmin || AdminUri is not { } admin) { OpenAdmin(); return; }
        var uri = new Uri(admin, "stations");
        if (!_browser.Open(uri)) Toasts.Show("Navigateur introuvable", Severity.Warning, uri.ToString());
    }


    private void OnMainChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(MainViewModel.LastInfo):
                // Derniere information du ViewModel d'antenne (refus, verrou AUTO, action faite) : un bandeau, jamais une boite de dialogue.
                if (!string.IsNullOrWhiteSpace(Main.LastInfo)) Toasts.Show(Main.LastInfo, SeverityOf(Main.LastInfo));
                break;
            case nameof(MainViewModel.HasCurrent):
                OnPropertyChanged(nameof(ShowOnAirStrip));
                OnPropertyChanged(nameof(IsOnAir));
                break;
            case nameof(MainViewModel.IsSessionExpired):
                OnPropertyChanged(nameof(ShowSessionExpiredBanner));
                OnPropertyChanged(nameof(ShowCodeDueBanner));
                break;
            case nameof(MainViewModel.ServerLabel):
            case nameof(MainViewModel.IsServerChipAlert):
            case nameof(MainViewModel.AirHostingState):
            case nameof(MainViewModel.AirHostingReason):
            case nameof(MainViewModel.TechnicalDetail):
                OnPropertyChanged(nameof(ConnectionLabel));
                OnPropertyChanged(nameof(ConnectionSeverity));
                OnPropertyChanged(nameof(ConnectionIconKey));
                OnPropertyChanged(nameof(ConnectionDetail));
                OnPropertyChanged(nameof(IsConnectionQuiet));
                OnPropertyChanged(nameof(ShowOnAirStrip));
                OnPropertyChanged(nameof(IsOnAir));
                break;
            case nameof(MainViewModel.ServerEncrypted):
                OnPropertyChanged(nameof(IsConnectionQuiet));
                break;
        }
    }

    /// <summary>Gravite d'une derniere information : le verrou AUTO et les refus en ambre, le reste en information.</summary>
    public static Severity SeverityOf(string info)
    {
        if (info == TransportLock.Hint) return Severity.Warning;
        string f = CommandPaletteViewModel.Fold(info);
        return f.Contains("impossible") || f.Contains("refus") || f.Contains("injoignable") || f.Contains("introuvable") || f.Contains("indisponible")
            // gardes de l'edition en direct : une ligne qui part, une heure fixe
            || f.Contains("ne peut plus") || f.Contains("ne se deplace pas") || f.Contains("plus rien ne peut") || f.Contains("ne remonte pas") ? Severity.Warning : Severity.Info;
    }

    // ------------------------------------------------------------------ palette de commandes

    private void BuildPalette()
    {
        string? Locked() => Main.IsTransportLocked ? TransportLock.Hint : null;
        foreach (var n in Navigation.Concat(UtilityNavigation).Where(n => !n.IsExternal))
            Palette.Register(new PaletteCommand($"Aller à : {n.Label}", "Navigation", n.Gesture, n.IconKey, NavigateCommand, n.Key, n.Key switch
            {
                "parametres" => "écran ouvrir réglages options préférences poste audio micro raccourcis console",
                "aide" => "écran ouvrir touches raccourcis clavier à propos version licences",
                "piges" => "écran ouvrir enregistrement écouter télécharger extrait",
                "cartoucheur" => "écran ouvrir cartwall carts jingles remplir second écran",
                _ => "écran ouvrir",
            }));
        if (_nav.TryGetValue("administration", out var admin))
            Palette.Register(new PaletteCommand("Ouvrir l'administration (navigateur)", "Navigation", "", admin.IconKey, OpenAdminCommand, null, "admin comptes serveur web"));
        Palette.Register(new PaletteCommand("Détacher cet écran vers le second écran", "Navigation", "", "Icon.monitor", DetachCurrentCommand, null, "fenêtre séparer moniteur écran double déplacer"));
        // Toujours accessible, depuis n'importe quel ecran : le retour au theme d'origine (ADR-0050).
        Palette.Register(new PaletteCommand("Revenir au thème d'origine", "Navigation", "", "Icon.eye", Settings.ThemeDesigner.UseOriginCommand, null, "theme couleurs apparence defaut retablir sombre"));
        if (Antenna is { } antenna)
        {
            foreach (var chip in antenna.All.Where(c => !c.IsCurrent))
                Palette.Register(new PaletteCommand($"Passer sur la station {chip.Name}", "Navigation", "", "Icon.radio", chip.Open, null, $"station antenne changer {chip.Code}"));
            if (antenna.HasChoice)
                Palette.Register(new PaletteCommand("Changer l'ordre des stations", "Navigation", "", "Icon.list-start", antenna.OpenOrderSettingsCommand, null,
                    "stations ordre ranger trier préférée première favori barre de titre"));
            if (antenna.CanChooseMode)
            {
                Palette.Register(new PaletteCommand("Passer en studio local", "Navigation", "", "Icon.radio-tower", antenna.UseStudioCommand, null, "mode prendre antenne carte son poste"));
                Palette.Register(new PaletteCommand("Passer en télécommande", "Navigation", "", "Icon.radio-tower", antenna.UseRemoteCommand, null, "mode rendre antenne serveur"));
            }
            if (antenna.CanSignOut)
                Palette.Register(new PaletteCommand("Se déconnecter", "Navigation", "", "Icon.log-out", antenna.SignOutCommand, null, "déconnexion quitter session compte changer fermer oublier rester connecté"));
        }
        if (Session.EnterCode is not null)
            Palette.Register(new PaletteCommand("Saisir le code de votre téléphone", "Navigation", "", "Icon.key-round", EnterCodeCommand, null, "code téléphone appli sécurité double authentification totp"));
        foreach (var s in Shortcuts.Where(s => s.Section != ShortcutMap.SectionCarts))
        {
            string icon = s.Label switch
            {
                "PLAY NEXT" => "Icon.skip-forward",
                "FADE" => "Icon.trending-down",
                "STOP" => "Icon.square",
                "ON (jouer maintenant)" => "Icon.circle-play",
                "PFL (pré-écoute)" => "Icon.headphones",
                "MICRO (ouvrir ou fermer)" => "Icon.mic",
                "Mode AUTO" or "Mode ASSIST" or "Mode LIVE" => "Icon.gauge",
                "Retirer" => "Icon.trash-2",
                "Recycler" => "Icon.repeat",
                "Monter la ligne" => "Icon.arrow-up",
                "Descendre la ligne" => "Icon.arrow-down",
                "Jouer ensuite" => "Icon.corner-down-right",
                "Médiathèque" => "Icon.library-big",
                "Programmation" => "Icon.calendar-clock",
                "Piges" => "Icon.archive",
                "Paramètres" => "Icon.settings",
                "Voice track" => "Icon.mic",
                "Éditeur de cue" => "Icon.audio-waveform",
                "Éditeur de mix" => "Icon.blend",
                _ => "Icon.command",
            };
            Palette.Register(new PaletteCommand(s.Label, s.Section, s.Display, icon, s.Command, s.Parameter, ReferenceEquals(s.Command, Main.ToggleMicKeyCommand) ? "micro voix parler pause" : null,
                s.IsTransport || ReferenceEquals(s.Command, Main.ToggleMicKeyCommand) ? Locked : null));
        }
        Palette.Register(new PaletteCommand("PAUSE / REPRENDRE l'antenne", ShortcutMap.SectionTransport, "", "Icon.pause", Main.TogglePauseCommand, null, "pause reprise", Locked));
        Palette.Register(new PaletteCommand("Arrêter tous les carts", ShortcutMap.SectionCarts, "", "Icon.square", Main.Cartwall.StopAllCommand, null, "cartoucheur cartwall stop"));
        Palette.Register(new PaletteCommand("Cartoucheur : mode SOLO", ShortcutMap.SectionCarts, "", "Icon.layout-grid", Main.Cartwall.SetSoloCommand));
        Palette.Register(new PaletteCommand("Cartoucheur : mode MIX", ShortcutMap.SectionCarts, "", "Icon.layout-grid", Main.Cartwall.SetMixCommand));
        foreach (var s in Shortcuts.Where(s => s.Section == ShortcutMap.SectionCarts))
            Palette.Register(new PaletteCommand($"Déclencher le {s.Label.ToLowerInvariant()}", ShortcutMap.SectionCarts, s.Display, "Icon.zap", s.Command, s.Parameter, "cart jingle"));
        Palette.Register(new PaletteCommand("Retirer les éléments joués", ShortcutMap.SectionPlaylist, "", "Icon.list", Main.ClearPlayedCommand, null, "nettoyer historique"));
        Palette.Register(new PaletteCommand("Vider la playlist (ce qui reste à venir)", ShortcutMap.SectionPlaylist, "", "Icon.trash-2", Main.ClearPendingCommand, null, "effacer"));
        Palette.Register(new PaletteCommand("Charger l'heure suivante", ShortcutMap.SectionPlaylist, "", "Icon.calendar-clock", Main.LoadNextHourCommand, null, "log heure"));

        // Editeurs (lot 2) : les variantes du voice track sur la ligne choisie de la playlist.
        const string editors = "Éditeurs";
        Palette.Register(new PaletteCommand("Voice track entre la ligne choisie et la suivante", editors, "", "Icon.mic", Main.OpenVoiceTrackBetweenCommand, null, "vt voix prise enregistrer"));
        Palette.Register(new PaletteCommand("Voice track avant la ligne choisie", editors, "", "Icon.mic", Main.OpenVoiceTrackBeforeCommand, null, "vt voix prise"));
        Palette.Register(new PaletteCommand("Voice track après la ligne choisie", editors, "", "Icon.mic", Main.OpenVoiceTrackAfterCommand, null, "vt voix prise"));
        Palette.Register(new PaletteCommand("Voice track pendant la ligne choisie (voix posée)", editors, "", "Icon.mic", Main.OpenVoiceOverCommand, null, "vt voix posee pendant baisse"));

        // Programmation (lot 3) : chaque onglet, Régénérer, l'heure en cours.
        const string programming = "Programmation";
        foreach (var tab in Programming.Tabs)
            Palette.Register(new PaletteCommand($"Programmation : {tab.Label}", programming, tab.Gesture, tab.IconKey, new RelayCommand(() =>
            {
                Navigate("programmation");
                Programming.SelectedTab = tab.Tab;
            }), null, tab.Summary));
        if (Programming.CanProgram)
        {
            Palette.Register(new PaletteCommand("Programmation : régénérer… (aperçu avant d'écrire)", programming, ShortcutCatalog.Display("Ctrl+Shift+G"), "Icon.refresh-cw", new RelayCommand(() =>
            {
                Navigate("programmation");
                Programming.SelectedTab = ProgrammingTab.Log;
                Programming.OpenGenerateCommand.Execute(null);
            }), null, "generer log journee heures"));
            Palette.Register(new PaletteCommand("Programmation : aller à l'heure en cours", programming, ShortcutCatalog.Display("Ctrl+Shift+N"), "Icon.clock", new RelayCommand(() =>
            {
                Navigate("programmation");
                Programming.SelectedTab = ProgrammingTab.Log;
                if (Programming.Log.GoToNowCommand.CanExecute(null)) Programming.Log.GoToNowCommand.Execute(null);
            }), null, "maintenant log"));
        }
        // Voix preparees a l'avance (contrat 1.13) : la suite des voix a enregistrer, depuis partout.
        Palette.Register(new PaletteCommand("Programmation : enregistrer la suite des voix", programming, ShortcutCatalog.Display("Ctrl+Return"), "Icon.mic", new AsyncRelayCommand(async () =>
        {
            Navigate("programmation");
            Programming.SelectedTab = ProgrammingTab.VoiceTracks;
            await Programming.VoicePage.EnsureLoadedAsync();
            if (Programming.VoicePage.RecordNextCommand.CanExecute(null)) await Programming.VoicePage.RecordNextCommand.ExecuteAsync(null);
        }), null, "voice track vt voix préparer avance emplacement suite enchaîner"));

        // Lot 4 : Piges, Paramètres (une action par section), Aide.
        const string piges = "Piges";
        System.Windows.Input.ICommand InPiges(System.Windows.Input.ICommand c) => new RelayCommand(() =>
        {
            Navigate("piges");
            if (c.CanExecute(null)) c.Execute(null);
        });
        Palette.Register(new PaletteCommand("Piges : actualiser", piges, "F5", "Icon.refresh-cw", InPiges(Airchecks.Airchecks.RefreshCommand), null, "recharger liste"));
        Palette.Register(new PaletteCommand("Piges : télécharger les heures cochées", piges, ShortcutCatalog.Display("Ctrl+Shift+S"), "Icon.import", InPiges(Airchecks.Airchecks.DownloadSelectedCommand), null, "copie fichier"));
        Palette.Register(new PaletteCommand("Piges : exporter l'extrait…", piges, ShortcutCatalog.Display("Ctrl+Shift+E"), "Icon.flag", InPiges(Airchecks.ExportExcerptCommand), null, "extrait fichier découper"));
        Palette.Register(new PaletteCommand("Piges : ouvrir le dossier des téléchargements", piges, ShortcutCatalog.Display("Ctrl+O"), "Icon.hard-drive", InPiges(Airchecks.Airchecks.OpenFolderCommand), null, "explorateur finder"));

        const string settings = "Paramètres";
        foreach (var page in Settings.Pages)
            Palette.Register(new PaletteCommand($"Paramètres : {page.Label}", settings, page.Gesture, page.IconKey, new RelayCommand(() =>
            {
                Navigate("parametres");
                Settings.SelectedPage = page.Page;
            }), null, page.Summary));
        Palette.Register(new PaletteCommand("Aide : touches de l'écran courant", "Aide", ShortcutCatalog.Display("Ctrl+F1"), "Icon.keyboard", OpenHelpCommand, null, "raccourcis clavier"));
        Palette.Register(new PaletteCommand("Aide : à propos (version, licences)", "Aide", "", "Icon.info", new RelayCommand(() =>
        {
            Navigate("aide");
            if (Help.Sections.FirstOrDefault(s => s.IsAbout) is { } about) Help.SelectCommand.Execute(about);
        }), null, "version contrat licences"));

        // Mediatheque (lot 2)
        const string library = "Médiathèque";
        System.Windows.Input.ICommand InLibrary(System.Windows.Input.ICommand c) => new RelayCommand(() =>
        {
            Navigate("mediatheque");
            if (c.CanExecute(null)) c.Execute(null);
        });
        Palette.Register(new PaletteCommand("Médiathèque : ajouter des fichiers…", library, ShortcutCatalog.Display("Ctrl+Shift+A"), "Icon.file-plus", InLibrary(Library.AddFilesCommand), null, "importer upload envoyer"));
        Palette.Register(new PaletteCommand("Médiathèque : ajouter un dossier…", library, "", "Icon.folder-plus", InLibrary(Library.AddFolderCommand), null, "importer upload envoyer"));
        Palette.Register(new PaletteCommand("Médiathèque : actualiser", library, "F5", "Icon.refresh-cw", InLibrary(Library.Browser.RefreshCommand), null, "recharger"));
        Palette.Register(new PaletteCommand("Médiathèque : déplacer vers…", library, "F6", "Icon.folder", InLibrary(Library.Browser.MoveToCommand), null, "ranger catégorie dossier classer"));
        Palette.Register(new PaletteCommand("Médiathèque : nouveau dossier…", library, "", "Icon.folder-plus", InLibrary(Library.NewFolderCommand), null, "créer dossier virtuel"));
        // Gerer les categories : seulement avec le droit de classer la mediatheque de la station.
        if (Library.CanManageCategories)
            Palette.Register(new PaletteCommand("Médiathèque : nouvelle catégorie…", library, "", "Icon.plus", InLibrary(Library.NewCategoryCommand), null, "créer catégorie classer"));
        Palette.Register(new PaletteCommand("Médiathèque : voir la playlist à venir (dépôt)", library, "", "Icon.list-music", InLibrary(Library.ShowPlaylistCommand), null, "glisser deposer"));
        foreach (var f in Library.Browser.QuickFilters)
            Palette.Register(new PaletteCommand($"Médiathèque : filtre « {f.Label} »", library, "", f.Key == "trash" ? "Icon.trash-2" : "Icon.filter", new RelayCommand(() =>
            {
                Navigate("mediatheque");
                if (!f.IsSelected) Library.Browser.ToggleQuickFilterCommand.Execute(f);
            }), null, f.Hint));
    }
}
