using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Automation;
using Radio.Automation.Remote;
using Radio.Client.Presentation.ViewModels;
using PlayoutMode = Radio.Client.Presentation.ViewModels.PlayoutMode;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Ce que la console de studio peut declencher sur le poste (ADR-0038). Implemente sur le ViewModel d'antenne
/// (<see cref="MainViewModelConsoleActions"/>) et bouchonne dans les tests. Chaque methode retourne null, ou la phrase de refus.
/// </summary>
public interface IConsoleActions
{
    string? PlayDeck(string deck);
    string? StopDeck(string deck);
    string? FadeDeck(string deck);
    /// <summary>PFL du deck : null = bascule ; vrai = allumer si eteint ; faux = eteindre si allume.</summary>
    string? PflDeck(string deck, bool? on);
    /// <summary>Un appui sur la case (joue, ou arrete si elle joue).</summary>
    string? ClickCart(int oneBased);
    string? StartCart(int oneBased);
    string? StopCart(int oneBased);
    string? PlayNext();
    string? Fade();
    string? Stop();
    string? SetMode(PlayoutMode mode);
    /// <summary>Declencheur REST envoye au serveur relie (POST /triggers/Rest/{cle}).</summary>
    Task<string?> ServerTriggerAsync(string key);
    /// <summary>
    /// L'antenne est en AUTO : les actions de transport de la console sont ignorees et journalisees (complement ADR-0008 du 2026-10). Par
    /// defaut faux (doubles de test, anciennes implementations).
    /// </summary>
    bool IsTransportLocked => false;
}

/// <summary>Une trame decodee pour le moniteur en clair : la trame, le message (null si vide) et sa phrase.</summary>
public sealed record ConsoleEvent(ConsoleFrame Frame, ConsoleMessage? Message)
{
    public string Description => Message?.Describe() ?? "(trame vide)";
    /// <summary>« 16:34:16.770 Fader 2 : à l'antenne (ON, ouvert) ».</summary>
    public string Text => $"{Frame.Utc.ToLocalTime():HH:mm:ss.fff} {Description}";
    /// <summary>« 16:34:16.770 FD 06 C9 02 60 28 00 0C — Fader 2 : à l'antenne (ON, ouvert) » (texte copie pour le decodage).</summary>
    public string DetailedText => $"{Frame.Utc.ToLocalTime():HH:mm:ss.fff} {Frame.Hex} — {Description}";
}

/// <summary>
/// Console de studio du poste : tient la liaison (pilote DHD RM2200D), decode les messages, reconnait les declencheurs (types ou appris)
/// et execute les regles sur les commandes existantes de la fenetre d'antenne. Les regles ne s'executent que quand une antenne est ouverte
/// sur ce poste ; chaque execution est ecrite dans ui-errors.log. Les evenements du pilote arrivent sur son thread : tout est rebascule sur
/// l'interface. Garde les 500 dernieres trames (bruit de fond d'un apprentissage) et, a part, les 300 derniers evenements hors mesureurs
/// (les mesureurs a 25 par seconde chasseraient tout en 20 s) ; les valeurs de fader (C8) n'y entrent qu'au changement.
/// </summary>
public sealed partial class ConsoleService : ObservableObject, IDisposable
{
    private const int RecentCapacity = 500;
    public const int EventCapacity = 300;
    public static readonly TimeSpan MetersThrottle = TimeSpan.FromMilliseconds(250);
    private readonly Func<DhdRm2200dOptions, IConsoleLink> _linkFactory;
    private readonly Action<Action> _dispatch;
    private readonly Action<string> _log;
    private readonly IClock _clock;
    private readonly object _gate = new();
    private readonly Queue<ConsoleFrame> _recent = new();
    private readonly Queue<ConsoleEvent> _events = new();
    private readonly Dictionary<int, ushort> _lastFaderValues = new();
    private readonly ConsoleMatcher _matcher;
    private IConsoleLink? _link;
    private bool _disposed;
    private long _meterFrames;
    private long _repeatedFaderValues;
    private ConsoleMeters? _lastMeters;
    private DateTime? _lastMetersRaisedUtc;

    public ConsoleService(ConsoleMapping mapping, Func<DhdRm2200dOptions, IConsoleLink> linkFactory, Action<Action> dispatch, Action<string> log, IClock? clock = null)
    {
        Mapping = mapping;
        _linkFactory = linkFactory;
        _dispatch = dispatch;
        _log = log;
        _clock = clock ?? SystemClock.Instance;
        _matcher = new ConsoleMatcher(mapping.Triggers(), mapping.Framing);
        RefreshLabels();
    }

    /// <summary>Configuration en vigueur (celle du fichier console.json, ou la derniere appliquee).</summary>
    public ConsoleMapping Mapping { get; private set; }
    public IConsoleLink? Link => _link;
    /// <summary>Commandes de la fenetre d'antenne ; null tant qu'aucune antenne n'est ouverte (rien ne s'execute alors).</summary>
    public IConsoleActions? Actions { get; set; }
    /// <summary>Garde supplementaire : l'antenne est-elle bien ouverte (poste relie ou demonstration) ?</summary>
    public Func<bool> IsStationOpen { get; set; } = () => true;

    [ObservableProperty] private ConsoleLinkStatus? _status;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsConnected))] private bool _isLinkUp;
    /// <summary>Puce d'etat : « CONSOLE OK », « CONSOLE : CONNEXION… », « CONSOLE PERDUE ».</summary>
    [ObservableProperty] private string _statusLabel = "";
    [ObservableProperty] private string _tooltip = "";
    /// <summary>Dernier evenement de console (execute, refuse ou ignore), en clair.</summary>
    [ObservableProperty] private string _lastEventText = "";
    [ObservableProperty] private DateTime? _lastEventUtc;

    public bool IsConfigured => Mapping.IsConfigured;
    public bool IsConnected => IsLinkUp;

    /// <summary>Chaque trame, sur le thread d'interface (apprentissage dans la fenetre Parametres).</summary>
    public event Action<ConsoleFrame>? FrameReceived;
    /// <summary>Chaque evenement decode hors mesureurs (valeur de fader au changement seulement), sur le thread d'interface : le moniteur en clair.</summary>
    public event Action<ConsoleEvent>? EventReceived;
    /// <summary>Derniers mesureurs, au plus quatre fois par seconde, sur le thread d'interface.</summary>
    public event Action<ConsoleMeters>? MetersChanged;
    /// <summary>Chaque regle executee (libelle, phrase), sur le thread d'interface.</summary>
    public event Action<string>? RuleExecuted;

    /// <summary>Trames de la derniere minute (au plus 500) : bruit de fond connu au debut d'un apprentissage.</summary>
    public IReadOnlyList<ConsoleFrame> RecentFrames
    {
        get
        {
            lock (_gate)
            {
                var cutoff = _clock.UtcNow - TimeSpan.FromSeconds(60);
                return _recent.Where(f => f.Utc >= cutoff).ToList();
            }
        }
    }

    /// <summary>Les 300 derniers evenements decodes hors mesureurs, du plus ancien au plus recent.</summary>
    public IReadOnlyList<ConsoleEvent> RecentEvents { get { lock (_gate) return _events.ToList(); } }
    /// <summary>Trames de mesureurs recues depuis la connexion (omises du moniteur et du texte copie).</summary>
    public long MeterFramesReceived { get { lock (_gate) return _meterFrames; } }
    /// <summary>Valeurs de fader (C8) repetees sans changement depuis la connexion (omises aussi).</summary>
    public long RepeatedFaderValues { get { lock (_gate) return _repeatedFaderValues; } }
    /// <summary>Derniers mesureurs recus (null tant qu'aucun).</summary>
    public ConsoleMeters? LastMeters { get { lock (_gate) return _lastMeters; } }

    // ------------------------------------------------------------------ liaison

    /// <summary>Ouvre la liaison si une console est configuree (au lancement du poste).</summary>
    public void Start()
    {
        if (Mapping.IsConfigured) Connect(Mapping.Host, Mapping.Port, Mapping.Framing, Mapping.CaptureEnabled);
        else RefreshLabels();
    }

    /// <summary>Connexion immediate avec les valeurs saisies (bouton « Connecter »), sans attendre l'enregistrement.</summary>
    public void Connect(string host, int port, ConsoleFraming framing, bool? capture = null)
    {
        Disconnect();
        var options = new DhdRm2200dOptions { Host = host.Trim(), Port = port, Framing = framing, CaptureEnabled = capture ?? Mapping.CaptureEnabled };
        var link = _linkFactory(options);
        link.StatusChanged += OnLinkStatusChanged;
        link.FrameReceived += OnFrame;
        lock (_gate)
        {
            _link = link;
            _recent.Clear();
            _events.Clear();
            _lastFaderValues.Clear();
            _meterFrames = 0;
            _repeatedFaderValues = 0;
            _lastMeters = null;
            _lastMetersRaisedUtc = null;
        }
        _matcher.Reset();
        link.Start();
        OnLinkStatusChanged(link.Status);
    }

    public void Disconnect()
    {
        IConsoleLink? link;
        lock (_gate) { link = _link; _link = null; }
        if (link is null) return;
        link.StatusChanged -= OnLinkStatusChanged;
        link.FrameReceived -= OnFrame;
        try { link.Dispose(); } catch (Exception ex) { _log("Console : fermeture de la liaison : " + ex.Message); }
        _dispatch(() => { Status = null; IsLinkUp = false; RefreshLabels(); });
    }

    /// <summary>
    /// Nouvelle configuration (ENREGISTRER de la fenetre Parametres) : les regles sont rechargees ; la liaison est rouverte seulement si
    /// l'adresse, le port, le pilote ou le decoupage ont change ; la capture suit la case a cocher.
    /// </summary>
    public void Apply(ConsoleMapping mapping)
    {
        bool sameLink = mapping.SameLinkAs(Mapping);
        Mapping = mapping;
        _matcher.SetTriggers(mapping.Triggers());
        if (!mapping.IsConfigured) { Disconnect(); RefreshLabels(); return; }
        if (!sameLink || _link is null) Connect(mapping.Host, mapping.Port, mapping.Framing, mapping.CaptureEnabled);
        else { _link.CaptureEnabled = mapping.CaptureEnabled; RefreshLabels(); }
    }

    private void OnLinkStatusChanged(ConsoleLinkStatus status) => _dispatch(() =>
    {
        if (_disposed) return;
        Status = status;
        IsLinkUp = status.IsConnected;
        RefreshLabels();
    });

    private void OnFrame(ConsoleFrame frame)
    {
        var message = ConsoleMessage.Parse(frame.Bytes);
        ConsoleEvent? evt = null;
        ConsoleMeters? meters = null;
        lock (_gate)
        {
            _recent.Enqueue(frame);
            while (_recent.Count > RecentCapacity) _recent.Dequeue();
            switch (message)
            {
                case ConsoleMeters m:
                    _meterFrames++;
                    _lastMeters = m;
                    var now = _clock.UtcNow;
                    if (_lastMetersRaisedUtc is null || now - _lastMetersRaisedUtc.Value >= MetersThrottle || now < _lastMetersRaisedUtc.Value)
                    {
                        _lastMetersRaisedUtc = now;
                        meters = m;
                    }
                    break;
                case ConsoleFaderValue v when _lastFaderValues.TryGetValue(v.Fader, out var last) && last == v.Value:
                    _repeatedFaderValues++;
                    break;
                case ConsoleFaderValue v:
                    _lastFaderValues[v.Fader] = v.Value;
                    evt = Remember(frame, message);
                    break;
                default:
                    evt = Remember(frame, message);
                    break;
            }
        }
        var edges = _matcher.Feed(frame);
        _dispatch(() =>
        {
            if (_disposed) return;
            try { FrameReceived?.Invoke(frame); }
            catch (Exception ex) { _log("Console : abonne en erreur : " + ex.Message); }
            if (evt is not null)
            {
                try { EventReceived?.Invoke(evt); }
                catch (Exception ex) { _log("Console : abonne en erreur : " + ex.Message); }
            }
            if (meters is not null)
            {
                try { MetersChanged?.Invoke(meters); }
                catch (Exception ex) { _log("Console : abonne en erreur : " + ex.Message); }
            }
            foreach (var edge in edges)
            {
                var rule = Mapping.Rules.FirstOrDefault(r => r.Id == edge.Key);
                if (rule is not null) Execute(rule, edge.IsOn, simulated: false);
            }
        });
    }

    /// <summary>Sous le verrou : range un evenement hors mesureurs dans l'anneau des 300 derniers.</summary>
    private ConsoleEvent Remember(ConsoleFrame frame, ConsoleMessage? message)
    {
        var evt = new ConsoleEvent(frame, message);
        _events.Enqueue(evt);
        while (_events.Count > EventCapacity) _events.Dequeue();
        return evt;
    }

    private void RefreshLabels()
    {
        if (!Mapping.IsConfigured) { StatusLabel = ""; Tooltip = "Aucune console configurée (Paramètres › Console)"; return; }
        var s = Status;
        StatusLabel = s is { State: ConsoleLinkState.Connected } ? "CONSOLE OK" : s is { State: ConsoleLinkState.Connecting } ? "CONSOLE : CONNEXION…" : "CONSOLE PERDUE";
        Tooltip = Describe(s) + (string.IsNullOrEmpty(LastEventText) ? "" : Environment.NewLine + "Dernier événement : " + LastEventText);
    }

    /// <summary>Phrase d'etat pour la fenetre Parametres et l'infobulle de la puce.</summary>
    public string Describe(ConsoleLinkStatus? s)
    {
        if (s is null) return Mapping.IsConfigured ? "Non connectée." : "Aucune console configurée.";
        string where = $"{ConsoleLabels.Driver(Mapping.Driver)} {s.Host}:{s.Port}";
        switch (s.State)
        {
            case ConsoleLinkState.Connected:
                string since = s.ConnectedSinceUtc is { } c ? " depuis " + c.ToLocalTime().ToString("HH:mm:ss") : "";
                string last = s.LastFrameUtc is { } l ? $" · dernière trame {l.ToLocalTime():HH:mm:ss}" : " · aucune trame reçue";
                return $"Connectée{since} · {where} · {s.FramesReceived} trame(s), {Kilo(s.BytesReceived)}{last}" + (s.Resyncs > 0 ? $" · {s.Resyncs} recalage(s)" : "");
            case ConsoleLinkState.Connecting:
                return $"Connexion à {where}… (essai {s.Attempts})" + (s.LastError is null ? "" : " · " + s.LastError);
            default:
                string retry = s.NextAttemptUtc is { } n && n > _clock.UtcNow ? $" · nouvel essai dans {Math.Max(1, (int)Math.Ceiling((n - _clock.UtcNow).TotalSeconds))} s" : "";
                return $"Déconnectée · {where}" + (s.LastError is null ? "" : " · " + s.LastError) + retry;
        }
    }

    private static string Kilo(long bytes) => bytes < 1024 ? $"{bytes} o" : bytes < 1024 * 1024 ? $"{bytes / 1024.0:0.#} ko" : $"{bytes / (1024.0 * 1024):0.#} Mo";

    // ------------------------------------------------------------------ execution

    /// <summary>Bouton « Tester » : la regle s'execute comme si la console avait envoye le front (memes gardes).</summary>
    public string Simulate(ConsoleRule rule, bool isOn) => Execute(rule, isOn, simulated: true);

    /// <summary>Execute une regle pour un front ; retourne la phrase ecrite dans le journal.</summary>
    public string Execute(ConsoleRule rule, bool isOn, bool simulated)
    {
        string what = ConsoleLabels.Describe(rule);
        string edge = isOn ? "activé" : "relâché";
        string head = simulated ? "Console (test) : " : "Console : ";
        string prefix = head + $"« {rule.Label} » {edge} → {what}";
        string outcome;
        string? line = null;
        if (Actions is null || !IsStationOpen()) outcome = " : ignoré, aucune antenne ouverte sur ce poste";
        else if (!rule.IsEnabled && !simulated) outcome = " : règle désactivée";
        else if (Actions.IsTransportLocked && ConsoleRule.IsTransport(rule.Action))
        {
            // Verrou de transport en AUTO (complement ADR-0008 du 2026-10) : un fader ouvert ou ferme par megarde n'interrompt pas l'automation.
            // « Console : « Fader 1 ouvert » ignoré en AUTO », puis le front et l'action en clair.
            outcome = " : ignoré en AUTO (sécurité)";
            line = $"{head}« {rule.Label} » ignoré en AUTO — {edge} → {what}";
        }
        else
        {
            string? refusal;
            try { refusal = Perform(rule, isOn, Actions); }
            catch (Exception ex) { refusal = ex.Message; }
            outcome = refusal is null ? "" : " : " + refusal;
        }
        line ??= prefix + outcome;
        _log(line);
        LastEventText = $"{_clock.UtcNow.ToLocalTime():HH:mm:ss} {rule.Label} {edge}" + (outcome.Length == 0 ? "" : outcome);
        LastEventUtc = _clock.UtcNow;
        RefreshLabels();
        try { RuleExecuted?.Invoke(line); } catch (Exception) { }
        return line;
    }

    /// <summary>Retourne null si rien n'etait a faire ou si la commande est passee ; sinon la phrase de refus. Le front relache n'agit qu'en mode Suivi.</summary>
    private static string? Perform(ConsoleRule rule, bool isOn, IConsoleActions a)
    {
        bool tally = rule.Mode == ConsoleRuleMode.Tally && ConsoleRule.UsesMode(rule.Action);
        if (!isOn && !tally) return "le relâchement n'agit pas en mode impulsion";
        switch (rule.Action)
        {
            case ConsoleActionKind.DeckAPlay:
            case ConsoleActionKind.DeckBPlay:
            {
                string deck = rule.Action == ConsoleActionKind.DeckAPlay ? "A" : "B";
                if (isOn) return a.PlayDeck(deck);
                return rule.Release == ConsoleReleaseAction.Fade ? a.FadeDeck(deck) : a.StopDeck(deck);
            }
            case ConsoleActionKind.DeckAPfl:
            case ConsoleActionKind.DeckBPfl:
            {
                string deck = rule.Action == ConsoleActionKind.DeckAPfl ? "A" : "B";
                return tally ? a.PflDeck(deck, isOn) : a.PflDeck(deck, null);
            }
            case ConsoleActionKind.Cartwall:
                if (!tally) return a.ClickCart(rule.CartIndex);
                return isOn ? a.StartCart(rule.CartIndex) : a.StopCart(rule.CartIndex);
            case ConsoleActionKind.PlayNext: return a.PlayNext();
            case ConsoleActionKind.Fade: return a.Fade();
            case ConsoleActionKind.Stop: return a.Stop();
            case ConsoleActionKind.ModeAuto: return a.SetMode(PlayoutMode.Auto);
            case ConsoleActionKind.ModeAssist: return a.SetMode(PlayoutMode.Assist);
            case ConsoleActionKind.ModeLive: return a.SetMode(PlayoutMode.Live);
            case ConsoleActionKind.ServerTrigger:
            {
                string key = (rule.ServerKey ?? "").Trim();
                if (key.Length == 0) return "clé du déclencheur serveur vide";
                if (!isOn) key += ":off";
                // Le serveur repond de facon asynchrone : le refus eventuel est journalise a l'arrivee.
                _ = a.ServerTriggerAsync(key);
                return null;
            }
            default: return "action inconnue";
        }
    }

    public void Dispose()
    {
        _disposed = true;
        Disconnect();
    }
}

/// <summary>Les actions de console sur la fenetre d'antenne : les memes commandes que les boutons (exclusivite A / B, droits, CanExecute inchanges).</summary>
public sealed class MainViewModelConsoleActions : IConsoleActions
{
    private readonly MainViewModel _main;
    private readonly Func<string, Task<string?>>? _serverTrigger;
    private readonly Action<string> _log;

    public MainViewModelConsoleActions(MainViewModel main, Func<string, Task<string?>>? serverTrigger, Action<string> log)
    {
        _main = main;
        _serverTrigger = serverTrigger;
        _log = log;
    }

    private DeckViewModel? Deck(string name) => _main.Decks.FirstOrDefault(d => d.Name.Equals(name, StringComparison.OrdinalIgnoreCase));

    /// <summary>Refus d'un geste de transport en AUTO (le service le filtre deja ; garde pour un appel direct).</summary>
    private const string LockedInAuto = "ignoré en AUTO (sécurité)";

    /// <summary>L'antenne est en AUTO : les actions de transport de la console sont ignorees (complement ADR-0008 du 2026-10).</summary>
    public bool IsTransportLocked => _main.IsTransportLocked;

    public string? PlayDeck(string deck)
    {
        if (Deck(deck) is not { } d) return $"deck {deck} introuvable";
        if (!_main.HasControl) return "ce poste ne tient pas l'antenne";
        if (_main.IsTransportLocked) return LockedInAuto;
        if (d.Item is null) return $"deck {deck} vide";
        if (!d.PlayCommand.CanExecute(null)) return d.IsOnAir ? $"deck {deck} déjà à l'antenne" : d.IsBlocked ? $"deck {deck} bloqué : {d.BlockedText}" : $"deck {deck} pas prêt";
        d.PlayCommand.Execute(null);
        return null;
    }

    public string? StopDeck(string deck)
    {
        if (Deck(deck) is not { } d) return $"deck {deck} introuvable";
        if (!_main.HasControl) return "ce poste ne tient pas l'antenne";
        if (_main.IsTransportLocked) return LockedInAuto;
        if (!d.StopCommand.CanExecute(null)) return $"deck {deck} n'est pas à l'antenne";
        d.StopCommand.Execute(null);
        return null;
    }

    public string? FadeDeck(string deck)
    {
        if (Deck(deck) is not { } d) return $"deck {deck} introuvable";
        if (!_main.HasControl) return "ce poste ne tient pas l'antenne";
        if (_main.IsTransportLocked) return LockedInAuto;
        if (!d.FadeCommand.CanExecute(null)) return $"deck {deck} n'est pas à l'antenne";
        d.FadeCommand.Execute(null);
        return null;
    }

    public string? PflDeck(string deck, bool? on)
    {
        if (Deck(deck) is not { } d) return $"deck {deck} introuvable";
        if (on is { } wanted && d.IsPflPlaying == wanted) return null; // deja dans l'etat voulu
        if (!d.PflCommand.CanExecute(null)) return d.Item is null ? $"deck {deck} vide" : "pré-écoute indisponible";
        d.PflCommand.Execute(null);
        return null;
    }

    public string? ClickCart(int oneBased)
    {
        if (!_main.HasControl) return "ce poste ne tient pas l'antenne";
        _main.Cartwall.TriggerCommand.Execute(oneBased.ToString(System.Globalization.CultureInfo.InvariantCulture));
        return null;
    }

    public string? StartCart(int oneBased) => _main.HasControl ? _main.Cartwall.StartCart(oneBased) : "ce poste ne tient pas l'antenne";
    public string? StopCart(int oneBased) => _main.HasControl ? _main.Cartwall.StopCart(oneBased) : "ce poste ne tient pas l'antenne";

    public string? PlayNext() => Run(_main.PlayNextCommand, "PLAY NEXT");
    public string? Fade() => Run(_main.FadeCurrentCommand, "FADE");
    public string? Stop() => Run(_main.StopAllCommand, "STOP");

    public string? SetMode(PlayoutMode mode)
    {
        if (!_main.SetModeCommand.CanExecute(mode)) return "ce poste ne tient pas l'antenne";
        _main.SetModeCommand.Execute(mode);
        return null;
    }

    public async Task<string?> ServerTriggerAsync(string key)
    {
        if (_serverTrigger is null) return "pas de serveur relié";
        try
        {
            var refusal = await _serverTrigger(key);
            if (refusal is not null) _log($"Console : déclencheur serveur « {key} » refusé : {refusal}");
            return refusal;
        }
        catch (Exception ex)
        {
            _log($"Console : déclencheur serveur « {key} » : {ex.Message}");
            return ex.Message;
        }
    }

    private string? Run(System.Windows.Input.ICommand command, string label)
    {
        if (_main.HasControl && _main.IsTransportLocked) return $"{label} {LockedInAuto}";
        if (!command.CanExecute(null)) return $"{label} indisponible : ce poste ne tient pas l'antenne";
        command.Execute(null);
        return null;
    }
}
