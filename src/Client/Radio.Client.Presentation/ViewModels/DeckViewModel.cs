using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Contracts;
using Fmt = Radio.Client.Presentation.ViewModels.TimeText;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Callbacks d'un deck vers le ViewModel principal (aucune logique d'antenne ici).</summary>
public sealed record DeckActions(Action<DeckViewModel> Play, Action<DeckViewModel> Stop, Action<DeckViewModel> Fade, Action<DeckViewModel>? Pause = null, Action<DeckViewModel>? Pfl = null, Action<DeckViewModel, double>? Gain = null);

/// <summary>
/// Un player (deck) tel que vu par l'animateur : element, etat, compteurs, forme d'onde, niveaux, pause, PFL, fader.
/// Les commandes sont relayees au ViewModel principal ; les niveaux, l'heure et la forme d'onde sont poses par lui.
/// Tout ce que la carte affiche (badge, ton de couleur, temps, puces, sous-ligne) est calcule ici, sans framework d'interface, pour etre teste.
/// </summary>
public sealed partial class DeckViewModel : ObservableObject
{
    public const double LevelFloorDb = -60;
    /// <summary>Strictement sous 10 s le temps restant passe en avertissement (ambre), strictement sous 3 s en critique (rouge) : couleur fixe, jamais de clignotement.</summary>
    public static readonly TimeSpan WarningThreshold = TimeSpan.FromSeconds(10);
    public static readonly TimeSpan CriticalThreshold = TimeSpan.FromSeconds(3);
    private readonly DeckActions _actions;

    public DeckViewModel(string name, string hotkeyHint, Action<DeckViewModel> onPlay, Action<DeckViewModel> onStop, Action<DeckViewModel> onFade)
        : this(name, hotkeyHint, new DeckActions(onPlay, onStop, onFade)) { }

    public DeckViewModel(string name, string hotkeyHint, DeckActions actions)
    {
        Name = name;
        HotkeyHint = hotkeyHint;
        _actions = actions;
    }

    public string Name { get; }
    public string HotkeyHint { get; }

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasItem), nameof(Title), nameof(Artist), nameof(ItemLabel), nameof(TypeLabel), nameof(ItemType), nameof(ShowFader), nameof(DurationText), nameof(TimeText),
        nameof(RemainingText), nameof(RemainingTone), nameof(Remaining), nameof(Progress), nameof(EndTimeText), nameof(InfoText), nameof(ShowOutroChip), nameof(ShowSegueChip),
        nameof(ShowProgressBar), nameof(WaveformPlaceholder), nameof(StartText), nameof(HasStartText), nameof(IntroLengthText), nameof(HasIntroLength))]
    [NotifyCanExecuteChangedFor(nameof(PflCommand))]
    private PlaylistItemViewModel? _item;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsOnAir), nameof(IsReady), nameof(IsError), nameof(StateKind), nameof(StateTone), nameof(StateBadgeText), nameof(StateLabel), nameof(ShowPause),
        nameof(PlayLabel), nameof(TimeText), nameof(RemainingTone), nameof(BlockedText), nameof(HasBlockedText), nameof(InfoText), nameof(EndTimeText), nameof(PlayHintText),
        nameof(IsInIntro), nameof(ShowIntroChip), nameof(IntroCountdownText), nameof(IntroSecondsText), nameof(ShowOutroChip), nameof(ShowSegueChip), nameof(TimeCaption), nameof(StartText),
        nameof(HasStartText))]
    [NotifyCanExecuteChangedFor(nameof(PlayCommand), nameof(StopCommand), nameof(FadeCommand), nameof(PauseCommand), nameof(PflCommand))]
    private DeckState _state;

    /// <summary>Un seul player a l'antenne a la fois : PLAY est refuse tant que l'autre deck joue (pose par le ViewModel principal).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(BlockedText), nameof(HasBlockedText), nameof(InfoText), nameof(PlayHintText))]
    [NotifyCanExecuteChangedFor(nameof(PlayCommand))]
    private bool _isBlocked;

    /// <summary>Nom du deck qui tient l'antenne quand celui-ci est bloque.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(BlockedText), nameof(HasBlockedText), nameof(InfoText))]
    private string _blockedBy = "";

    /// <summary>
    /// AUTO verrouille le transport (pose par le ViewModel principal, complement ADR-0008 du 2026-10) : PLAY, PAUSE / REPRENDRE, FADE et STOP du
    /// deck sont desactives (style desactive du socle) avec la phrase du verrou en infobulle ; PFL reste actif.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(TransportToolTip))]
    [NotifyCanExecuteChangedFor(nameof(PlayCommand), nameof(StopCommand), nameof(FadeCommand), nameof(PauseCommand))]
    private bool _isTransportLocked;

    /// <summary>Le compte n'a pas le droit de piloter : la phrase qui le dit, null sinon. Les boutons de transport du deck se grisent, le son continue.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(TransportToolTip))]
    [NotifyCanExecuteChangedFor(nameof(PlayCommand), nameof(StopCommand), nameof(FadeCommand), nameof(PauseCommand))]
    private string? _rightRefusal;

    /// <summary>Infobulle des boutons de transport du deck : le droit manquant, la phrase du verrou en AUTO, aucune sinon.</summary>
    public string? TransportToolTip => RightRefusal ?? (IsTransportLocked ? TransportLock.Hint : null);

    /// <summary>Note d'exclusivite, en texte attenue sous le temps du deck pret (jamais en couleur d'alerte : ce n'est pas une alarme).</summary>
    public string BlockedText => IsBlocked && IsReady ? $"attend la fin du deck {BlockedBy}" : "";
    public bool HasBlockedText => BlockedText.Length > 0;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(Progress), nameof(Remaining), nameof(RemainingText), nameof(RemainingTone), nameof(TimeText), nameof(IntroRemaining), nameof(IntroSecondsText),
        nameof(IsInIntro), nameof(ShowIntroChip), nameof(IntroCountdownText), nameof(PositionText), nameof(PlayheadMs), nameof(IntroLabel), nameof(NextIntroPoint), nameof(EndTimeText),
        nameof(InfoText), nameof(ShowOutroChip), nameof(ShowSegueChip))]
    private TimeSpan _position;

    /// <summary>Heure courante, posee a chaque tic par le ViewModel principal : sert a projeter l'heure de fin de l'element a l'antenne.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(EndTimeText), nameof(InfoText), nameof(StartText), nameof(HasStartText))]
    private DateTime _now;

    public bool HasItem => Item is not null;
    public string Title => Item?.Title ?? "—";
    public string Artist => Item?.Artist ?? "";
    /// <summary>Nom complet de l'element charge (« Artiste — Titre ») : infobulle du titre, jamais coupe.</summary>
    public string ItemLabel => Item?.ItemLabel ?? "";
    public string TypeLabel => Item?.TypeLabel ?? "";
    public ItemType? ItemType => Item?.Type;
    public bool IsOnAir => State is DeckState.Playing or DeckState.Fading;
    public bool IsReady => State == DeckState.Ready;
    public bool IsError => State == DeckState.Error;

    // ------------------------------------------------------------------ etat visuel : un badge ecrit, un ton de couleur

    /// <summary>Etat de la carte : l'etat moteur croise avec la pause (un deck a l'antenne en pause est « Paused »).</summary>
    public DeckVisualState StateKind => State switch
    {
        DeckState.Playing or DeckState.Fading when IsPaused => DeckVisualState.Paused,
        DeckState.Playing => DeckVisualState.OnAir,
        DeckState.Fading => DeckVisualState.Fading,
        DeckState.Ready => DeckVisualState.Ready,
        DeckState.Loading => DeckVisualState.Loading,
        DeckState.Error => DeckVisualState.Error,
        _ => DeckVisualState.Empty,
    };

    /// <summary>Famille de couleur de la carte (cles Brush.Deck.*) : rouge a l'antenne, vert pret, ambre pause / fondu, rouge sombre erreur, gris vide.</summary>
    public string StateTone => StateKind switch
    {
        DeckVisualState.OnAir => "OnAir",
        DeckVisualState.Ready => "Ready",
        DeckVisualState.Paused or DeckVisualState.Fading => "Paused",
        DeckVisualState.Error => "Error",
        _ => "Empty",
    };

    /// <summary>Badge d'etat, toujours ecrit (la couleur ne porte jamais seule l'information).</summary>
    public string StateBadgeText => StateKind switch
    {
        DeckVisualState.OnAir => "ON AIR",
        DeckVisualState.Paused => "PAUSE",
        DeckVisualState.Fading => "FONDU",
        DeckVisualState.Ready => "PRÊT",
        DeckVisualState.Loading => "CHARGEMENT",
        DeckVisualState.Error => "ERREUR",
        _ => "VIDE",
    };

    public string StateLabel => StateBadgeText;

    // ------------------------------------------------------------------ temps : une seule taille, un seul format sur les deux decks

    public double Progress => Item is null || Item.Duration <= TimeSpan.Zero ? 0 : Math.Clamp(Position / Item.Duration, 0, 1);
    public TimeSpan Remaining => Item is null ? TimeSpan.Zero : Item.Duration - Position;
    /// <summary>Temps restant signe : « −3:26 », dixiemes seulement sous 10 s (« −7.9 »).</summary>
    public string RemainingText => Item is null ? "" : Fmt.Remaining(Remaining);
    /// <summary>Duree totale de l'element charge, format court (« 3:31 »).</summary>
    public string DurationText => Item is null ? "" : Fmt.Duration(Item.Duration);
    /// <summary>Ce que le grand compteur affiche : le reste a l'antenne (pause et fondu compris), la duree sinon.</summary>
    public string TimeText => IsOnAir ? RemainingText : DurationText;
    /// <summary>Couleur du compteur a l'antenne : Normal, Warning (sous 10 s, ambre, quand les dixiemes apparaissent), Critical (sous 3 s, rouge) ; fixe, sans clignotement.</summary>
    public string RemainingTone => !IsOnAir || Item is null ? "Normal" : Remaining < CriticalThreshold ? "Critical" : Remaining < WarningThreshold ? "Warning" : "Normal";
    /// <summary>Heure de fin projetee de l'element a l'antenne (« fin 13:47:12 ») ; vide hors antenne ou tant que l'heure n'est pas connue.</summary>
    public string EndTimeText => IsOnAir && Item is not null && Now != default ? "fin " + Fmt.TimeOfDay(Now + Remaining) : "";
    /// <summary>Sous-ligne du compteur : heure de fin a l'antenne, note d'exclusivite sur le deck pret, cause de l'erreur sinon.</summary>
    public string InfoText => IsOnAir ? EndTimeText : IsError ? "fichier introuvable" : BlockedText;
    public string PositionText => Fmt.Duration(Position);
    /// <summary>Ce que dit le grand compteur : « RESTE » a l'antenne (pause et fondu compris), « DURÉE » sinon.</summary>
    public string TimeCaption => IsOnAir ? "RESTE" : "DURÉE";
    /// <summary>
    /// Heure de depart prevue de l'element charge (« 13:50:21 », backtiming de la playlist compris), tant qu'il n'est pas a l'antenne : ce que
    /// montrait le bloc SUIVANT de l'ecran Antenne. Vide a l'antenne, sans element ou sans heure connue.
    /// </summary>
    public string StartText => IsOnAir || Item is null || Item.ScheduledAt == default ? "" : Fmt.TimeOfDay(Item.ScheduledAt);
    public bool HasStartText => StartText.Length > 0;
    /// <summary>Duree de l'intro de l'element charge (« 0:15 ») : le temps de parole au depart ; vide sans intro.</summary>
    public string IntroLengthText => Item?.IntroText ?? "";
    public bool HasIntroLength => IntroLengthText.Length > 0;

    // ------------------------------------------------------------------ puces vivantes : intro (compte a rebours), outro, segue

    /// <summary>Points de parole de l'intro (ms depuis le cue-in), poses par SetCues ; a defaut, l'intro unique de la ligne.</summary>
    public int[] IntroPointsMs { get; private set; } = Array.Empty<int>();
    /// <summary>Prochain point d'intro apres la position courante (Intro 1, puis 2, puis 3) ; null quand l'intro est passee.</summary>
    public TimeSpan? NextIntroPoint
    {
        get
        {
            if (Item is null) return null;
            if (IntroPointsMs.Length == 0) return Item.Intro > TimeSpan.Zero && Position < Item.Intro ? Item.Intro : null;
            double pos = Position.TotalMilliseconds;
            foreach (var p in IntroPointsMs) if (p > pos) return TimeSpan.FromMilliseconds(p);
            return null;
        }
    }
    public int IntroPointIndex => IntroPointsMs.Length == 0 ? 1 : Math.Min(IntroPointsMs.Length, Array.FindIndex(IntroPointsMs, p => p > Position.TotalMilliseconds) + 1);
    public TimeSpan IntroRemaining => NextIntroPoint is { } n ? n - Position : TimeSpan.Zero;
    public bool IsInIntro => IsOnAir && !IsPaused && NextIntroPoint is not null;
    public string IntroLabel => IntroPointsMs.Length > 1 ? $"INTRO {IntroPointIndex}" : "INTRO";
    /// <summary>Secondes d'intro restantes, arrondies au superieur (compte a rebours de parole) ; vide hors intro.</summary>
    public string IntroSecondsText => IsInIntro ? Math.Ceiling(IntroRemaining.TotalSeconds).ToString("0") : "";
    /// <summary>La puce INTRO n'existe que pendant l'intro : rien avant, rien apres.</summary>
    public bool ShowIntroChip => IsInIntro;
    /// <summary>« INTRO 0:07 » (ou « INTRO 2 0:03 » avec plusieurs points de parole), decompte au superieur.</summary>
    public string IntroCountdownText => IsInIntro ? IntroLabel + " " + Fmt.Countdown(IntroRemaining) : "";

    /// <summary>Debut d'outro en ms fichier : marqueur du serveur, sinon la duree d'outro de la ligne comptee depuis le cue-out.</summary>
    private int? OutroStartFileMs => OutroStartMs ?? (CueOutMs > 0 && Item is { Outro: var o } && o > TimeSpan.Zero ? CueOutMs - (int)o.TotalMilliseconds : null);
    /// <summary>Le point de segue est passe : le suivant peut (ou va) demarrer.</summary>
    public bool ShowSegueChip => IsOnAir && Item is not null && SegueMs is { } s && PlayheadMs >= s;
    /// <summary>Dans l'outro (avant le segue) : on peut parler par-dessus la fin.</summary>
    public bool ShowOutroChip => IsOnAir && Item is not null && !ShowSegueChip && OutroStartFileMs is { } o && PlayheadMs >= o;

    // ------------------------------------------------------------------ pause

    /// <summary>Antenne en pause (pose par le ViewModel principal) : le badge du deck a l'antenne devient PAUSE.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(StateKind), nameof(StateTone), nameof(StateBadgeText), nameof(StateLabel), nameof(IsInIntro), nameof(ShowIntroChip), nameof(IntroCountdownText),
        nameof(IntroSecondsText), nameof(PauseLabel))]
    private bool _isPaused;

    public bool ShowPause => IsOnAir && _actions.Pause is not null;
    public string PauseLabel => IsPaused ? "REPRENDRE" : "PAUSE";
    /// <summary>PLAY, ou « LIRE QUAND MÊME » (inactif) quand le fichier manque : le bouton dit pourquoi il ne part pas.</summary>
    public string PlayLabel => IsError ? "LIRE QUAND MÊME" : "PLAY";

    // ------------------------------------------------------------------ raccourcis ecrits sur les boutons (poses par le ViewModel principal ; vide = pas de rappel)

    [ObservableProperty][NotifyPropertyChangedFor(nameof(PlayHintText))] private string _playHint = "";
    [ObservableProperty] private string _fadeHint = "";
    [ObservableProperty] private string _stopHint = "";

    /// <summary>Le rappel de PLAY n'apparait que quand la touche ferait la meme chose que le bouton : deck pret et non bloque.</summary>
    public string PlayHintText => IsReady && !IsBlocked ? PlayHint : "";

    // ------------------------------------------------------------------ PFL de deck (allume tant que la pre-ecoute de cet element tourne)

    [ObservableProperty] private bool _isPflPlaying;

    // ------------------------------------------------------------------ niveaux (dBFS ; LevelFloorDb = silence)

    [ObservableProperty] private double _peakLeftDb = LevelFloorDb;
    [ObservableProperty] private double _peakRightDb = LevelFloorDb;
    [ObservableProperty] private double _rmsLeftDb = LevelFloorDb;
    [ObservableProperty] private double _rmsRightDb = LevelFloorDb;

    public void SetLevels(double peakL, double peakR, double rmsL, double rmsR)
    {
        PeakLeftDb = Clamp(peakL); PeakRightDb = Clamp(peakR); RmsLeftDb = Clamp(rmsL); RmsRightDb = Clamp(rmsR);
    }

    public void ClearLevels() => SetLevels(LevelFloorDb, LevelFloorDb, LevelFloorDb, LevelFloorDb);

    private static double Clamp(double db) => double.IsFinite(db) ? Math.Max(LevelFloorDb, Math.Min(6, db)) : LevelFloorDb;

    // ------------------------------------------------------------------ forme d'onde (pics du media, marqueurs effectifs)

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasWaveform), nameof(ShowProgressBar), nameof(WaveformPlaceholder))] private byte[]? _waveformPeaks;
    [ObservableProperty] private int _waveformMsPerColumn = 20;
    [ObservableProperty] private int _waveformDurationMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ViewLengthMs), nameof(PlayheadMs), nameof(ShowOutroChip), nameof(ShowSegueChip))] private int _cueInMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ViewLengthMs), nameof(ShowOutroChip))] private int _cueOutMs;
    [ObservableProperty] private int? _introEndMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowOutroChip))] private int? _outroStartMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowOutroChip), nameof(ShowSegueChip))] private int? _segueMs;

    public bool HasWaveform => WaveformPeaks is { Length: > 0 };
    /// <summary>Element charge mais jamais analyse : barre de progression simple a la place de l'onde.</summary>
    public bool ShowProgressBar => HasItem && !HasWaveform;
    /// <summary>Texte de la zone d'onde quand il n'y a pas d'onde a dessiner.</summary>
    public string WaveformPlaceholder => HasItem ? "forme d'onde non disponible (élément non analysé)" : "aucun élément chargé";
    public int ViewLengthMs => Math.Max(1000, CueOutMs - CueInMs);
    /// <summary>Tete de lecture en ms fichier : position d'antenne + cue-in.</summary>
    public int PlayheadMs => CueInMs + (int)Position.TotalMilliseconds;

    /// <summary>Pose la forme d'onde et les marqueurs d'un element (null = rien de connu).</summary>
    public void SetCues(MediaCueDto? cue)
    {
        if (cue is null) { WaveformPeaks = null; WaveformDurationMs = 0; CueInMs = 0; CueOutMs = Item is null ? 0 : (int)Item.Duration.TotalMilliseconds; IntroEndMs = null; OutroStartMs = null; SegueMs = null; IntroPointsMs = Array.Empty<int>(); NotifyIntroChanged(); return; }
        var e = cue.Effective;
        IntroPointsMs = CueRules.IntroPointsFromCueIn(e);
        NotifyIntroChanged();
        WaveformPeaks = cue.Waveform?.Peaks;
        WaveformMsPerColumn = cue.Waveform?.MsPerColumn ?? 20;
        WaveformDurationMs = cue.Waveform?.DurationMs ?? cue.DurationMs;
        CueInMs = e.CueInMs;
        CueOutMs = e.CueOutMs ?? cue.DurationMs;
        IntroEndMs = e.IntroEndMs;
        OutroStartMs = e.OutroStartMs;
        SegueMs = e.SegueMs;
    }

    private void NotifyIntroChanged()
    {
        OnPropertyChanged(nameof(IntroLabel));
        OnPropertyChanged(nameof(IsInIntro));
        OnPropertyChanged(nameof(IntroSecondsText));
        OnPropertyChanged(nameof(ShowIntroChip));
        OnPropertyChanged(nameof(IntroCountdownText));
    }

    // ------------------------------------------------------------------ fader (studio local seulement)

    /// <summary>Le fader agit : pose par le ViewModel principal selon le controleur d'antenne.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowFader))] private bool _faderEnabled;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GainText))] private double _gainDb;

    public bool ShowFader => FaderEnabled && HasItem;
    public string GainText => GainDb <= -60 ? "−∞ dB" : GainDb.ToString("+0.0;-0.0;0.0") + " dB";

    partial void OnGainDbChanged(double value) => _actions.Gain?.Invoke(this, value);

    /// <summary>Remise a 0 dB (nouvel element) sans renvoyer la commande.</summary>
    public void ResetGain() { if (GainDb != 0) { GainDb = 0; } }

    // ------------------------------------------------------------------ commandes

    private bool CanPlay() => State == DeckState.Ready && !IsBlocked && !IsTransportLocked && RightRefusal is null;
    private bool CanStopOrFade() => IsOnAir && !IsTransportLocked && RightRefusal is null;
    private bool CanPause() => IsOnAir && _actions.Pause is not null && !IsTransportLocked && RightRefusal is null;
    private bool CanPfl() => _actions.Pfl is not null && Item is not null && !IsOnAir;

    [RelayCommand(CanExecute = nameof(CanPlay))]
    private void Play() => _actions.Play(this);

    [RelayCommand(CanExecute = nameof(CanStopOrFade))]
    private void Stop() => _actions.Stop(this);

    [RelayCommand(CanExecute = nameof(CanStopOrFade))]
    private void Fade() => _actions.Fade(this);

    [RelayCommand(CanExecute = nameof(CanPause))]
    private void Pause() => _actions.Pause?.Invoke(this);

    [RelayCommand(CanExecute = nameof(CanPfl))]
    private void Pfl() => _actions.Pfl?.Invoke(this);
}
