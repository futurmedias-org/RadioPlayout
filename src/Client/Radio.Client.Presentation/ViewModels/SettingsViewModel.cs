using System.IO;
using System.Collections.ObjectModel;
using System.Text.Json;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Audio;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Sections de la fenetre Parametres. <see cref="About"/> est conservee pour la compatibilite (fichiers de reglages, captures) : depuis la
/// refonte 2026-10, journal et version forment une seule section « Diagnostic » (<see cref="Logging"/>) et choisir About y mene.
/// <see cref="ServerAdmin"/> (« La station », poste 0.3.4) remplace la section Diffusion : les sorties, Stereo Tool, les comptes et les reglages
/// de la station se reglent dans l'administration web du serveur, ouverte dans le navigateur.
/// </summary>
public enum SettingsSection { Server, Accounts, Audio, Files, VoiceTracking, Shortcuts, Console, Logging, About, ServerAdmin }

/// <summary>
/// Une entree de la navigation : la section, son libelle (casse de phrase), l'espace auquel elle appartient (« Ce poste » : enregistre
/// avec Enregistrer ; « La station » : chaque action part tout de suite au serveur) et une phrase d'infobulle.
/// </summary>
public sealed record SettingsSectionItem(SettingsSection Section, string Label, string Space, string Hint);

/// <summary>
/// Un peripherique proposable dans une liste : null = par defaut ; Present = vu par le systeme en ce moment ; Channels = canaux du
/// peripherique (0 = inconnu : pilote ASIO, peripherique absent).
/// </summary>
public sealed record DeviceOption(string? Id, string Name, bool Present, int Channels = 0, bool IsDefault = false)
{
    public string Label => Present ? Name : Name + " (absent)";
}

/// <summary>Une paire de canaux proposee pour une sortie : Offset = premier canal (0 = « 1-2 »), ecrite comme sur une console.</summary>
public sealed record ChannelOption(int Offset, string Label)
{
    /// <summary>Canaux connus au-dela desquels on ne propose rien (matrices virtuelles, Dante Virtual Soundcard : 64).</summary>
    public const int MaxUnknownChannels = 64;

    /// <summary>
    /// Paires proposees pour un peripherique de <paramref name="channels"/> canaux : toutes les paires consecutives (1-2, 2-3, 3-4…), pour
    /// suivre un routage Dante ou une matrice ; canaux inconnus (ASIO non ouvert) : jusqu'a 64, verifies a l'ouverture.
    /// </summary>
    public static IReadOnlyList<ChannelOption> For(int channels)
    {
        int n = channels >= 2 ? channels : MaxUnknownChannels;
        return Enumerable.Range(0, n - 1).Select(o => new ChannelOption(o, $"{o + 1}-{o + 2}")).ToList();
    }
}

/// <summary>
/// Canaux lus sur l'entree micro : Count 0 = tous, convertis par le pilote (defaut) ; 1 = un canal en mono, recopie a gauche et a droite
/// (« Canal 2 ») ; 2 = une paire en stereo (« 1-2 »). Pour l'AVIO 2 canaux et les entrees multicanales d'une matrice ou d'une carte Dante.
/// </summary>
public sealed record InputChannelOption(int Offset, int Count, string Label)
{
    /// <summary>Selections proposees pour une entree de <paramref name="channels"/> canaux (inconnu : 2) : tous, chaque canal, chaque paire consecutive.</summary>
    public static IReadOnlyList<InputChannelOption> For(int channels)
    {
        int n = channels >= 1 ? Math.Min(channels, ChannelOption.MaxUnknownChannels) : 2;
        var list = new List<InputChannelOption> { new(0, 0, "Tous les canaux (conversion du pilote)") };
        for (int i = 0; i < n; i++) list.Add(new InputChannelOption(i, 1, $"Canal {i + 1}"));
        for (int i = 0; i + 1 < n; i++) list.Add(new InputChannelOption(i, 2, $"{i + 1}-{i + 2} (stéréo)"));
        return list;
    }

    public bool Matches(int offset, int count) => Count == count && (count == 0 || Offset == offset);
}

/// <summary>Un pilote audio propose, ecrit en francais (« WASAPI partagé ») — jamais la valeur d'enumeration (regle T1).</summary>
public sealed record AudioApiOption(AudioApi Api, string Label);

/// <summary>Un niveau de journal propose, ecrit en francais ; <see cref="Value"/> est la valeur du fichier de reglages.</summary>
public sealed record LogLevelOption(string Value, string Label);

/// <summary>Reglages d'un bus de sortie, edites dans la section Audio.</summary>
public sealed partial class BusSettingsViewModel : ObservableObject
{
    private readonly Func<BusSettingsViewModel, Task> _test;

    /// <summary>
    /// Pilotes proposes sur ce systeme, dans l'ordre de la phrase d'aide : WASAPI partagé, WASAPI exclusif, ASIO sous Windows ; Core Audio
    /// seul sous macOS (<see cref="AudioApiPolicy"/>).
    /// </summary>
    public static readonly IReadOnlyList<AudioApiOption> ApiOptions = ApiOptionsFor(AudioApiPolicy.IsMacOS);

    public static IReadOnlyList<AudioApiOption> ApiOptionsFor(bool macOS)
        => AudioApiPolicy.Choices(macOS).Select(a => new AudioApiOption(a, Wording.AudioApiName(a))).ToList();

    public BusSettingsViewModel(BusKind kind, string label, string hint, AudioBusConfig source, IReadOnlyList<DeviceOption> devices, Func<BusSettingsViewModel, Task> test)
    {
        Kind = kind;
        Label = label;
        Hint = hint;
        Devices = devices;
        _test = test;
        _device = devices.FirstOrDefault(d => d.Id == source.DeviceId) ?? devices[0];
        _api = AudioApiPolicy.Resolve(source.Api);
        _latencyMs = source.LatencyMs;
        _channelOptions = ChannelOption.For(_device.Channels);
        _channelOffset = Math.Max(0, source.ChannelOffset);
        // Reglage hors de la liste (peripherique qui a perdu des canaux, fichier edite a la main) : garde et montre tel quel.
        if (_channelOptions.All(o => o.Offset != _channelOffset))
            _channelOptions = _channelOptions.Append(new ChannelOption(_channelOffset, $"{_channelOffset + 1}-{_channelOffset + 2} (hors du périphérique)")).ToList();
    }

    public BusKind Kind { get; }
    public string Label { get; }
    public string Hint { get; }
    public IReadOnlyList<DeviceOption> Devices { get; }
    public IReadOnlyList<AudioApi> Apis { get; } = AudioApiPolicy.Choices(AudioApiPolicy.IsMacOS);

    [ObservableProperty] private DeviceOption _device;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedApiOption))] private AudioApi _api;
    [ObservableProperty] private int _latencyMs;
    /// <summary>Premier canal de la sortie (0 = canaux 1-2), pour les peripheriques multicanaux.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedChannelOption))] private int _channelOffset;
    /// <summary>Paires de canaux du peripherique choisi.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedChannelOption))] private IReadOnlyList<ChannelOption> _channelOptions;

    /// <summary>Paire choisie dans la liste ; liee a <see cref="ChannelOffset"/>.</summary>
    public ChannelOption? SelectedChannelOption
    {
        get => ChannelOptions.FirstOrDefault(o => o.Offset == ChannelOffset) ?? ChannelOptions.FirstOrDefault();
        set { if (value is not null) ChannelOffset = value.Offset; }
    }
    [ObservableProperty] private bool _isLocked;
    [ObservableProperty] private string _testStatus = "";

    /// <summary>Pilote choisi dans la liste ecrite en francais ; lie a <see cref="Api"/>.</summary>
    public AudioApiOption SelectedApiOption
    {
        get => ApiOptions.FirstOrDefault(o => o.Api == Api) ?? ApiOptions[0];
        set { if (value is not null) Api = value.Api; }
    }

    partial void OnDeviceChanged(DeviceOption value)
    {
        // Autre peripherique : ses paires de canaux ; une paire qu'il n'a pas revient a 1-2.
        ChannelOptions = ChannelOption.For(value.Channels);
        if (ChannelOptions.All(o => o.Offset != ChannelOffset)) ChannelOffset = 0;
        // Un pilote ASIO impose son API ; revenir a un endpoint WASAPI depuis ASIO revient en partage. Sous macOS, Core Audio seul.
        if (AudioApiPolicy.IsMacOS) return;
        if (value.Id is { } id && id.StartsWith("asio:", StringComparison.OrdinalIgnoreCase)) Api = AudioApi.Asio;
        else if (Api == AudioApi.Asio) Api = AudioApi.WasapiShared;
    }

    public AudioBusConfig ToConfig() => new() { DeviceId = Device.Id, Api = Api.ToString(), LatencyMs = LatencyMs, ChannelOffset = ChannelOffset };

    [RelayCommand]
    private Task Test() => _test(this);
}

/// <summary>
/// Un raccourci remappable de l'antenne (Parametres › Raccourcis) : geste capture a l'appui (format du fichier de reglages, « Ctrl+D1 »),
/// affiche en francais (« Ctrl+1 »), defaut rappele quand il differe, conflit ecrit (meme touche qu'une autre commande, ou touche qui veut
/// dire autre chose dans le reste du poste, d'apres <see cref="ShortcutCatalog.Meanings"/>).
/// </summary>
public sealed partial class ShortcutRowViewModel : ObservableObject
{
    public ShortcutRowViewModel(ShortcutDefinition def, string gesture) { Definition = def; _gesture = gesture; }
    public ShortcutDefinition Definition { get; }
    public string Label => Definition.Label;
    public string Default => Definition.DefaultGesture;
    /// <summary>Geste par defaut ecrit en francais (« Ctrl+1 »).</summary>
    public string DefaultDisplay => ShortcutCatalog.Display(Definition.DefaultGesture);
    /// <summary>Groupe de la ligne, comme dans l'aide : Antenne, Modes, Ligne de la playlist, Fenêtres et outils.</summary>
    public string Group => GroupOf(Definition.Key);

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsDefault), nameof(Display), nameof(DefaultText))] private string _gesture;
    /// <summary>Conflit bloquant (meme touche qu'une autre commande) ou avertissement (sens different ailleurs) ; vide sinon.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasConflict))] private string _conflict = "";
    /// <summary>Vrai quand <see cref="Conflict"/> bloque l'enregistrement (doublon, geste illisible).</summary>
    [ObservableProperty] private bool _isBlocking;

    public bool IsDefault => ShortcutCatalog.SameGesture(Gesture, Definition.DefaultGesture) || string.Equals(Gesture.Trim(), Definition.DefaultGesture, StringComparison.OrdinalIgnoreCase);
    public string Display => ShortcutCatalog.Display(Gesture);
    public bool HasConflict => Conflict.Length > 0;
    /// <summary>« par défaut : Ctrl+1 » quand le geste a ete change ; vide sinon.</summary>
    public string DefaultText => IsDefault ? "" : "par défaut : " + DefaultDisplay;

    [RelayCommand]
    private void RestoreDefault() => Gesture = Definition.DefaultGesture;

    public static string GroupOf(string key) => key switch
    {
        "PlayNext" or "Fade" or "Stop" or "Microphone" => "Antenne",
        "ModeAuto" or "ModeAssist" or "ModeLive" => "Modes",
        "PlaySelectedNext" or "PlaySelectedNow" or "Pfl" or "Recycle" or "Remove" or "MoveUp" or "MoveDown" => "Ligne de la playlist",
        _ => "Fenêtres et outils",
    };
}

/// <summary>Un groupe de raccourcis de la section Raccourcis (meme regroupement que l'aide F1).</summary>
public sealed record ShortcutGroupViewModel(string Title, IReadOnlyList<ShortcutRowViewModel> Rows);

/// <summary>
/// Fenetre Parametres (refonte 2026-10, lot E). Deux espaces, un modele chacun :
/// <list type="bullet">
/// <item><b>Ce poste</b> (Serveur, Audio, Fichiers, Voice tracking, Raccourcis, Console, Diagnostic) : un brouillon de
/// <see cref="ClientConfig"/> et de la configuration de console ; Enregistrer valide, applique a chaud ce qui peut l'etre (par
/// <see cref="ISettingsApplier"/>) puis ecrit les reglages du poste. Rien n'est ecrit tant que la validation echoue ; Annuler demande
/// confirmation quand quelque chose serait perdu.</item>
/// <item><b>La station</b> (Comptes ; Administration, qui ouvre l'administration web du serveur dans le navigateur ; administrateur) :
/// reglee sur le serveur, chaque action part tout de suite (pas de pied Enregistrer).</item>
/// </list>
/// Sans dependance a un framework d'interface : l'enumeration des peripheriques, l'application et la lecture des gestes sont injectees.
/// </summary>
public sealed partial class SettingsViewModel : ObservableObject
{
    public const string PosteSpace = "Ce poste";
    public const string StationSpace = "La station";

    private readonly ClientConfig _current;
    private readonly IAudioDeviceCatalog _devices;
    private readonly ISettingsApplier _applier;
    private readonly IDialogService _dialogs;
    private readonly Func<string, bool> _isValidGesture;
    private readonly ConsoleService? _consoleService;
    private string _baseline = "";

    /// <param name="reservedGesture">
    /// Geste reserve par le poste pour une definition (palette Ctrl+K, carts, aide du nouveau poste) : la raison ecrite sur la ligne, qui bloque
    /// l'enregistrement ; null = libre. L'ancien client Windows n'en donne pas.
    /// </param>
    public SettingsViewModel(ClientConfig current, IAudioDeviceCatalog devices, ISettingsApplier applier, IDialogService dialogs, Func<string, bool>? isValidGesture = null, string? appVersion = null, AppUpdateService? updates = null, Radio.Contracts.UserDto? account = null,
        Radio.Automation.Remote.ConsoleMapping? consoleMapping = null, ConsoleService? console = null, ServerAdminLink? serverAdmin = null, Func<ShortcutDefinition, string, string?>? reservedGesture = null)
    {
        _reservedGesture = reservedGesture;
        ServerAdmin = serverAdmin ?? ServerAdminLink.Offline();
        _current = current;
        _devices = devices;
        _applier = applier;
        _dialogs = dialogs;
        _isValidGesture = isValidGesture ?? (g => !string.IsNullOrWhiteSpace(g));
        AppVersion = appVersion ?? "";
        Updates = updates;
        // Comptes : plus d'ecran ici (ADR-0059 du serveur) : les droits, par categorie et par station, se reglent dans l'administration web.
        SectionItems = new[]
        {
            new SettingsSectionItem(SettingsSection.Server, "Serveur", PosteSpace, "Adresse du serveur, nom du poste, mises à jour"),
            new SettingsSectionItem(SettingsSection.Audio, "Audio", PosteSpace, "Une carte son par bus, micro du voice tracking"),
            new SettingsSectionItem(SettingsSection.Files, "Fichiers", PosteSpace, "Accès direct à la médiathèque, cache local"),
            new SettingsSectionItem(SettingsSection.VoiceTracking, "Voice tracking", PosteSpace, "Traitement de la voix pendant la prise"),
            new SettingsSectionItem(SettingsSection.Shortcuts, "Raccourcis", PosteSpace, "Touches de l'antenne, capturées à l'appui"),
            new SettingsSectionItem(SettingsSection.Console, "Console", PosteSpace, "Console de studio reliée en réseau"),
            new SettingsSectionItem(SettingsSection.Logging, "Diagnostic", PosteSpace, "Journal du poste et version"),
            new SettingsSectionItem(SettingsSection.Accounts, "Comptes", StationSpace, "Les comptes et leurs droits, dans l'administration web"),
            new SettingsSectionItem(SettingsSection.ServerAdmin, "Administration", StationSpace, "Sorties, Stereo Tool, comptes et réglages de la station, dans le navigateur"),
        };
        Sections = SectionItems.Select(s => s.Section).ToList();
        // Console de studio (ADR-0038) : visible pour tous ; les regles ne se modifient qu'avec le droit programmation.evenements (hors connexion : poste libre).
        _consoleService = console;
        bool canEditConsole = account is null || account.Access().CanAnywhere(Radio.Contracts.Perm.ProgrammationEvenements);
        Console = new ConsoleSettingsViewModel(consoleMapping ?? new Radio.Automation.Remote.ConsoleMapping { StoragePath = Path.Combine(Path.GetDirectoryName(current.StoragePath ?? ClientConfig.DefaultPath)!, "console.json") }, console, dialogs, canEditConsole);

        var draft = current.Clone();
        _serverUrl = draft.ServerUrl;
        _clientName = draft.ClientName;
        _studioLocalByDefault = draft.AirMode == "StudioLocal";
        _updateUrl = draft.UpdateUrl ?? "";
        _serverPathPrefix = draft.ServerPathPrefix ?? "";
        _clientPathPrefix = draft.ClientPathPrefix ?? "";
        _cacheMb = (int)(draft.CacheBytes / (1024 * 1024));
        _logLevel = draft.LogLevel;
        _reduceMotion = draft.ReduceMotion;
        var vt = draft.VoiceTracking;
        _highPassHz = vt.HighPassHz; _gateEnabled = vt.GateEnabled; _gateThresholdDbfs = vt.GateThresholdDbfs;
        _compressorEnabled = vt.CompressorEnabled; _compressorThresholdDbfs = vt.CompressorThresholdDbfs; _compressorRatio = vt.CompressorRatio; _makeupGainDb = vt.MakeupGainDb;
        _limiterEnabled = vt.LimiterEnabled; _limiterCeilingDbfs = vt.LimiterCeilingDbfs; _takesDirectory = vt.TakesDirectory ?? "";

        OutputDevices = BuildOutputOptions(draft);
        PlayerBDevices = new[] { SameAsPlayerA }.Concat(OutputDevices).ToList();
        InputDevices = BuildInputOptions(draft);
        Buses = new ObservableCollection<BusSettingsViewModel>
        {
            new(BusKind.Air, "Player A · antenne", "Sortie vers le processeur ou l'émetteur quand ce poste est en studio local (player A, et player B sans carte dédiée).", draft.Air, OutputDevices, TestBusAsync) { IsLocked = applier.IsAirHeld },
            new(BusKind.AirB, "Player B", "Carte son propre au player B (une voie par player sur la console) ; « comme le player A » = un seul bus antenne.", draft.AirB ?? new AudioBusConfig { DeviceId = SameAsPlayerA.Id }, PlayerBDevices, TestBusAsync) { IsLocked = applier.IsAirHeld },
            new(BusKind.Pfl, "PFL · casque", "Pré-écoute, éditeur de cue, voice tracking : jamais à l'antenne.", draft.Pfl, OutputDevices, TestBusAsync),
            new(BusKind.Cartwall, "Cartwall", "Jingles et effets ; souvent le même périphérique que l'antenne.", draft.Cartwall, OutputDevices, TestBusAsync),
        };
        _microphone = InputDevices.FirstOrDefault(d => d.Id == draft.Microphone.DeviceId) ?? InputDevices[0];
        _microphoneLatencyMs = draft.Microphone.LatencyMs;
        _microphoneChannelCount = draft.Microphone.EffectiveChannelCount;
        _microphoneChannelOffset = _microphoneChannelCount == 0 ? 0 : Math.Max(0, draft.Microphone.ChannelOffset);
        _microphoneChannelOptions = MicrophoneChannelsFor(_microphone);
        _microphoneOnAirLevelDb = draft.Microphone.OnAirLevelDb;

        var gestures = ShortcutCatalog.Resolve(draft.Shortcuts);
        Shortcuts = new ObservableCollection<ShortcutRowViewModel>(ShortcutCatalog.All.Select(d => new ShortcutRowViewModel(d, gestures[d.Key])));
        ShortcutGroups = Shortcuts.GroupBy(s => s.Group).Select(g => new ShortcutGroupViewModel(g.Key, g.ToList())).ToList();
        foreach (var s in Shortcuts) s.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(ShortcutRowViewModel.Gesture)) RefreshShortcutConflicts(); };
        RefreshShortcutConflicts();
        IsAirLocked = applier.IsAirHeld;
        _baseline = Snapshot();
        RefreshSectionHeader();
    }

    private readonly Func<ShortcutDefinition, string, string?>? _reservedGesture;

    public string AppVersion { get; }
    /// <summary>Version du contrat d'API (diagnostic) ; jamais ecrite a l'ecran (regle T1).</summary>
    public string ContractVersion => Radio.Contracts.ContractVersion.Full;
    public string ConfigPath => _current.StoragePath ?? ClientConfig.DefaultPath;
    /// <summary>Sections listees, dans l'ordre de la navigation (« Ce poste » puis « La station »).</summary>
    public IReadOnlyList<SettingsSection> Sections { get; }
    /// <summary>Entrees de la navigation, groupees par espace.</summary>
    public IReadOnlyList<SettingsSectionItem> SectionItems { get; }
    public IReadOnlyList<string> LogLevels { get; } = new[] { "Information", "Debug", "Warning" };
    /// <summary>Niveaux du journal ecrits en francais.</summary>
    public IReadOnlyList<LogLevelOption> LogLevelOptions { get; } = new[]
    {
        new LogLevelOption("Information", "Normal : erreurs et événements"),
        new LogLevelOption("Warning", "Discret : erreurs et avertissements seulement"),
        new LogLevelOption("Debug", "Détaillé : pour un diagnostic (volumineux)"),
    };
    /// <summary>Section Comptes (null quand le compte connecte n'est pas administrateur ou que le poste n'est pas connecte).</summary>
    public bool CanManageUsers => false;
    /// <summary>Phrase de la section Comptes quand la gestion des comptes n'est pas proposee (vide sinon).</summary>
    public string AccountsHint => "Les comptes et leurs droits se règlent dans l'administration web du serveur (menu Administration du serveur…, page Comptes).";
    /// <summary>Section Console (ADR-0038) : connexion, apprentissage, regles ; enregistree avec les reglages du poste.</summary>
    public ConsoleSettingsViewModel Console { get; }

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsStationSection), nameof(FooterStatus), nameof(FooterIsError), nameof(DismissText))] private SettingsSection _selectedSection = SettingsSection.Server;

    partial void OnSelectedSectionChanged(SettingsSection value)
    {
        // Journal et version forment la section Diagnostic : l'ancienne section « À propos » y mene.
        if (value == SettingsSection.About) { SelectedSection = SettingsSection.Logging; return; }
        // Les raccourcis de la section Comptes (Ins, Suppr, F5, Entree, Echap) ne valent que quand elle est affichee ; la premiere ouverture charge la liste.
        RefreshSectionHeader();
    }

    /// <summary>La section affichee est reglee sur le serveur (« La station ») : pas d'Enregistrer, chaque action part tout de suite.</summary>
    public bool IsStationSection => SelectedSection is SettingsSection.Accounts or SettingsSection.ServerAdmin;

    // ------------------------------------------------------------------ Administration du serveur (la station, administrateur, poste 0.3.4)

    /// <summary>Administration web du serveur (sorties, Stereo Tool, comptes, reglages de la station), la meme que la barre du haut.</summary>
    public ServerAdminLink ServerAdmin { get; }
    /// <summary>Le compte connecte est administrateur : le bouton ouvre l'administration dans le navigateur.</summary>
    public bool CanOpenServerAdmin => ServerAdmin.CanOpen;

    [RelayCommand(CanExecute = nameof(CanOpenServerAdmin))]
    private void OpenServerAdmin()
    {
        var (ok, message) = ServerAdmin.Open();
        Status = message;
        HasError = !ok;
    }

    // En-tete de la section affichee (regle T4) : titre, contexte, etat court.
    [ObservableProperty] private string _sectionTitle = "";
    [ObservableProperty] private string _sectionSubtitle = "";
    [ObservableProperty] private string _sectionBadge = "";

    private void RefreshSectionHeader()
    {
        var item = SectionItems.FirstOrDefault(s => s.Section == SelectedSection) ?? SectionItems[0];
        SectionTitle = item.Label;
        string poste = string.IsNullOrWhiteSpace(ClientName) ? PosteSpace : $"{PosteSpace} « {ClientName.Trim()} »";
        SectionSubtitle = item.Section switch
        {
            SettingsSection.Server => $"{poste} · adresse du serveur d'antenne, identité du poste, mises à jour",
            SettingsSection.Audio => $"{poste} · une carte son par bus, testée d'un bip",
            SettingsSection.Files => $"{poste} · lecture directe de la médiathèque et cache local",
            SettingsSection.VoiceTracking => $"{poste} · traitement de la voix pendant la prise",
            SettingsSection.Shortcuts => $"{poste} · touches de la fenêtre d'antenne",
            SettingsSection.Console => $"{poste} · console de studio reliée en réseau (DHD RM2200D)",
            SettingsSection.Logging or SettingsSection.About => $"{poste} · journal et version",
            SettingsSection.Accounts => $"{StationSpace} · réglée dans l'administration web",
            SettingsSection.ServerAdmin => $"{StationSpace} · réglée sur le serveur, dans le navigateur : sorties, Stereo Tool, comptes, réglages de la station",
            _ => poste,
        };
        SectionBadge = item.Section switch
        {
            SettingsSection.Audio when IsAirLocked => "ANTENNE TENUE",
            SettingsSection.Console when !Console.CanEdit => "LECTURE SEULE",
            SettingsSection.ServerAdmin when !CanOpenServerAdmin => "NON DISPONIBLE",
            _ => "",
        };
    }

    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterStatus), nameof(FooterIsError))] private string _status = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterStatus), nameof(FooterIsError))] private bool _hasError;
    [ObservableProperty] private bool _isBusy;
    /// <summary>Le poste tient l'antenne : la sortie antenne n'est pas modifiable maintenant.</summary>
    public bool IsAirLocked { get; }

    /// <summary>Pied : le statut des reglages du poste ; sur « La station », ce qu'il faut savoir du modele (tout part au serveur).</summary>
    public string FooterStatus => Status.Length > 0 ? Status
        : SelectedSection == SettingsSection.ServerAdmin ? "L'administration du serveur s'ouvre dans le navigateur ; Enregistrer ne concerne que « Ce poste »."
        : IsStationSection ? "Les comptes s'enregistrent sur le serveur à chaque action ; Enregistrer ne concerne que « Ce poste »." : "";
    public bool FooterIsError => HasError && Status.Length > 0;
    /// <summary>Renvoi du pied : « Annuler » pour les reglages du poste, « Fermer » sur la station.</summary>
    public string DismissText => IsStationSection ? "Fermer" : "Annuler";

    // Serveur
    [ObservableProperty][NotifyPropertyChangedFor(nameof(EffectiveUpdateUrlText), nameof(ServerCertificateText), nameof(HasTrustedFingerprint))] private string _serverUrl;
    [ObservableProperty] private string _clientName;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DefaultMode))] private bool _studioLocalByDefault;
    /// <summary>Adresse explicite du flux de mise a jour ; vide = deduite du serveur (ADR-0037).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(EffectiveUpdateUrlText))] private string _updateUrl;
    /// <summary>Service de mise a jour du poste (etat, « Verifier maintenant ») ; null quand la fenetre est ouverte sans lui (tests).</summary>
    public AppUpdateService? Updates { get; }
    public string EffectiveUpdateUrlText => ClientConfig.DeriveUpdateUrl(UpdateUrl, ServerUrl.Trim()) is { } url ? "Flux utilisé : " + url : "Flux utilisé : aucun (adresse du serveur vide)";

    partial void OnClientNameChanged(string value) => RefreshSectionHeader();

    /// <summary>Les deux modes proposes a la connexion (memes cartes que l'ecran de connexion).</summary>
    public IReadOnlyList<ConnectModeOption> Modes => ConnectViewModel.Modes;

    /// <summary>Mode propose par defaut a la connexion ; lie a <see cref="StudioLocalByDefault"/>.</summary>
    public ConnectModeOption DefaultMode
    {
        get => Modes[StudioLocalByDefault ? 1 : 0];
        set { if (value is not null) StudioLocalByDefault = value.StudioLocal; }
    }

    /// <summary>Empreinte enregistree pour l'adresse saisie (hote et port en https) ; null en http, sans premier contact ou adresse invalide.</summary>
    private TrustedServerConfig? TrustedForServerUrl()
        => Uri.TryCreate(ServerUrl.Trim(), UriKind.Absolute, out var u) && u.Scheme == Uri.UriSchemeHttps ? _current.FindTrustedServer(u.Host, u.Port) : null;

    /// <summary>Vrai quand « Oublier l'empreinte » a quelque chose a oublier.</summary>
    public bool HasTrustedFingerprint => TrustedForServerUrl() is not null;

    /// <summary>Ligne « Certificat du serveur : empreinte SHA-256 …, auto-signé, enregistré le … » (ADR-0039), ou ce qui l'explique.</summary>
    public string ServerCertificateText
    {
        get
        {
            if (!Uri.TryCreate(ServerUrl.Trim(), UriKind.Absolute, out var u)) return "Certificat du serveur : renseignez d'abord l'adresse du serveur.";
            if (u.Scheme != Uri.UriSchemeHttps) return "Connexion non chiffrée (http) : le poste bascule en https à la connexion si le serveur annonce TLS.";
            var trusted = _current.FindTrustedServer(u.Host, u.Port);
            if (trusted is null) return "Certificat du serveur : aucune empreinte enregistrée pour cette adresse ; elle sera enregistrée au premier contact (un certificat reconnu par une autorité n'est jamais épinglé).";
            return $"Certificat du serveur : empreinte SHA-256 {trusted.FingerprintSha256}, auto-signé, enregistré le {trusted.FirstSeenUtc.ToLocalTime().ToString("dd/MM/yyyy HH:mm", System.Globalization.CultureInfo.CurrentCulture)}.";
        }
    }

    /// <summary>
    /// « Oublier l'empreinte » : retire l'entree des reglages du poste tout de suite (pas au bouton Enregistrer : c'est ce qui debloque un
    /// poste devant un serveur reinstalle) ; le prochain contact enregistrera le certificat presente.
    /// </summary>
    [RelayCommand]
    private void ForgetFingerprint()
    {
        if (!Uri.TryCreate(ServerUrl.Trim(), UriKind.Absolute, out var u) || u.Scheme != Uri.UriSchemeHttps) { SetStatus("Aucune empreinte à oublier : l'adresse n'est pas en https.", true); return; }
        if (!_current.ForgetTrustedServer(u.Host, u.Port)) { SetStatus($"Aucune empreinte enregistrée pour {u.Host}:{u.Port}.", false); return; }
        try { _current.Save(); }
        catch (Exception ex) { SetStatus("Empreinte oubliée en mémoire, mais enregistrement impossible : " + ex.Message, true); return; }
        OnPropertyChanged(nameof(ServerCertificateText));
        OnPropertyChanged(nameof(HasTrustedFingerprint));
        SetStatus($"Empreinte oubliée : le prochain contact avec {u.Host}:{u.Port} enregistrera le certificat présenté.", false);
    }

    // Audio
    public IReadOnlyList<DeviceOption> OutputDevices { get; }
    public IReadOnlyList<DeviceOption> InputDevices { get; }
    public ObservableCollection<BusSettingsViewModel> Buses { get; }
    [ObservableProperty] private DeviceOption _microphone;
    [ObservableProperty] private int _microphoneLatencyMs;
    /// <summary>Canaux lus sur l'entree micro (0 = tous, 1 = un canal, 2 = une paire) et premier canal ; communs au voice tracking et a l'antenne.</summary>
    private int _microphoneChannelCount;
    private int _microphoneChannelOffset;
    public int MicrophoneChannelCount => _microphoneChannelCount;
    public int MicrophoneChannelOffset => _microphoneChannelOffset;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedMicrophoneChannel))] private IReadOnlyList<InputChannelOption> _microphoneChannelOptions;
    /// <summary>Niveau du micro a l'antenne (studio local), en dB, apres le traitement de la voix.</summary>
    [ObservableProperty] private double _microphoneOnAirLevelDb;

    /// <summary>Canal ou paire choisis dans la liste (canal et nombre de canaux changes ensemble : la liste ne voit jamais un etat intermediaire).</summary>
    public InputChannelOption SelectedMicrophoneChannel
    {
        get => MicrophoneChannelOptions.FirstOrDefault(o => o.Matches(MicrophoneChannelOffset, MicrophoneChannelCount)) ?? MicrophoneChannelOptions[0];
        set { if (value is not null) SetMicrophoneChannel(value.Offset, value.Count); }
    }

    private void SetMicrophoneChannel(int offset, int count)
    {
        offset = count == 0 ? 0 : Math.Max(0, offset);
        if (offset == _microphoneChannelOffset && count == _microphoneChannelCount) return;
        _microphoneChannelOffset = offset;
        _microphoneChannelCount = count;
        OnPropertyChanged(nameof(MicrophoneChannelOffset));
        OnPropertyChanged(nameof(MicrophoneChannelCount));
        OnPropertyChanged(nameof(SelectedMicrophoneChannel));
    }

    partial void OnMicrophoneChanged(DeviceOption value)
    {
        // Autre entree : ses canaux ; un canal qu'elle n'a pas revient a « tous les canaux ».
        var options = InputChannelOption.For(ChannelsOf(value));
        if (!options.Any(o => o.Matches(MicrophoneChannelOffset, MicrophoneChannelCount))) SetMicrophoneChannel(0, 0);
        MicrophoneChannelOptions = options;
    }

    /// <summary>Canaux annonces par une entree ; « par défaut » : ceux de l'entree par defaut du systeme.</summary>
    private int ChannelsOf(DeviceOption device) => device.Id is null ? InputDevices.FirstOrDefault(d => d.Id is not null && d.IsDefault)?.Channels ?? 0 : device.Channels;

    /// <summary>Selections de l'entree, plus le reglage enregistre s'il depasse ses canaux (peripherique qui en a perdu, fichier edite a la main).</summary>
    private IReadOnlyList<InputChannelOption> MicrophoneChannelsFor(DeviceOption device)
    {
        var options = InputChannelOption.For(ChannelsOf(device));
        if (MicrophoneChannelCount != 0 && !options.Any(o => o.Matches(MicrophoneChannelOffset, MicrophoneChannelCount)))
            options = options.Append(new InputChannelOption(MicrophoneChannelOffset, MicrophoneChannelCount,
                Radio.Audio.Recording.InputChannelMap.Label(MicrophoneChannelOffset, MicrophoneChannelCount) + " (hors du périphérique)")).ToList();
        return options;
    }

    // Fichiers
    [ObservableProperty] private string _serverPathPrefix;
    [ObservableProperty] private string _clientPathPrefix;
    [ObservableProperty] private int _cacheMb;

    // Voice tracking
    [ObservableProperty] private double _highPassHz;
    [ObservableProperty] private bool _gateEnabled;
    [ObservableProperty] private double _gateThresholdDbfs;
    [ObservableProperty] private bool _compressorEnabled;
    [ObservableProperty] private double _compressorThresholdDbfs;
    [ObservableProperty] private double _compressorRatio;
    [ObservableProperty] private double _makeupGainDb;
    [ObservableProperty] private bool _limiterEnabled;
    [ObservableProperty] private double _limiterCeilingDbfs;
    [ObservableProperty] private string _takesDirectory;

    // Raccourcis
    public ObservableCollection<ShortcutRowViewModel> Shortcuts { get; }
    /// <summary>Les memes lignes groupees comme l'aide F1 : Antenne, Modes, Ligne de la playlist, Fenêtres et outils.</summary>
    public IReadOnlyList<ShortcutGroupViewModel> ShortcutGroups { get; }

    /// <summary>
    /// Conflits des raccourcis, ecrits sur chaque ligne (regle T6) : meme touche qu'une autre commande ou geste illisible (bloquant a
    /// l'enregistrement), ou touche qui a un autre sens dans le reste du poste (<see cref="ShortcutCatalog.MeaningOf"/> ; avertissement).
    /// </summary>
    private void RefreshShortcutConflicts()
    {
        foreach (var row in Shortcuts)
        {
            string g = row.Gesture?.Trim() ?? "";
            if (!_isValidGesture(g)) { row.Conflict = $"Touche illisible : « {g} »"; row.IsBlocking = true; continue; }
            if (_reservedGesture?.Invoke(row.Definition, g) is { } reserved) { row.Conflict = reserved; row.IsBlocking = true; continue; }
            var twin = Shortcuts.FirstOrDefault(o => !ReferenceEquals(o, row) && ShortcutCatalog.SameGesture(o.Gesture, g) && _reservedGesture?.Invoke(o.Definition, o.Gesture) is null);
            if (twin is not null) { row.Conflict = $"Même touche que « {twin.Label} » : choisissez-en une autre"; row.IsBlocking = true; continue; }
            row.IsBlocking = false;
            var meaning = ShortcutCatalog.MeaningOf(g);
            var usual = ShortcutCatalog.MeaningOf(row.Definition.DefaultGesture);
            row.Conflict = !row.IsDefault && meaning is not null && meaning != usual ? $"Ailleurs dans le poste, {ShortcutCatalog.Display(g)} veut dire : {meaning.MeaningText}" : "";
        }
        OnPropertyChanged(nameof(ShortcutConflictCount));
    }

    /// <summary>Nombre de conflits bloquants des raccourcis (doublons, gestes illisibles).</summary>
    public int ShortcutConflictCount => Shortcuts.Count(s => s.IsBlocking);

    // Journal
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedLogLevel))] private string _logLevel;

    // Apparence et accessibilite (nouveau poste)
    /// <summary>Toujours reduire les animations (sinon : suivre le systeme).</summary>
    [ObservableProperty] private bool _reduceMotion;
    public string LogDirectory => Path.GetDirectoryName(ConfigPath) ?? "";

    /// <summary>Niveau du journal choisi dans la liste ecrite en francais ; lie a <see cref="LogLevel"/>.</summary>
    public LogLevelOption SelectedLogLevel
    {
        get => LogLevelOptions.FirstOrDefault(o => o.Value == LogLevel) ?? LogLevelOptions[0];
        set { if (value is not null) LogLevel = value.Value; }
    }

    /// <summary>Enregistre et applique ; la vue ferme la fenetre sur cet evenement.</summary>
    public event Action? Saved;
    public event Action? Cancelled;

    // ------------------------------------------------------------------ brouillon

    /// <summary>Configuration telle qu'editee (sans la persister).</summary>
    public ClientConfig BuildDraft()
    {
        var d = _current.Clone();
        d.ServerUrl = ServerUrl.Trim();
        d.ClientName = ClientName.Trim();
        d.AirMode = StudioLocalByDefault ? "StudioLocal" : "Remote";
        d.UpdateUrl = string.IsNullOrWhiteSpace(UpdateUrl) ? null : UpdateUrl.Trim();
        d.ServerPathPrefix = string.IsNullOrWhiteSpace(ServerPathPrefix) ? null : ServerPathPrefix.Trim();
        d.ClientPathPrefix = string.IsNullOrWhiteSpace(ClientPathPrefix) ? null : ClientPathPrefix.Trim();
        d.CacheBytes = (long)CacheMb * 1024 * 1024;
        d.LogLevel = LogLevel;
        d.ReduceMotion = ReduceMotion;
        foreach (var b in Buses)
        {
            var cfg = b.ToConfig();
            switch (b.Kind)
            {
                case BusKind.Air: d.Air = cfg; break;
                case BusKind.AirB: d.AirB = cfg.DeviceId == SameAsPlayerA.Id ? null : cfg; break;
                case BusKind.Pfl: d.Pfl = cfg; break;
                default: d.Cartwall = cfg; break;
            }
        }
        d.Microphone = new MicrophoneConfig
        {
            DeviceId = Microphone.Id,
            LatencyMs = MicrophoneLatencyMs,
            ChannelCount = MicrophoneChannelCount,
            ChannelOffset = MicrophoneChannelCount == 0 ? 0 : MicrophoneChannelOffset,
            OnAirLevelDb = MicrophoneOnAirLevelDb,
        };
        d.VoiceTracking = new VoiceTrackingConfig
        {
            HighPassHz = HighPassHz,
            GateEnabled = GateEnabled,
            GateThresholdDbfs = GateThresholdDbfs,
            CompressorEnabled = CompressorEnabled,
            CompressorThresholdDbfs = CompressorThresholdDbfs,
            CompressorRatio = CompressorRatio,
            MakeupGainDb = MakeupGainDb,
            LimiterEnabled = LimiterEnabled,
            LimiterCeilingDbfs = LimiterCeilingDbfs,
            TakesDirectory = string.IsNullOrWhiteSpace(TakesDirectory) ? null : TakesDirectory.Trim(),
        };
        d.Shortcuts = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        foreach (var s in Shortcuts) if (!s.IsDefault) d.Shortcuts[s.Definition.Key] = s.Gesture.Trim();
        return d;
    }

    /// <summary>Etat du brouillon a comparer (hors ce qui s'applique tout de suite : empreintes, session).</summary>
    private string Snapshot()
    {
        var d = BuildDraft();
        d.TrustedServers = new();
        d.SessionToken = null;
        // Un theme garde s'enregistre tout de suite (ThemeDesignerViewModel) : ce n'est pas une modification en attente.
        d.ThemePresets = new();
        d.ActiveThemeId = null;
        // Les volumes d'ecoute se reglent sur les ecrans qui ecoutent et s'enregistrent seuls : bouger un curseur n'allume pas « non enregistré » ici.
        d.ListenVolume = new();
        // L'ordre des stations se range dans la barre de titre ou la section Connexion et s'enregistre seul (ADR-0022, complement du 2026-11-07).
        d.StationOrder = new();
        d.LastStation = null;
        return d.ToJson();
    }

    /// <summary>Quelque chose de « Ce poste » a change depuis l'ouverture (ou le dernier enregistrement) : Annuler le perdrait.</summary>
    public bool IsDirty => Snapshot() != _baseline || Console.IsDirty;

    /// <summary>Erreurs de validation du brouillon (configuration + gestes + doublons).</summary>
    public IReadOnlyList<string> Validate(ClientConfig draft)
    {
        var errors = new List<string>(draft.Validate());
        foreach (var s in Shortcuts)
            if (!_isValidGesture(s.Gesture)) errors.Add($"Raccourci « {s.Label} » : geste illisible ({ShortcutCatalog.Display(s.Gesture)})");
        errors.AddRange(ShortcutCatalog.Conflicts(ShortcutCatalog.Resolve(draft.Shortcuts)));
        if (_reservedGesture is not null)
            foreach (var s in Shortcuts)
                if (_reservedGesture(s.Definition, s.Gesture.Trim()) is { } reserved) errors.Add($"Raccourci « {s.Label} » : {reserved}");
        if (IsAirLocked && !draft.Air.SameAs(_current.Air)) errors.Add("Ce poste tient l'antenne : la sortie antenne ne peut pas changer maintenant (rendez d'abord la main au serveur)");
        errors.AddRange(Console.Validate());
        return errors;
    }

    // ------------------------------------------------------------------ commandes

    [RelayCommand]
    private Task Save() => CommitAsync(close: true);

    [RelayCommand]
    private Task Apply() => CommitAsync(close: false);

    /// <summary>Annuler : ferme la fenetre ; si des reglages du poste seraient perdus, le demande d'abord (choix sur : continuer l'edition).</summary>
    [RelayCommand]
    private void Cancel()
    {
        if (IsDirty && !_dialogs.Confirm("Abandonner les modifications de ce poste ?",
                "Les réglages changés depuis l'ouverture de la fenêtre (Ce poste) ne seront pas enregistrés.",
                "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition")) return;
        Cancelled?.Invoke();
    }

    /// <summary>
    /// Échap (regle T6 : « sortir ») : abandonne d'abord la saisie en cours — formulaire de compte ouvert, apprentissage ou ecoute de la
    /// console —, sinon Annuler.
    /// </summary>
    [RelayCommand]
    private void Escape()
    {
        if (Console.IsLearning) { Console.CancelLearnCommand.Execute(null); return; }
        Cancel();
    }

    /// <summary>Ctrl+S : enregistre le compte ouvert dans Comptes, sinon les reglages du poste.</summary>
    [RelayCommand]
    private async Task SaveShortcut()
    {
        if (SelectedSection == SettingsSection.Accounts) return;
        await CommitAsync(close: true);
    }

    private async Task CommitAsync(bool close)
    {
        var draft = BuildDraft();
        var errors = Validate(draft);
        if (errors.Count > 0) { SetStatus(string.Join(" · ", errors), true); return; }
        IsBusy = true;
        try
        {
            var result = await _applier.ApplyAsync(_current, draft);
            if (!result.Ok) { SetStatus(string.Join(" · ", result.Messages), true); return; }
            CopyInto(_current, draft);
            try { _current.Save(); }
            catch (Exception ex) { SetStatus("Enregistrement impossible : " + ex.Message, true); return; }
            // Console : enregistree a cote des reglages du poste ; la liaison n'est rouverte que si l'adresse ou le decoupage a change.
            try
            {
                var consoleMapping = Console.BuildMapping();
                consoleMapping.Save();
                _consoleService?.Apply(consoleMapping);
                Console.Committed(consoleMapping);
            }
            catch (Exception ex) { SetStatus("Console : enregistrement impossible : " + ex.Message, true); return; }
            _baseline = Snapshot();
            var msgs = new List<string>(result.Messages);
            if (result.RestartRequired) msgs.Add("Certains réglages audio prendront effet au prochain lancement");
            SetStatus(msgs.Count == 0 ? "Paramètres enregistrés." : "Paramètres enregistrés · " + string.Join(" · ", msgs), false);
            if (close && !result.RestartRequired) Saved?.Invoke();
        }
        catch (Exception ex) { SetStatus("Application impossible : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private static void CopyInto(ClientConfig target, ClientConfig source)
    {
        target.ServerUrl = source.ServerUrl; target.ClientName = source.ClientName; target.AirMode = source.AirMode; target.UpdateUrl = source.UpdateUrl;
        target.ServerPathPrefix = source.ServerPathPrefix; target.ClientPathPrefix = source.ClientPathPrefix; target.CacheBytes = source.CacheBytes;
        target.Air = source.Air.Clone(); target.AirB = source.AirB?.Clone(); target.Pfl = source.Pfl.Clone(); target.Cartwall = source.Cartwall.Clone();
        target.Microphone = source.Microphone.Clone(); target.VoiceTracking = source.VoiceTracking.Clone();
        target.Shortcuts = new Dictionary<string, string>(source.Shortcuts, StringComparer.OrdinalIgnoreCase); target.LogLevel = source.LogLevel;
        target.ReduceMotion = source.ReduceMotion;
        target.ConfigVersion = ClientConfig.CurrentVersion;
    }

    private async Task TestBusAsync(BusSettingsViewModel bus)
    {
        bus.TestStatus = "Bip…";
        string? error = null;
        try { error = await _applier.TestBusAsync(bus.Kind, bus.ToConfig()); }
        catch (Exception ex) { error = ex.Message; }
        bus.TestStatus = error is null ? "OK : bip entendu ?" : "Échec : " + error;
    }

    /// <summary>« Verifier maintenant » : sur l'adresse telle que saisie (meme pas encore enregistree) ; le resultat s'affiche dans la ligne d'etat du service.</summary>
    [RelayCommand]
    private Task CheckUpdates() => Updates?.CheckNowAsync(ClientConfig.DeriveUpdateUrl(UpdateUrl, ServerUrl.Trim())) ?? Task.CompletedTask;

    [RelayCommand]
    private void ResetShortcuts()
    {
        foreach (var s in Shortcuts) s.Gesture = s.Definition.DefaultGesture;
        SetStatus("Raccourcis remis par défaut (à enregistrer).", false);
    }

    /// <summary>Export JSON des raccourcis (cle -> geste), pour dupliquer un poste.</summary>
    public string ExportShortcutsJson() => JsonSerializer.Serialize(Shortcuts.ToDictionary(s => s.Definition.Key, s => s.Gesture.Trim()), PresentationSettingsJson.Default.DictionaryStringString);

    public int ImportShortcutsJson(string json)
    {
        var map = JsonSerializer.Deserialize(json, PresentationSettingsJson.Default.DictionaryStringString) ?? new();
        int n = 0;
        foreach (var s in Shortcuts)
            if (map.TryGetValue(s.Definition.Key, out var g) && !string.IsNullOrWhiteSpace(g)) { s.Gesture = g.Trim(); n++; }
        return n;
    }

    [RelayCommand]
    private void ExportShortcuts()
    {
        string path = Path.Combine(LogDirectory, "raccourcis.json");
        try { File.WriteAllText(path, ExportShortcutsJson()); SetStatus("Raccourcis exportés dans " + path, false); }
        catch (Exception ex) { SetStatus("Export impossible : " + ex.Message, true); }
    }

    [RelayCommand]
    private async Task ImportShortcutsAsync()
    {
        string? file = await _dialogs.PickFileAsync("Raccourcis (*.json)|*.json", LogDirectory);
        if (file is null) return;
        try { int n = ImportShortcutsJson(File.ReadAllText(file)); SetStatus($"{n} raccourci{(n > 1 ? "s" : "")} importé{(n > 1 ? "s" : "")} (à enregistrer).", false); }
        catch (Exception ex) { SetStatus("Import impossible : " + ex.Message, true); }
    }

    /// <summary>Vider le cache : rien n'est perdu (les fichiers sont retelecharges au besoin) — question normale, le verbe en vert.</summary>
    [RelayCommand]
    private async Task ClearCacheAsync()
    {
        string dir = Path.Combine(LogDirectory, "cache");
        if (!await _dialogs.ConfirmAsync("Vider le cache de ce poste ?", "Les fichiers audio mis en cache sur ce poste sont supprimés ; ils seront retéléchargés au besoin.", "Vider le cache", ConfirmSeverity.Normal)) return;
        try
        {
            long bytes = 0; int n = 0;
            if (Directory.Exists(dir))
                foreach (var f in Directory.EnumerateFiles(dir)) { try { bytes += new FileInfo(f).Length; File.Delete(f); n++; } catch (Exception) { } }
            SetStatus($"Cache vidé : {n} fichier{(n > 1 ? "s" : "")}, {bytes / (1024 * 1024)} Mo.", false);
        }
        catch (Exception ex) { SetStatus("Cache : " + ex.Message, true); }
    }

    [RelayCommand]
    private void OpenLogFolder()
    {
        try { System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo("explorer.exe", LogDirectory) { UseShellExecute = true }); }
        catch (Exception ex) { SetStatus("Dossier : " + ex.Message, true); }
    }

    [RelayCommand]
    private void RefreshDevices()
    {
        // Les listes sont figees a l'ouverture (elles alimentent des ComboBox) ; on signale simplement l'etat.
        int outputs = _devices.Outputs().Select(d => d.Id).Distinct().Count();
        int inputs = _devices.Inputs().Count;
        SetStatus($"{outputs} sortie{(outputs > 1 ? "s" : "")} et {inputs} entrée{(inputs > 1 ? "s" : "")} détectée{(outputs + inputs > 1 ? "s" : "")} ; rouvrez la fenêtre pour actualiser les listes.", false);
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }

    // ------------------------------------------------------------------ peripheriques

    /// <summary>Option « pas de carte dediee » du player B : identifiant hors de tout peripherique reel.</summary>
    public static readonly DeviceOption SameAsPlayerA = new("=A", "Comme le player A (un seul bus antenne)", true);
    public IReadOnlyList<DeviceOption> PlayerBDevices { get; }

    private IReadOnlyList<DeviceOption> BuildOutputOptions(ClientConfig draft)
    {
        var list = new List<DeviceOption> { new(null, "Périphérique par défaut du système", true) };
        IReadOnlyList<AudioDeviceInfo> found;
        try { found = _devices.Outputs(); } catch (Exception) { found = Array.Empty<AudioDeviceInfo>(); }
        foreach (var d in found.GroupBy(d => d.Id).Select(g => g.First()))
            list.Add(new DeviceOption(d.Id, d.Api == AudioApi.Asio ? d.Name + " (ASIO)" : d.Name + (d.Channels > 2 ? $" · {d.Channels} canaux" : "") + (d.IsDefault ? " · défaut" : ""), true, d.Channels));
        foreach (var id in new[] { draft.Air.DeviceId, draft.Pfl.DeviceId, draft.Cartwall.DeviceId })
            if (id is not null && list.All(o => o.Id != id)) list.Add(new DeviceOption(id, ShortId(id), false));
        return list;
    }

    private IReadOnlyList<DeviceOption> BuildInputOptions(ClientConfig draft)
    {
        var list = new List<DeviceOption> { new(null, "Micro par défaut du système", true) };
        IReadOnlyList<Radio.Audio.Recording.AudioInputDeviceInfo> found;
        try { found = _devices.Inputs(); } catch (Exception) { found = Array.Empty<Radio.Audio.Recording.AudioInputDeviceInfo>(); }
        foreach (var d in found) list.Add(new DeviceOption(d.Id, $"{d.Name} · {d.Channels} canaux, {d.SampleRate} Hz" + (d.IsDefault ? " · défaut" : ""), true, d.Channels, d.IsDefault));
        if (draft.Microphone.DeviceId is { } id && list.All(o => o.Id != id)) list.Add(new DeviceOption(id, ShortId(id), false));
        return list;
    }

    private static string ShortId(string id) => id.Length > 24 ? "Périphérique " + id[^12..] : id;
}
