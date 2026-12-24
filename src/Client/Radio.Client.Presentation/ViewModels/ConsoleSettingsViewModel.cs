using System.Collections.ObjectModel;
using System.Globalization;
using System.IO;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Automation.Remote;
using Radio.Client.Presentation.Services;
using ConsoleKey = Radio.Automation.Remote.ConsoleKey; // System.ConsoleKey (usings implicites) porte le meme nom

namespace Radio.Client.Presentation.ViewModels;

public sealed record ConsoleDriverOption(ConsoleDriver Driver, string Label);
public sealed record ConsoleFramingOption(ConsoleFraming Framing, string Label);
public sealed record ConsoleTriggerOption(ConsoleTriggerKind Kind, string Label);
public sealed record ConsoleActionOption(ConsoleActionKind Action, string Label);
public sealed record ConsoleModeOption(ConsoleRuleMode Mode, string Label);
public sealed record ConsoleReleaseOption(ConsoleReleaseAction Release, string Label);
/// <summary>Une adresse vue sur le port de decouverte : « 192.168.1.50 · vue il y a 3 s · 12 annonces ».</summary>
public sealed record ConsoleDiscoveryRow(string Address, string Text);

/// <summary>Une regle de console telle qu'editee dans Parametres › Console ; les signatures apprises restent des objets, le reste est texte ou liste.</summary>
public sealed partial class ConsoleRuleViewModel : ObservableObject
{
    public ConsoleRuleViewModel(ConsoleRule rule)
    {
        Id = rule.Id;
        _label = rule.Label;
        _isEnabled = rule.IsEnabled;
        _trigger = ConsoleSettingsViewModel.Triggers.First(t => t.Kind == rule.Trigger);
        _action = ConsoleSettingsViewModel.Actions.First(a => a.Action == rule.Action);
        _mode = ConsoleSettingsViewModel.Modes.First(m => m.Mode == rule.Mode);
        _release = ConsoleSettingsViewModel.Releases.First(r => r.Release == rule.Release);
        _cartIndexText = rule.CartIndex.ToString(CultureInfo.InvariantCulture);
        _serverKey = rule.ServerKey ?? "";
        _channelText = rule.Channel?.ToString(CultureInfo.InvariantCulture) ?? "";
        _keyIdText = rule.KeyId is { } k ? ConsoleLabels.KeyId(k) : "";
        _on = rule.OnSignature;
        _off = rule.OffSignature;
        if (_on is not null) OnCandidates.Add(_on);
        if (_off is not null) OffCandidates.Add(_off);
    }

    public string Id { get; }

    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))] private string _label;
    [ObservableProperty] private bool _isEnabled;
    /// <summary>Nature du declencheur : fader a l'antenne, voie ON, touche ecoutee, ou trame apprise (ancien).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsLearned), nameof(TriggerText), nameof(ShowLearned), nameof(ShowKey), nameof(IsTyped))] private ConsoleTriggerOption _trigger;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ActionText), nameof(ShowMode), nameof(ShowRelease), nameof(ShowCart), nameof(ShowServerKey), nameof(ShowReleaseTest))] private ConsoleActionOption _action;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ActionText), nameof(ShowRelease), nameof(ShowReleaseTest))] private ConsoleModeOption _mode;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ActionText))] private ConsoleReleaseOption _release;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ActionText))] private string _cartIndexText;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ActionText))] private string _serverKey;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsLearned), nameof(TriggerText))] private string _channelText;
    /// <summary>Identifiant de la touche en hexadecimal (« 0x000F »), rempli par « Écouter la touche ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsLearned), nameof(TriggerText))] private string _keyIdText;
    /// <summary>Trame de l'etat actif ; null tant que la regle n'est pas apprise.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsLearned), nameof(TriggerText), nameof(OnHexText), nameof(HasManyOnCandidates))] private ConsoleSignature? _on;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(TriggerText), nameof(OffHexText), nameof(HasOff))] private ConsoleSignature? _off;

    /// <summary>Trames nouvelles vues pendant le geste (la premiere est retenue ; l'operateur peut en choisir une autre).</summary>
    public ObservableCollection<ConsoleSignature> OnCandidates { get; } = new();
    public ObservableCollection<ConsoleSignature> OffCandidates { get; } = new();

    public string Title => string.IsNullOrWhiteSpace(Label) ? "Règle sans libellé" : $"Règle « {Label} »";
    /// <summary>Le declencheur est complet (fader choisi, touche identifiee ou trame apprise).</summary>
    public bool IsLearned => ToRule().IsLearned;
    public bool IsTyped => Trigger.Kind != ConsoleTriggerKind.Learned;
    public bool HasOff => Off is not null;
    public bool HasManyOnCandidates => OnCandidates.Count > 1;
    public string TriggerText => ConsoleLabels.TriggerText(ToRule());
    public string OnHexText => On?.Hex ?? "non appris";
    public string OffHexText => Off?.Hex ?? "";
    public string ActionText => ConsoleLabels.Describe(ToRule());
    public bool ShowMode => ConsoleRule.UsesMode(Action.Action);
    public bool ShowRelease => ConsoleRule.UsesRelease(Action.Action) && Mode.Mode == ConsoleRuleMode.Tally;
    /// <summary>« Tester le relachement » a un sens pour une regle suivie.</summary>
    public bool ShowReleaseTest => ShowMode && Mode.Mode == ConsoleRuleMode.Tally;
    public bool ShowCart => Action.Action == ConsoleActionKind.Cartwall;
    public bool ShowServerKey => Action.Action == ConsoleActionKind.ServerTrigger;
    /// <summary>La zone « déclencheur appris » et « Apprendre… » : regles apprises, et touches (une touche non identifiee s'apprend encore par l'exemple).</summary>
    public bool ShowLearned => Trigger.Kind is ConsoleTriggerKind.Learned or ConsoleTriggerKind.Key;
    public bool ShowKey => Trigger.Kind == ConsoleTriggerKind.Key;

    public int? Channel => int.TryParse(ChannelText.Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var c) ? c : null;

    /// <summary>Identifiant de touche lu en hexadecimal (« 0x000F », « 000F », « f ») ; null si vide ou illisible.</summary>
    public int? KeyId => TryParseKeyId(KeyIdText, out var id) ? id : null;

    public static bool TryParseKeyId(string? text, out int id)
    {
        id = 0;
        string s = (text ?? "").Trim();
        if (s.StartsWith("0x", StringComparison.OrdinalIgnoreCase)) s = s[2..];
        return s.Length is > 0 and <= 4 && int.TryParse(s, NumberStyles.HexNumber, CultureInfo.InvariantCulture, out id);
    }

    public void SetKeyId(int id) => KeyIdText = ConsoleLabels.KeyId(id);

    public void SetLearnedOn(IReadOnlyList<ConsoleSignature> candidates)
    {
        OnCandidates.Clear();
        foreach (var c in candidates) OnCandidates.Add(c);
        On = candidates.FirstOrDefault();
        OnPropertyChanged(nameof(HasManyOnCandidates));
    }

    public void SetLearnedOff(IReadOnlyList<ConsoleSignature> candidates)
    {
        OffCandidates.Clear();
        foreach (var c in candidates) OffCandidates.Add(c);
        Off = candidates.FirstOrDefault();
    }

    public ConsoleRule ToRule()
    {
        var r = new ConsoleRule
        {
            Id = Id,
            Label = Label.Trim(),
            IsEnabled = IsEnabled,
            Trigger = Trigger.Kind,
            Action = Action.Action,
            Mode = Mode.Mode,
            Release = Release.Release,
            CartIndex = int.TryParse(CartIndexText.Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var cart) ? cart : 0,
            ServerKey = string.IsNullOrWhiteSpace(ServerKey) ? null : ServerKey.Trim(),
            Channel = Channel, // un texte illisible est signale par la validation de la section, pas ecrit
            KeyId = KeyId,
        };
        r.SetOn(On);
        r.SetOff(Off);
        return r;
    }
}

/// <summary>
/// Section Console de la fenetre Parametres (ADR-0038) : connexion a la console (immediate, comme TESTER pour l'audio), recherche des
/// adresses sur le reseau, capture des trames, moniteur en clair des messages decodes, regles a declencheur type (« Écouter » remplit le
/// numero de fader ou l'identifiant de touche depuis la console) ou appris par l'exemple, test d'une regle, import / export JSON.
/// Travaille sur un brouillon ; ENREGISTRER (fenetre) ecrit console.json et applique. Sans framework d'interface : le temps (delais, horloge) est injecte
/// pour les tests.
/// </summary>
public sealed partial class ConsoleSettingsViewModel : ObservableObject, IDisposable
{
    public static readonly TimeSpan BaselineDuration = LearnSession.DefaultBaselineDuration;
    /// <summary>Apres la premiere trame nouvelle, on attend encore un peu : un geste produit souvent plusieurs trames.</summary>
    public static readonly TimeSpan SettleDuration = TimeSpan.FromMilliseconds(700);
    public static readonly TimeSpan GestureTimeout = TimeSpan.FromSeconds(20);
    public static readonly TimeSpan PollInterval = TimeSpan.FromMilliseconds(100);
    /// <summary>Lignes du moniteur en clair (les derniers evenements decodes, le plus recent en premier).</summary>
    public const int MonitorLines = 12;
    /// <summary>Valeurs de <see cref="LearnStep"/> pendant une ecoute (les etapes 1 a 3 sont celles de l'apprentissage).</summary>
    public const int ListenFaderStep = 4;
    public const int ListenKeyStep = 5;

    public static readonly IReadOnlyList<ConsoleDriverOption> Drivers = new[] { ConsoleDriver.None, ConsoleDriver.DhdRm2200d }.Select(d => new ConsoleDriverOption(d, ConsoleLabels.Driver(d))).ToList();
    public static readonly IReadOnlyList<ConsoleFramingOption> Framings = new[] { ConsoleFraming.Dhd, ConsoleFraming.Blocks16, ConsoleFraming.Raw }.Select(f => new ConsoleFramingOption(f, ConsoleLabels.Framing(f))).ToList();
    public static readonly IReadOnlyList<ConsoleTriggerOption> Triggers = new[] { ConsoleTriggerKind.FaderOnAir, ConsoleTriggerKind.FaderOn, ConsoleTriggerKind.Key, ConsoleTriggerKind.Learned }.Select(k => new ConsoleTriggerOption(k, ConsoleLabels.Trigger(k))).ToList();
    public static readonly IReadOnlyList<ConsoleActionOption> Actions = Enum.GetValues<ConsoleActionKind>().Select(a => new ConsoleActionOption(a, ConsoleLabels.Action(a))).ToList();
    public static readonly IReadOnlyList<ConsoleModeOption> Modes = new[] { new ConsoleModeOption(ConsoleRuleMode.Tally, "Suivi : l'ouverture démarre, la fermeture arrête"), new ConsoleModeOption(ConsoleRuleMode.Pulse, "Impulsion : l'appui agit, comme un clic") };
    public static readonly IReadOnlyList<ConsoleReleaseOption> Releases = new[] { ConsoleReleaseAction.Stop, ConsoleReleaseAction.Fade }.Select(r => new ConsoleReleaseOption(r, ConsoleLabels.Release(r))).ToList();

    private ConsoleMapping _current;
    private readonly ConsoleService? _service;
    private readonly IDialogService _dialogs;
    private readonly Func<TimeSpan, CancellationToken, Task> _delay;
    private readonly Func<DateTime> _utcNow;
    private CancellationTokenSource? _learnCts;

    public ConsoleSettingsViewModel(ConsoleMapping current, ConsoleService? service, IDialogService dialogs, bool canEdit, Func<TimeSpan, CancellationToken, Task>? delay = null, Func<DateTime>? utcNow = null)
    {
        _current = current;
        _service = service;
        _dialogs = dialogs;
        CanEdit = canEdit;
        _delay = delay ?? Task.Delay;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        _selectedDriver = Drivers.First(d => d.Driver == current.Driver);
        _host = current.Host;
        _portText = current.Port.ToString(CultureInfo.InvariantCulture);
        _selectedFraming = Framings.First(f => f.Framing == current.Framing);
        _captureEnabled = current.CaptureEnabled;
        _showLinkDetails = current.Driver == ConsoleDriver.None || string.IsNullOrWhiteSpace(current.Host);
        Rules = new ObservableCollection<ConsoleRuleViewModel>(current.Rules.Select(r => new ConsoleRuleViewModel(r)));
        Rules.CollectionChanged += (_, _) => { OnPropertyChanged(nameof(HasRules)); DuplicateForFadersCommand.NotifyCanExecuteChanged(); };
        _selectedRule = Rules.FirstOrDefault();
        if (service is not null)
        {
            service.PropertyChanged += OnServiceChanged;
            service.EventReceived += OnEvent;
            service.MetersChanged += OnMeters;
            RefreshConnection();
            RefreshMonitor();
        }
        else ConnectionText = "Connexion et écoute indisponibles dans cette fenêtre (aucune liaison de console).";
    }

    /// <summary>Faux pour un animateur : les regles se lisent et se testent, ne se modifient pas.</summary>
    public bool CanEdit { get; }
    public string ReadOnlyHint => CanEdit ? "" : "Lecture seule : modifier les règles demande le droit « Modifier les événements » ; vous pouvez les tester.";
    public bool HasService => _service is not null;

    // ------------------------------------------------------------------ connexion

    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsDriverSelected))][NotifyCanExecuteChangedFor(nameof(ConnectCommand))] private ConsoleDriverOption _selectedDriver;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConnectCommand))] private string _host;
    [ObservableProperty] private string _portText;
    [ObservableProperty] private ConsoleFramingOption _selectedFraming;
    [ObservableProperty] private bool _captureEnabled;
    [ObservableProperty] private string _connectionText = "Non connectée.";
    /// <summary>« Dernière trame : FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert) ».</summary>
    [ObservableProperty] private string _lastFrameText = "";
    [ObservableProperty] private string _captureText = "";
    [ObservableProperty] private bool _isConnected;
    /// <summary>
    /// Les reglages et le diagnostic de la liaison (pilote, adresse, port, decoupage, recherche, capture, moniteur des trames) sont deplies.
    /// Replies par defaut une fois la console configuree (regle T8 : les regles d'abord) ; deplies tant qu'il n'y a ni pilote ni adresse.
    /// </summary>
    [ObservableProperty] private bool _showLinkDetails;
    [ObservableProperty] private string _discoveryText = "";
    /// <summary>Les 12 derniers evenements decodes (hors mesureurs), le plus recent en premier : « 16:34:16.770 Fader 2 : à l'antenne (ON, ouvert) ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasMonitor))] private string _consoleMonitorText = "";
    /// <summary>« Mesureurs : BDD / BA6 / BA6 », rafraichi au plus quatre fois par seconde.</summary>
    [ObservableProperty] private string _consoleMetersText = "";
    public bool HasMonitor => ConsoleMonitorText.Length > 0;
    public ObservableCollection<ConsoleDiscoveryRow> Discovered { get; } = new();
    public bool IsDriverSelected => SelectedDriver.Driver != ConsoleDriver.None;
    public string CaptureDirectory => _service?.Link?.CaptureDirectory ?? ConsoleMapping.DefaultCaptureDirectory;

    partial void OnCaptureEnabledChanged(bool value)
    {
        // La capture bascule tout de suite sur la liaison ouverte (le fichier suit) ; l'enregistrement la conserve.
        if (_service?.Link is { } link) link.CaptureEnabled = value;
        RefreshCaptureText();
    }

    /// <summary>Ou va la capture : le fichier du jour quand elle tourne, sinon le dossier. Sans liaison ouverte, la case ne fait rien avant Connecter.</summary>
    private void RefreshCaptureText()
    {
        var link = _service?.Link;
        CaptureText = !CaptureEnabled ? $"Capture inactive · dossier : {CaptureDirectory}"
            : link is null ? "Capture demandée : elle démarre à la connexion (Connecter ou Enregistrer)."
            : link.CaptureFile is { } file ? $"Capture en cours : {file} — envoyez ce fichier pour le décodage."
            : $"Capture active, en attente de la première trame · dossier : {CaptureDirectory}";
    }

    /// <summary>
    /// Les derniers evenements decodes (300 au plus, hors mesureurs), une ligne par trame « heure hexadecimal — description », puis le
    /// nombre de trames de mesureurs omises : a coller dans la conversation pour le decodage.
    /// </summary>
    public string BuildRecentFramesText()
    {
        var events = _service?.RecentEvents ?? Array.Empty<ConsoleEvent>();
        var status = _service?.Status;
        var sb = new System.Text.StringBuilder();
        sb.AppendLine($"Console {status?.Host}:{status?.Port} · découpage {SelectedFraming.Label} · {events.Count} événement(s) décodé(s) hors mesureurs · {DateTime.Now:yyyy-MM-dd HH:mm:ss}");
        foreach (var e in events.TakeLast(ConsoleService.EventCapacity)) sb.AppendLine(e.DetailedText);
        sb.AppendLine($"{_service?.MeterFramesReceived ?? 0} trame(s) de mesureurs omise(s)");
        if (_service?.RepeatedFaderValues is > 0 and var repeated) sb.AppendLine($"{repeated} valeur(s) de fader (message C8) répétée(s) sans changement omise(s)");
        return sb.ToString();
    }

    /// <summary>Ecriture dans le presse-papiers (posee par la vue ou la racine de composition) ; a defaut, <see cref="DefaultClipboardWriter"/>.</summary>
    public Action<string>? ClipboardWriter { get; set; }

    /// <summary>Presse-papiers par defaut du poste, pose une fois au lancement par le client (WPF ou Avalonia).</summary>
    public static Action<string>? DefaultClipboardWriter { get; set; }

    [RelayCommand]
    private void CopyRecentFrames()
    {
        if (_service is null || (_service.RecentFrames.Count == 0 && _service.MeterFramesReceived == 0 && _service.RecentEvents.Count == 0))
        {
            SetStatus("Aucune trame reçue pour l'instant : connectez la console et faites un geste (fader, touche).", true);
            return;
        }
        try
        {
            var writer = ClipboardWriter ?? DefaultClipboardWriter ?? throw new InvalidOperationException("aucun presse-papiers sur ce poste");
            writer(BuildRecentFramesText());
            int count = Math.Min(_service.RecentEvents.Count, ConsoleService.EventCapacity);
            SetStatus($"{count} événement(s) décodé(s) copié(s) dans le presse-papiers ({_service.MeterFramesReceived} trame(s) de mesureurs omise(s)) : collez-les dans la conversation.", false);
        }
        catch (Exception ex) { SetStatus("Presse-papiers indisponible : " + ex.Message, true); }
    }

    private int? ParsedPort => int.TryParse(PortText.Trim(), NumberStyles.Integer, CultureInfo.InvariantCulture, out var p) && p is >= 1 and <= 65535 ? p : null;

    private bool CanConnect() => HasService && IsDriverSelected && !string.IsNullOrWhiteSpace(Host) && !IsLearning;

    /// <summary>Connexion immediate avec les valeurs saisies, sans attendre ENREGISTRER (comme TESTER en audio).</summary>
    [RelayCommand(CanExecute = nameof(CanConnect))]
    private void Connect()
    {
        if (_service is null) return;
        if (ParsedPort is not { } port) { SetStatus("Port illisible : 2200 pour le RM2200D.", true); return; }
        _service.Connect(Host, port, SelectedFraming.Framing, CaptureEnabled);
        SetStatus($"Connexion à {Host.Trim()}:{port} demandée ; l'état s'écrit ci-dessus.", false);
        DisconnectCommand.NotifyCanExecuteChanged();
        RefreshMonitor();
    }

    private bool CanDisconnect() => _service?.Link is not null;

    [RelayCommand(CanExecute = nameof(CanDisconnect))]
    private void Disconnect()
    {
        _service?.Disconnect();
        SetStatus("Console déconnectée (la configuration enregistrée reconnectera au prochain lancement).", false);
        DisconnectCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Adresses qui diffusent sur le port UDP 2201 (la console et RM2200D.exe s'y annoncent) ; ecoute passive, au mieux.</summary>
    [RelayCommand]
    private void Discover()
    {
        if (_service is null) return;
        if (_service.Link is null)
        {
            _service.Connect(Host, ParsedPort ?? ConsoleMapping.DefaultPort, SelectedFraming.Framing, CaptureEnabled);
            DisconnectCommand.NotifyCanExecuteChanged();
        }
        RefreshDiscovered();
        if (Discovered.Count == 0) DiscoveryText = _service.Link?.Status.DiscoveryError ?? "Écoute des annonces UDP 2201 en cours : rien de vu pour l'instant. Laissez la console allumée, recliquez dans 30 s ; sinon lisez l'adresse dans RM2200D.exe.";
    }

    private void RefreshDiscovered()
    {
        Discovered.Clear();
        if (_service?.Link is not { } link) return;
        var now = _utcNow();
        foreach (var d in link.Discovered.OrderByDescending(d => d.LastSeenUtc))
        {
            int ago = Math.Max(0, (int)(now - d.LastSeenUtc).TotalSeconds);
            // L'annonce du RM2200D porte l'adresse IP et le masque de la console : ecrits quand ils se lisent.
            string beacon = DhdBeacon.TryParse(d.SampleHex, out var ip, out var mask) ? $" · s'annonce comme {ip} (masque {mask})" : "";
            Discovered.Add(new ConsoleDiscoveryRow(d.Address, $"{d.Address} · vue il y a {ago} s · {d.Datagrams} annonce(s){beacon}"));
        }
        DiscoveryText = Discovered.Count == 0 ? "" : $"{Discovered.Count} adresse(s) vue(s) sur le réseau : cliquez pour la reprendre comme adresse de la console." + (link.Status.DiscoveryError is { } err ? " " + err : "");
    }

    [RelayCommand]
    private void UseDiscovered(ConsoleDiscoveryRow? row)
    {
        if (row is null) return;
        Host = row.Address;
        if (!IsDriverSelected) SelectedDriver = Drivers.First(d => d.Driver == ConsoleDriver.DhdRm2200d);
        SetStatus($"Adresse {row.Address} reprise : Connecter, puis Enregistrer pour la conserver.", false);
    }

    [RelayCommand]
    private void OpenCaptureFolder()
    {
        try
        {
            Directory.CreateDirectory(CaptureDirectory);
            // Le dossier lui-meme comme cible du shell (pas explorer.exe + argument : un chemin avec espace serait coupe).
            System.Diagnostics.Process.Start(new System.Diagnostics.ProcessStartInfo { FileName = CaptureDirectory, UseShellExecute = true });
            SetStatus($"Dossier ouvert : {CaptureDirectory}", false);
        }
        catch (Exception ex) { SetStatus($"Impossible d'ouvrir {CaptureDirectory} : {ex.Message}", true); }
    }

    private void OnServiceChanged(object? sender, System.ComponentModel.PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(ConsoleService.Status) or nameof(ConsoleService.IsLinkUp) or nameof(ConsoleService.LastEventText)) RefreshConnection();
    }

    private void RefreshConnection()
    {
        if (_service is null) return;
        var s = _service.Status;
        IsConnected = _service.IsConnected;
        ConnectionText = _service.Describe(s);
        LastFrameText = s?.LastFrameHex is { } hex ? "Dernière trame : " + hex + DescribeHex(hex) : "";
        RefreshCaptureText();
        ConnectCommand.NotifyCanExecuteChanged();
        DisconnectCommand.NotifyCanExecuteChanged();
    }

    /// <summary>« — Fader 2 : à l'antenne (ON, ouvert) » derriere l'hexadecimal d'une trame, quand elle se decode.</summary>
    private static string DescribeHex(string hex)
        => ConsoleHex.TryParse(hex, out var bytes) && ConsoleMessage.Parse(bytes) is { } message ? " — " + message.Describe() : "";

    // ------------------------------------------------------------------ moniteur en clair

    private void OnEvent(ConsoleEvent evt) => RefreshMonitor();

    private void OnMeters(ConsoleMeters meters) => ConsoleMetersText = MetersText(meters);

    /// <summary>« Mesureurs : BDD / BA6 / BA6 » (le plus fort des deux canaux de chaque paire, valeur brute sur 12 bits).</summary>
    public static string MetersText(ConsoleMeters m)
        => "Mesureurs : " + string.Join(" / ", m.Pairs.Select(p => Math.Max(p.Left, p.Right).ToString("X3", CultureInfo.InvariantCulture)));

    private void RefreshMonitor()
    {
        if (_service is null) return;
        var events = _service.RecentEvents;
        ConsoleMonitorText = string.Join(Environment.NewLine, events.TakeLast(MonitorLines).Reverse().Select(e => e.Text));
        if (_service.LastMeters is { } meters) ConsoleMetersText = MetersText(meters);
        else if (events.Count == 0) ConsoleMetersText = "";
    }

    // ------------------------------------------------------------------ regles

    public ObservableCollection<ConsoleRuleViewModel> Rules { get; }
    public bool HasRules => Rules.Count > 0;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasSelection))][NotifyCanExecuteChangedFor(nameof(RemoveRuleCommand))] private ConsoleRuleViewModel? _selectedRule;
    public bool HasSelection => SelectedRule is not null;

    /// <summary>Premier numero de fader (1..16) qu'aucune regle n'utilise ; null si tous sont pris.</summary>
    private int? FirstFreeFader() => Enumerable.Range(1, ConsoleRule.MaxFader).Cast<int?>().FirstOrDefault(n => Rules.All(r => r.Channel != n));

    /// <summary>Nouvelle regle : fader a l'antenne du premier fader libre, Deck A : PLAY pour la premiere, Deck B : PLAY pour la deuxieme, suivi, STOP a la fermeture.</summary>
    [RelayCommand(CanExecute = nameof(CanEdit))]
    private void AddRule()
    {
        int n = Rules.Count + 1;
        int? fader = FirstFreeFader();
        var rule = new ConsoleRuleViewModel(new ConsoleRule
        {
            Label = fader is { } f ? $"Fader {f} ouvert" : $"Règle {n}",
            Trigger = ConsoleTriggerKind.FaderOnAir,
            Action = n == 2 ? ConsoleActionKind.DeckBPlay : ConsoleActionKind.DeckAPlay,
            Mode = ConsoleRuleMode.Tally,
            Release = ConsoleReleaseAction.Stop,
            Channel = fader,
        });
        Rules.Add(rule);
        SelectedRule = rule;
        SetStatus(fader is { } ff
            ? $"Règle ajoutée pour le fader {ff} : « Écouter » puis ouvrez le fader voulu sur la console si ce n'est pas le bon, choisissez l'action, puis Enregistrer."
            : "Règle ajoutée : « Écouter » puis ouvrez le fader voulu sur la console, choisissez l'action, puis Enregistrer.", false);
    }

    private bool CanRemoveRule() => CanEdit && SelectedRule is not null;

    [RelayCommand(CanExecute = nameof(CanRemoveRule))]
    private async Task RemoveRuleAsync()
    {
        if (SelectedRule is not { } rule) return;
        if (!await _dialogs.ConfirmAsync($"Supprimer la règle « {rule.Label} » ?", "Son déclencheur (fader, touche ou trame apprise) est perdu une fois les réglages enregistrés ; Annuler les modifications la garde.", "Supprimer la règle", ConfirmSeverity.Destructive)) return;
        int i = Rules.IndexOf(rule);
        Rules.Remove(rule);
        SelectedRule = Rules.Count == 0 ? null : Rules[Math.Min(i, Rules.Count - 1)];
        SetStatus($"Règle « {rule.Label} » supprimée (à enregistrer).", false);
    }

    private ConsoleRuleViewModel? LearnedFader(int channel) => Rules.FirstOrDefault(r => !r.IsTyped && r.On is not null && r.Channel == channel);

    /// <summary>Regle a declencheur type de fader (a l'antenne ou ON) avec un numero valide : la selection si elle convient, sinon la premiere.</summary>
    private ConsoleRuleViewModel? TypedFaderSource()
    {
        static bool Fits(ConsoleRuleViewModel r) => (r.Trigger.Kind is ConsoleTriggerKind.FaderOnAir or ConsoleTriggerKind.FaderOn) && ConsoleRule.IsValidFader(r.Channel);
        return SelectedRule is { } s && Fits(s) ? s : Rules.FirstOrDefault(Fits);
    }

    private bool CanDuplicateForFaders() => CanEdit && (TypedFaderSource() is not null || LearnedFader(1) is not null && LearnedFader(2) is not null);

    /// <summary>
    /// Faders 3 a 16 : avec le protocole decode, une regle a declencheur type se clone simplement pour chaque fader sans regle (libelle
    /// « Fader n ouvert », meme declencheur, declencheur serveur « fader-n » a orienter, desactivee). Anciennes regles apprises : les trames des
    /// faders 1 et 2 ne different que par un octet ; le meme pas donne les faders 3 a 16.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDuplicateForFaders))]
    private void DuplicateForFaders()
    {
        if (TypedFaderSource() is { } source)
        {
            int added = 0;
            for (int channel = 3; channel <= ConsoleRule.MaxFader; channel++)
            {
                if (Rules.Any(r => r.Channel == channel)) continue;
                Rules.Add(new ConsoleRuleViewModel(new ConsoleRule
                {
                    Label = $"Fader {channel} ouvert",
                    IsEnabled = false,
                    Trigger = source.Trigger.Kind,
                    Action = ConsoleActionKind.ServerTrigger,
                    ServerKey = $"fader-{channel}",
                    Mode = ConsoleRuleMode.Tally,
                    Channel = channel,
                }));
                added++;
            }
            SetStatus(added == 0
                ? "Les faders 3 à 16 ont déjà une règle."
                : $"{added} règle(s) ajoutée(s) pour les faders 3 à 16 (déclencheur « {source.Trigger.Label} »), désactivées : activez celles qui servent, choisissez leur action, puis Enregistrer.", false);
            return;
        }
        var first = LearnedFader(1)!;
        var second = LearnedFader(2)!;
        var field = ChannelInference.Detect(first.On!, second.On!);
        if (field is null) { SetStatus("Les trames des faders 1 et 2 diffèrent sur plusieurs octets (ou aucun) : impossible de deviner la numérotation. Apprenez chaque fader.", true); return; }
        var offField = first.Off is not null && second.Off is not null ? ChannelInference.Detect(first.Off, second.Off) : null;
        int learnedAdded = 0;
        foreach (var (channel, on) in ChannelInference.ProposeAll(first.On!, field, 3, 16))
        {
            if (Rules.Any(r => r.Channel == channel)) continue;
            var rule = new ConsoleRule
            {
                Label = $"Fader {channel} ouvert",
                IsEnabled = false,
                Trigger = ConsoleTriggerKind.Learned,
                Action = ConsoleActionKind.ServerTrigger,
                ServerKey = $"fader-{channel}",
                Mode = ConsoleRuleMode.Tally,
                Channel = channel,
            };
            rule.SetOn(on);
            if (offField is not null && offField.ByteIndex == field.ByteIndex && offField.Step == field.Step) rule.SetOff(ChannelInference.Propose(first.Off!, offField, channel));
            Rules.Add(new ConsoleRuleViewModel(rule));
            learnedAdded++;
        }
        string sign = field.Step > 0 ? "+" : "";
        SetStatus(learnedAdded == 0
            ? "Les faders 3 à 16 ont déjà une règle."
            : $"{learnedAdded} règle(s) proposée(s) pour les faders 3 à 16 (octet {field.ByteIndex + 1}, pas {sign}{field.Step}), ajoutées désactivées : activez celles qui servent, choisissez leur action, puis Enregistrer.", false);
    }

    /// <summary>« Tester » : la regle s'execute comme si la console avait envoye le front actif (memes gardes qu'a l'antenne).</summary>
    [RelayCommand]
    private void Test(ConsoleRuleViewModel? rule)
    {
        if (rule is null) return;
        if (_service is null) { SetStatus("Test indisponible dans cette fenêtre.", true); return; }
        SetStatus(_service.Simulate(rule.ToRule(), isOn: true), false);
    }

    [RelayCommand]
    private void TestRelease(ConsoleRuleViewModel? rule)
    {
        if (rule is null) return;
        if (_service is null) { SetStatus("Test indisponible dans cette fenêtre.", true); return; }
        SetStatus(_service.Simulate(rule.ToRule(), isOn: false), false);
    }

    // ------------------------------------------------------------------ ecoute (numero de fader, identifiant de touche) et apprentissage

    /// <summary>Un apprentissage ou une ecoute est en cours : le bandeau est affiche.</summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(LearnCommand), nameof(ListenFaderCommand), nameof(ListenKeyCommand), nameof(CancelLearnCommand), nameof(ConnectCommand))] private bool _isLearning;
    /// <summary>1 = ecoute du bruit, 2 = geste, 3 = retour au repos ; 4 = ecoute du fader, 5 = ecoute de la touche.</summary>
    [ObservableProperty] private int _learnStep;
    [ObservableProperty] private string _learnTitle = "";
    [ObservableProperty] private string _learnInstruction = "";
    [ObservableProperty] private string _learnDetail = "";

    private bool CanLearn() => CanEdit && HasService && !IsLearning;

    [RelayCommand(CanExecute = nameof(CanLearn))]
    private Task Learn(ConsoleRuleViewModel? rule) => rule is null ? Task.CompletedTask : LearnAsync(rule);

    /// <summary>« Écouter » : le prochain etat de fader (ou touche d'une tranche) recu de la console remplit le numero de fader.</summary>
    [RelayCommand(CanExecute = nameof(CanLearn))]
    private Task ListenFader(ConsoleRuleViewModel? rule) => rule is null ? Task.CompletedTask : ListenFaderAsync(rule);

    /// <summary>« Écouter la touche » : la prochaine touche appuyee, quel que soit son identifiant, remplit l'identifiant (et le fader si elle en a un).</summary>
    [RelayCommand(CanExecute = nameof(CanLearn))]
    private Task ListenKey(ConsoleRuleViewModel? rule) => rule is null ? Task.CompletedTask : ListenKeyAsync(rule);

    [RelayCommand(CanExecute = nameof(IsLearning))]
    private void CancelLearn() => _learnCts?.Cancel();

    public Task ListenFaderAsync(ConsoleRuleViewModel rule) => ListenAsync(rule, forKey: false);
    public Task ListenKeyAsync(ConsoleRuleViewModel rule) => ListenAsync(rule, forKey: true);

    internal sealed record ListenResult(int? Fader, int? KeyId, string Status);

    /// <summary>Ce qu'un message de la console apporte a l'ecoute ; null s'il ne dit rien (mesureurs, valeurs de fader, relachements).</summary>
    internal static ListenResult? Hear(ConsoleMessage? message, bool forKey)
    {
        switch (message)
        {
            case ConsoleFaderState s when !forKey:
                return new ListenResult(s.Fader, null, $"Fader {s.Fader} détecté ({s.ShortStateText})");
            case ConsoleKey { Pressed: true } k when forKey:
            {
                string where = k.IsOnKey ? $" (ON du fader {k.Fader})" : k.Fader is { } f ? $" (touche {k.KeyOffset} du fader {f})" : "";
                return new ListenResult(k.Fader, k.Id, $"Touche {ConsoleLabels.KeyId(k.Id)} détectée{where}");
            }
            case ConsoleKey { Pressed: true, Fader: { } fader } k:
                return new ListenResult(fader, null, $"Fader {fader} détecté (touche {(k.IsOnKey ? "ON" : k.KeyOffset?.ToString(CultureInfo.InvariantCulture))})");
            default:
                return null;
        }
    }

    /// <summary>
    /// Ecoute la console pendant 20 s au plus : le premier message utile remplit la regle (numero de fader, identifiant de touche). Le
    /// bandeau d'apprentissage sert de bandeau d'ecoute. Les mesureurs et les valeurs de fader sont ignores.
    /// </summary>
    private async Task ListenAsync(ConsoleRuleViewModel rule, bool forKey)
    {
        if (_service is null) { SetStatus("Écoute indisponible dans cette fenêtre.", true); return; }
        if (!_service.IsConnected) { SetStatus("Connectez la console d'abord (bouton Connecter).", true); return; }
        if (IsLearning) return;
        ListenResult? result = null;
        void OnFrame(ConsoleFrame f) => result ??= Hear(ConsoleMessage.Parse(f.Bytes), forKey);
        _learnCts = new CancellationTokenSource();
        var ct = _learnCts.Token;
        _service.FrameReceived += OnFrame;
        IsLearning = true;
        LearnStep = forKey ? ListenKeyStep : ListenFaderStep;
        LearnTitle = forKey ? $"Écoute de la touche pour « {rule.Label} »" : $"Écoute du fader pour « {rule.Label} »";
        LearnInstruction = forKey ? "Appuyez sur la touche voulue sur la console… (20 s)" : "Ouvrez ou fermez le fader voulu sur la console, ou appuyez sur sa touche ON… (20 s)";
        LearnDetail = "Rien reçu pour l'instant · 20 s";
        try
        {
            var start = _utcNow();
            while (result is null)
            {
                await _delay(PollInterval, ct);
                var elapsed = _utcNow() - start;
                if (result is not null) break;
                if (elapsed >= GestureTimeout) break;
                int left = Math.Max(0, (int)Math.Ceiling((GestureTimeout - elapsed).TotalSeconds));
                LearnDetail = $"Rien reçu pour l'instant · {left} s";
            }
            if (result is null) { SetStatus("Rien reçu en 20 s : la console est-elle reliée ?", true); return; }
            if (result.Fader is { } fader) rule.ChannelText = fader.ToString(CultureInfo.InvariantCulture);
            if (result.KeyId is { } keyId) rule.SetKeyId(keyId);
            SetStatus(result.Status + ". Enregistrez pour conserver la règle.", false);
        }
        catch (OperationCanceledException) { SetStatus("Écoute annulée.", false); }
        finally
        {
            _service.FrameReceived -= OnFrame;
            IsLearning = false;
            LearnStep = 0;
            _learnCts.Dispose();
            _learnCts = null;
            DuplicateForFadersCommand.NotifyCanExecuteChanged();
        }
    }

    /// <summary>
    /// Etapes guidees : 2 s sans toucher (bruit de fond, complete par les trames de la derniere minute), le geste (trames nouvelles),
    /// puis pour une regle suivie le retour au repos. Les trames arrivent par le service, sur le thread d'interface.
    /// </summary>
    public async Task LearnAsync(ConsoleRuleViewModel rule)
    {
        if (_service is null) { SetStatus("Apprentissage indisponible dans cette fenêtre.", true); return; }
        if (!_service.IsConnected) { SetStatus("Connectez d'abord la console (bouton Connecter) : l'apprentissage écoute ses trames.", true); return; }
        if (IsLearning) return;
        var session = new LearnSession(_service.Link?.Framing ?? SelectedFraming.Framing, BaselineDuration);
        session.SeedBaseline(_service.RecentFrames);
        _learnCts = new CancellationTokenSource();
        var ct = _learnCts.Token;
        void OnFrame(ConsoleFrame f) { session.Feed(f); LearnDetail = Detail(session); }
        _service.FrameReceived += OnFrame;
        IsLearning = true;
        LearnTitle = $"Apprentissage de « {rule.Label} »";
        try
        {
            session.Start(_utcNow());
            LearnStep = 1;
            LearnInstruction = "1. Ne touchez à rien pendant 2 secondes : le poste écoute le bruit de fond de la console.";
            LearnDetail = Detail(session);
            await _delay(BaselineDuration, ct);
            session.BeginGesture(_utcNow());
            LearnStep = 2;
            LearnInstruction = "2. Faites le geste maintenant : " + GestureHint(rule, on: true) + ".";
            var on = await WaitForCandidatesAsync(session, ct);
            if (on.Count == 0)
            {
                SetStatus($"Aucune trame nouvelle pendant le geste ({session.LastStepFrames} trame(s) reçue(s), toutes déjà connues). Vérifiez que la console est bien reliée à ce poste, attendez une minute sans la toucher et recommencez.", true);
                return;
            }
            rule.SetLearnedOn(on);
            string extra = on.Count > 1 ? $" ({on.Count} trames nouvelles : la première est retenue, changez-la dans la liste si besoin)" : "";
            if (rule.ShowReleaseTest)
            {
                session.BeginGesture(_utcNow());
                LearnStep = 3;
                LearnInstruction = "3. Revenez au repos : " + GestureHint(rule, on: false) + ".";
                var off = await WaitForCandidatesAsync(session, ct);
                rule.SetLearnedOff(off);
                SetStatus(off.Count == 0
                    ? $"Activation apprise pour « {rule.Label} » ({on[0].Hex}){extra} ; rien de nouveau au retour au repos : la règle n'agira qu'à l'activation."
                    : $"Déclencheur appris pour « {rule.Label} » : activation {on[0].Hex}, repos {off[0].Hex}{extra}. Enregistrez pour le conserver.", false);
            }
            else
            {
                rule.SetLearnedOff(Array.Empty<ConsoleSignature>());
                SetStatus($"Déclencheur appris pour « {rule.Label} » : {on[0].Hex}{extra}. Enregistrez pour le conserver.", false);
            }
        }
        catch (OperationCanceledException) { SetStatus("Apprentissage annulé.", false); }
        finally
        {
            _service.FrameReceived -= OnFrame;
            session.Finish();
            IsLearning = false;
            LearnStep = 0;
            _learnCts.Dispose();
            _learnCts = null;
            DuplicateForFadersCommand.NotifyCanExecuteChanged();
        }
    }

    private async Task<IReadOnlyList<ConsoleSignature>> WaitForCandidatesAsync(LearnSession session, CancellationToken ct)
    {
        var start = _utcNow();
        while (true)
        {
            await _delay(PollInterval, ct);
            var now = _utcNow();
            if (session.FirstCandidateUtc is { } first && now - first >= SettleDuration) break;
            if (now - start >= GestureTimeout) break;
            int left = Math.Max(0, (int)Math.Ceiling((GestureTimeout - (now - start)).TotalSeconds));
            LearnDetail = Detail(session) + $" · {left} s";
        }
        return session.NextStep();
    }

    private static string Detail(LearnSession s) => $"Bruit connu : {s.NoiseCount} trame(s) · reçues pendant le geste : {s.GestureFrames} · nouvelles : {s.Candidates.Count}";

    /// <summary>Consigne en clair selon l'action : fader, touche CUE / PFL, touche.</summary>
    public static string GestureHint(ConsoleRuleViewModel rule, bool on)
    {
        string fader = rule.Channel is { } c ? $"le fader {c}" : "le fader";
        if (rule.Trigger.Kind == ConsoleTriggerKind.Key) return on ? "appuyez sur la touche" : "relâchez la touche";
        return rule.Action.Action switch
        {
            ConsoleActionKind.DeckAPlay or ConsoleActionKind.DeckBPlay => on ? $"ouvrez {fader}" : $"refermez {fader}",
            ConsoleActionKind.DeckAPfl or ConsoleActionKind.DeckBPfl => on ? "appuyez sur la touche CUE / PFL de la voie" : "éteignez la touche CUE / PFL",
            ConsoleActionKind.Cartwall => on ? "appuyez sur la touche" : "relâchez la touche",
            _ => on ? "ouvrez le fader ou appuyez sur la touche" : "refermez le fader ou relâchez la touche",
        };
    }

    // ------------------------------------------------------------------ import / export

    [RelayCommand(CanExecute = nameof(CanEdit))]
    private async Task ImportAsync()
    {
        string? file = await _dialogs.PickFileAsync("Console (*.json)|*.json", Path.GetDirectoryName(_current.StoragePath ?? ConsoleMapping.DefaultPath));
        if (file is null) return;
        try
        {
            var imported = ConsoleMapping.Parse(File.ReadAllText(file));
            SelectedDriver = Drivers.First(d => d.Driver == imported.Driver);
            Host = imported.Host;
            PortText = imported.Port.ToString(CultureInfo.InvariantCulture);
            SelectedFraming = Framings.First(f => f.Framing == imported.Framing);
            CaptureEnabled = imported.CaptureEnabled;
            Rules.Clear();
            foreach (var r in imported.Rules) Rules.Add(new ConsoleRuleViewModel(r));
            SelectedRule = Rules.FirstOrDefault();
            SetStatus($"{imported.Rules.Count} règle(s) importée(s) depuis {Path.GetFileName(file)} (à enregistrer).", false);
        }
        catch (Exception ex) { SetStatus("Import impossible : " + ex.Message, true); }
    }

    [RelayCommand]
    private async Task ExportAsync()
    {
        string? file = await _dialogs.SaveFileAsync("Console (*.json)|*.json", "console.json");
        if (file is null) { SetStatus("Export annulé.", false); return; }
        try
        {
            File.WriteAllText(file, BuildMapping().ToJson());
            SetStatus($"Console exportée dans {file} (connexion et règles ; le même fichier se charge sur le serveur avec --console-mapping).", false);
        }
        catch (Exception ex) { SetStatus("Export impossible : " + ex.Message, true); }
    }

    // ------------------------------------------------------------------ brouillon

    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }

    /// <summary>Configuration telle qu'editee (sans la persister).</summary>
    public ConsoleMapping BuildMapping()
    {
        var m = _current.Clone();
        m.Driver = SelectedDriver.Driver;
        m.Host = Host.Trim();
        m.Port = ParsedPort ?? 0;
        m.Framing = SelectedFraming.Framing;
        m.CaptureEnabled = CaptureEnabled;
        m.Rules = Rules.Select(r => r.ToRule()).ToList();
        return m;
    }

    public IReadOnlyList<string> Validate()
    {
        var errors = new List<string>();
        if (ParsedPort is null) errors.Add("Console : port entre 1 et 65535 (2200 pour le RM2200D)");
        foreach (var r in Rules)
        {
            if (!string.IsNullOrWhiteSpace(r.ChannelText) && r.Channel is null) errors.Add($"Console : « {r.Label} » : numéro de fader illisible");
            if (!string.IsNullOrWhiteSpace(r.KeyIdText) && r.KeyId is null) errors.Add($"Console : « {r.Label} » : identifiant de touche illisible (attendu en hexadécimal, ex. 0x000F)");
        }
        errors.AddRange(BuildMapping().Validate().Where(e => !e.Contains("port entre", StringComparison.Ordinal) || ParsedPort is not null));
        return errors;
    }

    public bool IsDirty => BuildMapping().ToJson() != _current.ToJson();

    /// <summary>Apres ENREGISTRER : la configuration ecrite devient la reference du brouillon.</summary>
    public void Committed(ConsoleMapping saved) => _current = saved;

    public void Dispose()
    {
        _learnCts?.Cancel();
        if (_service is not null)
        {
            _service.PropertyChanged -= OnServiceChanged;
            _service.EventReceived -= OnEvent;
            _service.MetersChanged -= OnMeters;
        }
    }
}
