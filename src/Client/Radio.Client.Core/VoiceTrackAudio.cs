using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Audio.Players;
using Radio.Audio.Recording;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Audio de la session de voice tracking cote studio : deux players dedies (fin du precedent, debut du suivant) sur
/// le bus d'ecoute fourni (PFL / casque, jamais l'antenne) et un enregistreur micro. Les positions sont exprimees
/// en ms dans le fichier, comme les marqueurs de la playlist. Capacites studio en plus du contrat de session :
/// la crete reelle par tic pour l'onde en direct (<see cref="IVoiceTrackLiveWave"/>) et la reecoute du resultat
/// (<see cref="IVoiceTrackReplay"/>, un troisieme player cree a la demande pour la voix, les trois chaines par le segue).
/// </summary>
public sealed class VoiceTrackAudio : IVoiceTrackAudio, IVoiceTrackLiveWave, IVoiceTrackReplay, IVoiceMonitorDuck, IVoiceOverReplay
{
    private readonly AudioEngine _engine;
    private readonly MixBus _cueBus;
    private readonly Player _previous;
    private readonly Player _next;
    private readonly VoiceRecorderAdapter _recorder;
    private Player? _voice;
    private int _previousStartMs;
    private int _nextStartMs;
    private int _voiceStartMs;
    private int _stopAfterNextMs;
    private bool _replayActive;
    private float _nextStartGain = 1f;
    private int _overlayHostStartMs;
    private int _overlayVoiceStartMs;
    private readonly Action? _beforeListen;

    /// <param name="audio">Moteur (fabrique des players).</param>
    /// <param name="cueBus">Bus d'ecoute du studio.</param>
    /// <param name="inputBackend">Pilote d'entree (NAudioInputBackend en studio, NullAudioInputBackend sans micro).</param>
    /// <param name="inputSettings">Entree a ouvrir ; par defaut l'entree par defaut au format du moteur.</param>
    /// <param name="beforeListen">Appele avant chaque ecoute lancee sur le bus : le voice track s'entend a 100 %, quel que soit le volume des autres ecoutes.</param>
    public VoiceTrackAudio(AudioEngine audio, MixBus cueBus, IAudioInputBackend inputBackend,
        AudioInputSettings? inputSettings = null, VoiceProcessorSettings? processing = null,
        WavSampleFormat sampleFormat = WavSampleFormat.Pcm24, Action? beforeListen = null)
    {
        ArgumentNullException.ThrowIfNull(audio);
        ArgumentNullException.ThrowIfNull(cueBus);
        ArgumentNullException.ThrowIfNull(inputBackend);
        _engine = audio;
        _cueBus = cueBus;
        _beforeListen = beforeListen;
        var settings = inputSettings ?? AudioInputSettings.Default with { Format = audio.Format };
        _recorder = new VoiceRecorderAdapter(new VoiceRecorder(inputBackend, settings, processing, sampleFormat)); // micro absent : leve ici
        try
        {
            _previous = audio.CreatePlayer(cueBus);
            _next = audio.CreatePlayer(cueBus);
        }
        catch
        {
            _recorder.Dispose(); // bus plein : on ne laisse pas le micro ouvert derriere l'exception
            throw;
        }
    }

    public IVoiceRecorder Recorder => _recorder;

    /// <summary>Enregistreur concret (reglages, entree, frames perdues).</summary>
    public VoiceRecorder VoiceRecorder => _recorder.Inner;

    public void PlayPrevious(PlaylistEntry previous, int startMs)
    {
        ArgumentNullException.ThrowIfNull(previous);
        _beforeListen?.Invoke();
        _replayActive = false;
        int end = previous.CueOutMs;
        _previousStartMs = Math.Clamp(startMs, 0, Math.Max(0, end));
        _previous.ArmOverlay(null);
        _previous.ArmDuck(null);
        Play(_previous, previous, _previousStartMs, end);
    }

    public void PlayNext(PlaylistEntry next)
    {
        ArgumentNullException.ThrowIfNull(next);
        _beforeListen?.Invoke();
        _nextStartMs = Math.Max(0, next.CueInMs);
        // Suivant lance sous la voix : il part au gain regle (baisse sous la voix), jusqu'a l'arret de la prise.
        _next.ArmDuck(_nextStartGain < 1f ? new OverlayCue(null, 0, long.MaxValue / 4, _nextStartGain, 0, 0) : null);
        Play(_next, next, _nextStartMs, next.CueOutMs);
    }

    // ------------------------------------------------------------------ baisse a l'ecoute pendant la prise (complement ADR-0014 du 2026-10-01)

    public void DuckPrevious(float gainLinear, int rampMs) => _previous.RampGain(gainLinear, TimeSpan.FromMilliseconds(Math.Max(0, rampMs)));

    public void SetNextStartGain(float gainLinear) => _nextStartGain = float.IsFinite(gainLinear) ? Math.Clamp(gainLinear, 0f, 1f) : 1f;

    private static void Play(Player player, PlaylistEntry entry, int startMs, int endMs)
    {
        var item = new PlayerItem(entry.FilePath, TimeSpan.FromMilliseconds(startMs),
            endMs > startMs ? TimeSpan.FromMilliseconds(endMs) : null,
            null, TimeSpan.FromMilliseconds(Math.Max(0, entry.FadeOutMs)), entry.Cues.GainDb, entry.Id);
        player.Load(item);
        player.Play();
    }

    public void StopAll(TimeSpan fade)
    {
        _replayActive = false;
        _previous.ArmNext(null);
        _previous.ArmOverlay(null); // une voix posee pas encore partie ne part plus pendant le fondu
        _voice?.ArmNext(null);
        StopOne(_previous, fade);
        if (_voice is { } v) StopOne(v, fade);
        StopOne(_next, fade);
    }

    /// <summary>Fondu sur un player en lecture ; Stop sur les autres (annule aussi un depart en attente).</summary>
    private static void StopOne(Player player, TimeSpan fade)
    {
        if (fade > TimeSpan.Zero && player.State == PlayerState.Playing) player.FadeOut(fade);
        else player.Stop();
    }

    public int? PreviousPositionMs => PositionOf(_previous, _previousStartMs);
    public int? NextPositionMs => PositionOf(_next, _nextStartMs);

    /// <summary>Position dans le fichier : startMs + position lue ; startMs tant que le depart est en attente ; null arrete / termine.</summary>
    private static int? PositionOf(Player player, int startMs) => player.State switch
    {
        PlayerState.Playing => startMs + (int)player.Position.TotalMilliseconds,
        PlayerState.Loading or PlayerState.Ready => startMs,
        _ => null,
    };

    // ------------------------------------------------------------------ onde en direct

    public float TakePeak() => _recorder.Inner.TakePeak();

    // ------------------------------------------------------------------ reecoute du resultat

    /// <summary>La chaine tourne tant qu'un des players lit ou ouvre son fichier (un player arme attend en Ready pendant que le precedent joue).</summary>
    public bool IsReplaying => _replayActive && (IsLive(_previous) || IsLive(_voice) || IsLive(_next));

    private static bool IsLive(Player? p) => p?.State is PlayerState.Loading or PlayerState.Playing;

    int? IVoiceTrackReplay.PreviousPositionMs => _replayActive ? PlayingPosition(_previous, _previousStartMs) : null;
    public int? VoicePositionMs => _replayActive ? PlayingPosition(_voice, _voiceStartMs) : null;

    int? IVoiceTrackReplay.NextPositionMs
    {
        get
        {
            if (!_replayActive || _next.State != PlayerState.Playing) return null;
            int pos = (int)_next.Position.TotalMilliseconds;
            if (_stopAfterNextMs > 0 && pos >= _stopAfterNextMs) { _next.Stop(); return null; }
            return _nextStartMs + pos;
        }
    }

    /// <summary>Position pendant la reecoute : seulement quand le fichier joue vraiment (un player arme n'a pas encore de tete de lecture).</summary>
    private static int? PlayingPosition(Player? player, int startMs)
        => player?.State == PlayerState.Playing ? startMs + (int)player.Position.TotalMilliseconds : null;

    /// <summary>
    /// Rejoue le resultat comme l'automation le fera : A depuis LeadInMs avant son enchainement revise (fondu compris), la voix armee
    /// sur ce segue, B arme sur le segue de la voix. Sans precedent la voix part tout de suite ; sans suivant elle joue jusqu'a sa fin.
    /// </summary>
    public void PlayResult(VoiceTrackReplayRequest request)
    {
        ArgumentNullException.ThrowIfNull(request);
        _beforeListen?.Invoke();
        StopAll(TimeSpan.Zero);
        _voice ??= _engine.CreatePlayer(_cueBus);
        var vt = request.VoiceTrack;
        int vtCueIn = Math.Max(0, vt.CueInMs), vtCueOut = vt.CueOutMs;
        int vtSegue = Math.Clamp(vt.Cues.SegueMs ?? vtCueOut, vtCueIn, Math.Max(vtCueIn, vtCueOut));
        _stopAfterNextMs = Math.Max(0, request.StopAfterNextMs);

        Player? first = null;
        // Baisse de ce qui joue sous la voix (complement ADR-0014 du 2026-10-01) : la meme mecanique que le moteur d'antenne.
        var duck = vt.Duck is { IsActive: true } d ? VoiceOverlayRules.Normalize(d) : null;
        _previous.ArmOverlay(null);
        _previous.ArmDuck(null);
        _next.ArmDuck(null);
        if (request.Previous is { } previous)
        {
            var cues = request.PreviousCues ?? previous.Cues;
            int segue = Math.Clamp(cues.SegueMs ?? previous.CueOutMs, previous.CueInMs, Math.Max(previous.CueInMs, previous.CueOutMs));
            _previousStartMs = Math.Max(previous.CueInMs, segue - Math.Max(0, request.LeadInMs));
            int fade = cues.FadeOutMs ?? previous.FadeOutMs;
            var prevItem = new PlayerItem(previous.FilePath, TimeSpan.FromMilliseconds(_previousStartMs),
                previous.CueOutMs > _previousStartMs ? TimeSpan.FromMilliseconds(previous.CueOutMs) : null,
                TimeSpan.FromMilliseconds(Math.Max(_previousStartMs, segue)), TimeSpan.FromMilliseconds(Math.Max(0, fade)), previous.Cues.GainDb, previous.Id);
            _previous.Load(prevItem);
            if (duck is not null)
                _previous.ArmDuck(OverlayCue.FromTimes(_engine.Format, null, TimeSpan.FromMilliseconds(Math.Max(0, segue - _previousStartMs)), TimeSpan.FromMilliseconds(Math.Max(0, vtSegue - vtCueIn)),
                    duck.DuckDb, TimeSpan.FromMilliseconds(duck.DownMs), TimeSpan.FromMilliseconds(duck.UpMs), releaseToSilence: true));
            first = _previous;
        }

        _voiceStartMs = vtCueIn;
        // Le VT ne fond pas : au segue B demarre et la voix continue jusqu'a son cue-out (talk-over), comme a l'antenne.
        var voiceItem = new PlayerItem(vt.FilePath, TimeSpan.FromMilliseconds(vtCueIn),
            vtCueOut > vtCueIn ? TimeSpan.FromMilliseconds(vtCueOut) : null,
            request.Next is not null ? TimeSpan.FromMilliseconds(vtSegue) : null, TimeSpan.Zero, vt.Cues.GainDb, vt.Id);
        _voice.Load(voiceItem);

        if (request.Next is { } next)
        {
            _nextStartMs = Math.Max(0, next.CueInMs);
            var nextItem = new PlayerItem(next.FilePath, TimeSpan.FromMilliseconds(_nextStartMs),
                next.CueOutMs > _nextStartMs ? TimeSpan.FromMilliseconds(next.CueOutMs) : null,
                null, TimeSpan.Zero, next.Cues.GainDb, next.Id);
            _next.Load(nextItem);
            if (duck is not null && vtCueOut - vtSegue > 0)
                _next.ArmDuck(OverlayCue.FromTimes(_engine.Format, null, TimeSpan.Zero, TimeSpan.FromMilliseconds(vtCueOut - vtSegue), duck.DuckDb, TimeSpan.Zero, TimeSpan.FromMilliseconds(duck.UpMs)));
            _voice.ArmNext(_next);
        }

        _replayActive = true;
        if (first is not null)
        {
            _previous.ArmNext(_voice);
            _previous.Play();
        }
        else
        {
            _voice.Play();
        }
    }

    public void StopReplay() => StopAll(TimeSpan.FromMilliseconds(150));

    // ------------------------------------------------------------------ reecoute d'une voix posee pendant un element

    public int? HostReplayPositionMs => _replayActive ? PlayingPosition(_previous, _overlayHostStartMs) : null;
    public int? VoiceReplayPositionMs => _replayActive ? PlayingPosition(_voice, _overlayVoiceStartMs) : null;

    /// <summary>
    /// L'hote depuis <paramref name="leadInMs"/> avant la voix, la voix armee sur lui (OverlayCue : descente, depart a l'echantillon pres,
    /// remontee), exactement comme le moteur d'antenne la jouera ; le tout sur le bus d'ecoute.
    /// </summary>
    public void PlayOverlay(PlaylistEntry host, VoiceOverlayDto overlay, int leadInMs)
    {
        ArgumentNullException.ThrowIfNull(host);
        ArgumentNullException.ThrowIfNull(overlay);
        _beforeListen?.Invoke();
        StopAll(TimeSpan.Zero);
        _voice ??= _engine.CreatePlayer(_cueBus);
        var o = VoiceOverlayRules.Normalize(overlay);
        int voiceAtFile = host.CueInMs + o.OffsetMs;
        _overlayHostStartMs = Math.Clamp(voiceAtFile - Math.Max(0, leadInMs), host.CueInMs, Math.Max(host.CueInMs, host.CueOutMs - 1));
        _overlayVoiceStartMs = o.CueInMs;
        _previous.ArmDuck(null);
        _previous.ArmNext(null);
        _previous.Load(new PlayerItem(host.FilePath, TimeSpan.FromMilliseconds(_overlayHostStartMs),
            host.CueOutMs > _overlayHostStartMs ? TimeSpan.FromMilliseconds(host.CueOutMs) : null, null, TimeSpan.Zero, host.Cues.GainDb, host.Id));
        _voice.ArmNext(null);
        _voice.Load(new PlayerItem(o.FilePath, TimeSpan.FromMilliseconds(o.CueInMs), o.CueOutMs > o.CueInMs ? TimeSpan.FromMilliseconds(o.CueOutMs) : null, null, TimeSpan.Zero, (float)o.GainDb, host.Id));
        _previous.ArmOverlay(OverlayCue.FromTimes(_engine.Format, _voice, TimeSpan.FromMilliseconds(Math.Max(0, voiceAtFile - _overlayHostStartMs)), TimeSpan.FromMilliseconds(o.VoiceMs),
            o.DuckDb, TimeSpan.FromMilliseconds(o.DuckDownMs), TimeSpan.FromMilliseconds(o.DuckUpMs)));
        _replayActive = true;
        _previous.Play();
    }

    public void Dispose()
    {
        StopAll(TimeSpan.Zero);
        _recorder.Dispose();
        // Les players restent attaches au bus (pas de detachement dans le moteur) : ils resservent a la prochaine session.
        foreach (var player in new[] { _previous, _next, _voice })
            if (player is not null) _engine.ReleasePlayer(player, _cueBus);
    }
}

/// <summary>
/// Adapte <see cref="VoiceRecorder"/> (Radio.Audio) au contrat <see cref="IVoiceRecorder"/> (Radio.Automation) :
/// Radio.Audio ne peut pas referencer Radio.Automation, l'adaptation vit donc cote client.
/// </summary>
public sealed class VoiceRecorderAdapter : IVoiceRecorder
{
    public VoiceRecorderAdapter(VoiceRecorder inner) => Inner = inner ?? throw new ArgumentNullException(nameof(inner));

    public VoiceRecorder Inner { get; }

    public bool IsRecording => Inner.IsRecording;
    public TimeSpan Elapsed => Inner.Elapsed;
    public double InputPeakDbfs => Inner.InputPeakDbfs;
    public double GainReductionDb => Inner.GainReductionDb;
    public bool GateOpen => Inner.GateOpen;

    public void Start(string filePath) => Inner.Start(filePath);

    public RecordingResult Stop()
    {
        var r = Inner.Stop();
        return new RecordingResult(r.FilePath, r.DurationMs, r.LeadingSilenceMs, r.TrailingSilenceMs, r.PeakDbfs, r.Format);
    }

    public void Dispose() => Inner.Dispose();
}
