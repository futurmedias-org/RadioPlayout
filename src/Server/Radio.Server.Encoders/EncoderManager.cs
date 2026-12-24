using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>
/// Les encodeurs d'une station : demarres / arretes / redemarres selon les profils actifs, titre en cours propage
/// aux flux (selon le mode de chaque profil) et a l'export now-playing. Sans dependance au moteur d'automation :
/// l'hote appelle <see cref="SetNowPlaying"/> au depart de chaque element.
/// </summary>
public sealed class EncoderManager : IAsyncDisposable
{
    private readonly int _stationId;
    private readonly string _stationCode;
    private readonly string _ffmpeg;
    private readonly Func<EncoderProfileDto, IPcmSource> _sources;
    private readonly ILogger _log;
    private readonly ILoggerFactory? _loggerFactory;
    private readonly Dictionary<long, (EncoderProfileDto Profile, StreamEncoder Encoder, IPcmSource Source)> _encoders = new();
    private readonly object _gate = new();
    private NowPlayingOptions _nowPlaying;
    private NowPlayingExporter _exporter;
    private string? _currentDisplay;

    /// <summary>Une seule source pour tous les encodeurs (outils, tests a un seul flux).</summary>
    public EncoderManager(int stationId, string stationCode, string ffmpegPath, IPcmSource source, NowPlayingOptions? nowPlaying = null, ILoggerFactory? loggerFactory = null)
        : this(stationId, stationCode, ffmpegPath, _ => source, nowPlaying, loggerFactory) { }

    /// <summary>
    /// Une source par encodeur, fournie par <paramref name="sources"/> a son demarrage (prise du routeur : traite ou brut selon le profil, ADR-0041) ;
    /// une source jetable (IDisposable) est liberee a l'arret de son encodeur.
    /// </summary>
    public EncoderManager(int stationId, string stationCode, string ffmpegPath, Func<EncoderProfileDto, IPcmSource> sources, NowPlayingOptions? nowPlaying = null, ILoggerFactory? loggerFactory = null)
    {
        _stationId = stationId;
        _stationCode = stationCode;
        _ffmpeg = ffmpegPath;
        _sources = sources;
        _loggerFactory = loggerFactory;
        _log = (ILogger?)loggerFactory?.CreateLogger<EncoderManager>() ?? NullLogger.Instance;
        _nowPlaying = nowPlaying ?? new NowPlayingOptions(DefaultDisplay: stationCode);
        _exporter = new NowPlayingExporter(_nowPlaying, loggerFactory?.CreateLogger<NowPlayingExporter>());
    }

    public event Action<EncoderStatusDto>? StatusChanged;

    /// <summary>Blocage d'un encodeur detecte hors connexion par son chien de garde (message pret a afficher) ; un flux connecte bloque passe, lui, par StatusChanged.</summary>
    public event Action<string>? Incident;

    /// <summary>Reglages des encodeurs demarres ensuite (null = production) ; les tests y raccourcissent le chien de garde.</summary>
    public StreamEncoderOptions? EncoderOptions { get; init; }

    public NowPlayingDto? Current { get; private set; }

    public IReadOnlyList<EncoderStatusDto> Statuses
    {
        get { lock (_gate) return _encoders.Values.Select(e => e.Encoder.Status).ToList(); }
    }

    public void ConfigureNowPlaying(NowPlayingOptions options)
    {
        _nowPlaying = options;
        _exporter = new NowPlayingExporter(options, _loggerFactory?.CreateLogger<NowPlayingExporter>());
    }

    /// <summary>Aligne les encodeurs sur les profils : nouveaux demarres, disparus ou desactives arretes, modifies redemarres.</summary>
    public async Task ApplyAsync(IEnumerable<EncoderProfileDto> profiles)
    {
        var wanted = profiles.Where(p => p.IsEnabled).ToDictionary(p => p.Id);
        var toStop = new List<(StreamEncoder Encoder, IPcmSource Source)>();
        var toStart = new List<EncoderProfileDto>();
        lock (_gate)
        {
            foreach (var (id, entry) in _encoders.ToList())
            {
                if (!wanted.TryGetValue(id, out var p) || p != entry.Profile) { toStop.Add((entry.Encoder, entry.Source)); _encoders.Remove(id); }
            }
            foreach (var p in wanted.Values) if (!_encoders.ContainsKey(p.Id)) toStart.Add(p);
        }
        foreach (var (e, src) in toStop)
        {
            _log.LogInformation("Encodeur {Name} arrete", e.Profile.Name);
            await e.DisposeAsync();
            (src as IDisposable)?.Dispose();
        }
        foreach (var p in toStart)
        {
            var source = _sources(p);
            var enc = new StreamEncoder(p, _ffmpeg, source, options: EncoderOptions, log: _loggerFactory?.CreateLogger<StreamEncoder>());
            enc.StatusChanged += s => StatusChanged?.Invoke(s);
            enc.Incident += m => Incident?.Invoke(m);
            lock (_gate) _encoders[p.Id] = (p, enc, source);
            try
            {
                enc.Start();
                if (_currentDisplay is { } d) enc.SetMetadata(d);
                _log.LogInformation("Encodeur {Name} demarre vers {Target}", p.Name, enc.Status.Target);
            }
            catch (Exception ex) { _log.LogError("Encodeur {Name} : demarrage impossible : {Error}", p.Name, ex.Message); }
        }
    }

    /// <summary>Depart d'un element a l'antenne : met a jour les flux et l'export si le type est autorise.</summary>
    public async Task SetNowPlayingAsync(ItemKind kind, string artist, string title, int durationMs, DateTime startedUtc, CancellationToken ct = default)
    {
        if (NowPlayingFormatter.Display(_nowPlaying, _stationCode, kind, artist, title, durationMs, startedUtc) is not { } display) return;
        if (display == _currentDisplay) return;
        _currentDisplay = display;
        Current = new NowPlayingDto(_stationId, _stationCode, startedUtc, kind, title, artist, durationMs, display);
        List<StreamEncoder> encoders;
        lock (_gate) encoders = _encoders.Values.Select(e => e.Encoder).ToList();
        foreach (var e in encoders) e.SetMetadata(display);
        await _exporter.ExportAsync(Current, ct);
    }

    public void SetNowPlaying(ItemKind kind, string artist, string title, int durationMs, DateTime startedUtc) => _ = SetNowPlayingAsync(kind, artist, title, durationMs, startedUtc);

    public async ValueTask DisposeAsync()
    {
        List<(StreamEncoder Encoder, IPcmSource Source)> all;
        lock (_gate) { all = _encoders.Values.Select(e => (e.Encoder, e.Source)).ToList(); _encoders.Clear(); }
        // Ensemble : aucune source ne reste connectee en silence le temps que les autres s'arretent (repli d'Icecast, ADR-0051).
        await Task.WhenAll(all.Select(async pair =>
        {
            await pair.Encoder.DisposeAsync();
            (pair.Source as IDisposable)?.Dispose();
        }));
    }
}
