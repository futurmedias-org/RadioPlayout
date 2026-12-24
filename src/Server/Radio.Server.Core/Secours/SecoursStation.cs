using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Secours;

/// <summary>
/// Veille : pas encore de nouvelles de la source au demarrage (<see cref="Waiting"/>), source vue (<see cref="Standby"/>). Coupure : le moteur joue (<see cref="OnAir"/>).
/// Retour : la source est revenue, Icecast y a deja ramene les auditeurs ; le moteur continue un court moment (<see cref="Returning"/>), puis son fondu (<see cref="Fading"/>).
/// </summary>
public enum SecoursState { Waiting, Standby, OnAir, Returning, Fading }

/// <summary>
/// Le secours d'une station (ADR-0051) : tient l'encodeur permanent vers <c>/&lt;station&gt;-secours</c> et les relais, suit l'instantane de la base, decide au rythme du
/// sondage d'Icecast. Tout se decide dans <see cref="TickAsync"/>, un appel a la fois ; l'instantane arrive d'une autre boucle (publication atomique) : une base lente ou
/// absente ne retarde jamais la detection. Rien ici n'ecrit en base : il n'y a que des lectures, par <see cref="SecoursReader"/>.
/// </summary>
public sealed class SecoursStation : IAsyncDisposable
{
    private readonly SecoursStationInfo _info;
    private readonly SecoursOptions _o;
    private readonly ISecoursFactory _factory;
    private readonly IClock _clock;
    private readonly ILogger _log;
    private readonly Func<CancellationToken, Task<SecoursLive>>? _refresh;
    private readonly object _gate = new();
    private readonly Dictionary<long, (EncoderProfileDto Target, string Url, IStreamRelay Relay)> _relays = new();
    private readonly HashSet<string> _refusals = new();
    private SecoursLive? _live;
    private SecoursLive? _reconciled;
    private SecoursPlan? _plan;
    private SecoursPlan? _planInPlayout;
    private ISecoursOutput? _output;
    private EncoderProfileDto? _primary;
    private ISecoursPlayout? _playout;
    private string? _display;
    private string? _lastNotice;
    private DateTime? _firstAnswerUtc;
    private string? _noPrimaryReason;
    private DateTime? _waitingSinceUtc;
    private bool _waitingWarned;
    private DateTime _returnAtUtc;
    private DateTime _fadeEndUtc;

    /// <param name="refresh">Lecture d'un instantane frais a la perte de la source (bornee par <see cref="SecoursOptions.LossRefreshTimeout"/>) ; null = ce qu'on a.</param>
    public SecoursStation(SecoursStationInfo info, SecoursOptions options, ISecoursFactory factory, IClock? clock = null, ILogger? log = null, Func<CancellationToken, Task<SecoursLive>>? refresh = null)
    {
        _info = info;
        _o = options;
        _factory = factory;
        _clock = clock ?? SystemClock.Instance;
        _log = log ?? NullLogger.Instance;
        _refresh = refresh;
    }

    public SecoursStationInfo Info => _info;
    public SecoursState State { get; private set; } = SecoursState.Waiting;
    /// <summary>La sortie locale surveillee ; null sans sortie vers l'Icecast local (rien a secourir).</summary>
    public EncoderProfileDto? Primary => _primary;
    public EncoderStatusDto? OutputStatus => _output?.Status;
    public IReadOnlyList<EncoderStatusDto> RelayStatuses { get { lock (_gate) return _relays.Values.Select(r => r.Relay.Status).ToList(); } }
    public PlaylistEntry? Current => _playout?.Current;
    public TimeSpan Position => _playout?.Position ?? TimeSpan.Zero;
    /// <summary>Tache du tour en cours (la boucle n'en lance pas un second tant qu'il tourne).</summary>
    internal Task? TickTask { get; set; }

    public void Update(SecoursLive live) => Volatile.Write(ref _live, live);
    public void Update(SecoursPlan plan) => Volatile.Write(ref _plan, plan);

    /// <summary>La sortie vers l'Icecast local : /&lt;code&gt; de preference, sinon la premiere qui le vise. Sans Icecast maison connu, /&lt;code&gt; seulement.</summary>
    public static EncoderProfileDto? SelectPrimary(IReadOnlyList<EncoderProfileDto> profiles, IReadOnlyDictionary<long, string> relays, string stationCode, HouseIcecastOptions? house)
    {
        string mount = HouseIcecastOptions.MountFor(stationCode);
        var candidates = profiles.Where(p => p.IsEnabled && p.ServerKind == StreamServerKind.Icecast2 && !relays.ContainsKey(p.Id)).OrderBy(p => p.Id).ToList();
        bool Same(EncoderProfileDto p) => string.Equals(RelayRules.Normalize(p.Mount), mount, StringComparison.OrdinalIgnoreCase);
        if (house is null) return candidates.FirstOrDefault(Same);
        var local = candidates.Where(house.Targets).ToList();
        return local.FirstOrDefault(Same) ?? local.FirstOrDefault();
    }

    /// <summary>
    /// Le profil de l'encodeur permanent : ceux de la sortie locale (codec, debit, frequence, arguments ffmpeg, identifiants, nom du flux : le repli d'Icecast ne supporte pas
    /// un autre format), sur le montage de secours, cache des annuaires, titres tout de suite. Pas de processeur externe : le secours n'a pas de traitement.
    /// </summary>
    public static EncoderProfileDto SecoursProfile(EncoderProfileDto primary) => primary with
    {
        Name = "secours",
        Mount = primary.Mount.TrimEnd('/') + SecoursOptions.MountSuffix,
        IsPublic = false,
        MetadataMode = MetadataMode.Immediate,
        MetadataDelaySeconds = 0,
        MetadataMount = null,
        ProcessorCommand = null,
        SignalSource = EncoderSignalSource.Dry,
    };

    /// <summary>Un tour : aligne l'encodeur et les relais sur l'instantane, publie le titre, puis decide d'apres le releve d'Icecast.</summary>
    public async Task TickAsync(IcecastStatusSample status, CancellationToken ct = default)
    {
        var now = _clock.UtcNow;
        var live = Volatile.Read(ref _live);
        if (live is not null && !ReferenceEquals(live, _reconciled))
        {
            _reconciled = live;
            await ReconcileAsync(live, now);
        }
        WatchWaiting(now, status);
        var primary = _primary;
        if (primary is null) return;
        if (!status.Reachable) return; // Icecast ne repond pas : ni perte ni retour, personne ne peut rien entendre de toute facon.
        _firstAnswerUtc ??= now;
        bool hasSource = status.HasSource(primary.Mount);
        switch (State)
        {
            case SecoursState.Waiting:
                if (hasSource) { State = SecoursState.Standby; _log.LogInformation("Secours {Code} : source {Mount} vue, en veille", _info.Code, primary.Mount); }
                else if (now - _firstAnswerUtc.Value >= _o.InitialGrace) await TryTakeOverAsync(now, primary, ct);
                break;
            case SecoursState.Standby:
                if (!hasSource) await TryTakeOverAsync(now, primary, ct);
                break;
            case SecoursState.OnAir:
                if (hasSource)
                {
                    State = SecoursState.Returning;
                    _returnAtUtc = now + _o.ReturnDelay;
                    _log.LogInformation("Secours {Code} : source {Mount} revenue, les auditeurs y retournent ; fin du secours dans {Delay} s", _info.Code, primary.Mount, _o.ReturnDelay.TotalSeconds);
                }
                else TopUp();
                break;
            case SecoursState.Returning:
                if (!hasSource) { State = SecoursState.OnAir; _log.LogWarning("Secours {Code} : source {Mount} de nouveau perdue, le secours continue", _info.Code, primary.Mount); }
                else if (now >= _returnAtUtc)
                {
                    _playout?.FadeOut(_o.ReturnFade);
                    _fadeEndUtc = now + _o.ReturnFade;
                    State = SecoursState.Fading;
                }
                break;
            case SecoursState.Fading:
                if (now >= _fadeEndUtc)
                {
                    await StopPlayoutAsync();
                    State = SecoursState.Standby;
                    _log.LogInformation("Secours {Code} : retour au silence", _info.Code);
                }
                break;
        }
    }

    // ------------------------------------------------------------------ attente

    /// <summary>
    /// En attente, le secours ne protege personne : sans sortie locale, il n'a meme pas d'encodeur. Le serveur le sait aussi (administration, alerte, metrique), mais un serveur arrete ne dit
    /// plus rien : le journal de ce processus le dit de son cote, une fois par episode. Rien n'est ecrit ailleurs que dans ce journal.
    /// </summary>
    private void WatchWaiting(DateTime now, IcecastStatusSample status)
    {
        if (State != SecoursState.Waiting)
        {
            if (_waitingWarned) _log.LogInformation("Secours {Code} : de nouveau une source, en veille", _info.Code);
            _waitingSinceUtc = null;
            _waitingWarned = false;
            return;
        }
        _waitingSinceUtc ??= now;
        var waited = now - _waitingSinceUtc.Value;
        if (_waitingWarned || waited < _o.WaitingWarning) return;
        _waitingWarned = true;
        _log.LogWarning("Secours {Code} : sans source depuis {Seconds:F0} s : {Reason}. Le secours ne peut pas prendre le relais tant que cela dure : si le serveur s'arrête, les auditeurs n'entendront rien.",
            _info.Code, waited.TotalSeconds, WaitingReason(status));
    }

    private string WaitingReason(IcecastStatusSample status)
    {
        if (_primary is not { } primary) return _noPrimaryReason ?? $"aucune sortie locale active vers {HouseIcecastOptions.MountFor(_info.Code)} (désactivée ou supprimée)";
        if (!status.Reachable) return $"Icecast {primary.Host}:{primary.Port} ne répond pas";
        return $"pas de source sur {primary.Mount} et rien à reprendre";
    }

    // ------------------------------------------------------------------ prise d'antenne

    private async Task TryTakeOverAsync(DateTime now, EncoderProfileDto primary, CancellationToken ct)
    {
        var live = await FreshSnapshotAsync(ct);
        if (live is null) { Notice($"source {primary.Mount} perdue, mais aucun instantane de la base : rien a reprendre"); return; }
        // Le studio tient l'antenne : le flux du serveur etait du silence, rien a reprendre. Le bail expire vite si le serveur est mort (il passe par lui) : on regarde a chaque tour.
        if (live.StudioHolds(now)) { Notice($"source {primary.Mount} perdue, mais le studio « {live.LockHolder} » tient l'antenne : silence"); return; }
        var plan = Volatile.Read(ref _plan);
        if (live.Lines.Count == 0 && (plan is null || plan.Hours.Count == 0)) { Notice($"source {primary.Mount} perdue, playlist vide et aucune heure a venir : silence"); return; }
        _lastNotice = null;
        var age = now - live.ReadAtUtc;
        var playout = _factory.CreatePlayout(_info);
        playout.LineStarted += OnLineStarted;
        try { playout.Start(live, plan); }
        catch
        {
            await playout.DisposeAsync();
            throw;
        }
        _playout = playout;
        _planInPlayout = plan;
        _output?.Attach(playout.Pcm);
        State = SecoursState.OnAir;
        var onAir = live.OnAirLine;
        _log.LogWarning("Secours {Code} : source {Mount} perdue, le secours prend le relais{Line} (instantane vieux de {Age:F1} s)", _info.Code, primary.Mount,
            onAir is null ? "" : $" sur « {onAir.Artist} - {onAir.Title} »", Math.Max(0, age.TotalSeconds));
    }

    /// <summary>L'instantane le plus frais possible, sans jamais attendre : la position notee par un arret propre arrive en base dans la seconde, mais la base a pu tomber aussi.</summary>
    private async Task<SecoursLive?> FreshSnapshotAsync(CancellationToken ct)
    {
        var known = Volatile.Read(ref _live);
        if (_refresh is null) return known;
        try
        {
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
            cts.CancelAfter(_o.LossRefreshTimeout);
            var fresh = await _refresh(cts.Token);
            Volatile.Write(ref _live, fresh);
            return fresh;
        }
        catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested)
        {
            _log.LogWarning("Secours {Code} : base pas lue a la perte de la source ({Error}) : dernier instantane", _info.Code, ex.Message);
            return known;
        }
    }

    private void OnLineStarted(PlaylistEntry entry, TimeSpan position)
    {
        _log.LogInformation("Secours {Code} : a l'antenne « {Artist} - {Title} » a {Position:m\\:ss}", _info.Code, entry.Artist, entry.Title, position);
        var plan = Volatile.Read(ref _plan);
        PublishTitle(NowPlayingFormatter.Display(plan?.NowPlaying ?? new NowPlayingOptions(DefaultDisplay: _info.Code), _info.Code, entry.Kind, entry.Artist, entry.Title, (int)entry.AirLength.TotalMilliseconds, entry.StartedAtUtc ?? _clock.UtcNow));
    }

    /// <summary>Coupure longue : les heures du log lues depuis le debut de la coupure rejoignent la playlist (sans effet si la base est absente, ou sur une heure deja la).</summary>
    private void TopUp()
    {
        var plan = Volatile.Read(ref _plan);
        if (plan is null || ReferenceEquals(plan, _planInPlayout)) return;
        _planInPlayout = plan;
        _playout?.AddHours(plan.Hours);
    }

    private async Task StopPlayoutAsync()
    {
        _output?.Attach(null);
        var playout = _playout;
        _playout = null;
        if (playout is null) return;
        playout.LineStarted -= OnLineStarted;
        await playout.DisposeAsync();
    }

    private void Notice(string message)
    {
        if (message == _lastNotice) return;
        _lastNotice = message;
        _log.LogWarning("Secours {Code} : {Message}", _info.Code, message);
    }

    // ------------------------------------------------------------------ encodeur, relais, titre

    private async Task ReconcileAsync(SecoursLive live, DateTime now)
    {
        await ReconcileOutputAsync(live);
        await ReconcileRelaysAsync(live);
        // Hors coupure, le titre suit la ligne a l'antenne d'apres la base : les auditeurs passes au secours et les relais l'ont deja au bon moment. Pendant une coupure, c'est le moteur.
        if (State is SecoursState.Waiting or SecoursState.Standby or SecoursState.Returning && !live.StudioHolds(now) && live.OnAirLine is { } line)
        {
            var plan = Volatile.Read(ref _plan);
            PublishTitle(NowPlayingFormatter.Display(plan?.NowPlaying ?? new NowPlayingOptions(DefaultDisplay: _info.Code), _info.Code, line.Kind, line.Artist, line.Title, (int)line.AirLength.TotalMilliseconds, line.StartedAtUtc ?? now));
        }
    }

    private async Task ReconcileOutputAsync(SecoursLive live)
    {
        var primary = SelectPrimary(live.Profiles, live.Relays, _info.Code, _o.Icecast);
        _noPrimaryReason = null;
        if (primary is not null && primary.Codec is not (StreamCodec.Mp3 or StreamCodec.Aac))
        {
            Notice($"sortie locale {primary.Mount} en {primary.Codec.ToString().ToUpperInvariant()} : le repli ne prend que MP3 et AAC, pas de secours pour cette station");
            _noPrimaryReason = $"sortie locale {primary.Mount} en {primary.Codec.ToString().ToUpperInvariant()}, le repli ne prend que MP3 et AAC";
            primary = null;
        }
        if (primary is null)
        {
            if (_primary is null && _output is null) return;
            // Sortie retiree ou desactivee : plus rien a secourir, le silence ne protege plus personne.
            _log.LogInformation("Secours {Code} : plus de sortie locale active, encodeur de secours arrete", _info.Code);
            await StopPlayoutAsync();
            await StopOutputAsync();
            _primary = null;
            State = SecoursState.Waiting;
            _firstAnswerUtc = null;
            return;
        }
        var profile = SecoursProfile(primary);
        if (_output is not null && _output.Profile == profile) { _primary = primary; return; }
        if (_output is not null && State is not (SecoursState.Waiting or SecoursState.Standby)) return; // pendant une coupure, on ne touche a rien : au retour
        await StopOutputAsync();
        _primary = primary;
        var output = _factory.CreateOutput(_info, profile);
        _log.LogInformation("Secours {Code} : encodeur vers {Host}:{Port}{Mount}, {Format}", _info.Code, profile.Host, profile.Port, profile.Mount, FfmpegStreamEncoder.Describe(profile.Codec, profile.BitrateKbps));
        output.Start();
        if (_display is { } d) output.SetMetadata(d);
        _output = output;
    }

    private async Task StopOutputAsync()
    {
        var output = _output;
        _output = null;
        if (output is not null) await output.DisposeAsync();
    }

    private async Task ReconcileRelaysAsync(SecoursLive live)
    {
        var wanted = new Dictionary<long, (EncoderProfileDto Target, string Url)>();
        foreach (var target in live.Profiles.Where(p => p.IsEnabled && live.Relays.ContainsKey(p.Id)))
        {
            string mount = live.Relays[target.Id];
            var source = RelayRules.FindSource(live.Profiles, mount, target.Id);
            string? refusal = RelayRules.Refusal(target, source, mount, source is not null && live.Relays.ContainsKey(source.Id));
            if (refusal is not null)
            {
                // Une seule fois par raison : le refus reste affiche dans le journal sans le noyer.
                if (_refusals.Add(target.Name + "|" + refusal)) _log.LogError("Secours {Code} : relais « {Name} » refuse : {Refusal}", _info.Code, target.Name, refusal);
                continue;
            }
            wanted[target.Id] = (target, RelayRules.InputUrl(source!));
        }
        List<(long Id, IStreamRelay Relay)> toStop;
        lock (_gate) toStop = _relays.Where(kv => !wanted.TryGetValue(kv.Key, out var w) || w.Target != kv.Value.Target || w.Url != kv.Value.Url).Select(kv => (kv.Key, kv.Value.Relay)).ToList();
        foreach (var (id, relay) in toStop)
        {
            lock (_gate) _relays.Remove(id);
            _log.LogInformation("Secours {Code} : relais « {Name} » arrete", _info.Code, relay.Target.Name);
            await relay.DisposeAsync();
        }
        foreach (var (id, w) in wanted)
        {
            lock (_gate) { if (_relays.ContainsKey(id)) continue; }
            var relay = _factory.CreateRelay(_info, w.Target, w.Url);
            relay.Start();
            if (_display is { } d) relay.SetMetadata(d);
            lock (_gate) _relays[id] = (w.Target, w.Url, relay);
            _log.LogInformation("Secours {Code} : relais {Relay}", _info.Code, RelayRules.Describe(w.Target, live.Relays[id]));
        }
    }

    private void PublishTitle(string? display)
    {
        if (string.IsNullOrWhiteSpace(display)) return;
        List<IStreamRelay> relays;
        lock (_gate)
        {
            if (display == _display) return;
            _display = display;
            relays = _relays.Values.Select(r => r.Relay).ToList();
        }
        _output?.SetMetadata(display);
        foreach (var relay in relays) relay.SetMetadata(display);
    }

    public async ValueTask DisposeAsync()
    {
        await StopPlayoutAsync();
        await StopOutputAsync();
        List<IStreamRelay> relays;
        lock (_gate) { relays = _relays.Values.Select(r => r.Relay).ToList(); _relays.Clear(); }
        foreach (var relay in relays) await relay.DisposeAsync();
    }
}
