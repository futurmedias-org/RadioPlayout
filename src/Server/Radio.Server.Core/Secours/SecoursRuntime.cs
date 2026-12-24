using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Encoders;

namespace Radio.Server.Core.Secours;

/// <summary>L'encodeur permanent : le <see cref="StreamEncoder"/> des sorties du serveur (chiens de garde, reconnexion, titres), sur une source commutable.</summary>
public sealed class SecoursOutput : ISecoursOutput
{
    private readonly StreamEncoder _encoder;
    private readonly SwitchablePcmSource _source;

    public SecoursOutput(EncoderProfileDto profile, string ffmpegPath, AudioFormat format, StreamEncoderOptions? options, ILogger? log)
    {
        _source = new SwitchablePcmSource(format);
        // Une source de secours ne doit pas attendre une minute pour revenir : c'est elle qui doit etre la quand la source principale tombe.
        _encoder = new StreamEncoder(profile, ffmpegPath, _source, options: options ?? new StreamEncoderOptions(MaxBackoff: TimeSpan.FromSeconds(5)), log: log);
    }

    public EncoderProfileDto Profile => _encoder.Profile;
    public EncoderStatusDto Status => _encoder.Status;
    public void Start() => _encoder.Start();
    public void Attach(IPcmSource? source) => _source.Attach(source);
    public void SetMetadata(string song) => _encoder.SetMetadata(song);
    public ValueTask DisposeAsync() => _encoder.DisposeAsync();
}

/// <summary>
/// Le moteur du secours le temps d'une coupure : le moteur d'antenne du serveur (<see cref="AutomationEngine"/>, <see cref="AudioEngine"/> a horloge logicielle), sur une
/// playlist en memoire copiee de l'instantane. La reprise est <see cref="AutomationEngine.ResumeAfterRestart"/>, celle du serveur (complement ADR-0008 du 2026-10-03) :
/// position = cue-in + (maintenant - ancre), memes refus (fin trop proche, heure fixe passee, fichier absent), meme suite ; repères, gain, segues, voix posees et
/// heures fixes sont ceux du moteur. Aucun abonne n'ecrit quoi que ce soit : ni PlaylistStore, ni as-run, ni incident. Sans executeur, une ligne Commande est sautee (une
/// action de la grille ne part pas du secours) ; sans bouche-trou, un trou reste un silence ; sans rendu, des extraits a venir sont sautes.
/// </summary>
public sealed class SecoursPlayout : ISecoursPlayout
{
    private readonly SecoursStationInfo _station;
    private readonly SecoursOptions _o;
    private readonly IClock _clock;
    private readonly ILogger _log;
    private readonly AudioEngine _audio;
    private readonly MixBus _bus;
    private readonly SecoursPlaylist _lines = new();
    private readonly Playlist _playlist;
    private AutomationEngine? _engine;

    public SecoursPlayout(SecoursStationInfo station, SecoursOptions options, IClock? clock = null, ILogger? log = null)
    {
        _station = station;
        _playlist = _lines.Playlist;
        _o = options;
        _clock = clock ?? SystemClock.Instance;
        _log = log ?? NullLogger.Instance;
        var format = options.Format;
        _audio = new AudioEngine(format, new NullAudioBackend(), options.Decoders ?? new FfmpegDecoderFactory(options.FfmpegPath), options.Engine);
        _bus = _audio.CreateBus("SECOURS");
        if (options.GainDb != 0) _bus.Dsp = new DspChain(new GainStage(options.GainDb), new SoftLimiterStage(-1));
        Pcm = new TapPcmSource(_bus.AddTap("secours", 4));
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, format, 20));
    }

    public event Action<PlaylistEntry, TimeSpan>? LineStarted;
    public IPcmSource Pcm { get; }
    public PlaylistEntry? Current => _engine?.Current;
    public TimeSpan Position => _engine?.CurrentPosition ?? TimeSpan.Zero;

    /// <summary>
    /// Playlist = copie de l'instantane (le moteur modifie ses lignes), puis les heures a venir, puis la regle de l'heure libre (<see cref="SecoursPlaylist"/>), puis
    /// reprise. Commande posee avant le demarrage de la boucle : rien ne part avant elle.
    /// </summary>
    public void Start(SecoursLive live, SecoursPlan? plan)
    {
        _lines.Start(live, plan, _clock.UtcNow);
        // La suite ne prend jamais d'avance sur la fin de la ligne (complement ADR-0051 du 2026-11-08) : le serveur de retour la reprend la ou elle en est,
        // cale sur le segue de cette ligne ; une avance prise ici serait reentendue au retour.
        var engine = new AutomationEngine(_audio, _bus, _playlist, _clock, new AutomationOptions(CheckFilesExist: _o.CheckFilesExist, TimeZone: _station.TimeZone,
            RestartResumeMinimum: _o.RestartResumeMinimum), _log)
        { Mode = PlayoutMode.Auto };
        engine.EntryEvent += OnEntry;
        engine.ResumeAfterRestart(lastAliveUtc: null, fadeIn: TimeSpan.FromMilliseconds(300), scheduleContinued: true);
        _engine = engine;
        engine.Start();
    }

    private void OnEntry(EntryEvent e)
    {
        if (e.Kind != EntryEventKind.Started) return;
        var anchor = e.Entry.AirAnchorUtc ?? e.AtUtc;
        LineStarted?.Invoke(e.Entry, e.AtUtc > anchor ? e.AtUtc - anchor : TimeSpan.Zero);
    }

    public void AddHours(IReadOnlyList<SecoursLogHour> hours)
    {
        _lines.AddHours(hours, _clock.UtcNow);
    }

    /// <summary>Fondu final : LIVE d'abord, sinon l'AUTO lancerait la ligne suivante a la fin du fondu.</summary>
    public void FadeOut(TimeSpan fade)
    {
        if (_engine is not { } engine) return;
        engine.Mode = PlayoutMode.Live;
        engine.FadeCurrent(fade);
    }

    public ValueTask DisposeAsync()
    {
        try { _engine?.Dispose(); } catch (Exception ex) { _log.LogWarning("Arret du moteur de secours : {Error}", ex.Message); }
        try { _audio.Dispose(); } catch (Exception ex) { _log.LogWarning("Arret de l'audio de secours : {Error}", ex.Message); }
        return ValueTask.CompletedTask;
    }
}

/// <summary>Les vrais composants du secours.</summary>
public sealed class SecoursFactory : ISecoursFactory
{
    private readonly SecoursOptions _o;
    private readonly IClock _clock;
    private readonly Func<string, ILoggerFactory> _loggers;

    public SecoursFactory(SecoursOptions options, IClock? clock = null, Func<string, ILoggerFactory>? stationLoggers = null)
    {
        _o = options;
        _clock = clock ?? SystemClock.Instance;
        _loggers = stationLoggers ?? (_ => NullLoggerFactory.Instance);
    }

    public ISecoursOutput CreateOutput(SecoursStationInfo station, EncoderProfileDto secoursProfile)
        => new SecoursOutput(secoursProfile, _o.FfmpegPath, _o.Format, _o.Encoder, _loggers(station.Code).CreateLogger<StreamEncoder>());

    public ISecoursPlayout CreatePlayout(SecoursStationInfo station)
        => new SecoursPlayout(station, _o, _clock, _loggers(station.Code).CreateLogger<SecoursPlayout>());

    public IStreamRelay CreateRelay(SecoursStationInfo station, EncoderProfileDto target, string inputUrl)
        => new StreamRelay(target, inputUrl, _o.FfmpegPath, options: _o.Relay, log: _loggers(station.Code).CreateLogger<StreamRelay>());
}
