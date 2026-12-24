using Radio.Contracts;
using System.Collections.Concurrent;
using System.Diagnostics;
using System.Globalization;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Events;
using Radio.Audio.Fades;
using Radio.Audio.Mixing;
using Radio.Audio.Players;

namespace Radio.Automation;

public sealed record AutomationOptions(
    int PlayerCount = 3,
    TimeSpan? HardTimeFade = null,
    TimeSpan? PollInterval = null,
    bool HardTimesFireInAssist = true,
    bool CheckFilesExist = true,
    /// <summary>Rendu des elements « extraits à venir » (ADR-0029) ; null = ces elements sont sautes avec un incident.</summary>
    Radio.Audio.Rendering.IHookRenderer? HookRenderer = null,
    int HookCrossfadeMs = 1000,
    /// <summary>Avance du prechargement d'une heure fixe dans un player (30 s par defaut) : elle part a l'heure exacte, sans temps d'ouverture du fichier.</summary>
    TimeSpan? HardPreloadLead = null,
    /// <summary>Trou minimal avant une heure fixe pour lancer un bouche-trou (3 s par defaut) ; en dessous, le silence court est accepte.</summary>
    TimeSpan? GapFillMinimum = null,
    /// <summary>Fuseau des heures ecrites dans les notes, les incidents et les conflits (heure locale de la station) ; null = UTC.</summary>
    TimeZoneInfo? TimeZone = null,
    /// <summary>
    /// Reprise apres redemarrage (complement ADR-0008 du 2026-10-03) : temps qu'il doit rester avant le segue de la ligne interrompue (et
    /// avant la prochaine heure fixe) pour qu'elle reprenne (3 s par defaut) ; en dessous, la suite part comme avant.
    /// </summary>
    TimeSpan? RestartResumeMinimum = null,
    /// <summary>Fondu d'entree de la ligne reprise apres redemarrage (300 ms par defaut) : jamais un depart sec au milieu d'une onde.</summary>
    TimeSpan? RestartResumeFade = null)
{
    public TimeSpan HardFade => HardTimeFade ?? TimeSpan.FromSeconds(1.5);
    public TimeSpan Poll => PollInterval ?? TimeSpan.FromMilliseconds(20);
    public TimeSpan HardPreload => HardPreloadLead ?? TimeSpan.FromSeconds(30);
    public TimeSpan GapFillMin => GapFillMinimum ?? TimeSpan.FromSeconds(3);
    public TimeSpan RestartMinimum => RestartResumeMinimum ?? TimeSpan.FromSeconds(3);
    public TimeSpan RestartFade => RestartResumeFade ?? TimeSpan.FromMilliseconds(300);
}

/// <summary>
/// Started / Ended / Cut / Skipped : vie normale d'une ligne. Interrupted (complement ADR-0008 du 2026-10-03) : la ligne etait a l'antenne
/// quand le processus precedent s'est arrete et n'a pas repris au redemarrage ; leve une fois, a la reprise, pour l'as-run seulement
/// (jamais un declencheur « fin d'element » : ce serait un rejeu tardif, ADR-0012).
/// </summary>
public enum EntryEventKind { Started, Ended, Cut, Skipped, Interrupted }

/// <summary>
/// Evenement de ligne. Played = audio reellement diffuse (pour une ligne reprise apres redemarrage, sans le trou de l'arret).
/// Note = note d'as-run posee par le moteur (« repris après redémarrage (arrêt de 6 s) », « interrompu (redémarrage) ») ; null sinon.
/// </summary>
public sealed record EntryEvent(EntryEventKind Kind, PlaylistEntry Entry, DateTime AtUtc, TimeSpan Played, string? Note = null);

/// <summary>
/// Voix posee pendant une ligne (complement ADR-0014 du 2026-10-01) : depart (Started), fin (Ended) ou coupure (Cut), pour l'as-run.
/// Host = copie de la ligne hote ; jamais leve pour une voix qui n'est pas partie. Separe de <see cref="EntryEvent"/> : la voix ne change
/// ni le titre a l'antenne (now-playing, encodeurs), ni les declencheurs « debut d'element ».
/// </summary>
public sealed record OverlayEvent(EntryEventKind Kind, PlaylistEntry Host, VoiceOverlayDto Overlay, DateTime AtUtc, DateTime? StartedAtUtc, TimeSpan Played)
{
    /// <summary>
    /// Ligne d'as-run de la voix (serveur et poste) : Kind Voicetrack, le voice track en MediaItemId, rattachee a la ligne hote (PlaylistEntryId),
    /// note « voix pendant « X » » (« · coupée » si coupee), cle distincte de celle de l'hote.
    /// </summary>
    public AsRunDto ToAsRun(string holderId, string source, string holderName)
    {
        var started = StartedAtUtc ?? AtUtc;
        string note = $"voix pendant « {Host.Title} »" + (Kind == EntryEventKind.Cut ? " · coupée" : "");
        return new AsRunDto($"{holderId}:{Host.Id}:voix:{started.Ticks}", Overlay.MediaItemId, Host.Id, ItemKind.Voicetrack, Overlay.Title, VoiceTrackConventions.Artist,
            started, AtUtc, (int)Played.TotalMilliseconds, source, holderName, note.Length > 256 ? note[..256] : note);
    }
}

public sealed record AutomationIncident(DateTime AtUtc, string Kind, string Message, long? EntryId);

/// <summary>Demande de bouche-trou : duree du trou prevu, son debut et l'heure fixe qu'il precede (UTC).</summary>
public sealed record GapFillRequest(TimeSpan Gap, DateTime GapStartUtc, DateTime HardTimeUtc);

/// <summary>
/// Reponse a une demande de bouche-trou (complement ADR-0011 du 2026-09-29) : elements a enchainer dans l'ordre juste avant l'heure
/// fixe (le dernier est coupe en fondu par elle) et la source dite au journal (« catégorie COMBLAGES »). Si la suite ne couvre
/// pas tout le trou, le moteur en redemande quand le reste approche.
/// </summary>
public sealed record GapFill(IReadOnlyList<PlaylistEntry> Entries, string? Source = null)
{
    public static GapFill Of(PlaylistEntry entry, string? source = null) => new(new[] { entry }, source);
}

public sealed record AutomationSnapshot(
    PlayoutMode Mode,
    bool IsRunning,
    PlaylistEntry? Current,
    TimeSpan CurrentRemaining,
    TimeSpan CurrentPosition,
    PlaylistEntry? Next,
    IReadOnlyList<PlaylistEntry> Entries,
    IReadOnlyList<BacktimingConflict> Conflicts,
    TimeSpan OffsetFromSchedule,
    IReadOnlyList<long?>? SlotEntries = null);

/// <summary>
/// Moteur d'automation : enchaine la playlist sur les players d'un bus selon le mode.
///  - AUTO   : enchainement au segue (a l'echantillon pres via ArmNext), heures fixes, reprise apres trou ;
///  - ASSIST : le suivant est charge, l'animateur declenche (PlayNext) ; les heures fixes tirent quand meme (option) ;
///  - LIVE   : rien d'automatique.
/// Heures fixes (complement ADR-0011 du 2026-09-27) : la prochaine heure fixe en attente est prechargee dans un player 30 s avant
/// (au besoin en liberant un player precharge), part a l'heure exacte (reveil precis de la boucle), et rien de ce qui la suit dans
/// la liste ne part avant elle en AUTO ; un trou avant elle est comble par un bouche-trou (GapFiller) ; a l'heure, ce qui reste
/// devant elle est saute (sauf insertions a la main, qui passent apres).
/// Duree d'antenne (complement ADR-0011 du 2026-09-29) : le suivant part au point donne par <see cref="AirTime"/> (segue, sinon
/// cue-out), la meme mesure que le generateur ; un segue passe sans suivant pret (players occupes par des fins en fondu, heure souple
/// a venir) fait partir le suivant des qu'il le peut, jamais a la fin de la ligne.
/// Bascule de mode a chaud, sans toucher a l'audio en cours. Une boucle unique (thread dedie, 20 ms) possede
/// tout l'etat ; les commandes publiques sont mises en file. Jamais d'appel bloquant vers l'audio.
/// </summary>
public sealed class AutomationEngine : IDisposable
{
    private sealed class Slot
    {
        public required Player Player;
        public required MixBus Bus;
        public PlaylistEntry? Entry;
        public bool Started;
        public bool CutRequested;
        public bool SegueMissed; // segue atteint en AUTO sans suivant arme (pas pret, heure souple a venir) : le suivant part des qu'il peut
        public TimeSpan StartOffset; // decalage applique au cue-in (reprise en cours d'element) : position reelle = Player.Position + StartOffset
        public bool RestartStart;    // reprise apres redemarrage pas encore confirmee par le thread audio : le depart d'origine est garde
        public TimeSpan ResumeGap;   // audio perdu pendant l'arret (reprise apres redemarrage) : retire de la duree jouee de l'as-run
        public string? ResumeNote;   // note d'as-run de la ligne reprise apres redemarrage
        public OverlayVoice? Overlay; // voix posee pendant l'element du slot, prechargee avec lui
        public OverlayCue? DuckCue;   // baisse sous un voice track voisin (precedent arme sur le VT, ou suivant arme par lui)
        public DuckKey DuckKey;       // ce qui a servi a construire DuckCue (reconstruite seulement si cela change : aucune allocation par tour)
    }

    /// <summary>Player de voix posee (complement ADR-0014 du 2026-10-01), pris dans une reserve par bus, lie a la ligne hote tant qu'il sert.</summary>
    private sealed class OverlayVoice
    {
        public required Player Player;
        public required MixBus Bus;
        public Slot? Host;               // slot hote tant qu'il tient la ligne ; null quand la voix finit seule apres lui
        public PlaylistEntry? HostEntry; // ligne hote (as-run) ; null = libre
        public VoiceOverlayDto? Overlay;
        public OverlayCue? Cue;
        public bool CutRequested;
        public DateTime? StartedAtUtc;
        public bool InUse => HostEntry is not null;
    }

    private readonly record struct DuckKey(long VoiceTrackId, int HostNextStartMs, long StartOffsetTicks, int VtCueInMs, int VtNextStartMs, int VtCueOutMs, VoiceDuckDto? Duck);

    private readonly AudioEngine _audio;
    private readonly AudioEventSubscription _audioEvents;
    private readonly MixBus _bus;
    private readonly IClock _clock;
    private readonly AutomationOptions _opt;
    private readonly ILogger _log;
    private readonly ConcurrentQueue<Action> _commands = new();
    private readonly List<Slot> _slots = new();
    private readonly Dictionary<int, Slot> _byPlayer = new();
    private readonly List<OverlayVoice> _overlays = new();               // reserve de players de voix (crees a la demande, boucle seulement)
    private readonly Dictionary<int, OverlayVoice> _overlayByPlayer = new();
    /// <summary>Coupure d'une voix posee quand son hote part avant l'heure (stop, saut, fondu, PLAY NEXT, heure fixe).</summary>
    public static readonly TimeSpan OverlayCutFade = TimeSpan.FromMilliseconds(300);
    private readonly HashSet<long> _reportedMissing = new();
    private Thread? _loop;
    private volatile bool _running;
    private volatile bool _disposed;
    private int _mode;
    private int _lastVersion = -1;
    private DateTime _lastBacktiming = DateTime.MinValue;
    private volatile BacktimingResult _backtiming = new(Array.Empty<BacktimingConflict>(), TimeSpan.Zero, null);
    private volatile PlaylistEntry? _currentSnapshot;
    private long _currentRemainingTicks;
    private long _currentPositionTicks;
    private DateTime _lastUnderrunReport = DateTime.MinValue;
    private volatile bool _everStarted; // lu aussi par EditContext ; tant que rien n'a demarre (PlayNext / Resume), l'AUTO ne part pas tout seul
    private DateTime? _wakeAtUtc; // prochaine heure fixe a tirer : la boucle se reveille a l'instant exact
    private Task<GapFill?>? _fillerRequest; // demande de bouche-trou en cours (une a la fois)
    private readonly Dictionary<long, int> _fillersFor = new(); // demandes de bouche-trou servies par heure fixe
    private readonly HashSet<long> _fillerExhausted = new(); // heures fixes pour lesquelles la source n'a rien donne
    private const int MaxFillersPerHard = 8;
    private static readonly TimeSpan SegueGuard = TimeSpan.FromMilliseconds(300);
    private static readonly TimeSpan MinLateGrace = TimeSpan.FromSeconds(1);
    private static readonly TimeSpan SpinMargin = TimeSpan.FromMilliseconds(16); // resolution par defaut du minuteur Windows

    public AutomationEngine(AudioEngine audio, MixBus bus, Playlist playlist, IClock? clock = null, AutomationOptions? options = null, ILogger? log = null)
    {
        _audio = audio;
        _audioEvents = audio.SubscribeEvents();
        _bus = bus;
        Playlist = playlist;
        _clock = clock ?? SystemClock.Instance;
        _opt = options ?? new AutomationOptions();
        _log = log ?? NullLogger.Instance;
    }

    public Playlist Playlist { get; }
    public bool IsRunning => _running;

    /// <summary>Executeur des lignes « Commande » (texte d'actions, ADR-0030) ; null = ces lignes sont sautees avec un incident.</summary>
    public Func<string, CancellationToken, Task>? CommandRunner { get; set; }

    /// <summary>
    /// Source des bouche-trous (complement ADR-0011 des 2026-09-27 et 2026-09-29) : recoit le trou prevu avant l'heure fixe et rend
    /// les elements a enchainer pour le couvrir (le dernier sera coupe en fondu par l'heure fixe), ou null. Appelee hors de la boucle.
    /// Si la suite rendue ne couvre pas le trou, le moteur redemande quand le reste approche (huit demandes au plus par heure fixe).
    /// Cote serveur : categories de comblage, musique de l'heure, secours (AirFillService). Null = pas de bouche-trou, le trou reste un silence.
    /// </summary>
    public Func<GapFillRequest, CancellationToken, Task<GapFill?>>? GapFiller { get; set; }

    public PlayoutMode Mode
    {
        get => (PlayoutMode)Volatile.Read(ref _mode);
        set { Volatile.Write(ref _mode, (int)value); _log.LogInformation("Mode {Mode}", value); ModeChanged?.Invoke(value); }
    }

    public event Action<EntryEvent>? EntryEvent;
    /// <summary>Voix posees pendant une ligne : depart, fin, coupure (as-run). Leve sur la boucle du moteur.</summary>
    public event Action<OverlayEvent>? OverlayEvent;
    public event Action<AutomationIncident>? Incident;
    public event Action<PlayoutMode>? ModeChanged;

    public PlaylistEntry? Current => _currentSnapshot;
    public TimeSpan CurrentRemaining => new(Interlocked.Read(ref _currentRemainingTicks));
    public TimeSpan CurrentPosition => new(Interlocked.Read(ref _currentPositionTicks));
    public BacktimingResult LastBacktiming => _backtiming;

    /// <summary>
    /// Bus par player (index = numero de slot, cyclique) : un poste peut sortir le player A et le player B sur deux cartes son.
    /// Null = tous les players sur le bus du moteur. Fixe avant Start().
    /// </summary>
    public IReadOnlyList<MixBus>? PlayerBuses { get; init; }

    public AutomationSnapshot Snapshot()
    {
        var entries = Playlist.Snapshot();
        var cur = _currentSnapshot;
        var next = entries.FirstOrDefault(e => e.IsPending);
        // _slots n'est plus modifiee apres Start ; la lecture de slot.Entry est une lecture de reference (course benigne).
        var slots = _slots.Count == 0 ? null : _slots.Select(s => s.Entry?.Id).ToArray();
        return new AutomationSnapshot(Mode, _running, cur, CurrentRemaining, CurrentPosition, next, entries, _backtiming.Conflicts, _backtiming.OffsetFromSchedule, slots);
    }

    // ------------------------------------------------------------------
    // Cycle de vie
    // ------------------------------------------------------------------

    public void Start()
    {
        if (_running) return;
        CreateSlots();
        _running = true;
        _loop = new Thread(Loop) { IsBackground = true, Name = "Automation", Priority = ThreadPriority.AboveNormal };
        _loop.Start();
    }

    private void CreateSlots()
    {
        if (_slots.Count > 0) return;
        for (int i = 0; i < _opt.PlayerCount; i++)
        {
            var bus = PlayerBuses is { Count: > 0 } ? PlayerBuses[i % PlayerBuses.Count] : _bus;
            var p = _audio.CreatePlayer(bus);
            var s = new Slot { Player = p, Bus = bus };
            _slots.Add(s);
            _byPlayer[p.Id] = s;
        }
    }

    /// <summary>
    /// Simulation (tests, rejeu d'une heure sur horloge manuelle) : les players sont crees mais aucune boucle ne tourne ; l'appelant
    /// fait avancer le moteur tour par tour avec <see cref="Step"/>, entre deux blocs audio qu'il rend lui-meme.
    /// </summary>
    internal void StartStepped()
    {
        if (_running) return;
        CreateSlots();
        _running = true;
    }

    /// <summary>Un tour de boucle (evenements audio, commandes, tick), sur le thread appelant. Simulation seulement.</summary>
    internal void Step() => RunOnce();

    /// <summary>
    /// Arrete le moteur. La ligne a l'antenne n'est pas marquee jouee : elle garde sa position exacte et l'instant de l'arret
    /// (<see cref="PlaylistEntry.AirAnchorUtc"/>, <see cref="PlaylistEntry.AirStoppedAtUtc"/>) pour reprendre au redemarrage
    /// (<see cref="ResumeAfterRestart"/>) ; ce qui finissait (fondu demande, segue passe) est termine avec son as-run.
    /// </summary>
    public void Stop()
    {
        if (!_running) return;
        _running = false;
        _loop?.Join(TimeSpan.FromSeconds(2));
        CaptureAtStop(_clock.UtcNow);
        foreach (var s in _slots) { s.Player.Stop(); s.Player.ArmOverlay(null); s.Player.ArmDuck(null); s.Entry = null; s.Started = false; s.Overlay = null; s.DuckCue = null; s.RestartStart = false; s.ResumeGap = TimeSpan.Zero; s.ResumeNote = null; }
        foreach (var o in _overlays) { o.Player.Stop(); FreeOverlay(o); }
    }

    /// <summary>
    /// Etat d'antenne a l'arret du moteur (complement ADR-0008 du 2026-10-03), boucle arretee, players encore en lecture :
    ///  - la ligne a l'antenne reste « a l'antenne » avec sa position exacte (ancre = maintenant - position) et l'instant de l'arret :
    ///    au redemarrage elle reprend la ou elle en etait, plus la duree de l'arret ;
    ///  - une ligne en fin de vie (fondu demande par l'operateur ou une heure fixe, segue deja passe) est terminee maintenant (as-run) :
    ///    elle ne doit pas revenir au redemarrage ;
    ///  - un depart pas encore confirme par le thread audio redevient en attente (rien n'est sorti) ;
    ///  - une voix posee qui parlait est coupee par l'arret (as-run de la voix).
    /// </summary>
    private void CaptureAtStop(DateTime now)
    {
        var ended = new List<EntryEvent>();
        var voices = new List<OverlayEvent>();
        if (_slots.Any(s => s.Started && s.Entry is { Status: EntryStatus.Playing } && !s.RestartStart))
        {
            Playlist.Mutate(_ =>
            {
                foreach (var s in _slots)
                {
                    if (!s.Started || s.Entry is not { } e || e.Status != EntryStatus.Playing) continue;
                    if (s.RestartStart) continue; // reprise pas encore partie : l'ancre et l'arret precedents restent valables
                    if (e.StartedAtUtc is null) { e.Status = EntryStatus.Queued; continue; }
                    var position = s.Player.Position + s.StartOffset;
                    if (s.CutRequested || RemainingToSegue(s) <= TimeSpan.Zero)
                    {
                        e.Status = EntryStatus.Played;
                        e.EndedAtUtc = now;
                        var played = position - s.ResumeGap;
                        ended.Add(new EntryEvent(s.CutRequested ? EntryEventKind.Cut : EntryEventKind.Ended, e.Clone(), now, played < TimeSpan.Zero ? TimeSpan.Zero : played, s.ResumeNote));
                    }
                    else
                    {
                        e.AirAnchorUtc = now - position;
                        e.AirStoppedAtUtc = now;
                        _log.LogInformation("Arret du moteur : {Entry} a {Position}, il reprendra a cette position au redemarrage", e, Duration(position));
                    }
                }
            });
        }
        foreach (var o in _overlays)
            if (o.InUse && o.StartedAtUtc is not null)
                voices.Add(new OverlayEvent(EntryEventKind.Cut, o.HostEntry!.Clone(), o.Overlay!, now, o.StartedAtUtc, o.Player.Position));
        foreach (var ev in ended) EntryEvent?.Invoke(ev);
        foreach (var v in voices) OverlayEvent?.Invoke(v);
    }

    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        Stop();
        _audioEvents.Dispose();
        // Le moteur audio survit a ce moteur d'automation (studio local rouvert) : ses players resservent.
        foreach (var s in _slots) _audio.ReleasePlayer(s.Player, s.Bus);
        foreach (var o in _overlays) _audio.ReleasePlayer(o.Player, o.Bus);
        _slots.Clear();
        _overlays.Clear();
        _byPlayer.Clear();
        _overlayByPlayer.Clear();
    }

    // ------------------------------------------------------------------
    // Commandes (thread-safe, executees par la boucle)
    // ------------------------------------------------------------------

    public void PlayNext() => _commands.Enqueue(() => StartNextNow(fadeCurrent: true, _opt.HardFade, "PlayNext"));
    public void FadeCurrent(TimeSpan? fade = null) => _commands.Enqueue(() => FadeAllPlaying(fade ?? TimeSpan.FromSeconds(3), EntryEventKind.Cut));
    public void StopAll() => _commands.Enqueue(() => { foreach (var s in _slots) if (s.Started) CutSlot(s, TimeSpan.Zero); });

    /// <summary>STOP d'un deck : coupe sec cette ligne seulement (sans effet si elle n'est pas a l'antenne). En ASSIST / LIVE rien ne repart tout seul.</summary>
    public void StopEntry(long entryId) => _commands.Enqueue(() =>
    {
        foreach (var s in _slots) if (s.Started && s.Entry?.Id == entryId) CutSlot(s, TimeSpan.Zero);
    });

    /// <summary>FADE d'un deck : fondu de sortie de cette ligne seulement (3 s par defaut), meme regle qu'un fondu general pour la suite.</summary>
    public void FadeEntry(long entryId, TimeSpan? fade = null) => _commands.Enqueue(() =>
    {
        foreach (var s in _slots) if (s.Started && s.Entry?.Id == entryId) CutSlot(s, fade ?? TimeSpan.FromSeconds(3));
    });

    /// <summary>
    /// Coupe un slot demarre. Si le lecteur joue vraiment : arret sec ou fondu, la fin arrive par l'evenement PlayerStopped. Si le depart n'a pas
    /// encore ete confirme par le thread audio (chargement, pret : STOP presse juste apres PLAY, fichier lent a ouvrir), aucun evenement ne viendra
    /// et un fondu serait ignore : on annule le depart et on termine tout de suite, sinon le slot resterait fantome (ligne « a l'antenne » a 0:00,
    /// lecteur perdu, reprise apres trou impossible en AUTO).
    /// </summary>
    private void CutSlot(Slot s, TimeSpan fade)
    {
        // La voix posee suit son hote : coupee en 300 ms si elle parlait, jamais lancee pendant le fondu de l'hote.
        CutOverlay(s);
        if (s.Player.State != PlayerState.Playing)
        {
            s.Player.Stop();
            Finish(s, EntryEventKind.Cut, _clock.UtcNow);
            return;
        }
        s.CutRequested = true;
        if (fade <= TimeSpan.Zero) s.Player.Stop();
        else { s.Player.FadeOut(fade, FadeCurve.Logarithmic); s.Player.ArmNext(null); }
    }

    /// <summary>Pause de l'antenne (ASSIST / LIVE) : les players demarres se figent a l'echantillon, le reste ne bouge plus.</summary>
    public void Pause() => _commands.Enqueue(() =>
    {
        foreach (var s in _slots) if (s.Started && s.Player.State == PlayerState.Playing) s.Player.Pause();
        foreach (var o in _overlays) if (o.InUse && o.Player.State == PlayerState.Playing) o.Player.Pause(); // la voix posee se fige avec son hote
        Volatile.Write(ref _paused, 1);
    });

    /// <summary>Reprise apres pause, la ou la lecture s'etait arretee.</summary>
    public void ResumePaused() => _commands.Enqueue(() =>
    {
        foreach (var s in _slots) if (s.Started) s.Player.Resume();
        foreach (var o in _overlays) if (o.InUse) o.Player.Resume();
        Volatile.Write(ref _paused, 0);
        // La pause a decale la position par rapport a l'horloge : l'ancre de reprise apres redemarrage est recalee (une transition, une ecriture).
        var now = _clock.UtcNow;
        bool moved = false;
        foreach (var s in _slots)
        {
            if (!s.Started || s.RestartStart || s.Entry is not { Status: EntryStatus.Playing, StartedAtUtc: not null } e) continue;
            e.AirAnchorUtc = now - (s.Player.Position + s.StartOffset);
            moved = true;
        }
        if (moved) Playlist.Mutate(_ => { });
    });

    public bool IsPaused => Volatile.Read(ref _paused) == 1;
    private int _paused;

    /// <summary>Gain utilisateur (fader de deck) applique au player qui tient cet element ; remis a 0 dB au chargement suivant.</summary>
    public void SetGain(long entryId, float linear) => _commands.Enqueue(() =>
    {
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == entryId);
        slot?.Player.SetGain(Math.Clamp(linear, 0f, 4f));
    });

    /// <summary>Cretes lineaires (0..1+) du player a l'antenne, rafraichies a chaque tick : alimentent les vumetres des decks.</summary>
    public (float Left, float Right) CurrentPeaks => (Volatile.Read(ref _peakL), Volatile.Read(ref _peakR));
    private float _peakL, _peakR;
    public void SkipNext() => _commands.Enqueue(() =>
    {
        var next = Playlist.With(list => list.FirstOrDefault(e => e.IsPending));
        if (next is not null) MarkSkipped(next, "sauté par l'opérateur");
    });

    /// <summary>
    /// Reprise d'antenne a l'heure courante (reprise serveur apres perte ou rendu d'un studio, reprise de secours, commande Resume) :
    /// les elements deja depasses sont sautes, l'element theoriquement a l'antenne demarre a la bonne position, avec fondu.
    /// <paramref name="continueOnAir"/> (reprise du serveur apres un studio, complement ADR-0008 du 2026-10-03) : si ce moteur joue deja
    /// une ligne (la veille chaude suit la playlist), elle continue telle quelle et rien ne part par-dessus.
    /// </summary>
    public void ResumeAtCurrentTime(TimeSpan? fadeIn = null, bool continueOnAir = false)
        => _commands.Enqueue(() => Resume(fadeIn ?? TimeSpan.FromSeconds(1), continueOnAir));

    /// <summary>
    /// Premiere prise d'antenne apres un redemarrage du processus (complement ADR-0008 du 2026-10-03) : la ligne qui etait a l'antenne
    /// (statut Playing dans la playlist rechargee) reprend a sa position si c'est encore possible (<see cref="ResumeInterrupted"/>),
    /// sinon reprise a l'heure courante habituelle. <paramref name="lastAliveUtc"/> : dernier signe de vie connu du processus precedent
    /// (bail du verrou) quand il ne s'est pas arrete proprement ; sert a mesurer l'arret.
    /// <paramref name="scheduleContinued"/> (complement ADR-0051 du 2026-11-08) : pendant l'arret, la suite a continue ailleurs (flux de
    /// secours) ; si la ligne interrompue ne reprend pas, la suite est projetee depuis son segue et non depuis maintenant : l'antenne reprend la ou elle
    /// en est, sans rejouer ce qui est passe pendant l'arret. Faux : la suite part de maintenant (regle d'avant, personne n'a rien entendu).
    /// </summary>
    public void ResumeAfterRestart(DateTime? lastAliveUtc = null, TimeSpan? fadeIn = null, bool scheduleContinued = false) => _commands.Enqueue(() =>
    {
        if (ResumeInterrupted(lastAliveUtc, scheduleContinued, out var segueAt)) return;
        Resume(fadeIn ?? TimeSpan.FromSeconds(1), continueOnAir: true, continuedFromUtc: scheduleContinued ? segueAt ?? _clock.UtcNow : null);
    });

    // ------------------------------------------------------------------
    // Boucle
    // ------------------------------------------------------------------

    private void Loop()
    {
        while (_running)
        {
            RunOnce();
            WaitNextTick();
        }
    }

    private void RunOnce()
    {
        var events = _audioEvents.Reader;
        try
        {
            while (events.TryRead(out var evt)) HandleAudioEvent(evt);
            while (_commands.TryDequeue(out var cmd)) cmd();
            Tick();
        }
        catch (Exception ex)
        {
            // Une erreur d'automation ne doit jamais tuer la boucle : on journalise et on continue.
            _log.LogError(ex, "Boucle d'automation");
            RaiseIncident("automation", ex.Message, null);
        }
    }

    /// <summary>
    /// Attente entre deux ticks. Quand une heure fixe tombe avant le tick suivant (a la resolution du minuteur pres), la boucle dort
    /// jusqu'a juste avant puis attend activement l'instant exact : l'heure fixe part a moins d'une periode audio de son heure, pas
    /// jusqu'a une periode du moteur plus tard. Attente active bornee (horloge de test figee), une fois par heure fixe.
    /// </summary>
    private void WaitNextTick()
    {
        var poll = _opt.Poll;
        if (_wakeAtUtc is { } at)
        {
            var until = at - _clock.UtcNow;
            if (until < poll + SpinMargin)
            {
                if (until > SpinMargin) Thread.Sleep(until - SpinMargin);
                var sw = Stopwatch.StartNew();
                while (_clock.UtcNow < at && sw.Elapsed < poll + SpinMargin) Thread.SpinWait(64);
                return;
            }
        }
        Thread.Sleep(poll);
    }

    private void HandleAudioEvent(AudioEvent evt)
    {
        if (_overlayByPlayer.TryGetValue(evt.PlayerId, out var voice))
        {
            HandleOverlayEvent(voice, evt);
            return;
        }
        if (!_byPlayer.TryGetValue(evt.PlayerId, out var slot))
        {
            if (evt.Kind == AudioEventKind.CallbackOverrun) RaiseIncident("audio", "dépassement du temps de rendu", null);
            return;
        }
        var entry = slot.Entry;
        var now = _clock.UtcNow;
        switch (evt.Kind)
        {
            case AudioEventKind.PlayerStarted:
                if (entry is not null) RunCommandsBefore(entry); // les commandes placees entre l'element precedent et celui-ci s'executent a son depart
                if (entry is not null && (entry.StartedAtUtc is null || slot.RestartStart))
                {
                    // Instant reel du depart : horodatage du thread audio ramene sur l'horloge du moteur (pas l'instant ou la boucle lit l'evenement).
                    var lag = Stopwatch.GetElapsedTime(evt.TimestampTicks);
                    var startedAt = lag > TimeSpan.Zero && lag < TimeSpan.FromSeconds(2) ? now - lag : now;
                    // Reprise apres redemarrage : le depart d'origine est garde (une seule ligne d'as-run, meme cle) ; l'ancre suit le son reel.
                    bool resumed = slot.RestartStart;
                    slot.RestartStart = false;
                    entry.Status = EntryStatus.Playing;
                    if (!resumed) entry.StartedAtUtc = startedAt;
                    entry.AirAnchorUtc = startedAt - slot.StartOffset;
                    entry.AirStoppedAtUtc = null;
                    slot.Started = true;
                    _everStarted = true;
                    if (resumed) _log.LogInformation("ON AIR (reprise apres redemarrage) {Entry}", entry);
                    else _log.LogInformation("ON AIR {Entry}", entry);
                    EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Started, entry.Clone(), startedAt, TimeSpan.Zero, slot.ResumeNote));
                    Playlist.Mutate(_ => { }); // notifie les abonnes (statut, ancre : persistee avec la transition)
                }
                break;
            case AudioEventKind.PlayerEnded:
            case AudioEventKind.FadeCompleted:
            case AudioEventKind.PlayerStopped:
                if (entry is not null)
                {
                    // Fin naturelle (fin de fichier ou fondu de segue) = Ended ; fondu ou arret demande par l'operateur / une heure fixe = Cut.
                    bool cut = slot.CutRequested || evt.Kind == AudioEventKind.PlayerStopped;
                    Finish(slot, cut ? EntryEventKind.Cut : EntryEventKind.Ended, now);
                }
                else { slot.Started = false; }
                break;
            case AudioEventKind.SegueReached:
                // Segue passe sans suivant arme (evt.Data = player demarre, -1 = aucun) : pas pret (players tous occupes par des fins
                // en fondu), ou heure souple a venir. Le suivant part des qu'il le peut (Tick), pas a la fin de la ligne : le temps
                // d'antenne reste celui du plan (AirTime).
                if (entry is not null && slot.Started && !slot.CutRequested && evt.Data < 0 && Mode == PlayoutMode.Auto) slot.SegueMissed = true;
                break;
            case AudioEventKind.DecodeError:
                if (entry is not null)
                {
                    RaiseIncident("fichier", $"Fichier illisible : {entry.FilePath}", entry.Id);
                    entry.Status = EntryStatus.Error;
                    entry.EndedAtUtc = now;
                    entry.Note = "fichier illisible";
                    EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Skipped, entry.Clone(), now, TimeSpan.Zero));
                    bool wasOnAir = slot.Started;
                    CutOverlay(slot);
                    ClearDuck(slot, restore: false);
                    slot.Entry = null; slot.Started = false;
                    Playlist.Mutate(_ => { });
                    if (wasOnAir && Mode == PlayoutMode.Auto) StartNextNow(fadeCurrent: false, TimeSpan.Zero, "erreur fichier");
                }
                break;
            case AudioEventKind.Underrun:
                if (now - _lastUnderrunReport > TimeSpan.FromSeconds(10))
                {
                    _lastUnderrunReport = now;
                    RaiseIncident("audio", "sous-alimentation du player (disque ou réseau lent)", entry?.Id);
                }
                break;
        }
    }

    private void Finish(Slot slot, EntryEventKind kind, DateTime now)
    {
        var entry = slot.Entry!;
        // Duree jouee = audio reellement diffuse : une ligne reprise apres redemarrage ne compte pas le trou de l'arret.
        var played = slot.Player.Position + slot.StartOffset - slot.ResumeGap;
        if (played < TimeSpan.Zero) played = TimeSpan.Zero;
        // Voix posee : fin naturelle de l'hote = la voix qui parle encore continue seule (le suivant n'est pas baisse) ; coupure = elle est coupee.
        if (kind == EntryEventKind.Cut) CutOverlay(slot);
        else DetachOverlay(slot);
        if (entry.Status != EntryStatus.Played)
        {
            entry.Status = EntryStatus.Played;
            entry.EndedAtUtc = now;
            EntryEvent?.Invoke(new EntryEvent(kind, entry.Clone(), now, played, slot.ResumeNote));
        }
        slot.Entry = null;
        slot.Started = false;
        slot.CutRequested = false;
        slot.SegueMissed = false;
        slot.RestartStart = false;
        slot.ResumeGap = TimeSpan.Zero;
        slot.ResumeNote = null;
        Playlist.Mutate(_ => { });
        RunLeadingCommands();
    }

    // ------------------------------------------------------------------ voix posees (complement ADR-0014 du 2026-10-01)

    /// <summary>
    /// Pose, deplace ou retire (null) a chaud la voix posee pendant une ligne de la playlist. En attente : la playlist seule (la voix est
    /// prechargee avec la ligne) ; prechargee : la voix est rechargee ; a l'antenne : acceptee tant que la voix n'est pas partie et que la
    /// ligne n'a pas atteint le debut de la baisse ; une voix qui parle ne se deplace pas, mais se retire (coupee en 300 ms, l'hote remonte).
    /// Retourne null si accepte, sinon le motif du refus (phrase d'operateur).
    /// </summary>
    public string? UpdateOverlay(long entryId, VoiceOverlayDto? overlay)
    {
        var entry = Playlist.With(list => list.FirstOrDefault(e => e.Id == entryId)?.Clone());
        if (entry is null || entry.IsDone) return "Élément introuvable ou déjà joué.";
        if (overlay is not null)
        {
            if (!VoiceOverlayRules.CanHost(entry.Kind, entry.FilePath)) return "Cet élément ne peut pas porter de voix (commande ou voice track).";
            var o = VoiceOverlayRules.Normalize(overlay);
            var errors = VoiceOverlayRules.Validate(o, (int)entry.AirLength.TotalMilliseconds);
            if (errors.Count > 0) return string.Join(" ", errors);
            // Lecture benigne de l'etat des slots (comme UpdateCues) : la decision finale est prise sur la boucle.
            var slot = _slots.FirstOrDefault(s => s.Entry?.Id == entryId);
            if (slot is { Started: true })
            {
                if (slot.Overlay is { StartedAtUtc: not null }) return "La voix est déjà à l'antenne : elle ne peut plus être déplacée, seulement retirée.";
                var position = slot.Player.Position + slot.StartOffset;
                if (position + TimeSpan.FromMilliseconds(o.DuckDownMs + 200) >= TimeSpan.FromMilliseconds(o.OffsetMs))
                    return "Trop tard : l'élément a déjà passé ce moment.";
            }
        }
        if (!Playlist.SetOverlay(entryId, overlay)) return "Élément introuvable ou déjà joué.";
        _commands.Enqueue(() => RearmOverlay(entryId));
        return null;
    }

    private void RearmOverlay(long entryId)
    {
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == entryId);
        if (slot?.Entry is not { } e) return; // pas encore prechargee : la voix partira avec elle
        if (slot.Overlay is { StartedAtUtc: not null } && e.Overlay is not null) return; // voix deja partie : un deplacement n'a plus de sens
        bool hadVoice = slot.Overlay is not null;
        DropOverlay(slot);
        if (hadVoice && slot.Started && !slot.CutRequested) slot.Player.RampGain(1f, OverlayCutFade); // la baisse deja entamee se defait
        PrepareOverlay(slot, e);
    }

    /// <summary>Execute tout de suite sur la boucle du moteur (ou en simulation), sinon met en file : la reserve de voix n'appartient qu'a la boucle.</summary>
    private void RunOnLoop(Action action)
    {
        if (_loop is null || ReferenceEquals(Thread.CurrentThread, _loop)) action();
        else _commands.Enqueue(action);
    }

    /// <summary>
    /// Prepare la voix posee de la ligne qu'on vient de charger dans le slot : son fichier dans un player de voix du meme bus (rendu dans le
    /// meme bloc que l'hote, depart a l'echantillon pres), sa cue armee sur le player de l'hote. Fichier manquant, reserve vide ou decalage
    /// deja depasse (reprise en cours d'element) : l'element passe sans elle, avec un incident.
    /// </summary>
    private void PrepareOverlay(Slot slot, PlaylistEntry e)
    {
        if (e.Overlay is not { } raw || slot.Overlay is not null) return;
        var o = VoiceOverlayRules.Normalize(raw);
        if (o.VoiceMs <= 0 || string.IsNullOrWhiteSpace(o.FilePath)) return;
        if (_opt.CheckFilesExist && !PlaylistEntry.IsUrlPath(o.FilePath) && !File.Exists(o.FilePath))
        {
            if (_reportedMissingOverlay.Add(e.Id)) RaiseIncident("fichier", $"Voix pendant « {e.Title} » : fichier manquant ({o.FilePath}) ; l'élément passe sans elle.", e.Id);
            return;
        }
        var start = TimeSpan.FromMilliseconds(o.OffsetMs) - slot.StartOffset;
        if (start < TimeSpan.Zero)
        {
            RaiseIncident("reprise", $"Voix pendant « {e.Title} » dépassée à la reprise : elle ne passera pas.", e.Id);
            return;
        }
        var voice = AcquireOverlayPlayer(slot.Bus);
        if (voice is null)
        {
            RaiseIncident("audio", $"Voix pendant « {e.Title} » : aucun lecteur de voix libre, l'élément passe sans elle.", e.Id);
            return;
        }
        voice.Player.Load(new PlayerItem(o.FilePath, TimeSpan.FromMilliseconds(o.CueInMs), TimeSpan.FromMilliseconds(o.CueOutMs), null, TimeSpan.Zero, (float)o.GainDb, e.Id));
        voice.Cue = OverlayCue.FromTimes(_audio.Format, voice.Player, start, TimeSpan.FromMilliseconds(o.VoiceMs), o.DuckDb,
            TimeSpan.FromMilliseconds(o.DuckDownMs), TimeSpan.FromMilliseconds(o.DuckUpMs));
        voice.Host = slot;
        voice.HostEntry = e;
        voice.Overlay = o;
        voice.CutRequested = false;
        voice.StartedAtUtc = null;
        slot.Overlay = voice;
        slot.Player.ArmOverlay(voice.Cue);
        _log.LogDebug("Voix pendant {Entry} prechargee : a +{Offset} ms, baisse {Duck} dB", e, o.OffsetMs, o.DuckDb);
    }

    private readonly HashSet<long> _reportedMissingOverlay = new();

    /// <summary>Un player de voix libre sur ce bus (cree a la demande : au plus un par player d'antenne, plus un pour une voix qui finit seule).</summary>
    private OverlayVoice? AcquireOverlayPlayer(MixBus bus)
    {
        foreach (var o in _overlays)
            if (!o.InUse && ReferenceEquals(o.Bus, bus) && o.Player.State != PlayerState.Playing) return o;
        if (_overlays.Count(o => ReferenceEquals(o.Bus, bus)) >= _opt.PlayerCount + 1) return null;
        try
        {
            var p = _audio.CreatePlayer(bus);
            var v = new OverlayVoice { Player = p, Bus = bus };
            _overlays.Add(v);
            _overlayByPlayer[p.Id] = v;
            return v;
        }
        catch (InvalidOperationException ex)
        {
            _log.LogWarning("Voix posee : player impossible a creer ({Error})", ex.Message);
            return null;
        }
    }

    /// <summary>
    /// L'hote ne joue plus sa voix (coupe avant l'heure, saute, libere, recharge) : la cue est desarmee (la voix ne partira plus, meme pendant
    /// le fondu de l'hote) ; une voix qui parle est coupee en <see cref="OverlayCutFade"/>, une voix pas encore partie est liberee sans trace.
    /// </summary>
    private void DropOverlay(Slot slot)
    {
        slot.Player.ArmOverlay(null);
        var v = slot.Overlay;
        if (v is null) return;
        slot.Overlay = null;
        v.Host = null;
        if (v.Player.State == PlayerState.Playing)
        {
            v.CutRequested = true;
            v.Player.FadeOut(OverlayCutFade);
            _log.LogInformation("Voix pendant {Entry} coupee avec son element", v.HostEntry);
            return;
        }
        v.Player.Stop();
        FreeOverlay(v);
    }

    private void CutOverlay(Slot slot) => DropOverlay(slot);

    /// <summary>Fin naturelle de l'hote : une voix qui parle encore continue seule jusqu'a sa fin (le suivant n'est pas baisse) ; pas encore partie, elle est liberee.</summary>
    private void DetachOverlay(Slot slot)
    {
        slot.Player.ArmOverlay(null);
        var v = slot.Overlay;
        if (v is null) return;
        slot.Overlay = null;
        v.Host = null;
        if (v.Player.State == PlayerState.Playing)
        {
            _log.LogInformation("Voix pendant {Entry} : continue seule apres la fin de l'element", v.HostEntry);
            return;
        }
        // L'element a passe le depart de la voix sans qu'elle parte : pas prete a temps (fichier trop lent a charger), le thread audio l'a
        // abandonnee sans rien baisser (Player.ProcessCue). Une voix illisible a deja ete signalee et liberee par DecodeError.
        if (v.StartedAtUtc is null && v.Cue is { } cue && slot.Player.PositionFrames >= cue.VoiceStartFrame)
            RaiseIncident("fichier", $"Voix pendant « {v.HostEntry!.Title} » pas prête à son départ ({v.Overlay?.FilePath}) : l'élément est passé sans elle.", v.HostEntry.Id);
        v.Player.Stop();
        FreeOverlay(v);
    }

    private static void FreeOverlay(OverlayVoice v)
    {
        v.Host = null;
        v.HostEntry = null;
        v.Overlay = null;
        v.Cue = null;
        v.CutRequested = false;
        v.StartedAtUtc = null;
    }

    private void HandleOverlayEvent(OverlayVoice v, AudioEvent evt)
    {
        var now = _clock.UtcNow;
        switch (evt.Kind)
        {
            case AudioEventKind.PlayerStarted:
                if (!v.InUse) { v.Player.Stop(); return; } // liberee au meme instant (hote coupe) : rien ne doit sortir
                if (v.StartedAtUtc is null)
                {
                    var lag = Stopwatch.GetElapsedTime(evt.TimestampTicks);
                    var at = lag > TimeSpan.Zero && lag < TimeSpan.FromSeconds(2) ? now - lag : now;
                    v.StartedAtUtc = at;
                    _log.LogInformation("ON AIR voix pendant {Entry}", v.HostEntry);
                    OverlayEvent?.Invoke(new OverlayEvent(EntryEventKind.Started, v.HostEntry!.Clone(), v.Overlay!, at, at, TimeSpan.Zero));
                }
                break;
            case AudioEventKind.PlayerEnded:
            case AudioEventKind.FadeCompleted:
            case AudioEventKind.PlayerStopped:
                if (!v.InUse) return;
                if (v.StartedAtUtc is not null)
                {
                    bool cut = v.CutRequested || evt.Kind == AudioEventKind.PlayerStopped;
                    OverlayEvent?.Invoke(new OverlayEvent(cut ? EntryEventKind.Cut : EntryEventKind.Ended, v.HostEntry!.Clone(), v.Overlay!, now, v.StartedAtUtc, v.Player.Position));
                }
                if (v.Host is { } host && ReferenceEquals(host.Overlay, v))
                {
                    // Voix finie avant la fin prevue (fichier plus court que ses marqueurs) : l'hote remonte, sa cue est desarmee.
                    host.Player.ArmOverlay(null);
                    if (host.Started && !host.CutRequested) host.Player.RampGain(1f, TimeSpan.FromMilliseconds(v.Overlay!.DuckUpMs));
                    host.Overlay = null;
                }
                FreeOverlay(v);
                break;
            case AudioEventKind.DecodeError:
                if (!v.InUse) return;
                RaiseIncident("fichier", $"Voix pendant « {v.HostEntry!.Title} » illisible ({v.Overlay?.FilePath}) : l'élément passe sans elle.", v.HostEntry.Id);
                if (v.StartedAtUtc is not null)
                    OverlayEvent?.Invoke(new OverlayEvent(EntryEventKind.Cut, v.HostEntry.Clone(), v.Overlay!, now, v.StartedAtUtc, v.Player.Position));
                if (v.Host is { } h && ReferenceEquals(h.Overlay, v))
                {
                    h.Player.ArmOverlay(null);
                    if (h.Started && !h.CutRequested) h.Player.RampGain(1f, OverlayCutFade); // une baisse deja entamee se defait
                    h.Overlay = null;
                }
                FreeOverlay(v);
                break;
        }
    }

    /// <summary>
    /// Baisse sous un voice track pose avant / apres un element (complement ADR-0014 du 2026-10-01), recalculee a chaque tour en AUTO, sans
    /// allocation tant que rien ne change :
    ///  - l'element a l'antenne arme sur un VT qui baisse descend juste avant la voix (son segue moins la descente), ne fond plus a son segue,
    ///    reste baisse sous la voix et s'eteint en UpMs au depart du suivant du VT (a la fin de la voix sans suivant lance dessous) ;
    ///  - l'element arme sur le segue d'un VT a l'antenne qui baisse part baisse et remonte en UpMs a la fin de la voix.
    /// Hors de ces cas, une baisse armee sur un element pas encore parti (ou avant son segue) est retiree et son fondu de segue retabli.
    /// </summary>
    private void UpdateVoiceDucks(Slot? onAir, Slot? armed)
    {
        if (onAir?.Entry is { } a)
        {
            var vt = armed?.Entry;
            bool wants = vt is { Kind: ItemKind.Voicetrack, Duck.IsActive: true } && !onAir.CutRequested;
            bool beforeSegue = RemainingToSegue(onAir) > TimeSpan.Zero;
            // L'element a l'antenne peut porter encore la baisse de son propre debut (lance sous un VT) : on attend qu'elle soit remontee.
            bool leadActive = onAir.DuckCue is { ReleaseToSilence: false } lead && onAir.Player.PositionFrames < lead.DuckEndFrame + lead.UpFrames;
            if (wants && beforeSegue && !leadActive)
            {
                var d = vt!.Duck!;
                var key = new DuckKey(vt.Id, a.NextStartMs, onAir.StartOffset.Ticks, vt.CueInMs, vt.NextStartMs, vt.CueOutMs, d);
                if (onAir.DuckCue is null || onAir.DuckKey != key)
                {
                    // Une baisse qui s'eteint remplace le fondu de segue dans le player : l'element reste sous la voix (Player.ArmDuck).
                    var voiceStart = TimeSpan.FromMilliseconds(a.NextStartMs - a.CueInMs) - onAir.StartOffset;
                    var hold = TimeSpan.FromMilliseconds(Math.Max(0, vt.NextStartMs - vt.CueInMs));
                    onAir.DuckCue = OverlayCue.FromTimes(_audio.Format, null, voiceStart, hold, d.DuckDb, TimeSpan.FromMilliseconds(d.DownMs), TimeSpan.FromMilliseconds(d.UpMs), releaseToSilence: true);
                    onAir.DuckKey = key;
                    onAir.Player.ArmDuck(onAir.DuckCue);
                }
            }
            else if (!wants && beforeSegue && onAir.DuckCue is { ReleaseToSilence: true })
            {
                ClearDuck(onAir, restore: true);
            }
        }

        foreach (var s in _slots)
        {
            if (s.Started || s.Entry is null) continue;
            var vt = ReferenceEquals(s, armed) ? onAir?.Entry : null;
            int hold = vt is { Kind: ItemKind.Voicetrack, Duck.IsActive: true } ? vt.CueOutMs - vt.NextStartMs : 0;
            if (hold > 0)
            {
                var d = vt!.Duck!;
                var key = new DuckKey(vt.Id, -1, 0, vt.CueInMs, vt.NextStartMs, vt.CueOutMs, d);
                if (s.DuckCue is null || s.DuckKey != key)
                {
                    s.DuckCue = OverlayCue.FromTimes(_audio.Format, null, TimeSpan.Zero, TimeSpan.FromMilliseconds(hold), d.DuckDb, TimeSpan.Zero, TimeSpan.FromMilliseconds(d.UpMs));
                    s.DuckKey = key;
                    s.Player.ArmDuck(s.DuckCue);
                }
            }
            else if (s.DuckCue is not null)
            {
                ClearDuck(s, restore: false);
            }
        }
    }

    /// <summary>
    /// Retire la baisse sous un VT voisin (le fondu de segue de la ligne revient de lui-meme). <paramref name="restore"/> : la ligne joue et
    /// la descente avait commence (VT retire au dernier moment) : elle remonte, sauf si sa propre voix posee la tient baissee.
    /// </summary>
    private void ClearDuck(Slot slot, bool restore)
    {
        if (slot.DuckCue is not { } cue) return;
        slot.Player.ArmDuck(null);
        slot.DuckCue = null;
        slot.DuckKey = default;
        if (restore && slot.Started && slot.Overlay is null && slot.Player.PositionFrames >= cue.DuckStartFrame) slot.Player.RampGain(1f, OverlayCutFade);
    }

    // ------------------------------------------------------------------ lignes « Commande » (ADR-0030)

    /// <summary>Execute les commandes en attente placees avant l'element qui vient de demarrer (elles etaient « entre » les deux).</summary>
    private void RunCommandsBefore(PlaylistEntry started)
    {
        var due = Playlist.With(list => list.TakeWhile(e => e.Id != started.Id).Where(e => e.IsPending && e.IsCommand && !WaitsForItsTime(e)).ToList());
        foreach (var c in due) RunCommandEntry(c);
    }

    /// <summary>Execute les commandes en tete de la zone en attente, jusqu'au premier element jouable.</summary>
    private void RunLeadingCommands()
    {
        for (int guard = 0; guard < 100; guard++)
        {
            var first = Playlist.With(list => list.FirstOrDefault(e => e.IsPending));
            if (first is null || !first.IsCommand || WaitsForItsTime(first)) return;
            RunCommandEntry(first);
        }
    }

    /// <summary>Une commande : marquee jouee a l'instant (0 ms d'antenne), evenements Started / Ended emis, actions lancees hors du tick ; sans executeur, sautee avec incident.</summary>
    private void RunCommandEntry(PlaylistEntry e)
    {
        var runner = CommandRunner;
        if (runner is null) { MarkSkipped(e, "commande : aucun exécuteur d'actions sur ce poste", "commande"); return; }
        var now = _clock.UtcNow;
        string text = e.CommandText;
        bool taken = false;
        Playlist.Mutate(list =>
        {
            var x = list.FirstOrDefault(y => y.Id == e.Id);
            if (x is null || !x.IsPending) return;
            x.Status = EntryStatus.Played; x.StartedAtUtc = now; x.EndedAtUtc = now; x.Note = "commande exécutée";
            taken = true;
        });
        if (!taken) return;
        var snapshot = e.Clone();
        snapshot.Status = EntryStatus.Played; snapshot.StartedAtUtc = now; snapshot.EndedAtUtc = now; snapshot.Note = "commande exécutée";
        EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Started, snapshot, now, TimeSpan.Zero));
        EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Ended, snapshot, now, TimeSpan.Zero));
        _log.LogInformation("Commande #{Id} « {Title} » : {Text}", e.Id, e.Title, text);
        _ = Task.Run(async () =>
        {
            try { await runner(text, CancellationToken.None).ConfigureAwait(false); }
            catch (Exception ex) { RaiseIncident("commande", $"« {e.Title} » : {ex.Message}", e.Id); }
        });
    }

    private void Tick()
    {
        var now = _clock.UtcNow;
        var mode = Mode;

        // Etat courant expose. Pendant un enchainement deux players jouent : l'element a l'antenne est celui qui entre (pas en fondu,
        // le plus de temps avant son segue), pas celui qui s'eteint (sinon « reste 0:00 » et le suivant arme sur le mauvais player).
        Slot? onAir = null;
        foreach (var s in _slots)
            if (s.Started && s.Entry is not null && (onAir is null || IsMoreOnAir(s, onAir))) onAir = s;
        if (onAir?.Entry is { } cur)
        {
            _currentSnapshot = cur;
            var pos = onAir.Player.Position + onAir.StartOffset;
            Interlocked.Exchange(ref _currentPositionTicks, pos.Ticks);
            var nextStart = TimeSpan.FromMilliseconds(cur.NextStartMs - cur.CueInMs);
            Interlocked.Exchange(ref _currentRemainingTicks, Math.Max(0, (nextStart - pos).Ticks));
            Volatile.Write(ref _peakL, onAir.Player.PeakLeft);
            Volatile.Write(ref _peakR, onAir.Player.PeakRight);
        }
        else
        {
            _currentSnapshot = null;
            Interlocked.Exchange(ref _currentPositionTicks, 0);
            Interlocked.Exchange(ref _currentRemainingTicks, 0);
            Volatile.Write(ref _peakL, 0f);
            Volatile.Write(ref _peakR, 0f);
        }

        // Prochaine heure fixe en attente (ordre de la liste) : c'est la barriere. Rien de ce qui la suit ne part avant elle en AUTO,
        // ni n'est precharge (les players servent a ce qui passe avant, et a elle). Une ligne « Commande » a heure fixe n'est pas une
        // barriere : executee a son heure, elle ne prend jamais l'antenne.
        var gate = Playlist.With(list => list.FirstOrDefault(e => e.IsPending && e.Timing == EntryTiming.Hard && e.FixedTimeUtc is not null && !e.IsCommand));
        bool hardsFire = mode == PlayoutMode.Auto || (mode == PlayoutMode.Assist && _opt.HardTimesFireInAssist);
        if (_everStarted && hardsFire)
        {
            var dueCommand = Playlist.With(list => list.FirstOrDefault(e => e.IsPending && e.IsCommand && e.Timing == EntryTiming.Hard && e.HardStartUtc is { } h && h <= now));
            if (dueCommand is not null) FireHard(dueCommand, now);
        }

        // Prechargement des suivants dans les slots libres, jusqu'a l'heure fixe incluse
        var pending = Playlist.With(list => PendingUpTo(list, gate).Take(_slots.Count).ToList());
        foreach (var e in pending)
        {
            if (_slots.Any(s => s.Entry?.Id == e.Id)) continue;
            var free = _slots.FirstOrDefault(s => s.Entry is null && s.Player.State is not PlayerState.Playing);
            // Insertion devant des elements deja precharges (ecran insere par InsertList, insertion en suivant) : le player precharge dont
            // l'element passe le plus tard est libere pour celui qui passe avant lui ; sinon il attendrait qu'un fondu se termine et partirait
            // en retard sur le plan (complement ADR-0011 du 2026-09-30 : +3,4 s mesures a chaque ecran).
            if (free is null && !e.IsCommand) free = ReclaimFor(e, pending);
            if (free is null) break;
            TryLoad(free, e, blockingHook: false); // commande : jamais dans un player ; montage en cours : le slot reste libre pour le suivant
        }

        // Heure fixe prechargee au plus tard HardPreload avant son depart, quitte a liberer un player precharge (l'element redevient en attente).
        if (gate is not null && hardsFire && now >= gate.HardStartUtc!.Value - _opt.HardPreload) PreloadHard(gate);

        // Armement du segue (AUTO seulement), heures fixes, reprise apres trou
        // Les lignes « Commande » ne prennent jamais l'antenne : on arme le prochain element jouable ; rien a l'antenne = les commandes en tete s'executent.
        if (onAir is null && _everStarted && mode == PlayoutMode.Auto) RunLeadingCommands();
        var next = Playlist.With(list => list.FirstOrDefault(e => e.IsPending && !e.IsCommand)); // jamais apres la barriere : c'est au plus elle
        var nextSlot = next is null ? null : _slots.FirstOrDefault(s => s.Entry?.Id == next.Id);

        if (onAir is not null)
        {
            Player? arm = null;
            if (mode == PlayoutMode.Auto && next is not null && nextSlot is not null)
            {
                bool blockedByTime = next.Timing switch
                {
                    EntryTiming.Hard => true,
                    EntryTiming.Soft => next.FixedTimeUtc is { } soft && soft > now + CurrentRemaining,
                    _ => false,
                };
                if (!blockedByTime) arm = nextSlot.Player;
            }
            if (!ReferenceEquals(onAir.Player.ArmedNext, arm)) onAir.Player.ArmNext(arm);
            UpdateVoiceDucks(onAir, arm is null ? null : nextSlot);
        }
        else
        {
            UpdateVoiceDucks(null, null);
        }

        // Heure fixe due ?
        // Tant que rien n'a ete demarre (PlayNext / Resume), le moteur reste passif : c'est la reprise qui decide quoi sauter.
        if (gate is not null && _everStarted && hardsFire && now >= gate.HardStartUtc!.Value)
        {
            FireHard(gate, now);
        }
        else if (mode == PlayoutMode.Auto && (onAir is null || (onAir.SegueMissed && !onAir.CutRequested)) && next is not null && nextSlot is not null)
        {
            // Rien a l'antenne (reprise apres trou), ou segue passe sans suivant pret : le suivant part des qu'il est du, sans attendre
            // la fin de la ligne qui joue encore son outro (sinon l'antenne prend du retard sur le plan a chaque enchainement manque).
            if (NotYetDue(next, now) is null && _everStarted)
            {
                if (onAir is null) _log.LogInformation("Reprise apres trou : {Entry}", next);
                else { onAir.SegueMissed = false; _log.LogInformation("Segue passe sans suivant pret : {Entry} part des maintenant", next); }
                StartSlot(nextSlot, TimeSpan.Zero);
            }
        }

        // Trou avant l'heure fixe : bouche-trou demande a l'avance (AUTO seulement ; en ASSIST / LIVE le silence est l'affaire de l'animateur).
        if (gate is not null && mode == PlayoutMode.Auto && _everStarted && now < gate.HardStartUtc!.Value)
            RequestFillerIfNeeded(gate, now);

        // Reveil precis pour la prochaine heure fixe a tirer
        _wakeAtUtc = gate is not null && _everStarted && hardsFire && gate.HardStartUtc!.Value > now ? gate.HardStartUtc : null;

        // Backtiming (a chaque changement, sinon toutes les 500 ms)
        int version = Playlist.Version;
        if (version != _lastVersion || now - _lastBacktiming > TimeSpan.FromMilliseconds(500))
        {
            _lastVersion = version;
            _lastBacktiming = now;
            var remaining = onAir is null ? (TimeSpan?)null : CurrentRemaining;
            var options = new BacktimingOptions(TimeZone: _opt.TimeZone);
            _backtiming = Playlist.With(list => Backtiming.Compute(list, now, remaining, options));
        }
    }

    /// <summary>Temps restant avant le segue (depart du suivant) de l'element d'un slot demarre ; negatif une fois le segue passe.</summary>
    private static TimeSpan RemainingToSegue(Slot s)
        => TimeSpan.FromMilliseconds(s.Entry!.NextStartMs - s.Entry.CueInMs) - (s.Player.Position + s.StartOffset);

    /// <summary>Entre deux slots demarres : celui qui joue vraiment, puis celui qui n'est pas en fondu, puis celui qui a le plus de temps devant lui.</summary>
    private static bool IsMoreOnAir(Slot a, Slot b)
    {
        bool pa = a.Player.State == PlayerState.Playing, pb = b.Player.State == PlayerState.Playing;
        if (pa != pb) return pa;
        if (a.CutRequested != b.CutRequested) return !a.CutRequested;
        return RemainingToSegue(a) > RemainingToSegue(b);
    }

    /// <summary>Lignes en attente dans l'ordre, jusqu'a la barriere incluse (toutes s'il n'y en a pas).</summary>
    private static IEnumerable<PlaylistEntry> PendingUpTo(List<PlaylistEntry> list, PlaylistEntry? gate)
    {
        foreach (var e in list)
        {
            if (!e.IsPending) continue;
            yield return e;
            if (gate is not null && e.Id == gate.Id) yield break;
        }
    }

    /// <summary>Heure avant laquelle l'element ne doit pas partir tout seul (heure fixe ou souple pas encore atteinte), sinon null.</summary>
    private static DateTime? NotYetDue(PlaylistEntry e, DateTime now) => e.Timing switch
    {
        EntryTiming.Hard when e.HardStartUtc is { } h && now < h => h,
        EntryTiming.Soft when e.FixedTimeUtc is { } s && now < s => s,
        _ => null,
    };

    /// <summary>Charge un element dans un slot si c'est possible maintenant (jamais une commande ; montage des extraits pret ; fichier present).</summary>
    private bool TryLoad(Slot slot, PlaylistEntry e, bool blockingHook)
    {
        if (e.IsCommand) return false; // executee quand son tour vient
        if (e.IsHookPlaceholder && !PrepareHook(e, blockingHook)) return false;
        if (_opt.CheckFilesExist && !e.IsStream && !File.Exists(e.FilePath))
        {
            if (_reportedMissing.Add(e.Id)) MarkSkipped(e, "fichier manquant : " + e.FilePath, "fichier");
            return false;
        }
        Load(slot, e);
        return true;
    }

    /// <summary>Precharge l'heure fixe dans un player : un slot libre, sinon un player precharge qui n'est pas encore parti.</summary>
    private void PreloadHard(PlaylistEntry hard)
    {
        if (_slots.Any(s => s.Entry?.Id == hard.Id)) return;
        var slot = AcquireSlot(hard, force: false);
        if (slot is null) return;
        if (TryLoad(slot, hard, blockingHook: false))
            _log.LogInformation("Heure fixe {Time} prechargee : {Entry}", Hm(hard.FixedTimeUtc), hard);
    }

    /// <summary>
    /// Trouve un player pour <paramref name="target"/> : un slot libre, sinon le player precharge (pas encore parti) dont l'element
    /// est le plus loin dans la liste ; celui-ci est libere et son element redevient en attente (rien n'est perdu). Jamais un player
    /// qui tient une heure fixe, ni un player arme dont le segue est imminent ou passe (il est peut-etre deja en train de partir).
    /// <paramref name="force"/> (heure fixe due) : si tous les players jouent, un player en fondu est coupe sec pour le tick suivant.
    /// </summary>
    private Slot? AcquireSlot(PlaylistEntry target, bool force)
    {
        var free = _slots.FirstOrDefault(s => s.Entry is null && s.Player.State is not PlayerState.Playing);
        if (free is not null) return free;
        var order = Playlist.With(list =>
        {
            var d = new Dictionary<long, int>(list.Count);
            for (int i = 0; i < list.Count; i++) d[list[i].Id] = i;
            return d;
        });
        Slot? best = null;
        int bestIndex = -1;
        foreach (var s in _slots)
        {
            if (s.Started || s.Entry is not { } e || e.Id == target.Id || s.Player.State == PlayerState.Playing) continue;
            if (e.Timing == EntryTiming.Hard || SegueImminent(s)) continue;
            int i = order.TryGetValue(e.Id, out var k) ? k : int.MaxValue;
            if (i > bestIndex) { best = s; bestIndex = i; }
        }
        if (best is not null)
        {
            Release(best);
            return best;
        }
        if (force && _slots.FirstOrDefault(s => s.Started && s.CutRequested) is { } fading)
        {
            _log.LogWarning("Aucun player libre pour {Entry} : fondu en cours coupe sec", target);
            CutSlot(fading, TimeSpan.Zero);
        }
        return null;
    }

    /// <summary>
    /// Player pour <paramref name="target"/> quand aucun n'est libre : le player precharge (pas encore parti, pas une heure fixe, pas arme a
    /// quelques millisecondes de son segue) dont l'element passe apres lui dans la liste — le plus loin d'abord, ou hors des prochains
    /// elements a precharger. Null si tous les elements precharges passent avant lui (ordre normal : rien a liberer).
    /// </summary>
    private Slot? ReclaimFor(PlaylistEntry target, List<PlaylistEntry> pending)
    {
        int targetIndex = pending.FindIndex(p => p.Id == target.Id);
        if (targetIndex < 0) return null;
        Slot? best = null;
        int bestIndex = targetIndex;
        foreach (var s in _slots)
        {
            if (s.Started || s.Entry is not { } e || s.Player.State == PlayerState.Playing || e.Timing == EntryTiming.Hard || SegueImminent(s)) continue;
            int i = pending.FindIndex(p => p.Id == e.Id);
            if (i < 0) i = int.MaxValue; // n'est plus parmi les prochains elements : le premier a liberer
            if (i > bestIndex) { best = s; bestIndex = i; }
        }
        if (best is null) return null;
        var moved = best.Entry!;
        Release(best, $"pour {target}, passe avant lui");
        _log.LogDebug("Prechargement reordonne : {Moved} cede son player a {Target}", moved, target);
        return best;
    }

    /// <summary>Vrai si un player a l'antenne est arme sur ce slot et que son segue tombe dans moins de 300 ms (ou est deja passe).</summary>
    private bool SegueImminent(Slot target)
    {
        foreach (var o in _slots)
        {
            if (!o.Started || o.Entry is null || !ReferenceEquals(o.Player.ArmedNext, target.Player)) continue;
            if (RemainingToSegue(o) < SegueGuard) return true;
        }
        return false;
    }

    /// <summary>
    /// Vrai si la ligne est deja engagee a l'antenne (complement ADR-0008 du 2026-11-15) : son player est parti (depart demande, pas encore
    /// confirme), ou il est arme derriere un player qui s'eteint en fondu, dont l'enchainement est passe ou tombe dans moins de 300 ms : le
    /// thread audio peut la lancer a tout instant, la retirer ou passer devant elle couperait l'enchainement. Lecture benigne de l'etat des
    /// slots depuis n'importe quel fil, comme <see cref="UpdateOverlay"/> : la boucle reste seule a ecrire.
    /// </summary>
    public bool IsCommitted(long entryId)
    {
        foreach (var s in _slots)
        {
            if (s.Entry?.Id != entryId) continue;
            if (s.Started) return true;
            foreach (var o in _slots)
            {
                // Reference lue une fois : la boucle peut liberer le slot pendant la lecture.
                if (ReferenceEquals(o, s) || !o.Started || o.Entry is not { } oe || !ReferenceEquals(o.Player.ArmedNext, s.Player)) continue;
                var remaining = TimeSpan.FromMilliseconds(oe.NextStartMs - oe.CueInMs) - (o.Player.Position + o.StartOffset);
                if (o.CutRequested || o.SegueMissed || remaining < SegueGuard) return true;
            }
        }
        return false;
    }

    /// <summary>
    /// Etat de l'antenne pour juger un geste d'operateur sur la playlist (<see cref="PlaylistEditRules"/>), lu sans verrou comme le reste de
    /// l'etat expose. Rien a l'antenne en AUTO une fois lancee, boucle en marche : le suivant part au prochain tour (reste nul), il est
    /// donc protege. En pause, rien n'enchaine (REPRENDRE est verrouille en AUTO). Les heures fixes ne comptent que si le moteur les tire.
    /// </summary>
    public PlaylistEditContext EditContext()
    {
        var mode = Mode;
        bool live = _running && _everStarted;
        bool hardsFire = live && (mode == PlayoutMode.Auto || (mode == PlayoutMode.Assist && _opt.HardTimesFireInAssist));
        TimeSpan? remaining = _currentSnapshot is not null ? CurrentRemaining : live && mode == PlayoutMode.Auto ? TimeSpan.Zero : null;
        return new PlaylistEditContext(_clock.UtcNow, remaining, live && mode == PlayoutMode.Auto && !IsPaused, hardsFire, IsCommitted);
    }

    /// <summary>Libere un player precharge : desarme, depart en attente annule, l'element redevient en attente.</summary>
    private void Release(Slot s) => Release(s, "pour l'heure fixe");

    private void Release(Slot s, string reason)
    {
        var e = s.Entry!;
        foreach (var o in _slots) if (ReferenceEquals(o.Player.ArmedNext, s.Player)) o.Player.ArmNext(null);
        s.Player.Stop(); // le player ne joue pas : annule seulement un depart en attente, aucun evenement
        DropOverlay(s); // sa voix prechargee aussi
        ClearDuck(s, restore: false);
        s.Entry = null;
        s.Started = false;
        s.CutRequested = false;
        s.SegueMissed = false;
        Playlist.Mutate(_ => { if (e.Status == EntryStatus.Loaded) e.Status = EntryStatus.Queued; });
        _log.LogInformation("Player libere {Reason} : {Entry} redevient en attente", reason, e);
    }

    private void FireHard(PlaylistEntry hard, DateTime now)
    {
        // Retard tolere : la duree de l'element, au moins 1 s (une commande dure 0 ms : sans plancher, le moindre tick la sautait).
        var grace = hard.AirLength > MinLateGrace ? hard.AirLength : MinLateGrace;
        if (now - hard.HardStartUtc!.Value > grace)
        {
            // Heure fixe depassee de plus que sa propre duree (redemarrage, reprise tardive) : on ne la joue pas en retard, on la signale.
            MarkSkipped(hard, $"heure fixe {Hm(hard.FixedTimeUtc)} dépassée", "playlist");
            return;
        }
        if (hard.IsCommand) { RunCommandEntry(hard); return; } // commande a heure fixe : executee a l'heure, l'antenne ne bouge pas
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == hard.Id);
        if (slot is null)
        {
            // Pas prechargee (inseree au dernier moment, montage tardif) : un player est pris maintenant, jamais « pas de slot, on attend ».
            slot = AcquireSlot(hard, force: true);
            if (slot is null)
            {
                // Tous les players jouent : l'heure est la, ce qui joue part en fondu et un player se libere au tick suivant.
                foreach (var s in _slots) if (s.Started && !s.CutRequested) CutSlot(s, _opt.HardFade);
                return;
            }
            if (hard.IsHookPlaceholder && !PrepareHook(hard, blocking: true)) { if (hard.IsPending) MarkSkipped(hard, "extraits à venir : montage pas prêt à l'heure fixe", "hook"); return; }
            if (!TryLoad(slot, hard, blockingHook: true)) return;
        }
        _log.LogInformation("Heure fixe {Time} : {Entry}", Hm(hard.FixedTimeUtc), hard);
        FadeAllPlaying(_opt.HardFade, EntryEventKind.Cut);
        StartSlot(slot, TimeSpan.Zero);
        _fillersFor.Remove(hard.Id);
        _fillerExhausted.Remove(hard.Id);
        ClearBefore(hard, now);
    }

    /// <summary>
    /// A l'heure fixe (ou a la reprise quand elle est deja due) : ce qui attend encore devant elle dans la liste n'a plus lieu d'etre.
    /// Voir <see cref="ClearBeforeIn"/> ; ici, les slots des lignes sautees sont liberes et le tout est journalise.
    /// </summary>
    private void ClearBefore(PlaylistEntry hard, DateTime now)
    {
        List<PlaylistEntry> skipped = new(), removed = new(), kept = new();
        Playlist.Mutate(list => (skipped, removed, kept) = ClearBeforeIn(list, hard, now));
        ReportCleared(hard, skipped, removed, kept);
    }

    /// <summary>
    /// Regle des restes (complement ADR-0011 du 2026-09-27), sous le verrou de la playlist : les lignes en attente placees avant l'heure
    /// fixe sont sautees (statut Skipped, note « saute : heure fixe HH:mm », visibles dans l'historique) au lieu d'etre replacees apres
    /// elle (ce qui decalait toute l'heure suivante). Exceptions : les insertions a la main et les lignes a heure imposee plus tardive
    /// passent juste apres l'heure fixe, dans leur ordre ; un bouche-trou qui n'a pas servi est retire ; les lignes « Commande » restent
    /// (elles s'executent au depart de l'heure fixe, comme toute commande placee devant l'element qui part).
    /// </summary>
    private (List<PlaylistEntry> Skipped, List<PlaylistEntry> Removed, List<PlaylistEntry> Kept) ClearBeforeIn(List<PlaylistEntry> list, PlaylistEntry hard, DateTime now)
    {
        var skipped = new List<PlaylistEntry>();
        var removed = new List<PlaylistEntry>();
        var kept = new List<PlaylistEntry>();
        int h = list.FindIndex(e => e.Id == hard.Id);
        if (h <= 0) return (skipped, removed, kept);
        string note = $"sauté : heure fixe {Hm(hard.FixedTimeUtc)}";
        for (int i = 0; i < h; i++)
        {
            var e = list[i];
            if (!e.IsPending || e.IsCommand) continue;
            if (e.Origin == EntryOrigin.Manual || (e.Timing != EntryTiming.Normal && e.FixedTimeUtc is { } f && f > hard.FixedTimeUtc)) kept.Add(e);
            else if (e.Origin == EntryOrigin.Filler) removed.Add(e);
            else { e.Status = EntryStatus.Skipped; e.Note = note; e.EndedAtUtc = now; skipped.Add(e); }
        }
        if (kept.Count + removed.Count > 0)
        {
            list.RemoveAll(e => kept.Contains(e) || removed.Contains(e));
            list.InsertRange(list.FindIndex(e => e.Id == hard.Id) + 1, kept);
        }
        return (skipped, removed, kept);
    }

    private void ReportCleared(PlaylistEntry hard, List<PlaylistEntry> skipped, List<PlaylistEntry> removed, List<PlaylistEntry> kept)
    {
        foreach (var e in skipped.Concat(removed))
        {
            var slot = _slots.FirstOrDefault(s => s.Entry?.Id == e.Id && !s.Started);
            if (slot is not null) Release(slot); // statut deja « saute » : il reste tel quel
        }
        var now = _clock.UtcNow;
        foreach (var e in skipped) EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Skipped, e.Clone(), now, TimeSpan.Zero));
        if (skipped.Count > 0)
            RaiseIncident("playlist", $"Heure fixe {Hm(hard.FixedTimeUtc)} : {skipped.Count} élément(s) encore en attente devant elle sauté(s) ({string.Join(", ", skipped.Take(5).Select(e => $"« {e.Title} »"))}{(skipped.Count > 5 ? ", …" : "")})", hard.Id);
        if (removed.Count > 0) _log.LogInformation("Heure fixe {Time} : {N} bouche-trou(s) inutile(s) retire(s)", Hm(hard.FixedTimeUtc), removed.Count);
        if (kept.Count > 0) _log.LogInformation("Heure fixe {Time} : {N} insertion(s) a la main passent apres elle", Hm(hard.FixedTimeUtc), kept.Count);
    }

    // ------------------------------------------------------------------ bouche-trou avant une heure fixe

    /// <summary>
    /// Fin projetee de ce qui passe avant l'heure fixe et trou jusqu'a son depart. Ce qui joue compte jusqu'a son segue, chaque player
    /// demarre pris en compte (pendant un enchainement, celui qui entre) ; un player en fondu demande ne compte plus.
    /// </summary>
    private (DateTime GapStart, TimeSpan Gap) GapBefore(PlaylistEntry hard, DateTime now)
    {
        var cursor = now;
        foreach (var s in _slots)
        {
            if (!s.Started || s.Entry is null || s.CutRequested) continue;
            var end = now + RemainingToSegue(s);
            if (end > cursor) cursor = end;
        }
        cursor = Playlist.With(list =>
        {
            var c = cursor;
            foreach (var e in list)
            {
                if (e.Id == hard.Id) break;
                if (!e.IsPending || e.IsCommand) continue;
                if (e.Timing == EntryTiming.Soft && e.FixedTimeUtc is { } s && c < s) c = s;
                c += e.AirLength;
            }
            return c;
        });
        return (cursor, hard.HardStartUtc!.Value - cursor);
    }

    /// <summary>
    /// Demande un bouche-trou quand un trou d'au moins GapFillMinimum est prevu avant l'heure fixe et qu'il commence dans moins de
    /// HardPreload : la suite rendue est inseree juste avant l'heure fixe, enchainee comme des elements normaux, et le dernier est
    /// coupe en fondu par elle. Une suite qui ne couvre pas tout le trou est completee par une nouvelle demande quand le reste approche.
    /// </summary>
    private void RequestFillerIfNeeded(PlaylistEntry hard, DateTime now)
    {
        var filler = GapFiller;
        if (filler is null || _fillerRequest is not null || _fillerExhausted.Contains(hard.Id)) return;
        if (_fillersFor.TryGetValue(hard.Id, out int n) && n >= MaxFillersPerHard) return;
        var (gapStart, gap) = GapBefore(hard, now);
        if (gap < _opt.GapFillMin || gapStart - now > _opt.HardPreload) return;
        long hardId = hard.Id;
        var ask = new GapFillRequest(gap, gapStart, hard.HardStartUtc!.Value);
        var request = Task.Run(() => filler(ask, CancellationToken.None));
        _fillerRequest = request;
        request.ContinueWith(t => _commands.Enqueue(() => OnFiller(hardId, t)), TaskScheduler.Default);
    }

    private void OnFiller(long hardId, Task<GapFill?> request)
    {
        _fillerRequest = null;
        var hard = Playlist.With(list => list.FirstOrDefault(e => e.Id == hardId && e.IsPending));
        if (hard is null) return;
        var fill = request.IsCompletedSuccessfully ? request.Result : null;
        var entries = fill?.Entries.Where(e => e is not null).ToList() ?? new List<PlaylistEntry>();
        if (entries.Count == 0)
        {
            _fillerExhausted.Add(hardId);
            string why = request.Exception?.GetBaseException().Message is { Length: > 0 } m ? $" ({m})" : "";
            RaiseIncident("playlist", $"Trou avant l'heure fixe {Hm(hard.FixedTimeUtc)} : aucun bouche-trou disponible{why}", hardId);
            return;
        }
        var (_, gap) = GapBefore(hard, _clock.UtcNow);
        if (gap < _opt.GapFillMin) return; // comble entre-temps (insertion, chargement d'heure)
        string note = $"bouche-trou avant l'heure fixe {Hm(hard.FixedTimeUtc)}";
        var added = new List<PlaylistEntry>(entries.Count);
        foreach (var entry in entries)
        {
            entry.Origin = EntryOrigin.Filler;
            entry.Timing = EntryTiming.Normal;
            entry.FixedTimeUtc = null;
            entry.Status = EntryStatus.Queued;
            entry.Note = note;
            // Chaque element juste avant l'heure fixe : l'ordre de la suite est conserve.
            var inserted = Playlist.InsertBefore(hardId, entry);
            if (inserted is null) break;
            added.Add(inserted);
        }
        if (added.Count == 0) return;
        _fillersFor[hardId] = _fillersFor.GetValueOrDefault(hardId) + 1;
        var total = TimeSpan.FromTicks(added.Sum(e => e.AirLength.Ticks));
        string source = string.IsNullOrWhiteSpace(fill!.Source) ? "" : fill.Source + ", ";
        string titles = string.Join(", ", added.Take(3).Select(e => $"« {e.Title} »")) + (added.Count > 3 ? ", …" : "");
        _log.LogInformation("Bouche-trou ({Source}{N} titre(s), {Length}) avant l'heure fixe {Time} : trou de {Gap} ({Titles})", source, added.Count, Duration(total), Hm(hard.FixedTimeUtc), Duration(gap), titles);
        RaiseIncident("playlist", $"Bouche-trou ({source}{added.Count} titre{(added.Count > 1 ? "s" : "")}) avant l'heure fixe {Hm(hard.FixedTimeUtc)} : trou de {Duration(gap)} ({titles})", added[0].Id);
    }

    /// <summary>Duree lisible : « 2:13 », « 39:40 », « 1:05:00 ».</summary>
    private static string Duration(TimeSpan d)
    {
        if (d < TimeSpan.Zero) d = TimeSpan.Zero;
        return d.TotalHours >= 1 ? $"{(int)d.TotalHours}:{d.Minutes:00}:{d.Seconds:00}" : $"{d.Minutes}:{d.Seconds:00}";
    }

    private void StartNextNow(bool fadeCurrent, TimeSpan fade, string reason)
    {
        RunLeadingCommands(); // les « Commande » en tete de liste s'executent d'abord, sans prendre l'antenne
        var next = Playlist.With(list => list.FirstOrDefault(e => e.IsPending && !WaitsForItsTime(e))); // une commande gardee pour son heure ne bloque rien
        if (next is null) { _log.LogWarning("{Reason} : playlist vide", reason); return; }
        if (Mode == PlayoutMode.Auto && NotYetDue(next, _clock.UtcNow) is { } due)
        {
            // AUTO : une heure fixe ou souple ne part jamais avant son heure, meme sur PLAY NEXT (en ASSIST / LIVE, PLAY NEXT prime).
            // Ce qui joue est coupe si demande ; le trou jusqu'a l'heure est comble par le bouche-trou, l'heure fixe part a l'heure.
            if (fadeCurrent) FadeAllPlaying(fade, EntryEventKind.Cut);
            _everStarted = true;
            _log.LogInformation("{Reason} : « {Title} » attend son heure ({Due}), rien ne part avant en AUTO", reason, next.Title, Hm(due));
            return;
        }
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == next.Id);
        if (slot is null)
        {
            var free = AcquireSlot(next, force: false) ?? _slots.FirstOrDefault(s => !s.Started && s.Entry?.Timing != EntryTiming.Hard);
            if (free is null) { _log.LogWarning("{Reason} : aucun player libre", reason); return; }
            if (next.IsHookPlaceholder && !PrepareHook(next, blocking: true))
            {
                if (next.IsPending) MarkSkipped(next, "extraits à venir : montage pas prêt au lancement", "hook");
                StartNextNow(fadeCurrent, fade, reason); // l'element suivant prend sa place
                return;
            }
            if (_opt.CheckFilesExist && !next.IsStream && !File.Exists(next.FilePath)) { MarkSkipped(next, "fichier manquant : " + next.FilePath, "fichier"); return; }
            if (free.Entry is not null && !free.Started) Release(free);
            Load(free, next);
            slot = free;
        }
        if (fadeCurrent) FadeAllPlaying(fade, EntryEventKind.Cut);
        StartSlot(slot, TimeSpan.Zero);
    }

    private void FadeAllPlaying(TimeSpan fade, EntryEventKind kind)
    {
        foreach (var s in _slots) if (s.Started) CutSlot(s, fade);
    }

    /// <summary>Heure locale de la station (fuseau des options) : « HH:mm » a la minute ronde, sinon « HH:mm:ss ».</summary>
    private string Hm(DateTime? utc)
    {
        if (utc is not { } u) return "?";
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(u, DateTimeKind.Utc), _opt.TimeZone ?? TimeZoneInfo.Utc);
        return local.ToString(local.Second == 0 && local.Millisecond == 0 ? "HH:mm" : "HH:mm:ss", CultureInfo.InvariantCulture);
    }

    /// <summary>
    /// Applique des marqueurs revises a une ligne (editeur de mix) : en attente = playlist seule ; deja chargee dans un player mais pas
    /// partie = rechargee avec les nouveaux marqueurs ; a l'antenne = seuls le segue et le fondu de sortie bougent, a chaud, sans coupure.
    /// Retourne null si accepte, sinon le motif du refus.
    /// </summary>
    public string? UpdateCues(long entryId, CuePointsDto cues, int? fadeOutMs = null)
    {
        if (!Playlist.UpdateCues(entryId, cues, fadeOutMs)) return "Élément introuvable ou déjà joué.";
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == entryId);
        if (slot?.Entry is not { } entry) return null;
        if (!slot.Started)
        {
            Load(slot, entry); // nouveau PlayerItem : cue-in, cue-out, segue, fondu
            return null;
        }
        slot.Player.SetSegue(TimeSpan.FromMilliseconds(entry.NextStartMs));
        slot.Player.SetFadeOut(TimeSpan.FromMilliseconds(entry.Cues.SegueMs is null ? 0 : entry.FadeOutMs));
        _log.LogInformation("Marqueurs a chaud sur {Entry} : segue {Segue} ms, fondu {Fade} ms", entry, entry.NextStartMs, entry.FadeOutMs);
        return null;
    }

    private readonly Dictionary<long, Task<Radio.Audio.Rendering.HookRender?>> _hookRenders = new();

    /// <summary>
    /// Element « extraits à venir » (ADR-0029) : lance le montage des hooks des N prochains titres (hors thread audio), puis remplace
    /// le chemin, la duree et les marqueurs de l'element quand il est pret. Vrai = pret a charger ; faux = en cours (ou saute, avec
    /// incident). <paramref name="blocking"/> attend le rendu jusqu'a 1,5 s (lancement manuel, heure fixe).
    /// </summary>
    private bool PrepareHook(PlaylistEntry e, bool blocking)
    {
        if (_opt.HookRenderer is null)
        {
            if (_reportedMissing.Add(e.Id)) MarkSkipped(e, "extraits à venir : aucun moteur de rendu (FFmpeg absent)", "hook");
            return false;
        }
        if (!_hookRenders.TryGetValue(e.Id, out var task))
        {
            int count = e.HookCount;
            var sources = Playlist.With(list => list.SkipWhile(x => x.Id != e.Id).Skip(1)
                .Where(x => x.IsPending && x.Kind == ItemKind.Music && !x.IsHookPlaceholder && x.Cues.HookInMs is { } hi && x.Cues.HookOutMs is { } ho && ho > hi + 200)
                .Take(count)
                .Select(x => new Radio.Audio.Rendering.HookSource(x.FilePath, TimeSpan.FromMilliseconds(x.Cues.HookInMs!.Value), TimeSpan.FromMilliseconds(x.Cues.HookOutMs!.Value), x.Title, x.Artist))
                .ToList());
            if (sources.Count == 0)
            {
                if (_reportedMissing.Add(e.Id)) MarkSkipped(e, "extraits à venir : aucun titre suivant avec un hook", "hook");
                return false;
            }
            var renderer = _opt.HookRenderer;
            var crossfade = TimeSpan.FromMilliseconds(Math.Max(0, _opt.HookCrossfadeMs));
            task = Task.Run(() => renderer.RenderAsync(sources, crossfade, CancellationToken.None));
            _hookRenders[e.Id] = task;
            Playlist.Mutate(list => { var x = list.FirstOrDefault(y => y.Id == e.Id); if (x is not null) x.Note = "extraits : " + string.Join(" · ", sources.Select(src => src.Title)); });
            _log.LogInformation("Extraits à venir #{Id} : montage de {N} hook(s) ({Titles})", e.Id, sources.Count, string.Join(", ", sources.Select(src => src.Title)));
        }
        if (!task.IsCompleted)
        {
            if (!blocking) return false;
            try { task.Wait(TimeSpan.FromMilliseconds(1500)); } catch (AggregateException) { /* traite ci-dessous */ }
            if (!task.IsCompleted) return false;
        }
        _hookRenders.Remove(e.Id);
        var render = task.IsCompletedSuccessfully ? task.Result : null;
        if (render is null)
        {
            string why = task.Exception?.GetBaseException().Message is { Length: > 0 } m ? $" ({m})" : "";
            if (_reportedMissing.Add(e.Id)) MarkSkipped(e, "extraits à venir : rendu impossible" + why, "hook");
            return false;
        }
        int ms = (int)Math.Max(1, render.Duration.TotalMilliseconds);
        Playlist.Mutate(list =>
        {
            var x = list.FirstOrDefault(y => y.Id == e.Id);
            if (x is null) return;
            x.FilePath = render.FilePath; x.DurationMs = ms; x.Cues = new CuePointsDto(0, ms, null, null, ms, null, null, 0); x.FadeOutMs = 0;
        });
        _log.LogInformation("Extraits à venir #{Id} : montage pret, {Ms} ms ({File})", e.Id, ms, render.FilePath);
        return true;
    }

    private void Load(Slot slot, PlaylistEntry e)
    {
        var c = e.Cues;
        var item = new PlayerItem(
            e.FilePath,
            TimeSpan.FromMilliseconds(c.CueInMs),
            c.CueOutMs is { } co ? TimeSpan.FromMilliseconds(co) : null,
            TimeSpan.FromMilliseconds(e.NextStartMs), // toujours un point de depart du suivant : le thread audio enchaine a l'echantillon pres, meme sans segue explicite (= cue-out)
            TimeSpan.FromMilliseconds(c.SegueMs is null ? 0 : e.FadeOutMs),
            c.GainDb,
            e.Id,
            e.HasLoop ? TimeSpan.FromMilliseconds(c.LoopInMs!.Value) : null,
            e.HasLoop ? TimeSpan.FromMilliseconds(c.LoopOutMs!.Value) : null);
        // La voix et la baisse de l'element precedent du slot ne le suivent pas (une voix qui finit seule continue sur son propre player).
        RunOnLoop(() => { DropOverlay(slot); ClearDuck(slot, restore: false); });
        slot.Entry = e;
        slot.Started = false;
        slot.CutRequested = false;
        slot.SegueMissed = false;
        slot.StartOffset = TimeSpan.Zero;
        slot.RestartStart = false;
        slot.ResumeGap = TimeSpan.Zero;
        slot.ResumeNote = null;
        e.Status = EntryStatus.Loaded;
        slot.Player.SetGain(1f); // le fader de deck ne survit pas a l'element
        slot.Player.Load(item);
        RunOnLoop(() => { if (ReferenceEquals(slot.Entry, e) && !slot.Started) PrepareOverlay(slot, e); });
    }

    private void StartSlot(Slot slot, TimeSpan fadeIn)
    {
        if (slot.Entry is null) return;
        // Depart a la main (PLAY NEXT, heure fixe, reprise) : pas de baisse sous un VT voisin, la voix qui la justifiait est coupee.
        ClearDuck(slot, restore: false);
        slot.Started = true;
        slot.Entry.Status = EntryStatus.Playing; // engage des maintenant : le backtiming ne le deplacera plus (StartedAtUtc vient du thread audio)
        _everStarted = true;
        if (fadeIn > TimeSpan.Zero) slot.Player.Play(fadeIn); else slot.Player.Play();
    }

    private void MarkSkipped(PlaylistEntry e, string note, string incidentKind = "playlist")
    {
        Playlist.Mutate(list =>
        {
            var x = list.FirstOrDefault(y => y.Id == e.Id);
            if (x is null || !x.IsPending) return;
            x.Status = EntryStatus.Skipped; x.Note = note; x.EndedAtUtc = _clock.UtcNow;
        });
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == e.Id);
        if (slot is not null && !slot.Started) Release(slot); // desarme aussi le player a l'antenne qui l'aurait enchaine
        else if (slot is not null) { CutOverlay(slot); ClearDuck(slot, restore: false); slot.Entry = null; slot.Started = false; slot.Player.Stop(); }
        RaiseIncident(incidentKind, note, e.Id);
        EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Skipped, e.Clone(), _clock.UtcNow, TimeSpan.Zero));
    }

    /// <summary>
    /// Reprise a l'heure courante. Une heure fixe deja due (la derniere de la liste) fait foi : ce qui attend devant elle est traite
    /// comme a son depart (regle des restes), l'antenne reprend dans elle ou apres elle. Une heure fixe (ou souple) encore a venir
    /// n'est jamais demarree en avance, meme par la reprise de secours du serveur : le moteur attend son heure (prechargement,
    /// bouche-trou, depart a l'heure exacte).
    /// <paramref name="continuedFromUtc"/> (reprise apres redemarrage quand la suite a continue sur le flux de secours, complement ADR-0051 du
    /// 2026-11-08) : la suite est projetee depuis cet instant (segue de la ligne interrompue) et non depuis maintenant. Ce qui y est passe avant
    /// maintenant est note « passé pendant l'arrêt » (ni depart, ni as-run : le secours n'ecrit rien ; un incident par ligne, avec son type) ; une
    /// ligne dont il resterait moins que <see cref="AutomationOptions.RestartMinimum"/> passe aussi, comme la ligne interrompue ; celle a l'antenne
    /// reprend a sa position avec le fondu court de la reprise, et son as-run ne compte que ce que ce moteur diffuse (comme le trou d'une ligne
    /// reprise). Comme sur le secours, des extraits a venir et un fichier absent ne prennent aucun temps ; une commande n'est jamais la ligne
    /// reprise : passee si son heure (ou son tour) l'est, sinon en attente, a son heure si elle en porte une.
    /// </summary>
    private void Resume(TimeSpan fadeIn, bool continueOnAir = false, DateTime? continuedFromUtc = null)
    {
        var now = _clock.UtcNow;
        bool continued = continuedFromUtc is not null;
        var origin = continuedFromUtc is { } from && from < now ? from : now;
        if (continueOnAir)
        {
            // Reprise du serveur apres un studio (rendu d'antenne ou studio perdu) : la veille chaude a suivi la playlist en temps reel.
            // Ce qu'elle joue est deja a la bonne position : il continue, rien ne part par-dessus (avant : le suivant partait en plus).
            Slot? live = null;
            foreach (var s in _slots)
                if (s.Started && s.Entry is not null && !s.CutRequested && s.Player.State == PlayerState.Playing && (live is null || IsMoreOnAir(s, live))) live = s;
            if (live?.Entry is { } cur)
            {
                _everStarted = true;
                var pos = live.Player.Position + live.StartOffset;
                Playlist.Mutate(_ => cur.Note = "reprise : déjà à l'antenne");
                _log.LogInformation("Reprise d'antenne : {Entry} deja a l'antenne a {Position}, il continue", cur, Duration(pos));
                RaiseIncident("reprise", $"Reprise d'antenne : « {cur.Title} » déjà à l'antenne à {Duration(pos)}, il continue", cur.Id);
                return;
            }
        }
        PlaylistEntry? target = null;
        TimeSpan elapsed = TimeSpan.Zero;
        PlaylistEntry? dueHard = null;
        (List<PlaylistEntry> Skipped, List<PlaylistEntry> Removed, List<PlaylistEntry> Kept) cleared = (new(), new(), new());
        var passed = new List<(PlaylistEntry Entry, DateTime At, string? Detail)>(); // suite continuee : ce qui est passe pendant l'arret (incidents de reprise)
        var options = new BacktimingOptions(TimeZone: _opt.TimeZone);
        void Pass(PlaylistEntry e, DateTime at, string? detail)
        {
            e.Status = EntryStatus.Skipped;
            e.Note = detail is null ? PassedDuringStopNote : $"{PassedDuringStopNote} : {detail}";
            e.EndedAtUtc = now;
            passed.Add((e.Clone(), at, detail));
        }
        Playlist.Mutate(list =>
        {
            dueHard = list.LastOrDefault(e => e.IsPending && !e.IsCommand && e.Timing == EntryTiming.Hard && e.HardStartUtc is { } h && h <= now);
            if (continued) PassWhatTheSecoursSkips(list, origin, now, options, Pass);
            if (dueHard is { HardStartUtc: { } hardAt } && continued)
            {
                // Ce qui est parti avant l'heure fixe a ete diffuse pendant l'arret (coupe par elle au besoin) : passe, et non garde pour apres elle (une insertion a
                // la main n'est pas rejouee apres le top). Ce qui partait apres elle suit la regle des restes, comme sur le secours a l'heure fixe.
                Backtiming.Compute(list, origin, null, options);
                foreach (var e in list.TakeWhile(e => !ReferenceEquals(e, dueHard)))
                    if (e.IsPending && !e.IsCommand && e.ScheduledAtUtc is { } s && s < hardAt) Pass(e, s, null);
            }
            if (dueHard is not null) cleared = ClearBeforeIn(list, dueHard, now);
            Backtiming.Compute(list, origin, null, options);
            foreach (var e in list.Where(e => e.IsPending))
            {
                var start = e.ScheduledAtUtc ?? now;
                var end = start + e.AirLength;
                if (continued && e.IsCommand)
                {
                    // Une commande ne se reprend jamais (0 ms, jamais dans un player). Son heure, ou son tour (le depart de la ligne qui la suit), est passe pendant
                    // l'arret : pas rejouee en retard (le secours n'execute rien). A venir : en attente, a son heure si elle en porte une (pas au depart de la
                    // ligne reprise, qui n'est pas son tour), sinon au depart de la ligne qui la suit.
                    var at = e.Timing == EntryTiming.Hard && e.HardStartUtc is { } h ? h : start;
                    if (at <= now) Pass(e, at, "commande non exécutée");
                    else if (e.Timing == EntryTiming.Hard) _commandsAtTheirTime.Add(e.Id);
                    continue;
                }
                // Suite continuee : une fin de quelques secondes n'est pas relancee en fondu (meme regle que la ligne interrompue), la suivante part.
                bool tail = continued && start < now && end > now && end - now < _opt.RestartMinimum;
                if (end <= now || tail)
                {
                    if (continued) Pass(e, start, null);
                    else { e.Status = EntryStatus.Skipped; e.Note = "dépassé à la reprise"; e.EndedAtUtc = now; }
                    continue;
                }
                target = e;
                elapsed = now > start ? now - start : TimeSpan.Zero;
                break;
            }
        });
        if (dueHard is not null) ReportCleared(dueHard, cleared.Skipped, cleared.Removed, cleared.Kept);
        foreach (var s in _slots.Where(s => !s.Started && s.Entry is { IsDone: true }).ToList()) Release(s); // lignes depassees encore prechargees
        // Une trace par ligne passee, avec son type : une pub jouee par le secours n'a pas d'as-run ; l'incident, lui, est ecrit en base par le serveur.
        var inOrder = passed.OrderBy(p => p.At).ToList();
        foreach (var (e, at, detail) in inOrder)
            RaiseIncident("reprise", $"{PassedDuringStopIncident} : {KindLabel(e.Kind)} « {Who(e)} », prévu à {Hm(at)}{(detail is null ? "" : ", " + detail)}", e.Id);
        string passedText = PassedDuringStop(inOrder.Where(p => p.Detail is null).Select(p => p.Entry.Title).ToList());
        if (target is null)
        {
            // L'antenne est prise mais la playlist est vide (log pas encore charge, premiere mise en service) :
            // le prochain element ajoute demarre tout seul (« reprise apres trou »), sans attendre une nouvelle commande.
            _everStarted = true;
            RaiseIncident("reprise", "rien à reprendre : playlist vide, démarrage automatique du prochain élément" + passedText, null);
            return;
        }
        if (NotYetDue(target, now) is { } due)
        {
            // Jamais une heure fixe ou souple en avance (la reprise de secours du 25/09 lancait le top de 20:00 a 19:59:53).
            _everStarted = true;
            _log.LogInformation("Reprise d'antenne : {Entry} attend son heure ({Due})", target, Hm(due));
            RaiseIncident("reprise", $"Reprise d'antenne : « {target.Title} » attend son heure ({Hm(due)}), rien ne part avant{passedText}", target.Id);
            return;
        }
        // Suite continuee, au milieu d'une ligne : le debut est passe pendant l'arret (sur le secours) ; fondu court de la reprise, as-run sans ce debut.
        bool joined = continued && elapsed > TimeSpan.Zero;
        var slot = _slots.FirstOrDefault(s => s.Entry?.Id == target.Id) ?? AcquireSlot(target, force: false) ?? _slots.FirstOrDefault(s => s.Entry is null) ?? _slots[0];
        if (slot.Started) { CutOverlay(slot); slot.Player.Stop(); }
        else if (slot.Entry is not null && slot.Entry.Id != target.Id) Release(slot);
        DropOverlay(slot); // la voix est re-preparee ci-dessous, decalee du point de reprise
        ClearDuck(slot, restore: false);
        var c = target.Cues;
        var item = new PlayerItem(target.FilePath,
            TimeSpan.FromMilliseconds(c.CueInMs) + elapsed,
            c.CueOutMs is { } co ? TimeSpan.FromMilliseconds(co) : null,
            TimeSpan.FromMilliseconds(target.NextStartMs),
            TimeSpan.FromMilliseconds(c.SegueMs is null ? 0 : target.FadeOutMs), c.GainDb, target.Id);
        slot.Entry = target;
        slot.CutRequested = false;
        slot.SegueMissed = false;
        slot.StartOffset = elapsed;
        slot.RestartStart = false;
        slot.ResumeGap = joined ? elapsed : TimeSpan.Zero;
        slot.ResumeNote = joined ? $"repris à {Duration(elapsed)} après redémarrage (début pendant l'arrêt)" : null;
        target.Status = EntryStatus.Loaded;
        target.Note = joined ? $"reprise à {Duration(elapsed)} (début pendant l'arrêt)" : elapsed > TimeSpan.Zero ? $"reprise à {elapsed:mm\\:ss}" : "reprise";
        slot.Player.Load(item);
        PrepareOverlay(slot, target); // voix posee plus loin que le point de reprise : elle passe ; deja depassee : incident, l'element passe sans elle
        StartSlot(slot, joined ? _opt.RestartFade : fadeIn);
        _log.LogInformation("Reprise d'antenne sur {Entry} a +{Elapsed}", target, elapsed);
        RaiseIncident("reprise", $"Reprise d'antenne sur « {target.Title} » à +{elapsed:mm\\:ss}{passedText}", target.Id);
    }

    /// <summary>Note d'une ligne passee pendant un arret du serveur, pendant que la suite continuait sur le flux de secours (complement ADR-0051 du 2026-11-08).</summary>
    public const string PassedDuringStopNote = "passé pendant l'arrêt (flux de secours)";
    private const string PassedDuringStopIncident = "Passé pendant l'arrêt (flux de secours)";

    /// <summary>
    /// Le secours saute en 0 s ce qu'il ne peut pas jouer : des extraits a venir (il n'a pas de rendu), un fichier absent (verifie comme le moteur, TryLoad). Dans la suite
    /// continuee, une telle ligne qui tombe avant maintenant ne prend donc aucun temps : passee (« pas diffusé »), et la projection est refaite sans elle. Un fichier present
    /// mais illisible reste imprevisible (le secours le saute a l'ouverture, apres un instant) : limite connue.
    /// </summary>
    private void PassWhatTheSecoursSkips(List<PlaylistEntry> list, DateTime origin, DateTime now, BacktimingOptions options, Action<PlaylistEntry, DateTime, string?> pass)
    {
        var checkedFiles = new Dictionary<long, bool>();
        string? Skipped(PlaylistEntry e)
        {
            if (e.IsHookPlaceholder) return "pas diffusé, extraits à venir non rendus";
            if (!_opt.CheckFilesExist || e.IsStream) return null;
            if (!checkedFiles.TryGetValue(e.Id, out bool exists)) checkedFiles[e.Id] = exists = File.Exists(e.FilePath);
            return exists ? null : "pas diffusé, fichier manquant";
        }
        for (int guard = 0; guard <= list.Count; guard++)
        {
            Backtiming.Compute(list, origin, null, options);
            var silent = list.FirstOrDefault(e => e.IsPending && !e.IsCommand && e.ScheduledAtUtc is { } s && s < now && Skipped(e) is not null);
            if (silent is null) return;
            pass(silent, silent.ScheduledAtUtc!.Value, Skipped(silent));
        }
    }

    /// <summary>Type d'une ligne en clair, pour les traces de reprise.</summary>
    private static string KindLabel(ItemKind kind) => kind switch
    {
        ItemKind.Music => "musique",
        ItemKind.Jingle => "jingle",
        ItemKind.Id => "identifiant",
        ItemKind.Sweeper => "virgule sonore",
        ItemKind.Ad => "publicité",
        ItemKind.News => "info",
        ItemKind.Voicetrack => "voice track",
        ItemKind.Bed => "tapis",
        ItemKind.Hook => "extraits à venir",
        ItemKind.Stream => "flux",
        ItemKind.Command => "commande",
        _ => "élément",
    };

    private static string Who(PlaylistEntry e) => string.IsNullOrWhiteSpace(e.Artist) ? e.Title : $"{e.Artist} – {e.Title}";

    /// <summary>
    /// Commandes a heure fixe gardees pour leur heure par une reprise dans la suite continuee : ni le depart de la ligne reprise, ni une commande en tete ne les
    /// lancent avant (leur tour est passe pendant l'arret). La boucle du moteur seule y touche.
    /// </summary>
    private readonly HashSet<long> _commandsAtTheirTime = new();

    private bool WaitsForItsTime(PlaylistEntry e)
        => e.IsCommand && _commandsAtTheirTime.Contains(e.Id) && e.HardStartUtc is { } h && _clock.UtcNow < h;

    /// <summary>« (passés pendant l'arrêt : « B », « C ») » pour l'incident de reprise ; cinq titres au plus, puis le compte.</summary>
    private static string PassedDuringStop(IReadOnlyList<string> titles)
    {
        if (titles.Count == 0) return "";
        string list = string.Join(", ", titles.Take(5).Select(t => $"« {t} »")) + (titles.Count > 5 ? $" et {titles.Count - 5} autre(s)" : "");
        return $" ({(titles.Count == 1 ? "passé" : "passés")} pendant l'arrêt : {list})";
    }

    // ------------------------------------------------------------------ reprise apres redemarrage (complement ADR-0008 du 2026-10-03)

    /// <summary>
    /// Lignes encore « a l'antenne » dans la playlist rechargee (statut Playing sans player : le processus precedent s'est arrete,
    /// proprement ou non, pendant qu'elles jouaient), traitees a la premiere prise d'antenne :
    ///  - la plus recente (pendant un enchainement, celle qui entrait) reprend a cue-in + (maintenant - ancre), avec un fondu court, si
    ///    aucune heure fixe n'est tombee pendant l'arret, s'il reste au moins <see cref="AutomationOptions.RestartMinimum"/> avant son segue
    ///    et avant la prochaine heure fixe, et si son fichier est la. Son depart d'origine est garde (une seule ligne d'as-run, meme cle),
    ///    la duree jouee ne compte pas le trou ;
    ///  - les autres (et elle si elle ne reprend pas) sont terminees « interrompu (redémarrage) », avec un evenement Interrupted (as-run) ;
    ///  - une ligne dont le depart n'avait jamais ete confirme par le thread audio redevient en attente (rien n'etait sorti).
    /// Seule la ligne a l'antenne est reprise : les lignes deja passees le restent, et sans reprise la regle habituelle (heure fixe due,
    /// lignes depassees, heure fixe a venir jamais en avance) decide de la suite. Vrai si une ligne a repris.
    /// <paramref name="segueAt"/> : la ligne a l'antenne ne reprend pas, instant de son segue (ancre + temps d'antenne), d'ou la suite a continue sur
    /// le flux de secours (<paramref name="scheduleContinued"/>) ; null sinon.
    /// </summary>
    private bool ResumeInterrupted(DateTime? lastAliveUtc, bool scheduleContinued, out DateTime? segueAt)
    {
        segueAt = null;
        var now = _clock.UtcNow;
        var orphans = Playlist.With(list => list.Where(e => e.Status == EntryStatus.Playing && !_slots.Any(s => s.Started && s.Entry?.Id == e.Id)).ToList());
        if (orphans.Count == 0) return false;

        var candidate = orphans.LastOrDefault(e => e.StartedAtUtc is not null);
        TimeSpan elapsed = TimeSpan.Zero;
        TimeSpan? gap = null;
        string? refusal = null;
        if (candidate is not null)
        {
            var anchor = AnchorOf(candidate);
            elapsed = now > anchor ? now - anchor : TimeSpan.Zero;
            if (StopOf(candidate, lastAliveUtc, now) is { } stop) gap = now - stop > elapsed ? elapsed : now - stop;
            refusal = WhyNotResume(candidate, anchor, now);
        }
        // Player de la reprise : libre, sinon un player precharge libere (son element redevient en attente). Aucun ne joue au demarrage.
        Slot? slot = null;
        if (candidate is not null && refusal is null)
        {
            slot = AcquireSlot(candidate, force: false) ?? _slots.FirstOrDefault(s => !s.Started);
            if (slot is null) refusal = "aucun player libre";
        }

        var interrupted = new List<(PlaylistEntry Entry, DateTime EndedAt, TimeSpan Played)>();
        Playlist.Mutate(_ =>
        {
            foreach (var e in orphans)
            {
                if (e.StartedAtUtc is null) { e.Status = EntryStatus.Queued; e.AirAnchorUtc = null; e.AirStoppedAtUtc = null; continue; }
                if (refusal is null && ReferenceEquals(e, candidate)) continue;
                var anchor = AnchorOf(e);
                var end = StopOf(e, lastAliveUtc, now) ?? now;
                var natural = anchor + e.FullLength; // fin du fichier : la ligne n'a pas pu jouer au-dela
                if (end > natural) end = natural;
                if (end < e.StartedAtUtc.Value) end = e.StartedAtUtc.Value;
                e.Status = EntryStatus.Played;
                e.EndedAtUtc = end;
                e.Note = ReferenceEquals(e, candidate) && refusal is not null ? $"interrompu (redémarrage) : {refusal}" : "interrompu (redémarrage)";
                if (e.Note.Length > 256) e.Note = e.Note[..256];
                // Ce que ce serveur a diffuse : depuis son depart reel, pas depuis l'ancre (une ligne rejointe au milieu apres un arret a commence sur le secours).
                var from = e.StartedAtUtc.Value > anchor ? e.StartedAtUtc.Value : anchor;
                interrupted.Add((e.Clone(), end, end > from ? end - from : TimeSpan.Zero));
            }
        });
        foreach (var (e, end, played) in interrupted)
        {
            _log.LogInformation("Redemarrage : {Entry} interrompu a l'arret ({Played} diffuse)", e, Duration(played));
            EntryEvent?.Invoke(new EntryEvent(EntryEventKind.Interrupted, e, end, played, e.Note));
        }
        if (candidate is null) return false;
        if (refusal is not null)
        {
            segueAt = AnchorOf(candidate) + candidate.AirLength;
            RaiseIncident("reprise", $"Redémarrage : « {candidate.Title} » non repris ({refusal}) ; "
                + (scheduleContinued ? "la suite reprend là où elle en est (flux de secours)" : "l'antenne reprend à l'heure courante"), candidate.Id);
            return false;
        }

        if (slot!.Entry is not null) Release(slot, "pour la reprise apres redemarrage");
        DropOverlay(slot);
        ClearDuck(slot, restore: false);
        string downtime = gap is { } g ? $"arrêt de {Downtime(g)}" : "durée d'arrêt inconnue";
        var c = candidate.Cues;
        var item = new PlayerItem(candidate.FilePath,
            TimeSpan.FromMilliseconds(c.CueInMs) + elapsed,
            c.CueOutMs is { } co ? TimeSpan.FromMilliseconds(co) : null,
            TimeSpan.FromMilliseconds(candidate.NextStartMs),
            TimeSpan.FromMilliseconds(c.SegueMs is null ? 0 : candidate.FadeOutMs), c.GainDb, candidate.Id);
        slot.Entry = candidate;
        slot.CutRequested = false;
        slot.SegueMissed = false;
        slot.StartOffset = elapsed;
        slot.RestartStart = true;
        // Trou de l'arret, plus le debut joue avant le depart reel de ce serveur (ligne rejointe au milieu apres un premier arret : ce debut etait sur le secours).
        var candidateAnchor = AnchorOf(candidate);
        var notOurs = candidate.StartedAtUtc!.Value > candidateAnchor ? candidate.StartedAtUtc.Value - candidateAnchor : TimeSpan.Zero;
        var lost = (gap ?? TimeSpan.Zero) + notOurs;
        slot.ResumeGap = lost > elapsed ? elapsed : lost;
        slot.ResumeNote = $"repris après redémarrage ({downtime})";
        Playlist.Mutate(_ => candidate.Note = $"reprise après redémarrage à {Duration(elapsed)} ({downtime})");
        slot.Player.SetGain(1f);
        slot.Player.Load(item);
        PrepareOverlay(slot, candidate); // voix posee plus loin que le point de reprise : elle passe ; deja depassee : incident
        StartSlot(slot, _opt.RestartFade);
        _log.LogInformation("Reprise après redémarrage : « {Title} » à {Position} ({Downtime})", candidate.Title, Duration(elapsed), downtime);
        RaiseIncident("reprise", $"Reprise après redémarrage : « {candidate.Title} » à {Duration(elapsed)} ({downtime})", candidate.Id);
        return true;
    }

    /// <summary>
    /// Ancre de position d'une ligne interrompue : celle tenue a jour par le moteur, sinon le depart (ligne ecrite par une version qui ne
    /// tenait pas d'ancre : reprise au temps ecoule depuis le depart). Une ancre incoherente (apres maintenant, ou avant le depart de plus
    /// que la duree de la ligne) retombe aussi sur le depart.
    /// </summary>
    private DateTime AnchorOf(PlaylistEntry e)
    {
        var started = e.StartedAtUtc!.Value;
        if (e.AirAnchorUtc is { } a && a <= _clock.UtcNow + TimeSpan.FromSeconds(1) && a >= started - e.FullLength - TimeSpan.FromSeconds(1)) return a;
        return started;
    }

    /// <summary>Instant de l'arret : arret propre note par le moteur, sinon dernier signe de vie du processus (bail du verrou) ; le plus recent des deux.</summary>
    private static DateTime? StopOf(PlaylistEntry e, DateTime? lastAliveUtc, DateTime now)
    {
        DateTime? stop = e.AirStoppedAtUtc;
        if (lastAliveUtc is { } l && (stop is null || l > stop)) stop = l;
        if (stop is not { } s) return null;
        if (s > now) s = now;
        if (e.StartedAtUtc is { } started && s < started) s = started;
        return s;
    }

    /// <summary>Raison de ne pas reprendre la ligne interrompue (phrase du journal), ou null si elle reprend.</summary>
    private string? WhyNotResume(PlaylistEntry e, DateTime anchor, DateTime now)
    {
        // Une heure fixe tombee pendant l'arret fait foi (regle des restes) : la ligne qui jouait avant elle n'a plus lieu d'etre.
        var due = Playlist.With(list => list.LastOrDefault(x => x.IsPending && !x.IsCommand && x.Timing == EntryTiming.Hard && x.HardStartUtc is { } h && h <= now));
        if (due is not null) return $"heure fixe {Hm(due.FixedTimeUtc)} passée pendant l'arrêt";
        if (e.IsCommand || e.IsHookPlaceholder) return "élément sans fichier à reprendre";
        var segueAt = anchor + e.AirLength;
        var gate = Playlist.With(list => list.FirstOrDefault(x => x.IsPending && x.Timing == EntryTiming.Hard && x.FixedTimeUtc is not null && !x.IsCommand));
        if (gate?.HardStartUtc is { } hard && hard < segueAt && hard - now < _opt.RestartMinimum) return $"heure fixe {Hm(gate.FixedTimeUtc)} imminente";
        if (segueAt <= now) return "fini pendant l'arrêt";
        if (segueAt - now < _opt.RestartMinimum) return $"fin trop proche, reste {Duration(segueAt - now)}";
        if (_opt.CheckFilesExist && !e.IsStream && !File.Exists(e.FilePath)) return "fichier introuvable : " + e.FilePath;
        return null;
    }

    /// <summary>Duree d'arret lisible : « 6 s » sous la minute, sinon « 4:47 ».</summary>
    private static string Downtime(TimeSpan d) => d < TimeSpan.FromMinutes(1) ? $"{(int)Math.Round(Math.Max(0, d.TotalSeconds))} s" : Duration(d);

    private void RaiseIncident(string kind, string message, long? entryId)
    {
        _log.LogWarning("Incident {Kind} : {Message}", kind, message);
        Incident?.Invoke(new AutomationIncident(_clock.UtcNow, kind, message, entryId));
    }
}
