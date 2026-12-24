using System.Globalization;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Contracts;

namespace Radio.Server.Encoders;

public sealed record AudioLoggerOptions(
    string RootDirectory,
    string StationCode,
    StreamCodec Codec = StreamCodec.Mp3,
    /// <summary>Debit au demarrage, un des <see cref="AircheckConventions.BitrateChoices"/>. Modifiable a chaud (<see cref="AudioLogger.BitrateKbps"/>) : le fichier suivant le prend.</summary>
    int BitrateKbps = AircheckConventions.DefaultBitrateKbps,
    /// <summary>Retention en jours au demarrage ; les fichiers plus anciens sont supprimes a chaque rotation. Modifiable a chaud (<see cref="AudioLogger.RetentionDays"/>).</summary>
    int RetentionDays = AudioLoggerOptions.DefaultRetentionDays,
    /// <summary>En dessous de cet espace libre, l'enregistrement s'arrete (incident) plutot que de remplir le disque.</summary>
    long MinFreeBytes = 2L * 1024 * 1024 * 1024,
    /// <summary>Periode de rotation ; une heure en production, courte dans les tests.</summary>
    TimeSpan? Rotation = null,
    TimeZoneInfo? TimeZone = null,
    /// <summary>
    /// Chien de garde (complement ADR-0013 du 2026-10-08) : le fichier de l'heure qui n'avance plus pendant ce delai fait relancer l'enregistrement
    /// (incident) ; 10 s par defaut, <see cref="TimeSpan.Zero"/> le desactive.
    /// </summary>
    TimeSpan? StallTimeout = null,
    TimeSpan? WatchdogPeriod = null,
    /// <summary>Horloge de la pompe et du chien de garde (tests de longue duree) ; null = Stopwatch.</summary>
    MonotonicClock? Clock = null)
{
    /// <summary>Trente jours : le minimum legal de conservation des piges en France ; reglable de 1 a 365 jours depuis le client.</summary>
    public const int DefaultRetentionDays = 30;

    public TimeSpan RotationValue => Rotation ?? TimeSpan.FromHours(1);
    public TimeZoneInfo TimeZoneValue => TimeZone ?? TimeZoneInfo.Utc;
    public TimeSpan StallTimeoutValue => StallTimeout ?? TimeSpan.FromSeconds(10);
    public TimeSpan WatchdogPeriodValue => WatchdogPeriod ?? TimeSpan.FromSeconds(1);
    public MonotonicClock ClockValue => Clock ?? MonotonicClock.Default;
}

/// <summary>
/// Enregistreur d'antenne (audio logger) : la meme prise de bus que les encodeurs, un fichier par heure locale
/// (<racine>/<station>/<aaaa-MM-jj>/<HH>.mp3), rotation a la frontiere de l'heure sans perte (la prise tamponne pendant
/// le redemarrage de FFmpeg), purge par anciennete, arret propre si le disque manque. Obligation legale de conservation
/// : la retention par defaut est d'un mois (30 jours), modifiable a chaud depuis le client (reglage serveur persistant),
/// comme la qualite (128 kb/s par defaut), lue a chaque rotation pour l'encodeur du nouveau fichier.
/// <para>Chien de garde (complement ADR-0013 du 2026-10-08, apres deux jours de fichiers vides sans alerte) : si le fichier de l'heure n'avance
/// plus pendant <see cref="AudioLoggerOptions.StallTimeout"/>, incident « logger » et relance (nouvel FFmpeg sur le meme fichier, cadence de la
/// pompe remise a zero, thread neuf si l'ancien ne tourne plus).</para>
/// </summary>
public sealed class AudioLogger : IAsyncDisposable
{
    private readonly AudioLoggerOptions _opt;
    private readonly string _ffmpeg;
    private readonly IPcmSource _source;
    private readonly ILogger _log;
    private readonly Func<DateTime> _utcNow;
    private readonly MonotonicClock _clock;
    private readonly CancellationTokenSource _cts = new();
    private readonly object _gate = new();
    private FfmpegStreamEncoder? _encoder;
    private FileStream? _file;
    private string? _currentPath;
    private DateTime? _currentStartUtc;
    private DateTime _nextRotationUtc;
    private int _fileBitrateKbps;
    private PcmPump? _pump;
    private Task? _watchdog;
    private long _bytes;
    private string? _lastError;
    private int _filesKept;
    private int _retentionDays;
    private int _bitrateKbps;
    private volatile bool _paused;

    // Chien de garde
    private long _wdBytes, _wdBytesTicks;
    private long _graceUntilTicks;
    private long _nextRestartTicks, _restartBackoffTicks;
    private long _stallFromTicks; // 0 = pas de blocage ; sinon derniere progression avant le blocage
    private int _restarts;

    public AudioLogger(AudioLoggerOptions options, string ffmpegPath, IPcmSource source, ILogger? log = null, Func<DateTime>? utcNow = null)
    {
        if (!AircheckConventions.IsValidRetention(options.RetentionDays)) throw new ArgumentOutOfRangeException(nameof(options), options.RetentionDays, "Rétention entre 1 et 365 jours.");
        if (!AircheckConventions.IsValidBitrate(options.BitrateKbps)) throw new ArgumentOutOfRangeException(nameof(options), options.BitrateKbps, BitrateMessage);
        // Les piges sont compressees (28 Mo/h a 64 kb/s, dimensionnement disque et seuil PlausibleHourBytes) : le FLAC (environ 500 Mo/h) n'y a pas sa place.
        if (FfmpegStreamEncoder.IsLossless(options.Codec)) throw new ArgumentException("Le logger d'antenne n'enregistre pas en FLAC : piges en MP3, AAC ou Opus (le FLAC sert à alimenter Stereo Tool, ADR-0040).", nameof(options));
        _opt = options;
        _ffmpeg = ffmpegPath;
        _source = source;
        _log = log ?? NullLogger.Instance;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        _clock = options.ClockValue;
        _retentionDays = options.RetentionDays;
        _bitrateKbps = options.BitrateKbps;
    }

    private static string BitrateMessage => "Qualité parmi " + string.Join(", ", AircheckConventions.BitrateChoices) + " kb/s.";

    public event Action<string>? Incident;

    public AudioLoggerOptions Options => _opt;

    /// <summary>
    /// Retention en jours (1 a 365), lue par chaque purge : un changement depuis l'API prend effet a la prochaine rotation (heure ronde),
    /// jamais en cours d'heure, pour laisser le temps de corriger une saisie trop courte. Thread-safe (lu par la pompe, ecrit par l'API).
    /// </summary>
    public int RetentionDays
    {
        get => Volatile.Read(ref _retentionDays);
        set
        {
            if (!AircheckConventions.IsValidRetention(value)) throw new ArgumentOutOfRangeException(nameof(value), value, "Rétention entre 1 et 365 jours.");
            Volatile.Write(ref _retentionDays, value);
            _log.LogInformation("Logger d'antenne : retention {Days} jours (appliquee a la prochaine rotation)", value);
        }
    }

    /// <summary>
    /// Qualite en kb/s (un des <see cref="AircheckConventions.BitrateChoices"/>), lue par chaque rotation quand l'encodeur du nouveau fichier est
    /// cree : un changement depuis l'API vaut pour le fichier suivant (heure ronde), le fichier en cours garde son debit d'un bout a l'autre
    /// (un MP3 qui change de debit en cours de route reste lisible mais trompe les lecteurs sur la duree). Thread-safe (lu par la pompe, ecrit par l'API).
    /// </summary>
    public int BitrateKbps
    {
        get => Volatile.Read(ref _bitrateKbps);
        set
        {
            if (!AircheckConventions.IsValidBitrate(value)) throw new ArgumentOutOfRangeException(nameof(value), value, BitrateMessage);
            Volatile.Write(ref _bitrateKbps, value);
            _log.LogInformation("Logger d'antenne : qualite {Kbps} kb/s (appliquee au prochain fichier, a la prochaine rotation)", value);
        }
    }

    /// <summary>Relances de l'enregistrement par le chien de garde.</summary>
    public int Restarts => Volatile.Read(ref _restarts);

    /// <summary>Secondes sans que le fichier de l'heure avance, quand le chien de garde l'a vu BLOQUE ; null sinon.</summary>
    public double? StalledSeconds
    {
        get
        {
            long from = Interlocked.Read(ref _stallFromTicks);
            return from == 0 ? null : Math.Round(_clock.SecondsSince(from), 1);
        }
    }

    public AudioLoggerStatusDto Status
    {
        get
        {
            lock (_gate)
                return new AudioLoggerStatusDto(_encoder is not null && !_paused, _currentPath, _currentStartUtc, Volatile.Read(ref _bytes), _filesKept, FreeBytes(), _lastError,
                    Volatile.Read(ref _restarts), StalledSeconds);
        }
    }

    /// <summary>
    /// Ce qui ne va pas, pour la sante et la ligne OnAir : « BLOQUÉ (05.mp3 immobile depuis 12 s, relance n° 1) », ou la raison d'un arret
    /// (disque) ; null quand il enregistre.
    /// </summary>
    public static string? Problem(AudioLoggerStatusDto s)
    {
        if (s.StalledSeconds is double sec) return $"BLOQUÉ ({Path.GetFileName(s.CurrentFile)} immobile depuis {sec:F0} s{(s.Restarts > 0 ? $", relance n° {s.Restarts}" : "")})";
        if (!s.IsRecording) return "arrêté" + (string.IsNullOrWhiteSpace(s.LastError) ? "" : " : " + s.LastError);
        return null;
    }

    /// <summary>Controle de sante « logger » : degrade quand il est bloque ou arrete (le poste ecrit alors LOGGER COUPÉ).</summary>
    public static (HealthStatus Status, string Message) Health(AudioLoggerStatusDto s)
        => Problem(s) is { } p ? (HealthStatus.Degraded, p) : (HealthStatus.Ok, s.LastError ?? "enregistre");

    public string CurrentPathFor(DateTime utc)
    {
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), _opt.TimeZoneValue);
        string ext = _opt.Codec switch { StreamCodec.Aac => "aac", StreamCodec.Opus or StreamCodec.Flac => "ogg", _ => "mp3" };
        string name = _opt.RotationValue >= TimeSpan.FromHours(1) ? local.ToString("HH", CultureInfo.InvariantCulture) : local.ToString("HHmmss", CultureInfo.InvariantCulture);
        return Path.Combine(_opt.RootDirectory, _opt.StationCode, local.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture), name + "." + ext);
    }

    /// <summary>Prochaine frontiere de rotation (heure locale ronde en production).</summary>
    public DateTime NextBoundary(DateTime utc)
    {
        long period = _opt.RotationValue.Ticks;
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), _opt.TimeZoneValue);
        var nextLocal = new DateTime((local.Ticks / period + 1) * period, DateTimeKind.Unspecified);
        try { return TimeZoneInfo.ConvertTimeToUtc(nextLocal, _opt.TimeZoneValue); }
        catch (Exception) { return utc.AddTicks(period - utc.Ticks % period); }
    }

    public void Start()
    {
        if (_pump is not null) return;
        long now = _clock.Now();
        _wdBytesTicks = now;
        Interlocked.Exchange(ref _graceUntilTicks, now + _clock.TicksFor(_opt.StallTimeoutValue));
        Rotate(_utcNow());
        var fmt = _source.Format;
        int frames = fmt.SampleRate / 10;
        _pump = new PcmPump("audio-logger", _source, Write, readFrames: frames, silenceFrames: frames, sleepMs: 20, _clock,
            beforeTick: () => { var t = _utcNow(); if (t >= _nextRotationUtc) Rotate(t); },
            onError: ex => { lock (_gate) _lastError = ex.Message; });
        _pump.Start();
        if (_opt.StallTimeoutValue > TimeSpan.Zero) _watchdog = Task.Run(() => WatchdogLoopAsync(_cts.Token));
    }

    private void Write(ReadOnlySpan<byte> pcm)
    {
        if (_paused) return;
        var enc = Volatile.Read(ref _encoder);
        if (enc is null || !enc.IsRunning) return;
        try { enc.WritePcm(pcm); } catch (Exception) { }
    }

    /// <summary>Ferme le fichier courant et en ouvre un nouveau pour l'instant donne. Purge les anciens. Public pour les tests.</summary>
    public void Rotate(DateTime nowUtc)
    {
        lock (_gate)
        {
            CloseCurrent();
            _nextRotationUtc = NextBoundary(nowUtc);
            Purge();
            long free = FreeBytes();
            if (free >= 0 && free < _opt.MinFreeBytes)
            {
                // Un seul incident par episode : on reessaie a chaque rotation, en silence tant que rien ne change.
                bool wasPaused = _paused;
                _paused = true;
                string msg = $"Logger d'antenne suspendu : {free / (1024 * 1024)} Mo libres sous le minimum ({_opt.MinFreeBytes / (1024 * 1024)} Mo)";
                _lastError = msg;
                if (!wasPaused) { _log.LogError("{Message}", msg); Incident?.Invoke(msg); }
                return;
            }
            if (_paused) { _log.LogInformation("Logger d'antenne : espace disque retabli, reprise"); _lastError = null; }
            _paused = false;
            string path = CurrentPathFor(nowUtc);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            _file = new FileStream(path, FileMode.Append, FileAccess.Write, FileShare.Read, 64 * 1024);
            _currentPath = path;
            _currentStartUtc = nowUtc;
            _fileBitrateKbps = BitrateKbps; // la qualite du moment, figee pour toute la duree de ce fichier
            StartEncoder(_file);
            // Le nouveau FFmpeg a le temps de rendre sa premiere trame avant que le chien de garde ne juge.
            Interlocked.Exchange(ref _graceUntilTicks, Math.Max(Interlocked.Read(ref _graceUntilTicks), _clock.Now() + _clock.TicksFor(_opt.StallTimeoutValue)));
            _log.LogInformation("Logger d'antenne : {Path} ({Format})", path, FfmpegStreamEncoder.Describe(_opt.Codec, _fileBitrateKbps));
        }
    }

    /// <summary>
    /// Encodeur du fichier courant, au debit du fichier (sous _gate). Il n'ecrit que dans ce fichier-la : ses dernieres trames, rendues pendant
    /// son arret a la rotation, ne peuvent pas atterrir au debut du fichier suivant.
    /// </summary>
    private void StartEncoder(FileStream file)
    {
        var enc = new FfmpegStreamEncoder(_ffmpeg, _source.Format, _opt.Codec, _fileBitrateKbps, data => OnEncoded(file, data));
        enc.Exited += reason => { if (!_cts.IsCancellationRequested) { lock (_gate) _lastError = reason; _log.LogWarning("Logger d'antenne : {Reason}", reason); } };
        enc.Start();
        _encoder = enc;
    }

    /// <summary>
    /// Fil de lecture de l'encodeur : verrou du fichier seulement (jamais _gate, tenu par la rotation pendant qu'elle attend la vidange de
    /// l'encodeur sortant). Fichier deja ferme (vidange trop longue) : les octets sont perdus, pas ecrits ailleurs.
    /// </summary>
    private void OnEncoded(FileStream file, ReadOnlyMemory<byte> data)
    {
        lock (file)
        {
            try { file.Write(data.Span); Interlocked.Add(ref _bytes, data.Length); }
            catch (ObjectDisposedException) { }
            catch (Exception ex) { Volatile.Write(ref _lastError, ex.Message); }
        }
    }

    /// <summary>Attente au plus de la fin de l'encodage du fichier qu'on ferme (rotation, arret) : FFmpeg rend ce qu'il tient encore.</summary>
    private static readonly TimeSpan CloseDrain = TimeSpan.FromSeconds(3);

    private void CloseCurrent()
    {
        var enc = _encoder;
        _encoder = null;
        // Fin propre : les dernieres trames du fichier (jusqu'a 1 s de son retenue par le FFmpeg 5.1 de Debian) y sont ecrites avant sa fermeture.
        if (enc is not null) { try { enc.Stop(CloseDrain); } catch (Exception) { } }
        var f = _file;
        _file = null;
        if (f is not null) { lock (f) { try { f.Flush(true); f.Dispose(); } catch (Exception) { } } }
    }

    // ------------------------------------------------------------------ chien de garde (complement ADR-0013 du 2026-10-08)

    private async Task WatchdogLoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            try { await Task.Delay(_opt.WatchdogPeriodValue, ct); } catch (OperationCanceledException) { break; }
            try { CheckLiveness(); }
            catch (Exception ex) { _log.LogWarning("Logger d'antenne : chien de garde : {Error}", ex.Message); }
        }
    }

    /// <summary>
    /// Un tour du chien de garde : les octets rendus par FFmpeg pour le fichier de l'heure doivent avancer (la pompe donne du silence quand le
    /// bus se tait : le fichier grossit toujours). Suspendu pour disque plein : rien a juger (incident deja leve). Interne pour les tests.
    /// </summary>
    internal void CheckLiveness()
    {
        if (_cts.IsCancellationRequested) return;
        long now = _clock.Now();
        long stallTicks = _clock.TicksFor(_opt.StallTimeoutValue);
        long bytes = Interlocked.Read(ref _bytes);
        // Pendant la grace qui suit une relance, des octets peuvent encore venir de l'ancien FFmpeg (fin de son encodage a l'arret) :
        // ils ne prouvent pas que l'enregistrement est reparti.
        bool inGrace = now < Interlocked.Read(ref _graceUntilTicks);
        if (bytes != _wdBytes)
        {
            _wdBytes = bytes;
            _wdBytesTicks = now;
            if (!inGrace && Interlocked.Read(ref _stallFromTicks) is long from && from != 0)
            {
                Interlocked.Exchange(ref _stallFromTicks, 0);
                _restartBackoffTicks = 0;
                _nextRestartTicks = 0;
                string ok = $"Logger d'antenne rétabli : {Path.GetFileName(_currentPath)} avance de nouveau après {(now - from) / (double)_clock.Frequency:F0} s de blocage ({Volatile.Read(ref _restarts)} relance(s) au total)";
                _log.LogInformation("{Message}", ok);
                lock (_gate) _lastError = null;
                Incident?.Invoke(ok);
            }
            return;
        }
        bool active;
        string? file;
        lock (_gate) { active = !_paused && _file is not null; file = _currentPath; }
        if (!active) { _wdBytesTicks = now; return; }
        if (inGrace) return;
        if (now - _wdBytesTicks <= stallTicks) return;

        bool newEpisode = Interlocked.CompareExchange(ref _stallFromTicks, _wdBytesTicks, 0) == 0;
        if (now < _nextRestartTicks) return; // relance recente sans effet : on espace les suivantes
        int n = Interlocked.Increment(ref _restarts);
        string msg = $"Logger d'antenne BLOQUÉ : {Path.GetFileName(file)} n'avance plus depuis {(now - _wdBytesTicks) / (double)_clock.Frequency:F0} s ; relance n° {n} de l'enregistrement";
        _log.LogWarning("{Message}", msg);
        lock (_gate) _lastError = msg;
        if (newEpisode) Incident?.Invoke(msg);
        RestartPipeline();
        long after = _clock.Now();
        Interlocked.Exchange(ref _graceUntilTicks, after + stallTicks);
        _restartBackoffTicks = _restartBackoffTicks == 0 ? 2 * stallTicks : Math.Min(_restartBackoffTicks * 2, _clock.TicksFor(TimeSpan.FromSeconds(60)));
        _nextRestartTicks = after + _restartBackoffTicks;
    }

    /// <summary>Pompe remise a zero (thread neuf si l'ancien ne tourne plus) et FFmpeg neuf sur le meme fichier, au debit du fichier.</summary>
    private void RestartPipeline()
    {
        if (_pump is { } pump)
        {
            pump.Resync();
            if (pump.BeatAgeMs > _opt.StallTimeoutValue.TotalMilliseconds)
            {
                _log.LogError("Logger d'antenne : la pompe PCM ne tourne plus depuis {Ms} ms : nouveau thread", pump.BeatAgeMs);
                pump.ReplaceThread();
            }
        }
        lock (_gate)
        {
            if (_paused || _file is null || _cts.IsCancellationRequested) return;
            var old = _encoder;
            _encoder = null;
            if (old is not null) { try { old.Stop(); } catch (Exception) { } }
            lock (_file) { try { _file.Flush(); } catch (Exception) { } }
            // Le fichier est ouvert en ajout : les trames du nouvel FFmpeg suivent celles de l'ancien.
            try { StartEncoder(_file); }
            catch (Exception ex) { _lastError = "ffmpeg : " + ex.Message; }
        }
    }

    /// <summary>Supprime les dossiers-jours plus vieux que la retention courante (<see cref="RetentionDays"/>). Retourne le nombre de fichiers gardes. Public pour les tests.</summary>
    public int Purge()
    {
        lock (_gate)
        {
            string root = Path.Combine(_opt.RootDirectory, _opt.StationCode);
            int kept = 0;
            if (!Directory.Exists(root)) { _filesKept = 0; return 0; }
            var limit = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(_utcNow(), _opt.TimeZoneValue)).AddDays(-RetentionDays);
            foreach (var dir in Directory.GetDirectories(root))
            {
                if (DateOnly.TryParseExact(Path.GetFileName(dir), "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var day) && day < limit)
                {
                    try { Directory.Delete(dir, true); _log.LogInformation("Logger d'antenne : purge de {Dir}", dir); }
                    catch (Exception ex) { _lastError = "purge : " + ex.Message; }
                    continue;
                }
                kept += Directory.GetFiles(dir).Length;
            }
            _filesKept = kept;
            return kept;
        }
    }

    /// <summary>Espace libre du volume qui porte la racine (ou son premier ancetre existant : la racine n'existe pas encore au premier lancement).</summary>
    private long FreeBytes() => AircheckCatalog.FreeBytesFor(_opt.RootDirectory);

    public async ValueTask DisposeAsync()
    {
        _cts.Cancel();
        try { if (_watchdog is not null) await _watchdog; } catch (Exception) { }
        await Task.Run(() => { try { _pump?.Dispose(); } catch (Exception) { } });
        lock (_gate) CloseCurrent();
        _cts.Dispose();
    }
}
