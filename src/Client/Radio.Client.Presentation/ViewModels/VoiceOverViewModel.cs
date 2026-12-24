using System.Globalization;
using System.IO;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Fenetre « Voice track pendant » (complement ADR-0014 du 2026-10-01) : une voix posee par-dessus un element, l'element baisse dessous.
/// Deroule a la barre d'espace : ÉCOUTER l'element depuis 5 s avant l'endroit choisi, PARLER (l'element baisse au casque comme a l'antenne),
/// STOP, puis le resultat : glisser la voix sur l'onde de l'element ou la caler a ±0,1 s, regler la baisse (0 a −30 dB), la descente, la
/// remontee et le gain de la voix, RÉÉCOUTER (le mecanisme de l'antenne sur le bus d'ecoute), VALIDER. « Importer un fichier » remplace la
/// prise par un WAV deja monte. Ouverte sur une voix existante, elle se modifie (deplacer, regler) ou se retire, sans nouvelle prise.
/// Sans dependance a un framework d'interface ; aucune exception ne remonte a la vue (statut en texte + HasError).
/// </summary>
public sealed partial class VoiceOverViewModel : ObservableObject
{
    public const int NudgeStepMs = 100;
    public const int PrerollMs = 5000;
    public const int ReplayLeadInMs = 3000;
    private const double MeterFloorDbfs = -60;

    private readonly Func<PlaylistEntry, IVoiceOverSession> _sessionFactory;
    private readonly IUiClock _clock;
    private readonly IDialogService _dialogs;
    private readonly VoiceTrackOptions _options;
    private readonly VoiceLevelHistory _history = new();
    private IVoiceOverSession? _session;
    private IVoiceTrackLiveWave? _liveWave;
    private IVoiceOverReplay? _replay;
    private PlaylistEntry? _host;
    private VoiceOverlayDto? _existing;
    private int? _recordStartAxis;
    private bool _clockSubscribed;
    private bool _committed;
    private bool _syncingSound;
    private bool _takeIsRecording; // le plan vient d'une prise (fichier temporaire a nous), pas d'un fichier importe

    public VoiceOverViewModel(Func<PlaylistEntry, IVoiceOverSession> sessionFactory, IUiClock clock, IDialogService dialogs, VoiceTrackOptions? options = null)
    {
        _sessionFactory = sessionFactory;
        _clock = clock;
        _dialogs = dialogs;
        _options = options ?? new VoiceTrackOptions();
    }

    /// <summary>Depot de la voix validee (fichier + pose sur la ligne) ; rend la phrase de statut, leve en cas d'echec. Fourni par la fenetre appelante.</summary>
    public Func<VoiceOverlayPlanResult, Task<string>>? CommitHandler { get; set; }
    /// <summary>Retrait de la voix existante (mode modification) ; rend la phrase de statut.</summary>
    public Func<Task<string>>? RemoveHandler { get; set; }
    /// <summary>Duree d'un fichier importe (ms) ; null = illisible. Par defaut : en-tete WAV lu par WavPeakReader.</summary>
    public Func<string, int?> ProbeDurationMs { get; set; } = path => WavPeakReader.TryRead(path)?.DurationMs;
    /// <summary>La session est finie (validee, retiree ou abandonnee) : la fenetre se ferme.</summary>
    public event Action? CloseRequested;

    public VoiceOverTimelineModel Timeline { get; } = new();

    // ------------------------------------------------------------------ element et etat

    [ObservableProperty] private string _hostTitle = "";
    [ObservableProperty] private string _hostArtist = "";
    [ObservableProperty] private ItemType _hostType = ItemType.Music;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(WindowTitle), nameof(CanRemove))] private bool _isEditing;
    public string WindowTitle => $"Voice track pendant « {HostTitle} »";
    public string HostLabel => TimeText.ItemLabel(HostArtist, HostTitle);

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(StateLabel), nameof(StateHint), nameof(IsIdle), nameof(IsPreviewing), nameof(IsRecording), nameof(IsDone), nameof(IsCancelled), nameof(ShowFlowButtons), nameof(ShowResultButtons), nameof(ShowSound))]
    private VoiceTrackState _state;

    public bool IsIdle => State == VoiceTrackState.Idle;
    public bool IsPreviewing => State == VoiceTrackState.Previewing;
    public bool IsRecording => State is VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext;
    public bool IsDone => State == VoiceTrackState.Done;
    public bool IsCancelled => State == VoiceTrackState.Cancelled;
    public bool ShowFlowButtons => State is VoiceTrackState.Idle or VoiceTrackState.Previewing or VoiceTrackState.Recording;
    public bool ShowResultButtons => IsDone;
    /// <summary>Reglages de son : toujours visibles hors prise (la baisse se regle aussi avant de parler, l'ecoute la suit).</summary>
    public bool ShowSound => !IsRecording && !IsCancelled;

    public string StateLabel => State switch
    {
        VoiceTrackState.Idle => "PRÊT",
        VoiceTrackState.Previewing => "ÉCOUTE",
        VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext => "ENREGISTREMENT",
        VoiceTrackState.Done => IsEditing && Plan?.Overlay.MediaItemId is not null ? "VOIX POSÉE" : "TERMINÉ",
        _ => "ANNULÉ",
    };

    public string StateHint => State switch
    {
        VoiceTrackState.Idle => "rien n'est enregistré",
        VoiceTrackState.Previewing => "écoute de l'élément sur le casque · rien n'est enregistré",
        VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext => "micro ouvert : la prise s'enregistre, l'élément baisse",
        VoiceTrackState.Done => _committed ? "voix posée" : IsEditing && Plan?.Overlay.MediaItemId is not null ? "voix déjà posée : déplacez-la, réglez-la ou retirez-la" : "voix prête, pas encore posée",
        _ => "rien n'a été posé",
    };

    /// <summary>Ce que fera la prochaine touche, en une phrase.</summary>
    [ObservableProperty] private string _hintText = "";
    [ObservableProperty] private string _primaryLabel = "";
    [ObservableProperty] private VoiceTrackPrimaryTone _primaryTone = VoiceTrackPrimaryTone.Go;

    // ------------------------------------------------------------------ calage

    /// <summary>Debut de la voix, en ms depuis le debut de l'element (le curseur avant la prise, le plan apres).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(OffsetText))] private int _offsetMs;
    /// <summary>« 1:30.0 dans l'élément ».</summary>
    public string OffsetText => TimeText.Precise(OffsetMs) + " dans l'élément";
    /// <summary>Le compteur : ce qu'il compte et sa valeur.</summary>
    [ObservableProperty] private string _counterLabel = "";
    [ObservableProperty] private string _counterText = "";
    [ObservableProperty] private string _voiceLengthText = "";

    // ------------------------------------------------------------------ son

    [ObservableProperty][NotifyPropertyChangedFor(nameof(DuckText))] private double _duckDb = VoiceOverlayRules.DefaultDuckDb;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DownText))] private int _duckDownMs = VoiceOverlayRules.DefaultDownMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(UpText))] private int _duckUpMs = VoiceOverlayRules.DefaultUpMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GainText))] private double _gainDb;
    public string DuckText => DuckDb > -0.05 ? "pas de baisse" : $"{TimeText.Minus}{Math.Abs(DuckDb).ToString("0", CultureInfo.InvariantCulture)} dB";
    public string DownText => TimeText.Seconds(DuckDownMs);
    public string UpText => TimeText.Seconds(DuckUpMs);
    public string GainText => Math.Abs(GainDb) < 0.05 ? "0 dB" : (GainDb > 0 ? "+" : TimeText.Minus) + Math.Abs(GainDb).ToString("0.#", CultureInfo.GetCultureInfo("fr-FR")) + " dB";
    public double MinDuckDb => VoiceOverlayRules.MinDuckDb;
    public double MinGainDb => VoiceOverlayRules.MinGainDb;
    public double MaxGainDb => VoiceOverlayRules.MaxGainDb;
    public int MaxFadeMs => VoiceOverlayRules.MaxFadeMs;
    public VoiceOverlaySound Sound => new(DuckDb, DuckDownMs, DuckUpMs, GainDb);

    // ------------------------------------------------------------------ micro

    [ObservableProperty][NotifyPropertyChangedFor(nameof(InputLevelText))] private double _inputPeakDbfs = double.NegativeInfinity;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsCompressing), nameof(GainReductionText))] private double _gainReductionDb;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GateLabel))] private bool _gateOpen;
    public string InputLevelText => double.IsFinite(InputPeakDbfs) && InputPeakDbfs > MeterFloorDbfs ? $"{InputPeakDbfs:0.0} dBFS" : "−∞ dBFS";
    public bool IsCompressing => GainReductionDb >= 0.5;
    public string GainReductionText => GainReductionDb >= 0.05 ? $"Compression {TimeText.Minus}{GainReductionDb.ToString("0.0", CultureInfo.GetCultureInfo("fr-FR"))} dB" : "";
    public string GateLabel => GateOpen ? "Voix détectée" : "Silence";

    // ------------------------------------------------------------------ resultat

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasPlan), nameof(StateLabel), nameof(StateHint))] private VoiceOverlayPlanResult? _plan;
    public bool HasPlan => Plan is not null;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasWarnings), nameof(WarningsText))] private IReadOnlyList<string> _warnings = Array.Empty<string>();
    public bool HasWarnings => Warnings.Count > 0;
    public string WarningsText => string.Join("  ·  ", Warnings);
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ReplayLabel))] private bool _isReplaying;
    public string ReplayLabel => IsReplaying ? "■ Arrêter" : "◁ Réécouter";
    public bool CanReplay => _replay is not null;
    public bool CanRemove => IsEditing && RemoveHandler is not null;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasStatus))] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _isBusy;
    [ObservableProperty] private bool _isClosed;
    public bool HasStatus => !string.IsNullOrEmpty(Status);

    // ------------------------------------------------------------------ ouverture

    /// <summary>
    /// Ouvre sur un element (<paramref name="host"/> : fichier lisible depuis ce poste), son onde (magasin de cues) et, en modification, la voix
    /// deja posee et son onde. Le curseur part de la voix existante, sinon de la fin d'intro de l'element (on parle sur l'instrumental).
    /// </summary>
    public void Open(PlaylistEntry host, WaveformDto? hostWave, VoiceOverlayDto? existing = null, WaveformDto? existingVoiceWave = null)
    {
        ArgumentNullException.ThrowIfNull(host);
        DropSession(cancel: true);
        _host = host;
        _existing = existing is null ? null : VoiceOverlayRules.Normalize(existing);
        _committed = false;
        IsClosed = false;
        HostTitle = host.Title;
        HostArtist = host.Artist;
        HostType = MediaRowViewModel.ToType(host.Kind);
        IsEditing = _existing is not null;
        OnPropertyChanged(nameof(HostLabel));

        Timeline.HostPeaks = hostWave?.Peaks;
        Timeline.HostMsPerColumn = hostWave?.MsPerColumn ?? 20;
        Timeline.HostCueInMs = host.CueInMs;
        Timeline.HostCueOutMs = host.CueOutMs;
        Timeline.HostNextStartMs = host.NextStartMs;
        Timeline.HostIntroEndMs = host.Cues.IntroEndMs;
        Timeline.HostLabel = Wording.TypeName(HostType);

        _syncingSound = true;
        try
        {
            DuckDb = _existing?.DuckDb ?? VoiceOverlayRules.DefaultDuckDb;
            DuckDownMs = _existing?.DuckDownMs ?? VoiceOverlayRules.DefaultDownMs;
            DuckUpMs = _existing?.DuckUpMs ?? VoiceOverlayRules.DefaultUpMs;
            GainDb = _existing?.GainDb ?? 0;
        }
        finally { _syncingSound = false; }

        StartSession();
        var (min, max) = VoiceOverlayPlanner.OffsetRange(host);
        if (_existing is { } ex)
        {
            Plan = VoiceOverlayPlanner.Revise(new VoiceOverlayPlanResult(ex, Array.Empty<string>()), host, ex.OffsetMs);
            Warnings = Plan.Warnings;
            OffsetMs = Plan.Overlay.OffsetMs;
            _history.Reset();
            if (existingVoiceWave is { Peaks.Length: > 0 } wave && wave.MsPerColumn == _history.MsPerColumn) _history.Replace(wave.Peaks);
            else AdoptFilePeaks(ex.FilePath, ex.DurationMs);
            State = VoiceTrackState.Done;
        }
        else
        {
            OffsetMs = Math.Clamp(host.IntroMs is { } intro and > 0 ? intro : 0, min, max);
        }
        SubscribeClock();
        Timeline.FitAround(OffsetMs, Plan?.Overlay.VoiceMs ?? 12_000);
        RefreshAll();
    }

    private void SubscribeClock()
    {
        if (_clockSubscribed) return;
        _clock.Tick += OnTick;
        _clockSubscribed = true;
    }

    private void UnsubscribeClock()
    {
        if (!_clockSubscribed) return;
        _clock.Tick -= OnTick;
        _clockSubscribed = false;
    }

    private void StartSession()
    {
        if (_host is null) return;
        _recordStartAxis = null;
        try
        {
            _session = _sessionFactory(_host);
            _session.StateChanged += OnSessionStateChanged;
            _liveWave = _session as IVoiceTrackLiveWave ?? (_session as VoiceOverSession)?.Audio as IVoiceTrackLiveWave;
            _replay = _session as IVoiceOverReplay ?? (_session as VoiceOverSession)?.Audio as IVoiceOverReplay;
            State = _session.State;
            SetStatus("", error: false);
        }
        catch (Exception ex)
        {
            _session = null; _liveWave = null; _replay = null;
            State = VoiceTrackState.Cancelled;
            SetStatus("Micro indisponible : choisissez une entrée dans Paramètres › Audio (" + ex.Message + ").", error: true);
        }
        OnPropertyChanged(nameof(CanReplay));
    }

    private void DropSession(bool cancel)
    {
        if (_session is null) return;
        var s = _session;
        _session = null;
        s.StateChanged -= OnSessionStateChanged;
        try { _replay?.StopReplay(); } catch (Exception) { }
        _replay = null;
        _liveWave = null;
        try { if (cancel && s.State != VoiceTrackState.Cancelled) s.Cancel(); } catch (Exception) { }
        try { s.Dispose(); } catch (Exception) { }
    }

    private void OnSessionStateChanged(VoiceTrackState s)
    {
        // La session revient au repos apres l'ecoute ; « terminé » est decide par le ViewModel (prise ou import).
        if (State == VoiceTrackState.Done && s != VoiceTrackState.Cancelled) return;
        State = s;
        RefreshAll();
    }

    // ------------------------------------------------------------------ commandes

    private bool HasSession => _session is not null && !IsBusy && !IsClosed;
    private bool CanListen() => HasSession && IsIdle;
    private bool CanTalk() => HasSession && (IsIdle || IsPreviewing);
    private bool CanStop() => HasSession && (IsPreviewing || IsRecording);
    private bool CanAdvance() => HasSession && (IsIdle || IsPreviewing || IsRecording || (IsDone && CanReplay && Plan is not null));
    private bool CanReplayResult() => !IsBusy && !IsClosed && IsDone && Plan is not null && CanReplay;
    private bool CanRetake() => !IsBusy && !IsClosed && _host is not null && (IsDone || IsCancelled);
    private bool CanImport() => !IsBusy && !IsClosed && _host is not null && (IsIdle || IsDone);
    private bool CanCommit() => !IsBusy && !IsClosed && IsDone && Plan is not null && CommitHandler is not null;
    private bool CanRemoveVoice() => !IsBusy && !IsClosed && CanRemove;
    private bool CanCancel() => !IsBusy && !IsClosed;
    private bool CanNudge() => !IsBusy && !IsClosed && _host is not null && !IsRecording && !IsCancelled;

    /// <summary>P : l'element joue au casque depuis 5 s avant l'endroit choisi.</summary>
    [RelayCommand(CanExecute = nameof(CanListen))]
    private void Listen()
    {
        if (_session is null || _host is null) return;
        try { _session.StartPreview(_host.CueInMs + Math.Max(0, OffsetMs - PrerollMs)); SetStatus("", false); }
        catch (Exception ex) { SetStatus("Écoute impossible : " + ex.Message, true); }
        SyncState();
    }

    /// <summary>M : le micro s'ouvre ; l'element ecoute baisse comme il baissera a l'antenne.</summary>
    [RelayCommand(CanExecute = nameof(CanTalk))]
    private void Talk()
    {
        if (_session is null || _host is null) return;
        try
        {
            bool listening = IsPreviewing;
            _session.StartRecording(Sound);
            if (_session.State == VoiceTrackState.Recording)
            {
                _history.Reset();
                _liveWave?.TakePeak();
                _recordStartAxis = listening && _session.HostPositionMs is { } p ? p - _host.CueInMs : OffsetMs;
                // « Début de la voix » dit ou la prise commence vraiment (la ou l'element en etait), pas l'endroit choisi avant l'ecoute.
                if (listening) OffsetMs = Math.Max(0, _recordStartAxis.Value);
            }
            SetStatus("", false);
        }
        catch (Exception ex) { SetStatus("Enregistrement impossible : " + ex.Message, true); }
        SyncState();
    }

    /// <summary>F12 : fin de l'ecoute (retour au repos) ou de la prise (le resultat se dessine).</summary>
    [RelayCommand(CanExecute = nameof(CanStop))]
    private void Stop()
    {
        if (_session is null) return;
        if (IsPreviewing)
        {
            try { _session.StopPreview(); } catch (Exception) { }
            SyncState();
            return;
        }
        try
        {
            var plan = _session.Stop(OffsetMs, Sound);
            AdoptFilePeaks(plan.Overlay.FilePath, plan.Overlay.DurationMs);
            AdoptPlan(plan);
            _takeIsRecording = true;
            State = VoiceTrackState.Done;
            SetStatus("", false);
        }
        catch (Exception ex) { SetStatus("Arrêt impossible : " + ex.Message, true); SyncState(); }
        RefreshAll();
    }

    /// <summary>Espace : écouter → parler → stop, puis réécouter le resultat.</summary>
    [RelayCommand(CanExecute = nameof(CanAdvance))]
    private void Advance()
    {
        if (IsIdle) { if (ListenCommand.CanExecute(null)) Listen(); }
        else if (IsPreviewing) { if (TalkCommand.CanExecute(null)) Talk(); }
        else if (IsRecording) { if (StopCommand.CanExecute(null)) Stop(); }
        else if (IsDone && ReplayResultCommand.CanExecute(null)) ReplayResult();
    }

    [RelayCommand(CanExecute = nameof(CanReplayResult))]
    private void ReplayResult()
    {
        if (Plan is not { } plan || _host is null || _replay is null) return;
        try
        {
            if (IsReplaying) { _replay.StopReplay(); IsReplaying = false; }
            else { _replay.PlayOverlay(_host, plan.Overlay, ReplayLeadInMs); IsReplaying = true; }
            SetStatus("", false);
        }
        catch (Exception ex) { IsReplaying = false; SetStatus("Réécoute impossible : " + ex.Message, true); }
        RefreshAll();
    }

    /// <summary>Retour arriere : une nouvelle prise au meme endroit (la voix existante n'est touchee qu'a la validation).</summary>
    [RelayCommand(CanExecute = nameof(CanRetake))]
    private void Retake()
    {
        DropTake();
        DropSession(cancel: true);
        Plan = null;
        Warnings = Array.Empty<string>();
        _history.Reset();
        StartSession();
        RefreshAll();
        if (!HasError) SetStatus("Nouvelle prise.", false);
    }

    /// <summary>Ctrl+I : un fichier WAV deja monte remplace la prise ; il commence a l'endroit choisi.</summary>
    [RelayCommand(CanExecute = nameof(CanImport))]
    private void Import()
    {
        if (_host is null) return;
        string? path = _dialogs.PickFile("Fichier WAV|*.wav");
        if (path is null) return;
        ImportPath(path);
    }

    /// <summary>Importe un fichier WAV deja choisi : il remplace la prise et commence a l'endroit choisi.</summary>
    public void ImportPath(string path)
    {
        if (_host is null) return;
        int? duration;
        try { duration = ProbeDurationMs(path); } catch (Exception) { duration = null; }
        if (duration is not > 0) { SetStatus($"Fichier illisible : « {Path.GetFileName(path)} » n'est pas un WAV lisible.", true); return; }
        try { _replay?.StopReplay(); } catch (Exception) { }
        IsReplaying = false;
        DropTake();
        var plan = VoiceOverlayPlanner.FromFile(_host, path, duration.Value, OffsetMs, Sound, Path.GetFileNameWithoutExtension(path));
        _history.Reset();
        AdoptFilePeaks(path, duration.Value);
        AdoptPlan(plan);
        State = VoiceTrackState.Done;
        SetStatus($"Fichier importé : « {Path.GetFileName(path)} » ({TimeText.Seconds(duration.Value)}).", false);
        RefreshAll();
    }

    [RelayCommand(CanExecute = nameof(CanCommit))]
    private async Task CommitAsync()
    {
        if (Plan is not { } plan || CommitHandler is null) return;
        try { _replay?.StopReplay(); } catch (Exception) { }
        IsReplaying = false;
        IsBusy = true;
        RefreshCommands();
        string message;
        try { message = await CommitHandler(plan); }
        catch (Exception ex)
        {
            IsBusy = false;
            SetStatus("Échec de la validation : " + ex.Message, true);
            RefreshCommands();
            return;
        }
        IsBusy = false;
        _committed = true;
        SetStatus(message, false);
        Finish();
    }

    [RelayCommand(CanExecute = nameof(CanRemoveVoice))]
    private async Task RemoveVoiceAsync()
    {
        if (RemoveHandler is null) return;
        if (!await _dialogs.ConfirmAsync($"Retirer la voix posée pendant « {HostTitle} » ?", $"La voix de {TimeText.Duration(_existing?.VoiceMs ?? 0)} ne passera plus sur cet élément ; son fichier reste dans la médiathèque.",
                "Retirer la voix", ConfirmSeverity.Destructive, "Garder la voix")) return;
        IsBusy = true;
        RefreshCommands();
        try { SetStatus(await RemoveHandler(), false); }
        catch (Exception ex) { IsBusy = false; SetStatus("Retrait impossible : " + ex.Message, true); RefreshCommands(); return; }
        IsBusy = false;
        _committed = true;
        Finish();
    }

    /// <summary>Échap : abandon ; confirmation si une prise (ou un fichier importe) serait perdue.</summary>
    [RelayCommand(CanExecute = nameof(CanCancel))]
    private void Cancel()
    {
        if (CancelQuestion() is { } q && !_dialogs.Confirm(q.Question, q.Detail, q.Verb, q.Severity, q.SafeChoice)) return;
        AbandonNow();
    }

    /// <summary>Abandon sans bloquer le thread d'interface (client Avalonia) : meme question que <see cref="Cancel"/>, par ConfirmAsync.</summary>
    [RelayCommand(CanExecute = nameof(CanCancel))]
    private async Task AbandonAsync()
    {
        if (CancelQuestion() is { } q && !await _dialogs.ConfirmAsync(q.Question, q.Detail, q.Verb, q.Severity, q.SafeChoice)) return;
        if (!IsClosed) AbandonNow();
    }

    /// <summary>La question a poser avant d'abandonner (une prise ou un fichier importe serait perdu) ; null quand rien n'est perdu.</summary>
    public ConfirmRequest? CancelQuestion()
    {
        bool newTake = IsDone && Plan is not null && Plan.Overlay.MediaItemId is null && !_committed;
        return IsRecording
            ? new ConfirmRequest("Abandonner l'enregistrement en cours ?", "La prise s'arrête et son fichier est supprimé ; rien n'est posé sur l'élément.", "Abandonner la prise", ConfirmSeverity.Destructive, "Continuer la prise")
            : newTake ? new ConfirmRequest("Abandonner la voix sans la poser ?", "La voix n'est pas posée sur l'élément.", "Abandonner la voix", ConfirmSeverity.Destructive, "Revenir à la voix") : null;
    }

    /// <summary>
    /// Selecteur de fichier asynchrone pour l'import (client Avalonia) ; null = le selecteur synchrone des dialogues.
    /// </summary>
    public Func<Task<string?>>? PickWavAsync { get; set; }

    /// <summary>Ctrl+I sans bloquer le thread d'interface : choisit le WAV par <see cref="PickWavAsync"/>, puis l'importe comme <see cref="Import"/>.</summary>
    [RelayCommand(CanExecute = nameof(CanImport))]
    private async Task ImportFileAsync()
    {
        if (PickWavAsync is null) { Import(); return; }
        string? path = await PickWavAsync();
        if (path is not null) ImportPath(path);
    }

    private void AbandonNow()
    {
        DropTake();
        DropSession(cancel: true);
        State = VoiceTrackState.Cancelled;
        SetStatus("Voice track abandonné.", false);
        Finish();
    }

    /// <summary>← → : la voix (ou l'endroit choisi avant la prise) 0,1 s plus tot / plus tard ; Maj ×10, Ctrl ÷10.</summary>
    [RelayCommand(CanExecute = nameof(CanNudge))]
    private void Nudge(int deltaMs) => MoveOffset(OffsetMs + deltaMs);

    /// <summary>Glisser la voix sur la ligne de temps : nouvel axe du debut audible.</summary>
    [RelayCommand]
    private void MoveVoice(int axisMs) { if (CanNudge()) MoveOffset(axisMs); }

    private void MoveOffset(int target)
    {
        if (_host is null) return;
        var (min, max) = VoiceOverlayPlanner.OffsetRange(_host);
        if (Plan is { } plan)
        {
            Plan = VoiceOverlayPlanner.Revise(plan, _host, target);
            Warnings = Plan.Warnings;
            OffsetMs = Plan.Overlay.OffsetMs;
        }
        else OffsetMs = Math.Clamp(target, min, max);
        if (target < min || target > max) SetStatus(target < min ? "La voix ne peut pas commencer avant l'élément." : "La voix ne peut pas commencer après le départ du suivant.", false);
        else if (!HasError) SetStatus("", false);
        RefreshTimeline();
    }

    // ------------------------------------------------------------------ son : un reglage change le plan (le placement ne bouge pas)

    partial void OnDuckDbChanged(double value) => SoundChanged();
    partial void OnDuckDownMsChanged(int value) => SoundChanged();
    partial void OnDuckUpMsChanged(int value) => SoundChanged();
    partial void OnGainDbChanged(double value) => SoundChanged();

    private void SoundChanged()
    {
        if (_syncingSound) return;
        if (Plan is { } plan) Plan = plan with { Overlay = VoiceOverlayPlanner.WithSound(plan.Overlay, Sound) };
        if (IsReplaying) { try { _replay?.StopReplay(); } catch (Exception) { } IsReplaying = false; }
        RefreshTimeline();
        RefreshCommands();
    }

    // ------------------------------------------------------------------ interne

    private void AdoptPlan(VoiceOverlayPlanResult plan)
    {
        Plan = plan;
        Warnings = plan.Warnings;
        OffsetMs = plan.Overlay.OffsetMs;
        Timeline.FitAround(OffsetMs, plan.Overlay.VoiceMs);
    }

    /// <summary>Pics propres du fichier (prise ou import) quand il est lisible ; sinon l'onde dessinee en direct reste.</summary>
    private void AdoptFilePeaks(string path, int durationMs)
    {
        WaveformDto? wave;
        try { wave = WavPeakReader.TryRead(path, _history.MsPerColumn); } catch (Exception) { wave = null; }
        if (wave is null || wave.Peaks.Length == 0 || wave.MsPerColumn != _history.MsPerColumn) return;
        if (_history.Count > 0 && Math.Abs(wave.DurationMs - durationMs) > 500) return;
        byte max = 0;
        foreach (var p in wave.Peaks) if (p > max) max = p;
        if (max == 0 && _history.Count > 0) return;
        _history.Replace(wave.Peaks);
    }

    /// <summary>Prise jamais validee : son fichier part avec elle. Un fichier importe (choisi par l'operateur) n'est jamais supprime.</summary>
    private void DropTake()
    {
        bool recorded = _takeIsRecording;
        _takeIsRecording = false;
        if (!recorded || _committed || Plan is not { } p || p.Overlay.MediaItemId is not null) return;
        try { if (File.Exists(p.Overlay.FilePath)) File.Delete(p.Overlay.FilePath); }
        catch (IOException) { /* fichier encore ouvert par un player d'ecoute */ }
        catch (UnauthorizedAccessException) { }
    }

    private void Finish()
    {
        IsClosed = true;
        try { _replay?.StopReplay(); } catch (Exception) { }
        DropSession(cancel: !_committed);
        UnsubscribeClock();
        RefreshCommands();
        CloseRequested?.Invoke();
    }

    private void SyncState()
    {
        if (_session is not null && State != VoiceTrackState.Done) State = _session.State;
        RefreshAll();
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }

    private void RefreshAll()
    {
        RefreshCommands();
        RefreshFlow();
        RefreshTimeline();
        RefreshCounter();
        OnPropertyChanged(nameof(StateLabel));
        OnPropertyChanged(nameof(StateHint));
    }

    private void RefreshCommands()
    {
        ListenCommand.NotifyCanExecuteChanged();
        TalkCommand.NotifyCanExecuteChanged();
        StopCommand.NotifyCanExecuteChanged();
        AdvanceCommand.NotifyCanExecuteChanged();
        ReplayResultCommand.NotifyCanExecuteChanged();
        RetakeCommand.NotifyCanExecuteChanged();
        ImportCommand.NotifyCanExecuteChanged();
        ImportFileCommand.NotifyCanExecuteChanged();
        CommitCommand.NotifyCanExecuteChanged();
        RemoveVoiceCommand.NotifyCanExecuteChanged();
        CancelCommand.NotifyCanExecuteChanged();
        AbandonCommand.NotifyCanExecuteChanged();
        NudgeCommand.NotifyCanExecuteChanged();
    }

    private void RefreshFlow()
    {
        (PrimaryLabel, PrimaryTone, HintText) = State switch
        {
            VoiceTrackState.Idle => ("▶ Écouter l'élément", VoiceTrackPrimaryTone.Go,
                $"Espace : l'élément joue au casque depuis {TimeText.Seconds(PrerollMs)} avant {TimeText.Precise(OffsetMs)} ; M ouvre le micro tout de suite, la voix partira à {TimeText.Precise(OffsetMs)}."),
            VoiceTrackState.Previewing => ("● Parler", VoiceTrackPrimaryTone.Record, "Espace : le micro s'ouvre, la voix commence là où vous parlez ; l'élément baisse sous elle."),
            VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext => ("■ Stop", VoiceTrackPrimaryTone.Stop, "Espace ou F12 : fin de la prise ; vous pourrez ensuite déplacer la voix et régler la baisse."),
            VoiceTrackState.Done => ("", VoiceTrackPrimaryTone.Go, CanReplay
                ? $"Glissez la voix ou calez-la (← →), réglez la baisse, puis Espace pour réécouter et {ShortcutCatalog.Display("Ctrl+S")} pour poser la voix."
                : $"Glissez la voix ou calez-la (← →), réglez la baisse, puis {ShortcutCatalog.Display("Ctrl+S")} pour poser la voix."),
            _ => ("", VoiceTrackPrimaryTone.Go, $"{ShortcutCatalog.Display("Back")} pour réessayer, {ShortcutCatalog.Display("Escape")} pour fermer."),
        };
        OnPropertyChanged(nameof(ShowFlowButtons));
        OnPropertyChanged(nameof(ShowResultButtons));
    }

    private void RefreshCounter()
    {
        switch (State)
        {
            case VoiceTrackState.Previewing when _session?.HostPositionMs is { } p && _host is not null:
                CounterLabel = "élément"; CounterText = TimeText.Precise(p - _host.CueInMs); break;
            case VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext:
                CounterLabel = "prise"; CounterText = TimeText.Duration((long)(_session?.RecordingElapsed.TotalMilliseconds ?? 0)); break;
            case VoiceTrackState.Done when Plan is { } plan:
                CounterLabel = "voix"; CounterText = TimeText.Duration(plan.Overlay.VoiceMs); break;
            default:
                CounterLabel = "début de la voix"; CounterText = TimeText.Precise(OffsetMs); break;
        }
        VoiceLengthText = Plan is { } pl ? $"voix de {TimeText.Seconds(pl.Overlay.VoiceMs)} à {TimeText.Precise(pl.Overlay.OffsetMs)} · {DuckText}" : "";
    }

    private void RefreshTimeline()
    {
        var t = Timeline;
        t.DuckGain = DuckDb > -0.05 ? 1 : Math.Pow(10, DuckDb / 20);
        t.DuckDownMs = DuckDownMs;
        t.DuckUpMs = DuckUpMs;
        t.CursorMs = OffsetMs;
        t.IsRecordingLive = IsRecording;
        t.CanMoveVoice = IsDone && Plan is not null && !IsBusy;
        t.VoicePeaks = _history.Peaks;
        t.VoiceColumns = _history.Count;
        t.VoiceMsPerColumn = _history.MsPerColumn;
        t.VoiceGate = IsRecording ? _history.Gate : null;
        t.VoiceVersion = _history.Version;
        if (Plan is { } plan)
        {
            t.VoiceStartMs = plan.Overlay.OffsetMs - plan.Overlay.CueInMs;
            t.VoiceLengthMs = plan.Overlay.DurationMs;
            t.VoiceTrimInMs = plan.Overlay.CueInMs;
            t.VoiceTrimOutMs = plan.Overlay.CueOutMs;
        }
        else if (IsRecording && _recordStartAxis is { } start)
        {
            t.VoiceStartMs = start;
            t.VoiceLengthMs = _history.DurationMs;
            t.VoiceTrimInMs = 0;
            t.VoiceTrimOutMs = _history.DurationMs;
        }
        else
        {
            t.VoiceStartMs = null;
            t.VoiceLengthMs = 0;
            t.VoiceTrimInMs = 0;
            t.VoiceTrimOutMs = 0;
        }
        int? head = null;
        if (_host is not null)
        {
            if (IsReplaying && _replay?.HostReplayPositionMs is { } rp) head = rp - _host.CueInMs;
            else if ((IsPreviewing || IsRecording) && _session?.HostPositionMs is { } hp) head = hp - _host.CueInMs;
            else if (IsRecording && _recordStartAxis is { } rs) head = rs + _history.DurationMs;
        }
        t.PlayheadMs = head;
        if (head is { } h && (IsPreviewing || IsRecording || IsReplaying)) t.Follow(h);
    }

    private void OnTick(TimeSpan delta, DateTime now)
    {
        var s = _session;
        if (IsClosed) return;
        try
        {
            if (s is not null && State != VoiceTrackState.Done && s.State != State) { State = s.State; RefreshCommands(); RefreshFlow(); }
            if (s is not null)
            {
                InputPeakDbfs = s.InputPeakDbfs;
                GainReductionDb = s.GainReductionDb;
                GateOpen = s.GateOpen;
                if (IsRecording)
                {
                    float peak = _liveWave is { } live ? live.TakePeak() : VoiceLevelHistory.LinearFromDbfs(s.InputPeakDbfs);
                    _history.Append(Math.Max(0, delta.TotalMilliseconds), peak, s.GateOpen);
                }
            }
            if (IsReplaying && _replay is { IsReplaying: false }) { IsReplaying = false; RefreshCommands(); }
            RefreshTimeline();
            RefreshCounter();
        }
        catch (Exception ex) { SetStatus("Session en erreur : " + ex.Message, true); }
    }
}
