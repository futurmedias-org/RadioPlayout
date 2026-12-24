using System.IO;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Fenetre de voice tracking : pilote une IVoiceTrackSession posee entre deux elements, apres le precedent seul ou avant le suivant
/// seul (ecoute de la fin de A, prise, depart de B en talk-over, arret => plan), puis valide le plan via IVoiceTrackStore.
/// Expose tout ce que la vue dessine sans framework d'interface : les etapes du bandeau et la phrase « ce que fera la prochaine touche »
/// (<see cref="VoiceTrackFlow"/>), le gros compteur (libelle + valeur + ton), le micro (zone, gate, compression), la ligne de temps
/// a trois pistes (<see cref="VoiceTrackTimelineModel"/>, onde de la voix construite en direct par <see cref="VoiceLevelHistory"/>),
/// puis le calage du resultat (glisser / ±0,1 s, regles du planificateur) et la reecoute. Les positions et niveaux sont relus a
/// chaque tic de l'horloge UI (25 Hz). Aucune exception ne remonte a la vue : statut en texte + HasError.
/// </summary>
public sealed partial class VoiceTrackViewModel : ObservableObject
{
    private const double MeterFloorDbfs = -60;
    private const double HotThresholdDbfs = -6;
    private const double LowThresholdDbfs = -30;
    private const int CounterWarningMs = 3000;
    private const int ReplayLeadInMs = 3000;
    public const int NudgeStepMs = 100;
    /// <summary>Fin de A visible avant son enchainement.</summary>
    private const int TailViewMs = 20_000;
    private const int MinViewMs = 45_000;
    private const int ViewMarginMs = 6000;

    private readonly Func<PlaylistEntry?, PlaylistEntry?, IVoiceTrackSession> _sessionFactory;
    private readonly IVoiceTrackStore _store;
    private readonly IUiClock _clock;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private readonly VoiceTrackOptions _options;
    private readonly VoiceLevelHistory _history = new();

    private IVoiceTrackSession? _session;
    private IVoiceTrackLiveWave? _liveWave;
    private IVoiceTrackReplay? _replay;
    private PlaylistEntry? _previous;
    private PlaylistEntry? _next;
    private WaveformDto? _previousWave;
    private WaveformDto? _nextWave;
    private bool _clockSubscribed;

    // Axe de la ligne de temps (ms depuis le debut de l'ecoute, ou de la prise sans ecoute), alimente par les ticks.
    private double _axisMs;
    private bool _axisRunning;
    private int? _previewStartFileMs;   // position de A (ms fichier) a l'axe 0 ; null si A n'a pas ete ecoute
    private int? _recordStartAxis;
    private int? _nextStartAxis;
    private bool _replayed;

    public VoiceTrackViewModel(Func<PlaylistEntry?, PlaylistEntry?, IVoiceTrackSession> sessionFactory, IVoiceTrackStore store, IUiClock clock, IDialogService dialogs, int stationId, VoiceTrackOptions? options = null)
    {
        _sessionFactory = sessionFactory;
        _store = store;
        _clock = clock;
        _dialogs = dialogs;
        _stationId = stationId;
        _options = options ?? new VoiceTrackOptions();
        SubscribeClock();
    }

    /// <summary>Le plan a ete depose : la fenetre d'antenne insere le VT apres l'ancre <see cref="AnchorEntryId"/> (ou avant <see cref="NextEntryId"/> sans ancre).</summary>
    public event Action<long, VoiceTrackPlanResult>? Committed;

    /// <summary>
    /// Depot vers une heure planifiee (fenetre Programmation, complement ADR-0014 du 2026-10-01) : remplace le depot vers la playlist d'antenne
    /// (<see cref="IVoiceTrackStore.CommitAsync"/>) ; recoit le plan avec ses reglages de son, rend la phrase de statut, leve en cas d'echec.
    /// </summary>
    public Func<VoiceTrackPlanResult, Task<string>>? CommitHandler { get; set; }

    // ------------------------------------------------------------------
    // Son du resultat (complement ADR-0014 du 2026-10-01) : gain de la voix, baisse de ce qui joue sous elle
    // ------------------------------------------------------------------

    [ObservableProperty][NotifyPropertyChangedFor(nameof(VoiceGainText), nameof(SoundSummary))] private double _voiceGainDb;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DuckText), nameof(Duck), nameof(SoundSummary))] private double _duckDb = VoiceOverlayRules.DefaultDuckDb;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DuckTimesText), nameof(Duck))] private int _duckDownMs = VoiceOverlayRules.DefaultDownMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DuckTimesText), nameof(Duck))] private int _duckUpMs = VoiceOverlayRules.DefaultUpMs;
    public string VoiceGainText => Math.Abs(VoiceGainDb) < 0.05 ? "0 dB" : (VoiceGainDb > 0 ? "+" : TimeText.Minus) + Math.Abs(VoiceGainDb).ToString("0.#", System.Globalization.CultureInfo.GetCultureInfo("fr-FR")) + " dB";
    public string DuckText => DuckDb > -0.05 ? "pas de baisse" : TimeText.Minus + Math.Abs(DuckDb).ToString("0", System.Globalization.CultureInfo.InvariantCulture) + " dB";
    public string DuckTimesText => $"descente {TimeText.Seconds(DuckDownMs)} · remontée {TimeText.Seconds(DuckUpMs)}";
    /// <summary>Bouton « Son » du calage : « dessous −12 dB », « · voix +2 dB » quand le gain n'est pas nul (les curseurs s'ouvrent au-dessus).</summary>
    public string SoundSummary => (DuckDb > -0.05 ? "sans baisse" : "dessous " + DuckText) + (Math.Abs(VoiceGainDb) < 0.05 ? "" : " · voix " + VoiceGainText);
    /// <summary>Baisse appliquee au resultat ; null a 0 dB (comportement d'avant : la fin de A fond a son enchainement).</summary>
    public VoiceDuckDto? Duck => DuckDb > -0.05 ? null : new VoiceDuckDto(DuckDb, DuckDownMs, DuckUpMs);
    public double MinDuckDb => VoiceOverlayRules.MinDuckDb;
    public double MinGainDb => VoiceOverlayRules.MinGainDb;
    public double MaxGainDb => VoiceOverlayRules.MaxGainDb;
    /// <summary>La session est finie (validee ou abandonnee) : la fenetre peut se fermer.</summary>
    public event Action? CloseRequested;

    // ------------------------------------------------------------------
    // Elements et placement
    // ------------------------------------------------------------------

    /// <summary>Ligne de playlist apres laquelle le VT s'insere : A, ou l'element qui precede B ; 0 quand B est en tete de playlist.</summary>
    public long AnchorEntryId { get; private set; }
    /// <summary>Ligne de playlist de B (pour inserer avant lui quand il n'y a pas d'ancre), null sans B.</summary>
    public long? NextEntryId { get; private set; }
    [ObservableProperty] private VoiceTrackPlacement _placement;
    public bool HasPrevious => _previous is not null;
    public bool HasNext => _next is not null;
    [ObservableProperty] private string _previousTitle = "";
    [ObservableProperty] private string _previousArtist = "";
    [ObservableProperty] private string _previousSegueText = "";
    [ObservableProperty] private string _previousKindLabel = "";
    [ObservableProperty] private string _previousKindBrushKey = "Brush.Surface.3";
    /// <summary>Nature de A pour la pastille libellee (TypeChip, regle T11).</summary>
    [ObservableProperty] private ItemType _previousType = ItemType.Music;
    [ObservableProperty] private string _nextTitle = "";
    [ObservableProperty] private string _nextArtist = "";
    [ObservableProperty] private string _nextIntroText = "";
    [ObservableProperty] private string _nextKindLabel = "";
    [ObservableProperty] private string _nextKindBrushKey = "Brush.Surface.3";
    /// <summary>Nature de B pour la pastille libellee (TypeChip, regle T11).</summary>
    [ObservableProperty] private ItemType _nextType = ItemType.Music;
    /// <summary>Titre de la fenetre : « Voice track — A ▸ B », « … après A », « … avant B ».</summary>
    public string WindowTitle => Placement switch
    {
        VoiceTrackPlacement.Between => $"Voice track — {PreviousTitle} ▸ {NextTitle}",
        VoiceTrackPlacement.AfterPrevious => $"Voice track — après « {PreviousTitle} »",
        _ => $"Voice track — avant « {NextTitle} »",
    };
    /// <summary>Phrase du placement, sous l'en-tete.</summary>
    public string PlacementText => Placement switch
    {
        VoiceTrackPlacement.Between => "entre A et B",
        VoiceTrackPlacement.AfterPrevious => "après A — pas de suivant lancé sous la voix",
        _ => "avant B — la prise démarre seule",
    };

    // ------------------------------------------------------------------
    // Etat de session
    // ------------------------------------------------------------------

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(StateLabel), nameof(StateHint), nameof(IsIdle), nameof(IsPreviewing), nameof(IsRecording), nameof(IsDone), nameof(IsCancelled), nameof(ShowResultButtons), nameof(ShowPrimaryButton))]
    private VoiceTrackState _state;

    /// <summary>L'etat ecrit en une phrase, a cote du badge (regle T10) : ce qui se passe, et ce qui est perdu si on ferme.</summary>
    public string StateHint => State switch
    {
        VoiceTrackState.Idle => "rien n'est enregistré",
        VoiceTrackState.Previewing => "écoute de A sur le casque · rien n'est enregistré",
        VoiceTrackState.Recording => "micro ouvert : la prise s'enregistre",
        VoiceTrackState.RecordingWithNext => "micro ouvert, B lancé sous la voix",
        VoiceTrackState.Done => "prise terminée, pas encore dans la playlist",
        VoiceTrackState.Cancelled => "rien n'a été inséré dans la playlist",
        _ => "",
    };

    public string StateLabel => State switch
    {
        VoiceTrackState.Idle => "PRÊT",
        VoiceTrackState.Previewing => "ÉCOUTE",
        VoiceTrackState.Recording => "ENREGISTREMENT",
        VoiceTrackState.RecordingWithNext => "ENREGISTREMENT + SUIVANT",
        VoiceTrackState.Done => "TERMINÉ",
        VoiceTrackState.Cancelled => "ANNULÉ",
        _ => "?",
    };

    public bool IsIdle => State == VoiceTrackState.Idle;
    public bool IsPreviewing => State == VoiceTrackState.Previewing;
    public bool IsRecording => State is VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext;
    public bool IsDone => State == VoiceTrackState.Done;
    public bool IsCancelled => State == VoiceTrackState.Cancelled;

    [ObservableProperty] private bool _isBusy;
    [ObservableProperty] private bool _isClosed;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasStatus))] private string _status = "";
    [ObservableProperty] private bool _hasError;
    public bool HasStatus => !string.IsNullOrEmpty(Status);
    [ObservableProperty] private VoiceTrackPlanResult? _plan;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasWarnings), nameof(WarningsText))] private IReadOnlyList<string> _warnings = Array.Empty<string>();
    public bool HasWarnings => Warnings.Count > 0;
    public string WarningsText => string.Join("  ·  ", Warnings);

    // ------------------------------------------------------------------
    // Bandeau d'etapes, phrase d'aide, bouton principal
    // ------------------------------------------------------------------

    [ObservableProperty] private IReadOnlyList<VoiceTrackStepViewModel> _steps = Array.Empty<VoiceTrackStepViewModel>();
    [ObservableProperty] private string _hintText = "";
    [ObservableProperty] private string _primaryLabel = "";
    [ObservableProperty] private VoiceTrackPrimaryTone _primaryTone;
    public bool ShowPrimaryButton => State is VoiceTrackState.Idle or VoiceTrackState.Previewing or VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext;
    public bool ShowResultButtons => State == VoiceTrackState.Done;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ReplayLabel))] private bool _isReplaying;
    public bool CanReplay => _replay is not null;
    public string ReplayLabel => IsReplaying ? "■ Arrêter" : "◁ Réécouter";
    /// <summary>Etape courante du bandeau (diagnostic et tests) : ÉCOUTER une fois la prise finie, VALIDER apres la reecoute (ou tout de suite quand le poste ne sait pas reecouter).</summary>
    public VoiceTrackStepKind? CurrentStep => VoiceTrackFlow.CurrentStep(State, Placement, _replayed || !CanReplay);

    // ------------------------------------------------------------------
    // Positions et gros compteur
    // ------------------------------------------------------------------

    [ObservableProperty][NotifyPropertyChangedFor(nameof(PreviousRemainingText))] private int? _previousRemainingMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PreviousPositionText))] private int? _previousPositionMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(NextPositionText), nameof(NextIntroRemainingText))] private int? _nextPositionMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(RecordingElapsedText))] private TimeSpan _recordingElapsed;

    public string PreviousRemainingText => PreviousRemainingMs is { } r ? Countdown(r) : "—";
    public string PreviousPositionText => PreviousPositionMs is { } p ? Fmt(p) : "—";
    public string NextPositionText => NextPositionMs is { } p ? Fmt(p) : "—";
    public string NextIntroRemainingText => _next?.Cues.IntroEndMs is { } i && NextPositionMs is { } p && p < i ? Countdown(i - p) : "";
    public string RecordingElapsedText => Fmt((int)RecordingElapsed.TotalMilliseconds);

    /// <summary>Le libelle du compteur dit ce qu'il compte : « fin de A dans », « voix », « intro restante », « prise ».</summary>
    [ObservableProperty] private string _counterLabel = "";
    [ObservableProperty] private string _counterText = "—";
    [ObservableProperty] private VoiceTrackCounterTone _counterTone;
    /// <summary>L'autre valeur, en petit : « B lancé à 00:06.0 de voix », « vous parlez sur le chant »…</summary>
    [ObservableProperty] private string _counterSecondaryText = "";

    // ------------------------------------------------------------------
    // Micro
    // ------------------------------------------------------------------

    [ObservableProperty][NotifyPropertyChangedFor(nameof(InputLevel), nameof(InputLevelText), nameof(IsInputHot), nameof(MicZoneLabel))] private double _inputPeakDbfs = double.NegativeInfinity;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GainReductionText), nameof(IsCompressing))] private double _gainReductionDb;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GateLabel))] private bool _gateOpen;

    /// <summary>Crete d'entree ramenee a 0..1 sur l'echelle -60..0 dBFS.</summary>
    public double InputLevel => double.IsFinite(InputPeakDbfs) ? Math.Clamp((InputPeakDbfs - MeterFloorDbfs) / -MeterFloorDbfs, 0, 1) : 0;
    /// <summary>Valeur brute pour l'infobulle du vumetre ; jamais dans la vue principale.</summary>
    public string InputLevelText => double.IsFinite(InputPeakDbfs) && InputPeakDbfs > MeterFloorDbfs ? $"{InputPeakDbfs:0.0} dBFS" : "−∞ dBFS";
    public bool IsInputHot => InputPeakDbfs > HotThresholdDbfs;
    /// <summary>Zone ecrite du vumetre : trop bas (sous -30 dBFS), bon, trop fort (au-dessus de -6).</summary>
    public string MicZoneLabel => !double.IsFinite(InputPeakDbfs) || InputPeakDbfs <= MeterFloorDbfs ? "" : IsInputHot ? "trop fort" : InputPeakDbfs < LowThresholdDbfs ? "trop bas" : "bon";
    public bool IsCompressing => GainReductionDb >= 0.5;
    public string GainReductionText => GainReductionDb >= 0.05 ? $"Compression {TimeText.Minus}{GainReductionDb.ToString("0.0", System.Globalization.CultureInfo.GetCultureInfo("fr-FR"))} dB" : "";
    /// <summary>Le gate du micro ecrit pour l'animateur : « Voix détectée » (ouvert) ou « Silence » (ferme : le bruit de fond est coupé).</summary>
    public string GateLabel => GateOpen ? "Voix détectée" : "Silence";

    // ------------------------------------------------------------------
    // Ligne de temps et calage du resultat
    // ------------------------------------------------------------------

    public VoiceTrackTimelineModel Timeline { get; } = new();
    [ObservableProperty] private string _voiceOffsetText = "";
    [ObservableProperty] private string _nextOffsetText = "";
    /// <summary>Sous la ligne de temps une fois la prise finie : comment caler, ou pourquoi un deplacement a ete refuse.</summary>
    [ObservableProperty] private string _adjustHint = "";
    private static string DefaultAdjustHint => $"Glissez la voix ou le départ de B sur la ligne de temps, ou choisissez une poignée (1 la voix, 2 le départ de B) et calez-la : ← → 0,1 s, {Shortcuts.ShortcutCatalog.ModifierName(Shortcuts.KeyModifiers.Shift)} 1 s, {Shortcuts.ShortcutCatalog.CommandKeyName} 0,01 s.";

    /// <summary>Poignee que calent les fleches : celle choisie (1, 2, clic sur la ligne de temps), sinon le depart de B quand il existe, sinon la voix.</summary>
    public VoiceTrackHandle CalageHandle => Timeline.SelectedHandle ?? (HasNext ? VoiceTrackHandle.Next : VoiceTrackHandle.Voice);
    public bool IsVoiceHandleChosen => CalageHandle == VoiceTrackHandle.Voice;
    public bool IsNextHandleChosen => CalageHandle == VoiceTrackHandle.Next;

    private void RefreshHandleChoice()
    {
        OnPropertyChanged(nameof(CalageHandle));
        OnPropertyChanged(nameof(IsVoiceHandleChosen));
        OnPropertyChanged(nameof(IsNextHandleChosen));
    }

    // ------------------------------------------------------------------
    // Ouverture
    // ------------------------------------------------------------------

    /// <summary>
    /// Ouvre (ou rouvre) une session : entre <paramref name="previous"/> et <paramref name="next"/>, apres le precedent seul (next null)
    /// ou avant le suivant seul (previous null). <paramref name="anchorEntryId"/> = ligne apres laquelle inserer (A, ou l'element qui
    /// precede B) ; les formes d'onde viennent du magasin de cues quand elles existent. Une session active precedente est abandonnee.
    /// </summary>
    public void Open(PlaylistEntry? previous, PlaylistEntry? next, long anchorEntryId, long? nextEntryId = null, WaveformDto? previousWave = null, WaveformDto? nextWave = null)
    {
        if (previous is null && next is null) throw new ArgumentException("Un voice track se pose sur au moins un element (precedent ou suivant).", nameof(previous));
        DropSession(cancel: true);
        _previous = previous;
        _next = next;
        _previousWave = previousWave;
        _nextWave = nextWave;
        AnchorEntryId = anchorEntryId;
        NextEntryId = nextEntryId;
        OnPropertyChanged(nameof(AnchorEntryId));
        OnPropertyChanged(nameof(NextEntryId));
        OnPropertyChanged(nameof(HasPrevious));
        OnPropertyChanged(nameof(HasNext));
        Placement = VoiceTrackFlow.PlacementOf(previous is not null, next is not null);
        PreviousTitle = previous?.Title ?? "";
        PreviousArtist = previous?.Artist ?? "";
        PreviousSegueText = previous is null ? "" : "enchaînement à " + TimeText.Duration(previous.NextStartMs);
        PreviousKindLabel = previous is null ? "" : KindLabel(previous.Kind);
        PreviousKindBrushKey = previous is null ? "Brush.Surface.3" : KindBrushKey(previous.Kind);
        PreviousType = previous is null ? ItemType.Music : MediaRowViewModel.ToType(previous.Kind);
        NextTitle = next?.Title ?? "";
        NextArtist = next?.Artist ?? "";
        NextIntroText = next is null ? "" : next.IntroMs is { } i and > 0 ? "intro de " + TimeText.Seconds(i) : "sans intro";
        NextKindLabel = next is null ? "" : KindLabel(next.Kind);
        NextKindBrushKey = next is null ? "Brush.Surface.3" : KindBrushKey(next.Kind);
        NextType = next is null ? ItemType.Music : MediaRowViewModel.ToType(next.Kind);
        OnPropertyChanged(nameof(WindowTitle));
        OnPropertyChanged(nameof(PlacementText));
        IsClosed = false;
        SubscribeClock(); // une reouverture apres Finish doit de nouveau recevoir les ticks
        StartSession();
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
        if (_previous is null && _next is null) return;
        ResetTake();
        try
        {
            _session = _sessionFactory(_previous, _next);
            _session.StateChanged += OnSessionStateChanged;
            _liveWave = _session as IVoiceTrackLiveWave ?? (_session as VoiceTrackSession)?.Audio as IVoiceTrackLiveWave;
            _replay = _session as IVoiceTrackReplay ?? (_session as VoiceTrackSession)?.Audio as IVoiceTrackReplay;
            State = _session.State;
            SetStatus("", error: false);
        }
        catch (Exception ex)
        {
            _session = null;
            _liveWave = null;
            _replay = null;
            State = VoiceTrackState.Cancelled;
            SetStatus("Micro indisponible : choisissez une entrée dans Paramètres › Audio (" + ex.Message + ").", error: true);
        }
        OnPropertyChanged(nameof(CanReplay));
        // Le bandeau ne promet ÉCOUTER que si le poste sait reecouter (micro reel ou session de demonstration).
        if (Steps.Count == 0 || Steps.Any(s => s.Kind == VoiceTrackStepKind.Listen) != CanReplay) Steps = VoiceTrackFlow.Steps(Placement, includeListen: CanReplay);
        RefreshAll();
    }

    private void ResetTake()
    {
        Plan = null;
        Warnings = Array.Empty<string>();
        PreviousRemainingMs = null;
        PreviousPositionMs = null;
        NextPositionMs = null;
        RecordingElapsed = TimeSpan.Zero;
        InputPeakDbfs = double.NegativeInfinity;
        GainReductionDb = 0;
        GateOpen = false;
        IsReplaying = false;
        _replayed = false;
        _axisMs = 0;
        _axisRunning = false;
        _previewStartFileMs = null;
        _recordStartAxis = null;
        _nextStartAxis = null;
        _history.Reset();
        AdjustHint = "";
        Timeline.SelectedHandle = null;
        RefreshHandleChoice();
    }

    private void DropSession(bool cancel)
    {
        if (_session is null) return;
        var s = _session;
        _session = null;
        s.StateChanged -= OnSessionStateChanged;
        try { _replay?.StopReplay(); } catch (Exception) { /* reecoute deja arretee */ }
        _replay = null;
        _liveWave = null;
        // Prise terminee mais non validee : la session reelle ignore Cancel apres Done, on supprime donc nous-memes son fichier.
        string? abandonedTake = cancel && s.State == VoiceTrackState.Done && Plan is { } p ? p.VoiceTrack.FilePath : null;
        try
        {
            if (cancel && s.State != VoiceTrackState.Cancelled) s.Cancel();
        }
        catch (Exception) { /* abandon : rien a montrer */ }
        try { s.Dispose(); } catch (Exception) { }
        DeleteQuietly(abandonedTake);
    }

    private static void DeleteQuietly(string? path)
    {
        if (string.IsNullOrEmpty(path)) return;
        try { if (File.Exists(path)) File.Delete(path); }
        catch (IOException) { /* fichier encore ouvert : le nettoyage de %TEMP% s'en chargera */ }
        catch (UnauthorizedAccessException) { }
    }

    private void OnSessionStateChanged(VoiceTrackState s)
    {
        State = s;
        RefreshAll();
    }

    // ------------------------------------------------------------------
    // Commandes du deroule
    // ------------------------------------------------------------------

    private bool HasSession => _session is not null && !IsBusy && !IsClosed;
    private bool CanStartPreview() => HasSession && IsIdle && HasPrevious;
    private bool CanStartRecording() => HasSession && (IsIdle || IsPreviewing);
    private bool CanStartNext() => HasSession && State == VoiceTrackState.Recording && HasNext;
    private bool CanStop() => HasSession && (IsPreviewing || IsRecording);
    private bool CanCancel() => !IsBusy && !IsClosed;
    private bool CanCommit() => HasSession && IsDone && Plan is not null;
    private bool CanRetake() => !IsBusy && !IsClosed && (_previous is not null || _next is not null) && (IsDone || IsCancelled);
    private bool CanAdvance() => HasSession && VoiceTrackFlow.SpaceAction(State, Placement, CanReplay) != VoiceTrackSpaceAction.None;
    private bool CanReplayResult() => HasSession && IsDone && Plan is not null && CanReplay;
    private bool CanNudgeVoice() => HasSession && IsDone && Plan is not null && HasPrevious;
    private bool CanNudgeNext() => HasSession && IsDone && Plan is not null && HasNext;
    private bool CanNudgeSelected() => CalageHandle == VoiceTrackHandle.Voice ? CanNudgeVoice() : CanNudgeNext();

    [RelayCommand(CanExecute = nameof(CanStartPreview))]
    private void StartPreview()
    {
        if (_session is null || _previous is null) return;
        try
        {
            _session.StartPreview();
            if (_session.State == VoiceTrackState.Previewing)
            {
                _axisMs = 0;
                _axisRunning = true;
                _previewStartFileMs = _session.PreviousPositionMs ?? Math.Max(_previous.CueInMs, _previous.NextStartMs - Math.Max(0, _options.PrerollMs));
            }
            SetStatus("", error: false);
        }
        catch (Exception ex) { SetStatus("Écoute impossible : " + ex.Message, error: true); }
        SyncState();
    }

    [RelayCommand(CanExecute = nameof(CanStartRecording))]
    private void StartRecording()
    {
        if (_session is null) return;
        try
        {
            bool listening = IsPreviewing;
            _session.StartRecording();
            if (_session.State == VoiceTrackState.Recording)
            {
                // Au casque comme a l'antenne (complement ADR-0014 du 2026-10-01) : A descend sous la voix, B partira baisse.
                if ((_session as VoiceTrackSession)?.Audio is IVoiceMonitorDuck monitor)
                {
                    float gain = Duck is { } d ? (float)Math.Pow(10, d.DuckDb / 20) : 1f;
                    monitor.SetNextStartGain(gain);
                    if (listening && gain < 1f) monitor.DuckPrevious(gain, DuckDownMs);
                }
                if (!_axisRunning) { _axisMs = 0; _axisRunning = true; }
                _recordStartAxis = (int)Math.Round(_axisMs);
                _history.Reset();
                _liveWave?.TakePeak(); // repart de zero : les cretes accumulees avant la prise ne sont pas de la voix
            }
            SetStatus("", error: false);
        }
        catch (Exception ex) { SetStatus("Enregistrement impossible : " + ex.Message, error: true); }
        SyncState();
    }

    [RelayCommand(CanExecute = nameof(CanStartNext))]
    private void StartNext()
    {
        if (_session is null) return;
        try
        {
            _session.StartNext();
            if (_session.State == VoiceTrackState.RecordingWithNext) _nextStartAxis = (int)Math.Round(_axisMs);
            SetStatus("", error: false);
        }
        catch (Exception ex) { SetStatus("Départ du suivant impossible : " + ex.Message, error: true); }
        SyncState();
    }

    /// <summary>Pendant l'ecoute : arrete et revient au repos (nouvelle session). Pendant la prise : finalise et construit le plan.</summary>
    [RelayCommand(CanExecute = nameof(CanStop))]
    private void Stop()
    {
        if (_session is null) return;
        if (IsPreviewing)
        {
            DropSession(cancel: true);
            StartSession();
            if (!HasError) SetStatus("Écoute arrêtée.", error: false); // ne pas masquer « Micro indisponible »
            return;
        }
        try
        {
            var plan = _session.Stop();
            _axisRunning = false;
            Plan = plan;
            Warnings = plan.Warnings;
            RecordingElapsed = TimeSpan.FromMilliseconds(plan.Timeline.RecordingDurationMs);
            AdoptFilePeaks(plan);
            AdjustHint = DefaultAdjustHint;
            SetStatus("", error: false);
        }
        catch (Exception ex) { SetStatus("Arrêt impossible : " + ex.Message, error: true); }
        SyncState();
    }

    /// <summary>La barre d'espace : avance d'une etape (ecoute → micro → B → stop), puis reecoute une fois la prise finie.</summary>
    [RelayCommand(CanExecute = nameof(CanAdvance))]
    private void Advance()
    {
        switch (VoiceTrackFlow.SpaceAction(State, Placement, CanReplay))
        {
            case VoiceTrackSpaceAction.StartPreview: if (StartPreviewCommand.CanExecute(null)) StartPreview(); break;
            case VoiceTrackSpaceAction.StartRecording: if (StartRecordingCommand.CanExecute(null)) StartRecording(); break;
            case VoiceTrackSpaceAction.StartNext: if (StartNextCommand.CanExecute(null)) StartNext(); break;
            case VoiceTrackSpaceAction.Stop: if (StopCommand.CanExecute(null)) Stop(); break;
            case VoiceTrackSpaceAction.ToggleReplay: if (ReplayResultCommand.CanExecute(null)) ReplayResult(); break;
        }
    }

    /// <summary>Abandonne. Confirmation seulement si une prise est en cours ou terminee sans etre validee.</summary>
    [RelayCommand(CanExecute = nameof(CanCancel))]
    private void Cancel()
    {
        if (CancelQuestion() is { } q && !_dialogs.Confirm(q.Question, q.Detail, q.Verb, q.Severity, q.SafeChoice)) return;
        AbandonNow();
    }

    /// <summary>
    /// Abandon sans bloquer le thread d'interface (client Avalonia : dialogue dans la fenetre) : meme question que <see cref="Cancel"/>,
    /// posee par <see cref="IDialogService.ConfirmAsync"/>.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanCancel))]
    private async Task AbandonAsync()
    {
        if (CancelQuestion() is { } q && !await _dialogs.ConfirmAsync(q.Question, q.Detail, q.Verb, q.Severity, q.SafeChoice)) return;
        if (!IsClosed) AbandonNow();
    }

    /// <summary>La question a poser avant d'abandonner (une prise serait perdue) ; null quand rien n'est perdu.</summary>
    public ConfirmRequest? CancelQuestion() => IsRecording
        ? new ConfirmRequest("Abandonner l'enregistrement en cours ?", "La prise s'arrête et son fichier est supprimé ; la playlist ne change pas.", "Abandonner la prise", ConfirmSeverity.Destructive, "Continuer la prise")
        : IsDone && Plan is not null
            ? new ConfirmRequest("Abandonner la prise sans la valider ?", $"La prise de {TimeText.Duration(RecordingElapsed)} n'est pas insérée dans la playlist et son fichier est supprimé.", "Abandonner la prise", ConfirmSeverity.Destructive, "Revenir à la prise")
            : null;

    private void AbandonNow()
    {
        DropSession(cancel: true);
        State = VoiceTrackState.Cancelled;
        SetStatus("Voice track abandonné.", error: false);
        Finish();
    }

    [RelayCommand(CanExecute = nameof(CanCommit))]
    private async Task CommitAsync()
    {
        if (Plan is not { } raw) return;
        // Reglages de son du resultat (complement ADR-0014 du 2026-10-01) : gain de la voix et baisse de ce qui joue sous elle.
        var plan = VoiceTrackPlanner.WithSound(raw, VoiceGainDb, Duck);
        try { _replay?.StopReplay(); } catch (Exception) { }
        IsReplaying = false;
        IsBusy = true;
        RefreshCommands();
        string done;
        try
        {
            // Depot vers une heure planifiee (Programmation) quand la fenetre appelante le fournit, sinon la playlist d'antenne.
            done = CommitHandler is { } handler ? await handler(plan) : $"Voice track validé (n° {await _store.CommitAsync(_stationId, AnchorEntryId, plan)}).";
        }
        catch (Exception ex)
        {
            IsBusy = false;
            SetStatus("Échec de la validation : " + ex.Message, error: true);
            RefreshCommands();
            return;
        }
        IsBusy = false;
        SetStatus(done, error: false);
        DropSession(cancel: false);
        try
        {
            Committed?.Invoke(AnchorEntryId, plan);
        }
        catch (Exception ex)
        {
            // Le depot a reussi mais la fenetre d'antenne n'a pas pu inserer le plan : on le dit et on reste ouvert,
            // sans permettre un second depot du meme voice track (Plan efface => VALIDER indisponible, ANNULER sans confirmation).
            Plan = null;
            SetStatus($"{done.TrimEnd('.')} mais non inséré dans la playlist : {ex.Message}", error: true);
            RefreshCommands();
            return;
        }
        Finish();
    }

    /// <summary>Recommence sur les memes elements : la prise precedente est supprimee (Cancel de l'ancienne session).</summary>
    [RelayCommand(CanExecute = nameof(CanRetake))]
    private void Retake()
    {
        DropSession(cancel: true);
        StartSession();
        if (!HasError) SetStatus("Nouvelle prise.", error: false);
    }

    // ------------------------------------------------------------------
    // Resultat : reecoute et calage
    // ------------------------------------------------------------------

    /// <summary>Rejoue le resultat comme a l'antenne depuis 3 s avant la voix ; un second appel arrete.</summary>
    [RelayCommand(CanExecute = nameof(CanReplayResult))]
    private void ReplayResult()
    {
        if (Plan is not { } plan) return;
        if (_replay is null) { SetStatus("Réécoute indisponible sur ce poste.", error: false); return; }
        try
        {
            if (IsReplaying)
            {
                _replay.StopReplay();
                IsReplaying = false;
            }
            else
            {
                var sounded = VoiceTrackPlanner.WithSound(plan, VoiceGainDb, Duck); // le resultat avec son gain et sa baisse, comme a l'antenne
                _replay.PlayResult(new VoiceTrackReplayRequest(_previous, sounded.PreviousCues, sounded.VoiceTrack, _next, ReplayLeadInMs));
                IsReplaying = true;
                _replayed = true;
            }
            SetStatus("", error: false);
        }
        catch (Exception ex) { SetStatus("Réécoute impossible : " + ex.Message, error: true); }
        RefreshAll();
    }

    /// <summary>Fleches : cale la poignee choisie (<see cref="CalageHandle"/>) ; ±100 ms, Maj ±1 s, Ctrl ±10 ms (le sens commun des fleches du poste).</summary>
    [RelayCommand(CanExecute = nameof(CanNudgeSelected))]
    private void NudgeSelected(int deltaMs)
    {
        if (CalageHandle == VoiceTrackHandle.Voice) NudgeVoice(deltaMs); else NudgeNext(deltaMs);
    }

    /// <summary>Debut de la voix par rapport a A (boutons ◀ ▶ de la voix, fleches quand la voix est la poignee choisie).</summary>
    [RelayCommand(CanExecute = nameof(CanNudgeVoice))]
    private void NudgeVoice(int deltaMs)
    {
        if (Plan is not { } plan || _previous is null) return;
        int basePos = plan.Timeline.PreviousPositionAtRecordStartMs ?? (_previous.NextStartMs - plan.VoiceTrack.CueInMs);
        MoveVoiceTo(basePos + deltaMs);
    }

    /// <summary>Depart de B dans la prise (boutons ◀ ▶ de B, fleches quand B est la poignee choisie).</summary>
    [RelayCommand(CanExecute = nameof(CanNudgeNext))]
    private void NudgeNext(int deltaMs)
    {
        if (Plan is not { } plan || _next is null) return;
        int baseOffset = plan.Timeline.NextStartOffsetInRecordingMs ?? plan.VoiceTrack.CueOutMs;
        MoveNextTo(baseOffset + deltaMs);
    }

    /// <summary>Glisser d'une poignee sur la ligne de temps : nouvelle abscisse du debut du bloc, convertie en position de A ou en offset de B.</summary>
    [RelayCommand]
    private void MoveHandle(VoiceTrackHandleMove? move)
    {
        if (move is null || Plan is null) return;
        Timeline.SelectedHandle = move.Handle;
        RefreshHandleChoice();
        NudgeSelectedCommand.NotifyCanExecuteChanged();
        switch (move.Handle)
        {
            case VoiceTrackHandle.Voice when CanNudgeVoice():
                // Le bloc voix commence a la colonne 0 de la prise : sa position sur l'axe est celle de A au debut de la prise, moins le decalage de A.
                MoveVoiceTo(Timeline.PreviousFileMs(move.AxisMs));
                break;
            case VoiceTrackHandle.Voice:
                AdjustHint = HasPrevious ? "" : "Sans précédent, c'est le départ de B qui se règle : glissez B ou utilisez ← →.";
                break;
            case VoiceTrackHandle.Next when CanNudgeNext() && Timeline.VoiceStartMs is { } voiceStart:
                MoveNextTo(move.AxisMs - voiceStart);
                break;
            case VoiceTrackHandle.Next:
                AdjustHint = HasNext ? "" : "Sans suivant, rien ne part sous la voix : seul le début de la voix se règle.";
                break;
        }
    }

    /// <summary>Choisit la poignee que calent les fleches (1 = la voix, 2 = le depart de B ; clic sur la ligne de temps).</summary>
    [RelayCommand]
    private void SelectHandle(VoiceTrackHandle? handle)
    {
        if (handle == VoiceTrackHandle.Voice && !HasPrevious) { AdjustHint = IsDone ? "Sans précédent, c'est le départ de B qui se règle." : AdjustHint; return; }
        if (handle == VoiceTrackHandle.Next && !HasNext) { AdjustHint = IsDone ? "Sans suivant, seul le début de la voix se règle." : AdjustHint; return; }
        Timeline.SelectedHandle = handle;
        RefreshHandleChoice();
        NudgeSelectedCommand.NotifyCanExecuteChanged();
    }

    private void MoveVoiceTo(int previousPositionMs)
    {
        if (Plan is not { } plan || _previous is null) return;
        if (VoiceTrackPlanner.PreviousPositionRange(plan, _previous) is not { } range) return;
        int clamped = Math.Clamp(previousPositionMs, range.Min, range.Max);
        string? refusal = previousPositionMs > range.Max
            ? $"La voix ne peut pas commencer après l'enchaînement prévu de « {_previous.Title} » ({TimeText.Duration(_previous.NextStartMs)}) : il serait déjà terminé."
            : previousPositionMs < range.Min ? $"La voix ne peut pas commencer avant le début de « {_previous.Title} »." : null;
        Revise(plan.Timeline with { PreviousPositionAtRecordStartMs = clamped }, refusal);
    }

    private void MoveNextTo(int nextOffsetMs)
    {
        if (Plan is not { } plan || _next is null) return;
        var (min, max) = VoiceTrackPlanner.NextStartRange(plan);
        int clamped = Math.Clamp(nextOffsetMs, min, max);
        string? refusal = nextOffsetMs < min
            ? $"« {_next.Title} » ne peut pas partir avant le début de la voix."
            : nextOffsetMs > max ? $"« {_next.Title} » ne peut pas partir après la fin de la voix : au plus tard, il démarre quand la voix se termine." : null;
        Revise(plan.Timeline with { NextStartOffsetInRecordingMs = clamped }, refusal);
    }

    private void Revise(VoiceTrackTimeline timeline, string? refusal)
    {
        if (Plan is not { } plan) return;
        if (IsReplaying)
        {
            try { _replay?.StopReplay(); } catch (Exception) { }
            IsReplaying = false;
        }
        if (timeline != plan.Timeline)
        {
            Plan = VoiceTrackPlanner.Revise(plan, _previous, _next, timeline, _options);
            Warnings = Plan.Warnings;
        }
        AdjustHint = refusal ?? DefaultAdjustHint;
        RefreshAll();
    }

    /// <summary>Apres le STOP : des pics propres calcules sur le fichier de la prise remplacent l'onde dessinee a la volee, si le fichier est lisible et correspond a la prise.</summary>
    private void AdoptFilePeaks(VoiceTrackPlanResult plan)
    {
        WaveformDto? wave;
        try { wave = WavPeakReader.TryRead(plan.VoiceTrack.FilePath, _history.MsPerColumn); }
        catch (Exception) { wave = null; }
        if (wave is null || wave.Peaks.Length == 0 || wave.MsPerColumn != _history.MsPerColumn) return;
        if (Math.Abs(wave.DurationMs - plan.Timeline.RecordingDurationMs) > 500) return; // fichier de demonstration ou tronque : on garde l'onde en direct
        byte max = 0;
        foreach (var p in wave.Peaks) if (p > max) max = p;
        if (max == 0) return;
        _history.Replace(wave.Peaks);
    }

    private void Finish()
    {
        IsClosed = true;
        UnsubscribeClock();
        RefreshCommands();
        CloseRequested?.Invoke();
    }

    private void SyncState()
    {
        if (_session is not null) State = _session.State;
        RefreshAll();
    }

    private void SetStatus(string text, bool error)
    {
        Status = text;
        HasError = error;
    }

    private void RefreshAll()
    {
        RefreshCommands();
        RefreshFlow();
        RefreshTimeline();
        RefreshCounter();
    }

    private void RefreshCommands()
    {
        StartPreviewCommand.NotifyCanExecuteChanged();
        StartRecordingCommand.NotifyCanExecuteChanged();
        StartNextCommand.NotifyCanExecuteChanged();
        StopCommand.NotifyCanExecuteChanged();
        CancelCommand.NotifyCanExecuteChanged();
        AbandonCommand.NotifyCanExecuteChanged();
        CommitCommand.NotifyCanExecuteChanged();
        RetakeCommand.NotifyCanExecuteChanged();
        AdvanceCommand.NotifyCanExecuteChanged();
        ReplayResultCommand.NotifyCanExecuteChanged();
        NudgeVoiceCommand.NotifyCanExecuteChanged();
        NudgeNextCommand.NotifyCanExecuteChanged();
        NudgeSelectedCommand.NotifyCanExecuteChanged();
    }

    private void RefreshFlow()
    {
        VoiceTrackFlow.Apply(Steps, _session is null ? null : CurrentStep);
        OnPropertyChanged(nameof(CurrentStep));
        HintText = _session is null ? "" : VoiceTrackFlow.Hint(State, Placement, PreviousTitle, NextTitle, Math.Max(0, _options.PrerollMs), CanReplay, IsReplaying);
        var primary = VoiceTrackFlow.Primary(State, Placement);
        PrimaryLabel = primary?.Label ?? "";
        PrimaryTone = primary?.Tone ?? VoiceTrackPrimaryTone.Go;
        OnPropertyChanged(nameof(ShowPrimaryButton));
        OnPropertyChanged(nameof(ShowResultButtons));
    }

    // ------------------------------------------------------------------
    // Tick de l'horloge UI : positions, niveaux, onde de la voix, ligne de temps, compteur
    // ------------------------------------------------------------------

    private void OnTick(TimeSpan delta, DateTime now)
    {
        var s = _session;
        if (s is null || IsClosed) return;
        try
        {
            if (s.State != State) { State = s.State; RefreshCommands(); RefreshFlow(); }

            int? prevPos = s.PreviousPositionMs;
            PreviousPositionMs = prevPos;
            PreviousRemainingMs = prevPos is { } p && _previous is not null ? Math.Max(0, _previous.NextStartMs - p) : (IsIdle ? null : 0);
            NextPositionMs = s.NextPositionMs;
            if (IsRecording) RecordingElapsed = s.RecordingElapsed;

            InputPeakDbfs = s.InputPeakDbfs;
            GainReductionDb = s.GainReductionDb;
            GateOpen = s.GateOpen;

            double ms = Math.Max(0, delta.TotalMilliseconds);
            if (_axisRunning) _axisMs += ms;
            if (IsRecording)
            {
                float peak = _liveWave is { } live ? live.TakePeak() : VoiceLevelHistory.LinearFromDbfs(s.InputPeakDbfs);
                _history.Append(ms, peak, s.GateOpen);
            }
            if (IsDone && _replay is not null)
            {
                bool replaying = _replay.IsReplaying;
                if (IsReplaying && !replaying) { IsReplaying = false; RefreshFlow(); RefreshCommands(); }
            }
            RefreshTimeline();
            RefreshCounter();
        }
        catch (Exception ex) { SetStatus("Session en erreur : " + ex.Message, error: true); }
    }

    // ------------------------------------------------------------------
    // Compteur
    // ------------------------------------------------------------------

    private void RefreshCounter()
    {
        string label, text, secondary = "";
        var tone = VoiceTrackCounterTone.Normal;
        switch (State)
        {
            case VoiceTrackState.Idle when _previous is { } a:
                label = "fin de A dans";
                text = Countdown(Math.Min(Math.Max(0, _options.PrerollMs), Math.Max(0, a.NextStartMs - a.CueInMs)));
                secondary = "ce que vous entendrez avant l'enchaînement";
                break;
            case VoiceTrackState.Idle:
                label = "prise";
                text = Fmt(0);
                secondary = "Espace ouvre le micro";
                break;
            case VoiceTrackState.Previewing:
                label = "fin de A dans";
                text = Countdown(PreviousRemainingMs ?? 0);
                if (PreviousRemainingMs is { } rr && rr <= CounterWarningMs) tone = VoiceTrackCounterTone.Warning;
                break;
            case VoiceTrackState.Recording:
                label = "voix";
                text = RecordingElapsedText;
                secondary = PreviousRemainingMs is { } left && left > 0 ? "fin de A dans " + TimeText.Seconds(left) : HasNext ? "B en attente" : "";
                break;
            case VoiceTrackState.RecordingWithNext when _next?.Cues.IntroEndMs is { } introEnd && NextPositionMs is { } np:
                label = "intro restante";
                int remaining = introEnd - np;
                text = Countdown(Math.Max(0, remaining));
                tone = remaining <= 0 ? VoiceTrackCounterTone.Critical : remaining <= CounterWarningMs ? VoiceTrackCounterTone.Warning : VoiceTrackCounterTone.Normal;
                secondary = remaining <= 0 ? "vous parlez sur le chant" : "voix " + RecordingElapsedText + LaunchedText();
                break;
            case VoiceTrackState.RecordingWithNext:
                label = "voix";
                text = RecordingElapsedText;
                secondary = _next?.Cues.IntroEndMs is null ? "B lancé, sans intro" + LaunchedText() : "B lancé" + LaunchedText();
                break;
            case VoiceTrackState.Done when Plan is { } plan:
                label = "prise";
                text = Fmt(plan.Timeline.RecordingDurationMs);
                secondary = "voix de " + TimeText.Seconds(plan.VoiceTrack.CueOutMs - plan.VoiceTrack.CueInMs) + " après rognage";
                if (HasNext) secondary += plan.Timeline.NextStartOffsetInRecordingMs is { } off ? " · B lancé à " + TimeText.Seconds(off) + " de voix" : " · B part à la fin de la voix";
                break;
            case VoiceTrackState.Done:
                label = "prise";
                text = RecordingElapsedText;
                break;
            default:
                label = "";
                text = "—";
                break;
        }
        CounterLabel = label;
        CounterText = text;
        CounterTone = tone;
        CounterSecondaryText = secondary;

        string LaunchedText() => _nextStartAxis is { } n && _recordStartAxis is { } r0 ? " · B lancé à " + TimeText.Seconds(Math.Max(0, n - r0)) + " de voix" : "";
    }

    // ------------------------------------------------------------------
    // Ligne de temps
    // ------------------------------------------------------------------

    private void RefreshTimeline()
    {
        var t = Timeline;
        var a = _previous;
        var b = _next;
        int? startPos = Plan?.Timeline.PreviousPositionAtRecordStartMs;

        // A : decalage fichier → axe. Ecoute : A a l'axe 0 est a _previewStartFileMs. Sans ecoute : son enchainement tombe au debut de la prise.
        int previousOffset = a is null ? 0 : _previewStartFileMs ?? (a.NextStartMs - (_recordStartAxis ?? 0));
        int? voiceStart = _recordStartAxis;
        if (Plan is not null && a is not null && startPos is { } sp) voiceStart = sp - previousOffset;

        int? nextStart = null, nextGhost = null;
        if (b is not null)
        {
            if (Plan is { } plan && voiceStart is { } vs) nextStart = vs + (plan.Timeline.NextStartOffsetInRecordingMs ?? plan.VoiceTrack.CueOutMs);
            else if (_nextStartAxis is { } n) nextStart = n;
            else if (IsRecording) nextGhost = (int)Math.Round(_axisMs);
            else nextGhost = a is not null ? a.NextStartMs - previousOffset : 0;
        }

        // Fondu de A sous la voix : pendant la prise, la ou la voix a commence ; apres, les marqueurs revises du plan.
        int? fadeStart = null;
        int fadeMs = Math.Max(0, _options.PreviousFadeOutMs);
        if (a is not null)
        {
            if (Plan is { } plan && plan.PreviousCues is { } pc)
            {
                if (pc.SegueMs is { } seg && seg < a.NextStartMs) { fadeStart = seg; fadeMs = pc.FadeOutMs ?? a.FadeOutMs; }
            }
            else if (IsRecording && _previewStartFileMs is { } ps && _recordStartAxis is { } rs)
            {
                int at = ps + rs;
                if (at < a.NextStartMs) { fadeStart = at; if (at >= a.CueOutMs - VoiceTrackPlanner.PreviousCutToleranceMs) fadeMs = a.FadeOutMs; }
            }
        }

        int? playhead = null;
        if (IsPreviewing || IsRecording) playhead = (int)Math.Round(_axisMs);
        else if (IsDone && IsReplaying && _replay is { } rp)
        {
            if (rp.VoicePositionMs is { } vp && voiceStart is { } vs0) playhead = vs0 + vp;
            else if (rp.PreviousPositionMs is { } pp && a is not null) playhead = pp - previousOffset;
            else if (rp.NextPositionMs is { } npos && b is not null && nextStart is { } ns) playhead = ns + (npos - b.CueInMs);
        }

        int voiceLength = Plan is { } pl ? pl.Timeline.RecordingDurationMs : _history.DurationMs;
        int introLen = b is not null && b.Cues.IntroEndMs is { } ie ? Math.Max(0, ie - b.CueInMs) : 0;

        // Fenetre : la fin de A avant son enchainement (ou 3 s avant la voix sans A), au moins 45 s, etendue a ce qui se passe.
        int zero = a is not null ? a.NextStartMs - previousOffset : voiceStart ?? 0;
        int viewStart = a is not null ? zero - TailViewMs : zero - 3000;
        int viewEnd = viewStart + MinViewMs;
        if (playhead is { } ph) viewEnd = Math.Max(viewEnd, ph + ViewMarginMs);
        if (voiceStart is { } v0) viewEnd = Math.Max(viewEnd, v0 + voiceLength + 4000);
        if (nextStart is { } n0) viewEnd = Math.Max(viewEnd, n0 + introLen + 4000);
        if (nextGhost is { } g0 && !IsRecording) viewEnd = Math.Max(viewEnd, g0 + introLen + 2000);

        t.ViewStartMs = viewStart;
        t.ViewLengthMs = Math.Max(1000, viewEnd - viewStart);
        t.RulerZeroMs = zero;

        t.HasPrevious = a is not null;
        if (a is not null)
        {
            t.PreviousPeaks = _previousWave?.Peaks;
            t.PreviousMsPerColumn = _previousWave?.MsPerColumn ?? 20;
            t.PreviousDurationMs = a.DurationMs;
            t.PreviousOffsetMs = previousOffset;
            t.PreviousCueInMs = a.CueInMs;
            t.PreviousCueOutMs = a.CueOutMs;
            t.PreviousSegueMs = a.NextStartMs;
            t.PreviousFadeStartMs = fadeStart;
            t.PreviousFadeMs = fadeMs;
        }

        t.VoicePeaks = _history.Peaks;
        t.VoiceColumns = _history.Count;
        t.VoiceMsPerColumn = _history.MsPerColumn;
        t.VoiceGate = _history.Gate;
        t.VoiceVersion = _history.Version;
        t.VoiceStartMs = voiceStart;
        t.VoiceLengthMs = voiceLength;
        t.VoiceTrimInMs = Plan?.VoiceTrack.CueInMs ?? 0;
        t.VoiceTrimOutMs = Plan?.VoiceTrack.CueOutMs ?? voiceLength;
        t.IsRecordingLive = IsRecording;

        t.HasNext = b is not null;
        if (b is not null)
        {
            t.NextPeaks = _nextWave?.Peaks;
            t.NextMsPerColumn = _nextWave?.MsPerColumn ?? 20;
            t.NextDurationMs = b.DurationMs;
            t.NextStartMs = nextStart;
            t.NextGhostMs = nextGhost;
            t.NextCueInMs = b.CueInMs;
            t.NextIntroEndMs = b.Cues.IntroEndMs;
            t.NextCueOutMs = b.CueOutMs;
        }

        t.PlayheadMs = playhead;
        t.IsDucking = IsRecording && a is not null && fadeStart is not null && PreviousPositionMs is not null;
        t.CanMoveVoice = CanNudgeVoice();
        t.CanMoveNext = CanNudgeNext();

        RefreshOffsetTexts();
    }

    private void RefreshOffsetTexts()
    {
        if (Plan is not { } plan || !IsDone)
        {
            VoiceOffsetText = "";
            NextOffsetText = "";
            return;
        }
        if (_previous is { } a && plan.PreviousCues is { } pc)
        {
            int before = a.NextStartMs - (pc.SegueMs ?? a.NextStartMs);
            VoiceOffsetText = before > 0 ? $"voix {VoiceTrackFlow.Seconds(before)} avant l'enchaînement de A" : "voix à l'enchaînement de A";
        }
        else VoiceOffsetText = "";
        if (_next is not null)
        {
            int segue = plan.VoiceTrack.Cues.SegueMs ?? plan.VoiceTrack.CueOutMs;
            NextOffsetText = segue >= plan.VoiceTrack.CueOutMs ? "B part à la fin de la voix" : $"B part à {VoiceTrackFlow.Seconds(Math.Max(0, segue - plan.VoiceTrack.CueInMs))} de voix";
        }
        else NextOffsetText = "";
    }

    // ------------------------------------------------------------------
    // Libelles
    // ------------------------------------------------------------------

    /// <summary>
    /// Duree ecoulee d'une prise (compteur « voix », « prise ») : la duree du poste, « 0:08 » (regle T2 : la precision au dixieme est
    /// reservee au cue et au mix ; la position exacte se lit sur la ligne de temps).
    /// </summary>
    public static string Fmt(int ms) => TimeText.Duration(Math.Max(0, ms));

    /// <summary>Compte a rebours (« fin de A dans », « intro restante ») ecrit comme le reste d'un deck, sans signe : « 0:12 », « 7.9 » sous 10 s.</summary>
    public static string Countdown(int ms) => TimeText.Remaining(TimeSpan.FromMilliseconds(Math.Max(0, ms)), withSign: false);

    /// <summary>Code de la pastille de type (Wording.TypeCode) : MUS, JIN, PUB, INFO, VT, TAPIS, EXTR… — jamais « BED », « HOOK ».</summary>
    public static string KindLabel(ItemKind kind) => Wording.TypeCode(MediaRowViewModel.ToType(kind));

    /// <summary>Cle de pinceau du type (meme famille de couleurs que la playlist), resolue par la vue.</summary>
    public static string KindBrushKey(ItemKind kind) => kind switch
    {
        ItemKind.Music => "Brush.Type.Music",
        ItemKind.Ad => "Brush.Type.Ad",
        ItemKind.News => "Brush.Type.News",
        ItemKind.Voicetrack => "Brush.Type.Voicetrack",
        ItemKind.Bed or ItemKind.Stream => "Brush.Type.Bed",
        _ => "Brush.Type.Jingle",
    };
}
