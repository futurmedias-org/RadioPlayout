using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Mixing;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core;

public enum ServerAirState { Stopped = 0, Standby = 1, OnAir = 2 }

public sealed record StationPlayoutOptions(
    string ServerId = "server",
    string ServerName = "Serveur",
    TimeSpan? ServerLease = null,
    TimeSpan? ClientLease = null,
    TimeSpan? CheckInterval = null,
    TimeSpan? HandoverFade = null,
    AutomationOptions? Automation = null,
    TimeZoneInfo? TimeZone = null,
    int PlayedRetention = PlaylistRetention.DefaultMaxPlayed,
    /// <summary>
    /// Le flux de secours couvre la station, pouvait prendre le relais et tourne (ADR-0051, lu au demarrage de la station) : pendant un arret de ce serveur, sans studio
    /// au verrou, la suite a continue sur lui. Au redemarrage, si la ligne interrompue ne reprend pas, l'antenne reprend la ou en est la suite, sans rejouer ce que
    /// le secours a diffuse (complement du 2026-11-08).
    /// </summary>
    bool SecoursCovers = false)
{
    public TimeSpan ServerLeaseValue => ServerLease ?? TimeSpan.FromSeconds(10);
    public TimeSpan ClientLeaseValue => ClientLease ?? TimeSpan.FromSeconds(5);
    public TimeSpan CheckIntervalValue => CheckInterval ?? TimeSpan.FromSeconds(1);
    /// <summary>Le verrou se relit a chaque tour de l'arbitre, le bail du serveur ne s'ecrit qu'au tiers de sa duree : deux renouvellements peuvent se perdre avant son expiration.</summary>
    public TimeSpan ServerRenewValue => TimeSpan.FromTicks(ServerLeaseValue.Ticks / 3);
    public TimeSpan HandoverFadeValue => HandoverFade ?? TimeSpan.FromSeconds(1.5);
    /// <summary>Fuseau de la station : borne l'heure locale en cours pour la retention des lignes jouees (UTC par defaut).</summary>
    public TimeZoneInfo TimeZoneValue => TimeZone ?? TimeZoneInfo.Utc;
}

/// <summary>
/// Tient l'antenne d'une station cote serveur. Arbitre du verrou :
///  - personne ne tient l'antenne, ou bail expire  → le serveur prend le verrou et reprend a l'heure courante (fondu) ;
///  - un client tient l'antenne (studio local)     → veille chaude : playlist suivie, players prets, rien a l'antenne ;
///  - le serveur tient l'antenne                   → renouvellement du bail, automation AUTO.
/// La perte de la base ne coupe jamais l'antenne : le verrou n'est pas relache, l'automation continue sur la
/// playlist en memoire, les ecritures sont rejouees au retour (DurableWriter).
/// C'est aussi le backend des appels client (heartbeat, prise / rendu d'antenne, as-run) que l'API exposera au jalon 11.
/// </summary>
public sealed class StationPlayoutService : IAsyncDisposable
{
    private readonly Func<RadioDbContext> _db;
    private readonly AudioEngine _audio;
    private readonly MixBus _bus;
    private readonly IClock _clock;
    private readonly StationPlayoutOptions _opt;
    private readonly ILogger _log;
    private readonly CancellationTokenSource _cts = new();
    private Task? _arbiter;
    private Guid _token;
    private DateTime _lastRenewUtc = DateTime.MinValue;
    private AirLockDto _lastKnownLock;
    private int _state;
    private DateTime _lastClientSeenUtc;

    public StationPlayoutService(int stationId, string stationCode, Func<RadioDbContext> db, AudioEngine audio, MixBus bus,
        AirLockService locks, DurableWriter writer, IClock? clock = null, StationPlayoutOptions? options = null, ILogger? log = null)
    {
        StationId = stationId;
        StationCode = stationCode;
        _db = db;
        _audio = audio;
        _bus = bus;
        Locks = locks;
        Writer = writer;
        _clock = clock ?? SystemClock.Instance;
        _opt = options ?? new StationPlayoutOptions();
        _log = log ?? NullLogger.Instance;
        _lastKnownLock = AirLockDto.Free(stationId);
        Store = new PlaylistStore(stationId, db, writer, log);
    }

    public int StationId { get; }
    public string StationCode { get; }
    public AirLockService Locks { get; }
    public DurableWriter Writer { get; }
    public PlaylistStore Store { get; }
    public AutomationEngine Engine { get; private set; } = null!;

    /// <summary>Auditeurs connectes a l'instant (ADR-0031), fourni par le sondeur des serveurs de flux ; null = inconnu.</summary>
    public Func<int?>? ListenerCount { get; set; }
    private readonly Dictionary<long, int?> _listenersAtStart = new();

    private int? TakeListenersAtStart(long entryId)
    {
        lock (_listenersAtStart) return _listenersAtStart.Remove(entryId, out var n) ? n : null;
    }
    public ServerAirState State => (ServerAirState)Volatile.Read(ref _state);
    public AirLockDto LastKnownLock => _lastKnownLock;
    public event Action<ServerAirState>? StateChanged;
    public event Action<IncidentDto>? IncidentRaised;

    /// <summary>Incident emis par un composant tiers (moteur d'actions, detection de silence) : journalise et ecrit en differe.</summary>
    public void RaiseIncident(IncidentDto incident) => RecordIncident(incident);

    // Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : la premiere prise d'antenne du processus reprend la ligne qui etait
    // a l'antenne ; dernier signe de vie du processus precedent lu dans le bail du verrou (arret brutal : il n'a pas pu noter son arret).
    private bool _restartResumePending;
    private DateTime? _previousLastAliveUtc;
    // Le processus precedent tenait-il l'antenne ? Faux si un studio (ou un autre serveur) tient le verrou au demarrage : ce que la veille
    // chaude jouait n'etait pas a l'antenne, sa ligne interrompue n'a pas d'as-run serveur (le studio ecrit le sien).
    private bool _previousHeldAir = true;
    // Le secours a-t-il pu tenir l'antenne pendant l'arret (complement ADR-0051 du 2026-11-08) ? Il se tait seulement quand un studio tient le verrou. Avec une
    // identite par pod (instanceId: pod), apres un arret brutal le verrou est encore au nom de l'ancien pod : un serveur, pas un studio, le secours a joue.
    private bool _noStudioAtStop = true;

    public async Task StartAsync(CancellationToken ct = default)
    {
        var playlist = await Store.LoadAsync(ct);
        _restartResumePending = true;
        try
        {
            // Bail encore a notre nom : le processus precedent ne l'a pas rendu (arret brutal). Il le renouvelait au tiers de sa duree a l'antenne :
            // fin du bail - duree du bail = dernier signe de vie, a ce tiers pres (3 s). Arret propre : verrou rendu, l'arret est note sur la ligne.
            var previous = await Locks.GetAsync(StationId, ct);
            bool ours = previous.HolderKind == LockHolderKind.Server && previous.HolderId == _opt.ServerId;
            _previousHeldAir = ours || previous.HolderKind == LockHolderKind.None;
            _noStudioAtStop = previous.HolderKind != LockHolderKind.Client;
            if (ours && previous.LeaseUntilUtc is { } until)
                _previousLastAliveUtc = DateTime.SpecifyKind(until, DateTimeKind.Utc) - _opt.ServerLeaseValue;
        }
        catch (Exception ex) { _log.LogWarning("Verrou illisible au demarrage : {Error}", ex.Message); }
        foreach (var e in playlist.Snapshot().Where(e => e.Status == EntryStatus.Playing))
            _log.LogInformation("Redemarrage : {Entry} etait a l'antenne a l'arret (depart {Started:HH:mm:ss} UTC) ; repris a sa position a la prise d'antenne si possible{Secours}", e, e.StartedAtUtc,
                _opt.SecoursCovers && _noStudioAtStop ? ", sinon la suite la ou elle en est (flux de secours)" : "");
        // Heures des notes et incidents de l'automation (« saute : heure fixe 21:00 ») : heure locale de la station.
        var automation = _opt.Automation ?? new AutomationOptions();
        if (automation.TimeZone is null) automation = automation with { TimeZone = _opt.TimeZoneValue };
        Engine = new AutomationEngine(_audio, _bus, playlist, _clock, automation, _log) { Mode = PlayoutMode.Auto };
        Engine.EntryEvent += OnEntryEvent;
        Engine.OverlayEvent += OnOverlayEvent;
        Engine.Incident += i => RecordIncident(new IncidentDto(i.AtUtc, i.Kind, i.Message, i.EntryId, "server"));
        Engine.Start();
        SetState(ServerAirState.Standby);
        _arbiter = Task.Run(() => ArbiterLoopAsync(_cts.Token));
    }

    // ------------------------------------------------------------------
    // Arbitre
    // ------------------------------------------------------------------

    private async Task ArbiterLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try { await ArbitrateAsync(ct); }
            catch (OperationCanceledException) { break; }
            catch (Exception ex)
            {
                // Base injoignable : on garde l'etat courant. Si nous sommes a l'antenne, nous y restons.
                _log.LogWarning("Arbitre : {Error}", ex.Message);
                if (State == ServerAirState.Standby && _clock.UtcNow - _lastClientSeenUtc > _opt.ClientLeaseValue + _opt.CheckIntervalValue)
                {
                    // Le client ne nous parle plus (heartbeats passent par nous) et la base est muette : on reprend l'antenne.
                    TakeAir("base injoignable et client silencieux");
                }
            }
            // Retention des lignes jouees (une fois par minute, memoire seule : la base suit par le journal differe).
            if (_clock.UtcNow >= _nextPruneUtc)
            {
                _nextPruneUtc = _clock.UtcNow + PlaylistRetention.Period;
                try { PrunePlayed(); } catch (Exception ex) { _log.LogWarning("Retention de la playlist : {Error}", ex.Message); }
            }
            try { await Task.Delay(_opt.CheckIntervalValue, ct); } catch (OperationCanceledException) { break; }
        }
    }

    private DateTime _nextPruneUtc = DateTime.MinValue;

    /// <summary>
    /// Retire de la playlist en memoire les lignes jouees des heures precedentes (fin avant le debut de l'heure locale en cours,
    /// fuseau de la station) et borne les lignes jouees gardees dans l'heure a <see cref="StationPlayoutOptions.PlayedRetention"/>.
    /// Jamais la ligne a l'antenne ni une ligne en attente. Les lignes retirees sont effacees de PlaylistEntries par le magasin
    /// (l'as-run garde l'historique), donc pas ressuscitees au prochain demarrage. Retourne le nombre retire.
    /// </summary>
    public int PrunePlayed(DateTime? nowUtc = null)
    {
        int n = PlaylistRetention.Apply(Store.Playlist, nowUtc ?? _clock.UtcNow, _opt.TimeZoneValue, _opt.PlayedRetention);
        if (n > 0) _log.LogInformation("Playlist : {N} élément(s) joué(s) retiré(s)", n);
        return n;
    }

    private async Task ArbitrateAsync(CancellationToken ct)
    {
        var now = _clock.UtcNow;
        var current = await Locks.GetAsync(StationId, ct);
        _lastKnownLock = current;

        if (current.IsHeldAt(now) && current.HolderKind == LockHolderKind.Client)
        {
            _lastClientSeenUtc = now;
            if (State != ServerAirState.Standby) GoStandby(current.HolderName ?? "client");
            return;
        }

        if (current.IsHeldAt(now) && current.HolderId == _opt.ServerId)
        {
            if (_token == Guid.Empty)
            {
                // Bail laisse par le processus precedent (arret brutal) : meme detenteur, on reprend son jeton au lieu d'echouer au
                // renouvellement chaque seconde jusqu'a l'expiration du bail.
                var adopted = await Locks.TryAcquireAsync(StationId, _opt.ServerId, _opt.ServerName, LockHolderKind.Server, _opt.ServerLeaseValue, false, ct);
                if (adopted.Granted) { _token = adopted.Token!.Value; _lastKnownLock = adopted.Lock; _lastRenewUtc = now; }
            }
            else if (now - _lastRenewUtc >= _opt.ServerRenewValue)
            {
                if (await Locks.RenewAsync(StationId, _opt.ServerId, _token, _opt.ServerLeaseValue, ct)) _lastRenewUtc = now;
                else _log.LogWarning("Renouvellement du bail serveur refuse");
            }
            if (State != ServerAirState.OnAir) TakeAir("bail serveur retrouve");
            return;
        }

        // Libre ou expire : on prend.
        bool clientLost = current.HolderKind == LockHolderKind.Client;
        var result = await Locks.TryAcquireAsync(StationId, _opt.ServerId, _opt.ServerName, LockHolderKind.Server, _opt.ServerLeaseValue, false, ct);
        if (!result.Granted) { _log.LogInformation("Verrou non obtenu : {Msg}", result.Message); return; }
        _token = result.Token!.Value;
        _lastKnownLock = result.Lock;
        _lastRenewUtc = now;
        if (State != ServerAirState.OnAir)
        {
            if (clientLost)
            {
                var lostFor = now - (current.LeaseUntilUtc ?? now);
                RecordIncident(new IncidentDto(now, "reprise", $"Client « {current.HolderName} » perdu (bail expiré depuis {lostFor.TotalSeconds:F1} s) : le serveur reprend l'antenne", null, "server"));
            }
            TakeAir(clientLost ? "client perdu" : "antenne libre");
        }
    }

    private void TakeAir(string reason)
    {
        _log.LogInformation("Serveur a l'antenne ({Reason})", reason);
        SetState(ServerAirState.OnAir);
        Engine.Mode = PlayoutMode.Auto;
        if (_restartResumePending)
        {
            // Premiere prise d'antenne du processus : la ligne qui etait a l'antenne avant l'arret reprend a sa position (sinon reprise habituelle).
            // Le secours a tenu l'antenne pendant l'arret si la station est couverte (et lui en marche) et si aucun studio ne la tenait (sinon il se tait) :
            // la suite a continue, l'antenne la reprend la ou elle en est (complement ADR-0051 du 2026-11-08).
            _restartResumePending = false;
            Engine.ResumeAfterRestart(_previousLastAliveUtc, TimeSpan.FromSeconds(1), scheduleContinued: _opt.SecoursCovers && _noStudioAtStop);
        }
        else
        {
            // Retour d'un studio (rendu ou perdu) : la veille chaude a suivi la playlist ; ce qu'elle joue continue, rien ne part par-dessus.
            Engine.ResumeAtCurrentTime(TimeSpan.FromSeconds(1), continueOnAir: true);
        }
    }

    /// <summary>
    /// Arret propre du service (SIGINT / SIGTERM : arret ou mise a jour du conteneur, du pod ou du service) : le moteur s'arrete tout de suite,
    /// la ligne a l'antenne garde sa position exacte et l'instant de l'arret sans etre marquee jouee (complement ADR-0008 du 2026-10-03) ;
    /// l'ecriture part par le journal differe dans la seconde. A appeler avant de fermer les encodeurs : la position notee est celle du
    /// dernier son diffuse. Sans cet appel, DisposeAsync fait la meme chose plus tard.
    /// </summary>
    public void PrepareShutdown() => Engine?.Stop();

    private void GoStandby(string holder)
    {
        _log.LogInformation("Veille chaude : antenne tenue par {Holder}", holder);
        SetState(ServerAirState.Standby);
        Engine.FadeCurrent(_opt.HandoverFadeValue);
    }

    private void SetState(ServerAirState s)
    {
        if (State == s) return;
        Volatile.Write(ref _state, (int)s);
        StateChanged?.Invoke(s);
    }

    // ------------------------------------------------------------------
    // Backend des appels client (futur Radio.Server.Api)
    // ------------------------------------------------------------------

    public async Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest req, CancellationToken ct = default)
    {
        var now = _clock.UtcNow;
        if (req.ContractMajor != ContractVersion.Major)
            return new HeartbeatResponse(false, now, _lastKnownLock, false, $"Version de contrat {req.ContractMajor} incompatible avec {ContractVersion.Major}");
        bool renewed = false;
        if (req.HoldsAir && req.LockToken is { } token)
        {
            renewed = await Locks.RenewAsync(StationId, req.ClientId, token, _opt.ClientLeaseValue, ct);
            if (renewed) _lastClientSeenUtc = now;
        }
        var lockState = await Locks.GetAsync(StationId, ct);
        _lastKnownLock = lockState;
        return new HeartbeatResponse(true, now, lockState, renewed, renewed || !req.HoldsAir ? null : "Bail non renouvelé : l'antenne a changé de main");
    }

    /// <summary>Un client demande l'antenne (studio local). Le serveur passe en veille chaude avec fondu.</summary>
    public async Task<LockResult> RequestClientControlAsync(string clientId, string clientName, bool force = false, CancellationToken ct = default)
    {
        var result = await Locks.TryAcquireAsync(StationId, clientId, clientName, LockHolderKind.Client, _opt.ClientLeaseValue, force, ct);
        if (result.Granted)
        {
            _lastClientSeenUtc = _clock.UtcNow;
            _lastKnownLock = result.Lock;
            RecordIncident(new IncidentDto(_clock.UtcNow, "antenne", $"Antenne prise par le poste « {clientName} »{(force ? " (prise forcée)" : "")}", null, "server"));
            GoStandby(clientName);
        }
        return result;
    }

    /// <summary>Le client rend l'antenne proprement : le serveur reprend a l'heure courante avec fondu.</summary>
    public async Task<bool> ReleaseClientControlAsync(string clientId, Guid token, CancellationToken ct = default)
    {
        bool ok = await Locks.ReleaseAsync(StationId, clientId, token, ct);
        if (ok) RecordIncident(new IncidentDto(_clock.UtcNow, "antenne", $"Antenne rendue par le poste « {clientId} »", null, "server"));
        return ok;
    }

    /// <summary>As-run pousse par un client (eventuellement en differe). Deduplique par ClientKey.</summary>
    public async Task<int> AcceptAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default)
    {
        if (items.Count == 0) return 0;
        using var db = _db();
        var keys = items.Select(i => i.ClientKey).ToList();
        var existing = await db.AsRun.Where(a => a.StationId == StationId && keys.Contains(a.ClientKey)).Select(a => a.ClientKey).ToListAsync(ct);
        var known = existing.ToHashSet();
        int accepted = 0;
        foreach (var i in items)
        {
            if (!known.Add(i.ClientKey)) continue;
            db.AsRun.Add(ToRow(i));
            accepted++;
        }
        await db.SaveChangesAsync(ct);
        return accepted;
    }

    public StationStateDto GetState()
    {
        var snap = Engine.Snapshot();
        return new StationStateDto(StationId, StationCode, _clock.UtcNow, _lastKnownLock, (int)snap.Mode, State == ServerAirState.OnAir,
            snap.Entries.Select(PlaylistStore.ToDto).ToList(), snap.Current?.Id, (int)snap.CurrentRemaining.TotalMilliseconds,
            (int)snap.CurrentPosition.TotalMilliseconds, (int)snap.OffsetFromSchedule.TotalMilliseconds, snap.Conflicts.Select(c => c.Message).ToList(), Engine.IsPaused);
    }

    // ------------------------------------------------------------------
    // Journal
    // ------------------------------------------------------------------

    private void OnEntryEvent(EntryEvent e)
    {
        if (e.Kind == EntryEventKind.Started) { lock (_listenersAtStart) _listenersAtStart[e.Entry.Id] = ListenerCount?.Invoke(); return; }
        if (e.Kind is not (EntryEventKind.Ended or EntryEventKind.Cut or EntryEventKind.Interrupted)) return;
        if (State != ServerAirState.OnAir) return; // en veille chaude, ce que joue le serveur n'est pas a l'antenne
        if (e.Kind == EntryEventKind.Interrupted && !_previousHeldAir) return; // interrompue en veille chaude : jamais diffusee par le serveur
        var entry = e.Entry;
        // Une ligne = une diffusion (complement ADR-0008 du 2026-10-03) : une ligne reprise apres redemarrage garde son depart d'origine,
        // donc sa cle, et n'est ecrite qu'a sa fin, duree jouee sans le trou, note « repris après redémarrage (arrêt de 6 s) » ; une ligne
        // interrompue par l'arret et non reprise est ecrite a la reprise (Interrupted), note « interrompu (redémarrage) ».
        string? note = e.Kind == EntryEventKind.Cut ? (e.Note is null ? "coupé" : "coupé ; " + e.Note) : e.Note;
        if (note is { Length: > 256 }) note = note[..256];
        bool interrupted = e.Kind == EntryEventKind.Interrupted;
        var dto = new AsRunDto($"{_opt.ServerId}:{entry.Id}:{entry.StartedAtUtc?.Ticks ?? 0}", entry.MediaItemId, entry.Id, entry.Kind, entry.Title, entry.Artist,
            entry.StartedAtUtc ?? e.AtUtc, e.AtUtc, (int)e.Played.TotalMilliseconds, "server", _opt.ServerName, note,
            TakeListenersAtStart(entry.Id), interrupted ? null : ListenerCount?.Invoke());
        Writer.Enqueue("asrun:" + dto.ClientKey, async (db, ct) =>
        {
            if (await db.AsRun.AnyAsync(a => a.StationId == StationId && a.ClientKey == dto.ClientKey, ct)) return;
            db.AsRun.Add(ToRow(dto));
            if (dto.MediaItemId is { } mid)
            {
                var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == mid, ct);
                if (m is not null) { m.LastPlayedAt = dto.StartedAtUtc; m.PlayCount++; }
            }
            await db.SaveChangesAsync(ct);
        });
    }

    /// <summary>
    /// Voix posee pendant une ligne (complement ADR-0014 du 2026-10-01) : une ligne d'as-run Voicetrack a sa fin (ou a sa coupure), rattachee a
    /// la ligne hote (PlaylistEntryId), le voice track en MediaItemId ; cle distincte de celle de l'hote. Rien en veille chaude.
    /// </summary>
    private void OnOverlayEvent(OverlayEvent e)
    {
        if (e.Kind is not (EntryEventKind.Ended or EntryEventKind.Cut)) return;
        if (State != ServerAirState.OnAir) return;
        var dto = e.ToAsRun(_opt.ServerId, "server", _opt.ServerName);
        Writer.Enqueue("asrun:" + dto.ClientKey, async (db, ct) =>
        {
            if (await db.AsRun.AnyAsync(a => a.StationId == StationId && a.ClientKey == dto.ClientKey, ct)) return;
            db.AsRun.Add(ToRow(dto));
            await db.SaveChangesAsync(ct);
        });
    }

    private void RecordIncident(IncidentDto i)
    {
        IncidentRaised?.Invoke(i);
        Writer.Enqueue("incident", async (db, ct) =>
        {
            db.Incidents.Add(new IncidentRow { StationId = StationId, AtUtc = i.AtUtc, Kind = i.Kind, Message = i.Message.Length > 1024 ? i.Message[..1024] : i.Message, EntryId = i.EntryId, Source = i.Source });
            await db.SaveChangesAsync(ct);
        });
    }

    private AsRunEntry ToRow(AsRunDto i) => new()
    {
        StationId = StationId,
        MediaItemId = i.MediaItemId,
        PlaylistEntryId = i.PlaylistEntryId,
        Kind = i.Kind,
        Title = i.Title,
        Artist = i.Artist,
        StartedAtUtc = i.StartedAtUtc,
        EndedAtUtc = i.EndedAtUtc,
        PlayedMs = i.PlayedMs,
        Source = i.Source,
        HolderName = i.HolderName,
        ClientKey = i.ClientKey,
        Note = i.Note,
        ListenersStart = i.ListenersStart,
        ListenersEnd = i.ListenersEnd,
    };

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        if (_arbiter is not null) { try { await _arbiter; } catch (Exception) { } }
        Engine?.Dispose();
        if (State == ServerAirState.OnAir && _token != Guid.Empty)
        {
            try { await Locks.ReleaseAsync(StationId, _opt.ServerId, _token); } catch (Exception) { }
        }
        _cts.Dispose();
    }
}
