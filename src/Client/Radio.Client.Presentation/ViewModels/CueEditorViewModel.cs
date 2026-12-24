using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

public enum CueMarker { CueIn, IntroEnd, Intro2, Intro3, HookIn, HookOut, LoopIn, LoopOut, OutroStart, Segue, Anchor, CueOut }

/// <summary>
/// Etat du transport de pre-ecoute, ecrit noir sur blanc pour la vue : le fichier se telecharge (transport grise, « Telechargement du
/// fichier… »), pret, en lecture, ou indisponible avec la raison (fichier absent sur ce poste, pas de bus PFL, aucun element).
/// </summary>
public enum CueTransportState { Downloading, Ready, Playing, Unavailable }

/// <summary>Un raccourci de l'editeur (geste ecrit comme sur le bouton, description) : sert au panneau d'aide et aux tests.</summary>
public sealed record KeyHint(string Gesture, string Description);

/// <summary>
/// Editeur de cue : marqueurs en millisecondes, forme d'onde, pre-ecoute, zoom, curseur clavier, annulation pas a pas. Sans dependance a un framework d'interface.
/// Les valeurs affichees sont les valeurs effectives ; un marqueur "manuel" surcharge l'automatique et peut y revenir.
/// Tout geste passe par une commande ou par <see cref="HandleKey"/> (la fenetre traduit les touches en gestes texte).
/// Vumetre de la pre-ecoute (<see cref="Meter"/>). Jetable : la fenetre le libere a sa fermeture (pre-ecoute arretee, horloge lachee).
/// </summary>
public sealed partial class CueEditorViewModel : ObservableObject, IDisposable
{
    private readonly ICueStore _store;
    private readonly ICueAudition _audition;
    private readonly IUiClock _clock;
    private bool _disposed;
    private const int SeguePreviewMs = 5000;
    private const int EndingPreviewMs = 3000;
    private const int MaxUndo = 200;
    /// <summary>Pas du curseur au clavier, les memes que les poignees du mix (regle T6) : ← 100 ms, Maj+← ×10, Ctrl+← ÷10.</summary>
    public const int CursorStepMs = 100, CursorBigStepMs = 1000, CursorFineStepMs = 10;

    public CueEditorViewModel(ICueStore store, ICueAudition audition, IUiClock clock)
    {
        _store = store;
        _audition = audition;
        _clock = clock;
        clock.Tick += OnTick;
        MarkerRows = Enum.GetValues<CueMarker>().Select(m => new MarkerRowViewModel(this, m)).ToList();
        MainMarkers = new[] { CueMarker.CueIn, CueMarker.IntroEnd, CueMarker.OutroStart, CueMarker.Segue, CueMarker.CueOut }.Select(m => MarkerRows.First(r => r.Marker == m)).ToList();
        _keys = BuildKeyMap();
        Shortcuts = _keys.Select(k => new KeyHint(k.Key, k.Value.Description)).ToList();
    }

    /// <summary>La vue doit fermer la fenetre (apres Echap, Entree ou FERMER). La pre-ecoute est deja arretee.</summary>
    public event Action? CloseRequested;

    /// <summary>Vumetre de la pre-ecoute (player PFL de l'editeur).</summary>
    public AuditionMeterViewModel Meter { get; } = new();

    // ------------------------------------------------------------------
    // Element charge
    // ------------------------------------------------------------------

    [ObservableProperty] private MediaCueDto? _item;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(WindowTitle), nameof(HeaderText))] private string _title = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(WindowTitle), nameof(HeaderText))] private string _artist = "";
    [ObservableProperty] private string _filePath = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DurationText))] private int _durationMs;
    [ObservableProperty] private byte[]? _peaks;
    [ObservableProperty] private int _msPerColumn = 20;
    [ObservableProperty] private string _loudnessText = "";
    [ObservableProperty] private string _replayGainText = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FooterText))] private string _status = "";
    [ObservableProperty] private bool _isBusy;
    /// <summary>Statut du pied : les erreurs de coherence (badge ambre) tant qu'il y en a, sinon la derniere information.</summary>
    public string FooterText => HasErrors ? ErrorsText : Status;
    /// <summary>Ancienne bulle d'aide (refonte 2026-10 : l'aide est la fenetre F1 du poste) ; gardee pour la regle des touches.</summary>
    [ObservableProperty] private bool _showShortcuts;
    /// <summary>Volet « Avance » : table complete des marqueurs, hook, boucle, mesures. Replie par defaut, memorise par poste par la fenetre.</summary>
    [ObservableProperty] private bool _showAdvanced;

    /// <summary>Forme d'onde normalisee au pic du fichier (defaut) ou a l'echelle 1:1 ; affichage seulement, memorise par poste.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(WaveScaleText), nameof(WaveToolTip))] private bool _waveNormalized = true;
    public string WaveScaleText => WaveNormalized ? "vue normalisée : le pic du fichier occupe toute la hauteur" : "échelle 1:1 : la pleine hauteur est le niveau maximal";
    public string WaveToolTip => $"Clic = curseur (en lecture, la pré-écoute saute là) · glisser = parcourir · glisser un drapeau = déplacer le marqueur · molette = défiler · {ShortcutCatalog.DisplayText("Ctrl+molette")} = zoom · bande du haut = vue d'ensemble.\n"
        + "Zones : intro (cyan), extrait (rose), boucle (gris), outro (violet), enchaînement → fin (ambre), rampe = fondu de sortie, sombre = avant le début et après la fin.\n"
        + "Onde : " + WaveScaleText + " (réglage dans « Avancé »).";

    // ------------------------------------------------------------------
    // Etat du transport (telechargement / pret / lecture / indisponible)
    // ------------------------------------------------------------------

    private bool _downloading;
    private bool _fileReady;

    /// <summary>Pre-ecoute possible : bus PFL disponible et fichier lisible sur ce poste (verifie au chargement).</summary>
    public bool CanAudition => _audition.IsAvailable && _fileReady;

    public CueTransportState TransportState => _downloading ? CueTransportState.Downloading : !CanAudition ? CueTransportState.Unavailable : IsPlaying ? CueTransportState.Playing : CueTransportState.Ready;
    public bool IsDownloading => _downloading;
    /// <summary>Les boutons de transport repondent (pret ou en lecture).</summary>
    public bool IsTransportEnabled => TransportState is CueTransportState.Ready or CueTransportState.Playing;
    /// <summary>Pourquoi la pre-ecoute est indisponible ; vide quand elle l'est.</summary>
    public string UnavailableReason => CanAudition ? "" : !_audition.IsAvailable ? "pas de sortie PFL sur ce poste" : Item is null ? "aucun élément chargé" : "fichier absent sur ce poste";
    /// <summary>Phrase du transport quand il ne peut pas jouer ; vide sinon (rien n'est ecrit quand tout va bien).</summary>
    public string TransportText => TransportState switch
    {
        CueTransportState.Downloading => "Téléchargement du fichier…",
        CueTransportState.Unavailable => "Pré-écoute indisponible : " + UnavailableReason,
        _ => "",
    };

    private void NotifyTransport()
    {
        OnPropertyChanged(nameof(CanAudition));
        OnPropertyChanged(nameof(TransportState));
        OnPropertyChanged(nameof(IsDownloading));
        OnPropertyChanged(nameof(IsTransportEnabled));
        OnPropertyChanged(nameof(UnavailableReason));
        OnPropertyChanged(nameof(TransportText));
    }

    /// <summary>Titre de fenetre : « ● » devant tant que des marqueurs ne sont pas enregistres.</summary>
    public string WindowTitle => (IsDirty ? "● " : "") + "Éditeur de cue" + (Title.Length > 0 || Artist.Length > 0 ? " — " + TimeText.ItemLabel(Artist, Title) : "");
    /// <summary>Ligne de titre de l'editeur : « Artiste — Titre » (le titre seul sans artiste, l'editeur seul sans element).</summary>
    public string HeaderText => Title.Length > 0 || Artist.Length > 0 ? TimeText.ItemLabel(Artist, Title) : "Éditeur de cue";

    // Marqueurs effectifs (ms). Intro / outro / segue peuvent etre absents.
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CueInText), nameof(EffectiveLengthText), nameof(AirLengthText), nameof(IntroLengthText))] private int _cueInMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CueOutText), nameof(EffectiveLengthText), nameof(AirLengthText), nameof(RemainingText))] private int _cueOutMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IntroEndText), nameof(IntroLengthText))] private int? _introEndMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(OutroStartText))] private int? _outroStartMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SegueText), nameof(AirLengthText), nameof(FadeOutText))] private int? _segueMs;
    [ObservableProperty] private int? _fadeInMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(FadeOutText), nameof(FadeOutShortText))] private int? _fadeOutMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GainText))] private double _gainDb;

    // Marqueurs etendus (contrat 1.1)
    [ObservableProperty] private int? _intro2Ms;
    [ObservableProperty] private int? _intro3Ms;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HookText))] private int? _hookInMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HookText))] private int? _hookOutMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HookText))] private int? _hookFadeMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(LoopText))] private int? _loopInMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(LoopText))] private int? _loopOutMs;
    [ObservableProperty] private int? _anchorMs;
    private readonly HashSet<CueMarker> _manualExtended = new();

    /// <summary>Une ligne par marqueur : libelle, valeur, origine, boutons. Construite une fois, rafraichie a chaque changement.</summary>
    public IReadOnlyList<MarkerRowViewModel> MarkerRows { get; }

    /// <summary>Les cinq boutons de la rangee principale, dans l'ordre d'antenne : IN, INTRO, OUTRO, SEGUE, OUT (memes lignes que <see cref="MarkerRows"/>).</summary>
    public IReadOnlyList<MarkerRowViewModel> MainMarkers { get; }

    /// <summary>Tous les raccourcis effectifs, dans l'ordre du tableau d'aide.</summary>
    public IReadOnlyList<KeyHint> Shortcuts { get; }

    public string HookText => HookInMs is { } hi && HookOutMs is { } ho ? $"{Fmt(hi)} → {Fmt(ho)} ({TimeText.Seconds(ho - hi)}, fondu {TimeText.Seconds(HookFadeMs ?? 0)})" : "aucun extrait";
    public string LoopText => LoopInMs is { } li && LoopOutMs is { } lo ? $"{Fmt(li)} → {Fmt(lo)} ({TimeText.Seconds(lo - li)})" : "pas de boucle";
    /// <summary>Sans enchainement, le moteur ne joue pas le fondu de sortie (le titre va jusqu'a sa fin) : le texte le dit au lieu de promettre un fondu.</summary>
    public string FadeOutText => SegueMs is null ? "pas d'enchaînement : le titre va jusqu'à sa fin, sans fondu de sortie"
        : FadeOutMs is { } f && f > 0 ? $"fondu de {TimeText.Seconds(f)} après l'enchaînement" : "aucun fondu : arrêt net à l'enchaînement";
    /// <summary>Segments du fondu de sortie (ms) : la valeur n'est ecrite a cote que si elle n'en est pas un (« 2,5 s » apres F).</summary>
    public static readonly IReadOnlyList<int> FadeOutSegments = new[] { 0, 1000, 2000, 3000, 5000 };
    /// <summary>Valeur du fondu hors segments (« 2,5 s ») ; vide quand un segment est enfonce (la valeur s'y lit deja).</summary>
    public string FadeOutShortText => FadeOutSegments.Contains(FadeOutMs ?? 0) ? "" : TimeText.Seconds(FadeOutMs ?? 0);
    public string GainText => Decibels(GainDb) + (GainIsManual ? " (manuel)" : "");

    /// <summary>Decibels avec signe et virgule : « +4,2 dB », « −1,5 dB », « 0,0 dB ».</summary>
    public static string Decibels(double db)
    {
        double r = Math.Round(db, 1, MidpointRounding.AwayFromZero);
        string sign = r > 0 ? "+" : r < 0 ? TimeText.Minus : "";
        return sign + Math.Abs(r).ToString("0.0", System.Globalization.CultureInfo.GetCultureInfo("fr-FR")) + " dB";
    }

    // Origine de chaque marqueur (surcharge manuelle ou valeur automatique)
    [ObservableProperty] private bool _cueInIsManual;
    [ObservableProperty] private bool _cueOutIsManual;
    [ObservableProperty] private bool _introIsManual;
    [ObservableProperty] private bool _outroIsManual;
    [ObservableProperty] private bool _segueIsManual;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(GainText))] private bool _gainIsManual;

    // « Aucun » (contrat 1.37) : fin d'intro, outro, enchainement supprimes pour de bon, meme quand l'analyse en propose un.
    [ObservableProperty] private bool _introIsNone;
    [ObservableProperty] private bool _outroIsNone;
    [ObservableProperty] private bool _segueIsNone;
    // « Revenir a l'automatique » demande dans cette session : le drapeau part a faux. Sans geste, il part a null (inchange) : un marqueur que personne
    // n'a touche ne change jamais d'etat, ni dans la fiche (serveur 1.37 : null = inchange) ni sur une ligne (PlaylistLineCueStore garde sa valeur).
    private bool _introBackToAuto, _outroBackToAuto, _segueBackToAuto;

    private void SetBackToAuto(CueMarker marker, bool value)
    {
        switch (marker)
        {
            case CueMarker.IntroEnd: _introBackToAuto = value; break;
            case CueMarker.OutroStart: _outroBackToAuto = value; break;
            case CueMarker.Segue: _segueBackToAuto = value; break;
        }
    }

    /// <summary>Drapeau « aucun » a envoyer : vrai si supprime ici ou deja supprime, faux si ramene a l'automatique ici, null sinon (inchange).</summary>
    private static bool? NoneFlag(bool isNone, bool backToAuto) => isNone ? true : backToAuto ? false : null;

    /// <summary>Seuls la fin d'intro, l'outro et l'enchainement peuvent valoir « aucun » ; jamais le debut ni la fin.</summary>
    public static bool CanBeNone(CueMarker marker) => marker is CueMarker.IntroEnd or CueMarker.OutroStart or CueMarker.Segue;

    /// <summary>Pourquoi « Supprimer » n'est pas offert (serveur de moins de 1.37) ; null quand il l'est.</summary>
    public string? NoneUnavailableReason => _store.NoneUnavailableReason;

    /// <summary>Le marqueur est supprime (« aucun ») : absent meme si l'analyse en propose un.</summary>
    public bool IsNone(CueMarker marker) => marker switch
    {
        CueMarker.IntroEnd => IntroIsNone,
        CueMarker.OutroStart => OutroIsNone,
        CueMarker.Segue => SegueIsNone,
        _ => false,
    };

    private void SetNone(CueMarker marker, bool value)
    {
        switch (marker)
        {
            case CueMarker.IntroEnd: IntroIsNone = value; break;
            case CueMarker.OutroStart: OutroIsNone = value; break;
            case CueMarker.Segue: SegueIsNone = value; break;
        }
    }

    [ObservableProperty]
    [NotifyCanExecuteChangedFor(nameof(NudgeCommand), nameof(SetAtPlayheadCommand), nameof(ResetSelectedCommand), nameof(PlayFromSelectedCommand))]
    [NotifyPropertyChangedFor(nameof(SelectedMarkerLabel))]
    private CueMarker _selectedMarker = CueMarker.CueIn;

    public string SelectedMarkerLabel => MarkerRows.First(r => r.Marker == SelectedMarker).Label;

    [ObservableProperty][NotifyPropertyChangedFor(nameof(PlayheadText), nameof(TransportPositionText), nameof(RemainingText))] private int _playheadMs;
    [ObservableProperty] private bool _isPlaying;
    /// <summary>Position ou la derniere lecture a demarre : ⏹ y ramene le curseur.</summary>
    private int _playStartMs;

    partial void OnIsPlayingChanged(bool value) => NotifyTransport();

    // Zoom : fenetre visible [ViewStartMs, ViewStartMs + ViewLengthMs]
    [ObservableProperty] private int _viewStartMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ZoomText))] private int _viewLengthMs;
    public string ZoomText => DurationMs > 0 && ViewLengthMs > 0 && ViewLengthMs < DurationMs
        ? $"zoom ×{(DurationMs / (double)ViewLengthMs).ToString("0.#", System.Globalization.CultureInfo.GetCultureInfo("fr-FR"))} · {CueTime.FormatShort(ViewLengthMs)} visibles" : "tout le fichier";

    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertAllCommand), nameof(SaveAndCloseCommand))][NotifyPropertyChangedFor(nameof(WindowTitle))] private bool _isDirty;
    /// <summary>Messages bruts de <see cref="CueRules"/> (analyses par <see cref="MarkersOf"/>) ; l'ecran lit <see cref="ErrorsText"/>, traduit dans le vocabulaire du poste.</summary>
    public List<string> Errors { get; private set; } = new();
    public bool HasErrors => Errors.Count > 0;
    public string ErrorsText => string.Join(" ", Errors.Select(Say));

    /// <summary>
    /// Un message de <see cref="CueRules"/> (contrat partage, sans accents, vocabulaire « cue-in / segue / hook ») ecrit dans le vocabulaire
    /// du poste (glossaire docs/ux/vocabulaire.md : debut, fin, enchainement, extrait). Un message inconnu est rendu tel quel.
    /// </summary>
    public static string Say(string error) => error switch
    {
        "Le cue-in ne peut pas etre negatif." => "Le début ne peut pas être négatif.",
        "Le cue-out depasse la fin du fichier." => "La fin dépasse la fin du fichier.",
        "Le cue-out doit etre apres le cue-in." => "La fin doit être après le début.",
        "La fin d'intro doit etre entre le cue-in et le cue-out." => "La fin d'intro doit être entre le début et la fin.",
        "Le point de segue doit etre entre le cue-in et le cue-out." => "L'enchaînement doit être entre le début et la fin.",
        "Le debut d'outro doit etre entre le cue-in et le cue-out." => "L'outro doit commencer entre le début et la fin.",
        "La fin d'intro doit preceder le segue." => "La fin d'intro doit précéder l'enchaînement.",
        "Le fondu d'entree doit etre entre 0 et 30 s." => "Le fondu d'entrée doit durer de 0 à 30 s.",
        "Le fondu de sortie doit etre entre 0 et 30 s." => "Le fondu de sortie doit durer de 0 à 30 s.",
        "Le gain doit etre entre -30 et +20 dB." => "Le gain doit être entre −30 et +20 dB.",
        "Intro 2 doit suivre la fin d'intro et preceder le cue-out." => "Intro 2 doit suivre la fin d'intro et précéder la fin.",
        "Intro 3 doit suivre Intro 2 et preceder le cue-out." => "Intro 3 doit suivre Intro 2 et précéder la fin.",
        "Le debut du hook doit etre entre le cue-in et le cue-out." => "Le début d'extrait doit être entre le début et la fin.",
        "La fin du hook doit suivre son debut et preceder le cue-out." => "La fin d'extrait doit suivre son début et précéder la fin.",
        "Le fondu du hook doit etre entre 0 et 30 s." => "Le fondu de l'extrait doit durer de 0 à 30 s.",
        "Le hook demande un debut et une fin." => "L'extrait demande un début et une fin.",
        "Le debut de boucle doit etre entre le cue-in et le cue-out." => "Le début de boucle doit être entre le début et la fin.",
        "La fin de boucle doit suivre son debut d'au moins 100 ms et preceder le cue-out." => "La fin de boucle doit suivre son début d'au moins 100 ms et précéder la fin.",
        "La boucle demande un debut et une fin." => "La boucle demande un début et une fin.",
        "L'ancre doit etre entre le cue-in et le cue-out." => "L'ancre doit être entre le début et la fin.",
        _ => error,
    };

    public string CueInText => Fmt(CueInMs);
    public string CueOutText => Fmt(CueOutMs);
    public string IntroEndText => IntroEndMs is { } i ? Fmt(i) : "—";
    public string IntroLengthText => IntroEndMs is { } i ? Fmt(Math.Max(0, i - CueInMs)) : "—";
    public string OutroStartText => OutroStartMs is { } o ? Fmt(o) : "—";
    public string SegueText => SegueMs is { } s ? Fmt(s) : "—";
    /// <summary>Duree d'antenne : du debut a l'enchainement (ou a la fin sans enchainement), la mesure du moteur et du generateur.</summary>
    public string AirLengthText => Fmt(Radio.Automation.AirTime.LineMs(ItemKind.Music, null, CurrentEffective(), CueOutMs));
    /// <summary>Duree effective jouee : du debut a la fin (libellee dans la ligne de titre).</summary>
    public string EffectiveLengthText => CueTime.Format(Math.Max(0, CueOutMs - CueInMs));
    public string DurationText => CueTime.Format(DurationMs);
    public string PlayheadText => CueTime.Format(PlayheadMs);
    /// <summary>Position du transport en gros mono, meme format que les marqueurs : « 0:12.34 ».</summary>
    public string TransportPositionText => Fmt(PlayheadMs);
    /// <summary>Reste jusqu'a la fin, ecrit comme sur le deck : « −2:41 », dixiemes sous 10 s (« −7.9 ») ; jamais negatif.</summary>
    public string RemainingText => TimeText.Remaining(TimeSpan.FromMilliseconds(Math.Max(0, CueOutMs - PlayheadMs)));

    /// <summary>Le format unique du cue (<see cref="CueTime.Format"/>) : « 0:00.18 ».</summary>
    public static string Fmt(int ms) => CueTime.Format(ms);

    // ------------------------------------------------------------------
    // Chargement / sauvegarde
    // ------------------------------------------------------------------

    /// <summary>
    /// Charge un element. Le magasin peut devoir telecharger le fichier depuis le serveur (plusieurs secondes pour un FLAC) : pendant
    /// ce temps le transport est en etat Downloading et grise ; il passe a Ready (ou Unavailable avec la raison) a l'arrivee.
    /// </summary>
    public async Task LoadAsync(long mediaItemId, CancellationToken ct = default)
    {
        Stop();
        IsBusy = true;
        _downloading = true;
        NotifyTransport();
        try
        {
            var dto = await _store.GetAsync(mediaItemId, ct);
            if (dto is null) { Status = "Élément introuvable"; return; }
            Apply(dto);
            Status = "";
        }
        catch (Exception ex) { Status = "Échec du chargement : " + ex.Message; }
        finally
        {
            IsBusy = false;
            _downloading = false;
            NotifyTransport();
        }
    }

    // ------------------------------------------------------------------ change ailleurs (contrat 1.14)

    /// <summary>Les marqueurs de l'element ouvert ont change ailleurs alors que des modifications attendent : bandeau « Modifié ailleurs · Recharger ».</summary>
    [ObservableProperty] private bool _hasExternalChange;
    public string ExternalChangeText => SyncText.ModifiedElsewhere;

    /// <summary>
    /// La mediatheque a change ailleurs (contrat 1.14) : les marqueurs de l'element ouvert sont relus. Inchanges : rien ne bouge. Changes et rien
    /// d'enregistre ici : ils remplacent l'affichage, zoom et curseur gardes. Changes alors que des marqueurs sont modifies ici, ou pendant
    /// l'ecoute : rien n'est ecrase, le bandeau le dit.
    /// </summary>
    public async Task OnExternalChangeAsync(CancellationToken ct = default)
    {
        if (Item is not { } current || IsBusy) return;
        MediaCueDto? dto;
        try { dto = await _store.GetAsync(current.MediaItemId, ct); }
        catch (Exception) { return; }
        if (dto is null || !ReferenceEquals(Item, current)) return;
        if (dto.Effective == current.Effective && dto.Manual == current.Manual && dto.Title == current.Title && dto.Artist == current.Artist) return;
        if (IsDirty || IsPlaying) { HasExternalChange = true; return; }
        ApplyKeepingView(dto);
    }

    /// <summary>« Recharger » du bandeau : la version du serveur remplace les marqueurs modifies ici (l'ecran confirme d'abord).</summary>
    public async Task ReloadFromServerAsync(CancellationToken ct = default)
    {
        if (Item is not { } current) return;
        Stop();
        MediaCueDto? dto;
        try { dto = await _store.GetAsync(current.MediaItemId, ct); }
        catch (Exception ex) { Status = "Échec du chargement : " + ex.Message; return; }
        if (dto is not null) ApplyKeepingView(dto);
    }

    private void ApplyKeepingView(MediaCueDto dto)
    {
        int start = ViewStartMs, length = ViewLengthMs, playhead = PlayheadMs;
        Apply(dto);
        ViewLengthMs = Math.Clamp(length, 1000, Math.Max(1000, dto.DurationMs));
        ViewStartMs = Math.Clamp(start, 0, Math.Max(0, dto.DurationMs - ViewLengthMs));
        PlayheadMs = Math.Clamp(playhead, 0, Math.Max(0, dto.DurationMs));
        HasExternalChange = false;
        OnPropertyChanged(nameof(ZoomText));
    }

    private void Apply(MediaCueDto dto)
    {
        Item = dto;
        Title = dto.Title; Artist = dto.Artist; FilePath = dto.FilePath; DurationMs = dto.DurationMs;
        _fileReady = !string.IsNullOrEmpty(FilePath) && System.IO.File.Exists(FilePath);
        Peaks = dto.Waveform?.Peaks; MsPerColumn = dto.Waveform?.MsPerColumn ?? 20;
        var fr = System.Globalization.CultureInfo.GetCultureInfo("fr-FR");
        LoudnessText = dto.LoudnessLufs is { } l ? $"{(l < 0 ? TimeText.Minus : "")}{Math.Abs(l).ToString("0.0", fr)} LUFS (gain {Decibels(dto.Effective.GainDb)})" : "non analysée";
        ReplayGainText = dto.ReplayGainDb is { } rg ? $"ReplayGain {Decibels(rg)}" : "";
        var e = dto.Effective;
        CueInMs = e.CueInMs; CueOutMs = e.CueOutMs ?? dto.DurationMs; IntroEndMs = e.IntroEndMs; OutroStartMs = e.OutroStartMs; SegueMs = e.SegueMs;
        FadeInMs = e.FadeInMs; FadeOutMs = e.FadeOutMs; GainDb = e.GainDb;
        Intro2Ms = e.Intro2Ms; Intro3Ms = e.Intro3Ms; HookInMs = e.HookInMs; HookOutMs = e.HookOutMs; HookFadeMs = e.HookFadeMs; LoopInMs = e.LoopInMs; LoopOutMs = e.LoopOutMs; AnchorMs = e.AnchorMs;
        var m = dto.Manual;
        CueInIsManual = m.CueInMs is not null; CueOutIsManual = m.CueOutMs is not null; IntroIsManual = m.IntroEndMs is not null;
        OutroIsManual = m.OutroStartMs is not null; SegueIsManual = m.SegueMs is not null; GainIsManual = m.GainOverrideDb is not null;
        IntroIsNone = m.NoIntro == true && m.IntroEndMs is null; OutroIsNone = m.NoOutro == true && m.OutroStartMs is null; SegueIsNone = m.NoSegue == true && m.SegueMs is null;
        _introBackToAuto = _outroBackToAuto = _segueBackToAuto = false;
        _manualExtended.Clear();
        if (m.Intro2Ms is not null) _manualExtended.Add(CueMarker.Intro2);
        if (m.Intro3Ms is not null) _manualExtended.Add(CueMarker.Intro3);
        if (m.HookInMs is not null) _manualExtended.Add(CueMarker.HookIn);
        if (m.HookOutMs is not null) _manualExtended.Add(CueMarker.HookOut);
        if (m.LoopInMs is not null) _manualExtended.Add(CueMarker.LoopIn);
        if (m.LoopOutMs is not null) _manualExtended.Add(CueMarker.LoopOut);
        if (m.AnchorMs is not null) _manualExtended.Add(CueMarker.Anchor);
        ViewStartMs = 0; ViewLengthMs = Math.Max(1000, dto.DurationMs);
        PlayheadMs = CueInMs; _playStartMs = CueInMs;
        _undo.Clear(); _coalesceMarker = null; LoopArmed = false;
        _loaded = Capture();
        UndoCommand.NotifyCanExecuteChanged();
        IsDirty = false;
        Validate();
        NotifyTransport();
        OnPropertyChanged(nameof(ZoomText));
    }

    private ManualCuesDto BuildManual() => new(
        CueInIsManual ? CueInMs : null,
        CueOutIsManual ? CueOutMs : null,
        IntroIsManual ? IntroEndMs : null,
        OutroIsManual ? OutroStartMs : null,
        SegueIsManual ? SegueMs : null,
        FadeInMs != Item?.Auto.FadeInMs ? FadeInMs : null,
        FadeOutMs,
        GainIsManual ? GainDb : null,
        IsManual(CueMarker.Intro2) ? Intro2Ms : null,
        IsManual(CueMarker.Intro3) ? Intro3Ms : null,
        IsManual(CueMarker.HookIn) ? HookInMs : null,
        HookFadeMs != Item?.Auto.HookFadeMs ? HookFadeMs : null,
        IsManual(CueMarker.HookOut) ? HookOutMs : null,
        IsManual(CueMarker.LoopIn) ? LoopInMs : null,
        IsManual(CueMarker.LoopOut) ? LoopOutMs : null,
        IsManual(CueMarker.Anchor) ? AnchorMs : null,
        // « Aucun » : seulement ce que l'operateur a fait ici (supprimer, revenir a l'automatique) ; null pour un marqueur non touche. Un magasin qui ne
        // sait pas l'enregistrer (serveur de moins de 1.37) ne recoit jamais vrai : « Supprimer » n'y est pas offert.
        NoneFlag(IntroIsNone, _introBackToAuto),
        NoneFlag(OutroIsNone, _outroBackToAuto),
        NoneFlag(SegueIsNone, _segueBackToAuto));

    private CuePointsDto CurrentEffective() => new(CueInMs, CueOutMs, IntroEndMs, OutroStartMs, SegueMs, FadeInMs, FadeOutMs, (float)GainDb,
        Intro2Ms, Intro3Ms, HookInMs, HookFadeMs, HookOutMs, LoopInMs, LoopOutMs, AnchorMs);

    private void Validate()
    {
        Errors = CueRules.Validate(CurrentEffective(), DurationMs).ToList();
        OnPropertyChanged(nameof(HasErrors));
        OnPropertyChanged(nameof(ErrorsText));
        OnPropertyChanged(nameof(FooterText));
        SaveCommand.NotifyCanExecuteChanged();
        SaveAndCloseCommand.NotifyCanExecuteChanged();
        foreach (var r in MarkerRows) r.Refresh();
    }

    /// <summary>Marqueurs concernes par un message de <see cref="CueRules"/> (pour l'afficher sur la bonne ligne). Vide = erreur globale (fondu, gain).</summary>
    public static IReadOnlyList<CueMarker> MarkersOf(string error)
    {
        string e = error.ToLowerInvariant();
        if (e.StartsWith("le cue-in")) return new[] { CueMarker.CueIn };
        if (e.StartsWith("le cue-out")) return new[] { CueMarker.CueOut };
        if (e.StartsWith("la fin d'intro")) return e.Contains("segue") ? new[] { CueMarker.IntroEnd, CueMarker.Segue } : new[] { CueMarker.IntroEnd };
        if (e.StartsWith("intro 2")) return new[] { CueMarker.Intro2 };
        if (e.StartsWith("intro 3")) return new[] { CueMarker.Intro3 };
        if (e.StartsWith("le point de segue")) return new[] { CueMarker.Segue };
        if (e.StartsWith("le debut d'outro")) return new[] { CueMarker.OutroStart };
        if (e.Contains("hook")) return new[] { CueMarker.HookIn, CueMarker.HookOut };
        if (e.Contains("boucle")) return new[] { CueMarker.LoopIn, CueMarker.LoopOut };
        if (e.Contains("ancre")) return new[] { CueMarker.Anchor };
        return Array.Empty<CueMarker>();
    }

    private bool CanSave() => IsDirty && !HasErrors && Item is not null;

    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task SaveAsync()
    {
        if (Item is null) return;
        IsBusy = true;
        try
        {
            var dto = await _store.SaveAsync(Item.MediaItemId, BuildManual());
            Apply(dto);
            Status = "Marqueurs enregistrés";
        }
        catch (Exception ex) { Status = "Échec de l'enregistrement : " + ex.Message; }
        finally { IsBusy = false; }
    }

    private bool CanSaveAndClose() => Item is not null && !HasErrors;

    /// <summary>Entree : enregistre s'il y a quelque chose a enregistrer, puis ferme. Ne ferme pas si l'enregistrement echoue.</summary>
    [RelayCommand(CanExecute = nameof(CanSaveAndClose))]
    private async Task SaveAndCloseAsync()
    {
        if (Item is null) return;
        if (HasErrors) { Status = "Corrigez les marqueurs avant d'enregistrer : " + ErrorsText; return; }
        if (IsDirty)
        {
            await SaveAsync();
            if (IsDirty) return;
        }
        Stop();
        CloseRequested?.Invoke();
    }

    /// <summary>Echap / FERMER : arrete la pre-ecoute puis demande la fermeture (la fenetre confirme s'il reste des modifications).</summary>
    [RelayCommand]
    private void Close()
    {
        Stop();
        CloseRequested?.Invoke();
    }

    private bool CanRevertAll() => IsDirty;

    /// <summary>Revient a l'etat charge (ou enregistre) : toutes les modifications de la session sont perdues.</summary>
    [RelayCommand(CanExecute = nameof(CanRevertAll))]
    private void RevertAll()
    {
        if (Item is not null) { Apply(Item); Status = "Modifications annulées"; }
    }

    // ------------------------------------------------------------------
    // Annulation pas a pas (Ctrl+Z)
    // ------------------------------------------------------------------

    /// <summary>Photographie de tous les marqueurs (valeurs et origines) : une entree de la pile d'annulation.</summary>
    private readonly record struct Snapshot(int CueIn, int CueOut, int? IntroEnd, int? OutroStart, int? Segue, int? FadeIn, int? FadeOut, double Gain,
        int? Intro2, int? Intro3, int? HookIn, int? HookOut, int? HookFade, int? LoopIn, int? LoopOut, int? Anchor,
        bool CueInManual, bool CueOutManual, bool IntroManual, bool OutroManual, bool SegueManual, bool GainManual, int ManualExtendedMask,
        bool IntroNone, bool OutroNone, bool SegueNone, bool IntroAuto, bool OutroAuto, bool SegueAuto);

    private readonly List<Snapshot> _undo = new();
    private Snapshot _loaded;
    /// <summary>Marqueur en cours de glisser : ses deplacements successifs ne font qu'une seule entree d'annulation.</summary>
    private CueMarker? _coalesceMarker;

    public int UndoDepth => _undo.Count;

    private Snapshot Capture() => new(CueInMs, CueOutMs, IntroEndMs, OutroStartMs, SegueMs, FadeInMs, FadeOutMs, GainDb,
        Intro2Ms, Intro3Ms, HookInMs, HookOutMs, HookFadeMs, LoopInMs, LoopOutMs, AnchorMs,
        CueInIsManual, CueOutIsManual, IntroIsManual, OutroIsManual, SegueIsManual, GainIsManual,
        _manualExtended.Aggregate(0, (mask, m) => mask | (1 << (int)m)),
        IntroIsNone, OutroIsNone, SegueIsNone, _introBackToAuto, _outroBackToAuto, _segueBackToAuto);

    private void Restore(Snapshot s)
    {
        CueInMs = s.CueIn; CueOutMs = s.CueOut; IntroEndMs = s.IntroEnd; OutroStartMs = s.OutroStart; SegueMs = s.Segue; FadeInMs = s.FadeIn; FadeOutMs = s.FadeOut; GainDb = s.Gain;
        Intro2Ms = s.Intro2; Intro3Ms = s.Intro3; HookInMs = s.HookIn; HookOutMs = s.HookOut; HookFadeMs = s.HookFade; LoopInMs = s.LoopIn; LoopOutMs = s.LoopOut; AnchorMs = s.Anchor;
        CueInIsManual = s.CueInManual; CueOutIsManual = s.CueOutManual; IntroIsManual = s.IntroManual; OutroIsManual = s.OutroManual; SegueIsManual = s.SegueManual; GainIsManual = s.GainManual;
        _manualExtended.Clear();
        foreach (var m in Enum.GetValues<CueMarker>()) if ((s.ManualExtendedMask & (1 << (int)m)) != 0) _manualExtended.Add(m);
        IntroIsNone = s.IntroNone; OutroIsNone = s.OutroNone; SegueIsNone = s.SegueNone;
        _introBackToAuto = s.IntroAuto; _outroBackToAuto = s.OutroAuto; _segueBackToAuto = s.SegueAuto;
    }

    /// <summary>A appeler avant toute modification. Un glisser continu du meme marqueur n'empile qu'une fois.</summary>
    private void PushUndo(CueMarker? coalesce = null)
    {
        if (coalesce is not null && _coalesceMarker == coalesce) return;
        _coalesceMarker = coalesce;
        _undo.Add(Capture());
        if (_undo.Count > MaxUndo) _undo.RemoveAt(0); // borne haute : on oublie la plus ancienne
        UndoCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Fin d'un glisser : le prochain deplacement du meme marqueur fera une nouvelle entree.</summary>
    public void EndGesture() => _coalesceMarker = null;

    private bool CanUndo() => _undo.Count > 0;

    /// <summary>Ctrl+Z : annule la derniere modification de marqueur (un glisser complet compte pour une).</summary>
    [RelayCommand(CanExecute = nameof(CanUndo))]
    private void Undo()
    {
        if (_undo.Count == 0) return;
        var s = _undo[^1];
        _undo.RemoveAt(_undo.Count - 1);
        _coalesceMarker = null;
        Restore(s);
        IsDirty = !Capture().Equals(_loaded);
        UndoCommand.NotifyCanExecuteChanged();
        Validate();
        Status = _undo.Count > 0 ? $"Annulé ({_undo.Count} restant{(_undo.Count > 1 ? "s" : "")})" : "Annulé";
    }

    // ------------------------------------------------------------------
    // Edition des marqueurs
    // ------------------------------------------------------------------

    [RelayCommand]
    private void SelectMarker(CueMarker marker) { SelectedMarker = marker; foreach (var r in MarkerRows) r.Refresh(); }

    /// <summary>Selectionne la ligne precedente / suivante (touches haut / bas), en boucle.</summary>
    public void SelectAdjacentMarker(int direction)
    {
        var all = Enum.GetValues<CueMarker>();
        int i = (Array.IndexOf(all, SelectedMarker) + direction + all.Length) % all.Length;
        SelectMarker(all[i]);
    }

    /// <summary>Deplace un marqueur (souris ou clavier). Bornes : dans le fichier ; les autres marqueurs sont pousses si besoin.</summary>
    public void MoveMarker(CueMarker marker, int ms) => MoveMarker(marker, ms, continuing: false);

    /// <summary>Idem ; <paramref name="continuing"/> = deplacement d'un glisser en cours (une seule entree d'annulation par glisser).</summary>
    public void MoveMarker(CueMarker marker, int ms, bool continuing)
    {
        PushUndo(continuing ? marker : null);
        ms = Math.Clamp(ms, 0, Math.Max(0, DurationMs));
        switch (marker)
        {
            case CueMarker.CueIn:
                CueInMs = Math.Min(ms, CueOutMs - 10); CueInIsManual = true;
                if (IntroEndMs is { } i && i < CueInMs) IntroEndMs = CueInMs;
                break;
            case CueMarker.CueOut:
                CueOutMs = Math.Max(ms, CueInMs + 10); CueOutIsManual = true;
                if (SegueMs is { } s && s > CueOutMs) SegueMs = CueOutMs;
                if (OutroStartMs is { } o && o > CueOutMs) OutroStartMs = CueOutMs;
                break;
            case CueMarker.IntroEnd:
                IntroEndMs = Clamp(ms, CueInMs, SegueMs ?? CueOutMs); IntroIsManual = true; IntroIsNone = false; _introBackToAuto = false;
                break;
            case CueMarker.OutroStart:
                OutroStartMs = Clamp(ms, CueInMs, CueOutMs); OutroIsManual = true; OutroIsNone = false; _outroBackToAuto = false;
                break;
            case CueMarker.Segue:
                SegueMs = Clamp(ms, Math.Max(CueInMs, IntroEndMs ?? CueInMs), CueOutMs); SegueIsManual = true; SegueIsNone = false; _segueBackToAuto = false;
                break;
            case CueMarker.Intro2:
                Intro2Ms = Clamp(ms, IntroEndMs ?? CueInMs, CueOutMs); _manualExtended.Add(marker);
                if (Intro3Ms is { } i3 && i3 < Intro2Ms) Intro3Ms = Intro2Ms;
                break;
            case CueMarker.Intro3:
                Intro3Ms = Clamp(ms, Intro2Ms ?? IntroEndMs ?? CueInMs, CueOutMs); _manualExtended.Add(marker);
                break;
            case CueMarker.HookIn:
                HookInMs = Clamp(ms, CueInMs, Math.Max(CueInMs, CueOutMs - 1000)); _manualExtended.Add(marker);
                if (HookOutMs is null || HookOutMs <= HookInMs) { HookOutMs = Math.Min(CueOutMs, HookInMs.Value + 10_000); _manualExtended.Add(CueMarker.HookOut); }
                HookFadeMs ??= 1500;
                break;
            case CueMarker.HookOut:
                HookOutMs = Clamp(ms, Math.Min(CueOutMs, (HookInMs ?? CueInMs) + 100), CueOutMs); _manualExtended.Add(marker);
                if (HookInMs is null) { HookInMs = Math.Max(CueInMs, HookOutMs.Value - 10_000); _manualExtended.Add(CueMarker.HookIn); }
                HookFadeMs ??= 1500;
                break;
            case CueMarker.LoopIn:
                LoopInMs = Clamp(ms, CueInMs, Math.Max(CueInMs, CueOutMs - 200)); _manualExtended.Add(marker);
                if (LoopOutMs is null || LoopOutMs <= LoopInMs + 100) { LoopOutMs = Math.Min(CueOutMs, LoopInMs.Value + 8000); _manualExtended.Add(CueMarker.LoopOut); }
                break;
            case CueMarker.LoopOut:
                LoopOutMs = Clamp(ms, Math.Min(CueOutMs, (LoopInMs ?? CueInMs) + 200), CueOutMs); _manualExtended.Add(marker);
                if (LoopInMs is null) { LoopInMs = Math.Max(CueInMs, LoopOutMs.Value - 8000); _manualExtended.Add(CueMarker.LoopIn); }
                break;
            case CueMarker.Anchor:
                AnchorMs = Clamp(ms, CueInMs, CueOutMs); _manualExtended.Add(marker);
                break;
        }
        IsDirty = true;
        Validate();
    }

    /// <summary>Clamp tolerant : si la borne haute passe sous la borne basse (marqueurs croises), la borne basse gagne au lieu de lever.</summary>
    private static int Clamp(int value, int min, int max) => max < min ? min : Math.Clamp(value, min, max);

    public int? MarkerValue(CueMarker marker) => marker switch
    {
        CueMarker.CueIn => CueInMs,
        CueMarker.CueOut => CueOutMs,
        CueMarker.IntroEnd => IntroEndMs,
        CueMarker.OutroStart => OutroStartMs,
        CueMarker.Segue => SegueMs,
        CueMarker.Intro2 => Intro2Ms,
        CueMarker.Intro3 => Intro3Ms,
        CueMarker.HookIn => HookInMs,
        CueMarker.HookOut => HookOutMs,
        CueMarker.LoopIn => LoopInMs,
        CueMarker.LoopOut => LoopOutMs,
        CueMarker.Anchor => AnchorMs,
        _ => null,
    };

    /// <summary>Le marqueur porte une surcharge manuelle (sinon : valeur automatique ou absent).</summary>
    public bool IsManual(CueMarker marker) => marker switch
    {
        CueMarker.CueIn => CueInIsManual,
        CueMarker.CueOut => CueOutIsManual,
        CueMarker.IntroEnd => IntroIsManual,
        CueMarker.OutroStart => OutroIsManual,
        CueMarker.Segue => SegueIsManual,
        _ => _manualExtended.Contains(marker),
    };

    /// <summary>Valeur automatique (analyse) du marqueur ; null si l'analyse n'en propose pas.</summary>
    public int? AutoValue(CueMarker marker) => Item is null ? null : marker switch
    {
        CueMarker.CueIn => Item.Auto.CueInMs,
        CueMarker.CueOut => Item.Auto.CueOutMs ?? DurationMs,
        CueMarker.IntroEnd => Item.Auto.IntroEndMs,
        CueMarker.OutroStart => Item.Auto.OutroStartMs,
        CueMarker.Segue => Item.Auto.SegueMs,
        CueMarker.HookIn => Item.Auto.HookInMs,
        CueMarker.HookOut => Item.Auto.HookOutMs,
        _ => null,
    };

    /// <summary>
    /// « Revenir à l'automatique » : la valeur de l'analyse (ou rien si elle n'en propose pas) ; un marqueur supprime (« aucun ») redevient automatique.
    /// Hook et boucle vont par paire.
    /// </summary>
    public void ResetMarker(CueMarker marker)
    {
        if (Item is null) return;
        PushUndo();
        var a = Item.Auto;
        switch (marker)
        {
            case CueMarker.CueIn: CueInMs = a.CueInMs; CueInIsManual = false; break;
            case CueMarker.CueOut: CueOutMs = a.CueOutMs ?? DurationMs; CueOutIsManual = false; break;
            case CueMarker.IntroEnd: IntroEndMs = a.IntroEndMs; IntroIsManual = false; IntroIsNone = false; _introBackToAuto = true; break;
            case CueMarker.OutroStart: OutroStartMs = a.OutroStartMs; OutroIsManual = false; OutroIsNone = false; _outroBackToAuto = true; break;
            case CueMarker.Segue: SegueMs = a.SegueMs; SegueIsManual = false; SegueIsNone = false; _segueBackToAuto = true; break;
            case CueMarker.Intro2: Intro2Ms = null; _manualExtended.Remove(marker); break;
            case CueMarker.Intro3: Intro3Ms = null; _manualExtended.Remove(marker); break;
            case CueMarker.HookIn or CueMarker.HookOut:
                HookInMs = a.HookInMs; HookOutMs = a.HookOutMs; HookFadeMs = a.HookFadeMs;
                _manualExtended.Remove(CueMarker.HookIn); _manualExtended.Remove(CueMarker.HookOut);
                break;
            case CueMarker.LoopIn or CueMarker.LoopOut:
                LoopInMs = null; LoopOutMs = null;
                _manualExtended.Remove(CueMarker.LoopIn); _manualExtended.Remove(CueMarker.LoopOut);
                break;
            case CueMarker.Anchor: AnchorMs = null; _manualExtended.Remove(marker); break;
        }
        LoopArmed = false;
        IsDirty = true;
        Validate();
    }

    /// <summary>Le marqueur peut etre supprime : fin d'intro, outro ou enchainement qui a une valeur (rien a supprimer sinon), et magasin qui sait le dire.</summary>
    public bool CanRemoveMarker(CueMarker marker) => Item is not null && CanBeNone(marker) && NoneUnavailableReason is null && MarkerValue(marker) is not null;

    /// <summary>« Intro supprimée », « Outro supprimée », « Enchaînement supprimé ».</summary>
    public static string RemovedText(CueMarker marker) => marker switch
    {
        CueMarker.IntroEnd => "Intro supprimée",
        CueMarker.OutroStart => "Outro supprimée",
        _ => "Enchaînement supprimé",
    };

    /// <summary>
    /// « Supprimer » (contrat 1.37) : la fin d'intro, l'outro ou l'enchainement n'existe plus pour ce titre, meme si l'analyse en
    /// propose un. Sans enchainement, le suivant part a la fin ; sans outro ni intro, pas de compte a rebours de parole. Face a un serveur trop
    /// ancien, ou pour un autre marqueur, le geste revient a l'ancien comportement (<see cref="ResetMarker"/>) et le statut dit pourquoi.
    /// </summary>
    public void RemoveMarker(CueMarker marker)
    {
        if (Item is null) return;
        if (!CanBeNone(marker)) { ResetMarker(marker); return; }
        if (NoneUnavailableReason is { } reason)
        {
            ResetMarker(marker);
            Status = $"{MarkerRows.First(r => r.Marker == marker).Label} : retour à l'automatique. {reason}";
            return;
        }
        if (MarkerValue(marker) is null) { Status = $"{MarkerRows.First(r => r.Marker == marker).Label} : aucun marqueur à supprimer"; return; }
        PushUndo();
        switch (marker)
        {
            case CueMarker.IntroEnd: IntroEndMs = null; IntroIsManual = false; break;
            case CueMarker.OutroStart: OutroStartMs = null; OutroIsManual = false; break;
            case CueMarker.Segue: SegueMs = null; SegueIsManual = false; break;
        }
        SetNone(marker, true);
        SetBackToAuto(marker, false);
        IsDirty = true;
        Validate();
        Status = RemovedText(marker) + (marker == CueMarker.Segue ? " : le titre ira jusqu'à sa fin" : "");
    }

    /// <summary>
    /// Ecoute d'un marqueur, comme a l'antenne : cue-in = 5 s a partir de lui ; cue-out = 5 s jusqu'a lui ; segue et outro = 3 s avant
    /// jusqu'au cue-out (on entend la sortie telle qu'elle passera) ; hook et boucle = l'extrait entier ; autres = 3 s avant, 2 s apres.
    /// </summary>
    public void TestMarker(CueMarker marker)
    {
        int? v = MarkerValue(marker);
        if (v is null) { Status = "Marqueur non posé"; return; }
        switch (marker)
        {
            case CueMarker.CueIn: Play(v.Value, Math.Min(CueOutMs, v.Value + 5000)); break;
            case CueMarker.CueOut: Play(Math.Max(CueInMs, v.Value - 5000), v.Value); break;
            case CueMarker.Segue or CueMarker.OutroStart: Play(Math.Max(CueInMs, v.Value - 3000), CueOutMs); break;
            case CueMarker.HookIn or CueMarker.HookOut when HookInMs is { } hi && HookOutMs is { } ho: Play(hi, ho); break;
            case CueMarker.LoopIn or CueMarker.LoopOut when LoopInMs is { } li && LoopOutMs is { } lo: Play(li, lo); break;
            default: Play(Math.Max(CueInMs, v.Value - 3000), Math.Min(CueOutMs, v.Value + 2000)); break;
        }
    }

    [RelayCommand] private void SetHookFade(int? ms) { PushUndo(); HookFadeMs = ms; IsDirty = true; Validate(); }
    [RelayCommand] private void PlayHook() => TestMarker(CueMarker.HookIn);
    [RelayCommand] private void PlayLoop() => TestMarker(CueMarker.LoopIn);
    [RelayCommand] private void PlaySelected() => TestMarker(SelectedMarker);

    [RelayCommand]
    private void Nudge(int deltaMs)
    {
        int current = MarkerValue(SelectedMarker) ?? PlayheadMs;
        MoveMarker(SelectedMarker, current + deltaMs);
    }

    [RelayCommand]
    private void SetAtPlayhead() => MoveMarker(SelectedMarker, PlayheadMs);

    /// <summary>« Revenir à l'automatique » pour le marqueur selectionne (supprime la surcharge et « aucun ») ; Maj+Suppr.</summary>
    [RelayCommand]
    private void ResetSelected() => ResetMarker(SelectedMarker);

    /// <summary>
    /// Suppr : « Supprimer » la fin d'intro, l'outro ou l'enchainement selectionne ; les autres marqueurs reviennent a l'automatique (ou sont
    /// effaces) comme avant.
    /// </summary>
    [RelayCommand]
    private void RemoveSelected() => RemoveMarker(SelectedMarker);

    [RelayCommand]
    private void SetGain(double db)
    {
        PushUndo();
        GainDb = Math.Clamp(db, -30, 20);
        GainIsManual = true;
        IsDirty = true;
        Validate();
    }

    [RelayCommand] private void NudgeGain(double deltaDb) => SetGain(Math.Round((GainDb + deltaDb) * 10) / 10);

    [RelayCommand]
    private void ResetGain()
    {
        if (Item is null) return;
        PushUndo();
        GainDb = Item.Auto.GainDb;
        GainIsManual = false;
        IsDirty = true;
        Validate();
    }

    /// <summary>
    /// Segment de fondu de sortie. Un clic sur la valeur deja active ne change rien : pas d'entree d'annulation, pas de ● ;
    /// on renotifie seulement FadeOutMs pour que le segment (ToggleButton, liaison OneWay) reste enfonce.
    /// </summary>
    [RelayCommand]
    private void SetFadeOut(int? ms)
    {
        if ((FadeOutMs ?? 0) == (ms ?? 0)) { OnPropertyChanged(nameof(FadeOutMs)); return; }
        PushUndo(); FadeOutMs = ms; IsDirty = true; Validate();
    }

    // ------------------------------------------------------------------
    // Curseur (tete de lecture) et pose au clavier
    // ------------------------------------------------------------------

    private bool _loopArmed;
    /// <summary>Vrai apres L : la prochaine pression pose la fin de boucle.</summary>
    public bool LoopArmed
    {
        get => _loopArmed;
        private set { if (_loopArmed == value) return; _loopArmed = value; OnPropertyChanged(); }
    }

    /// <summary>Deplace le curseur ; en lecture, la pre-ecoute repart de la nouvelle position.</summary>
    public void NudgeCursor(int deltaMs) => Seek(PlayheadMs + deltaMs);

    [RelayCommand] private void MoveCursor(int deltaMs) => NudgeCursor(deltaMs);

    /// <summary>Pose un marqueur au curseur et le selectionne (touches I, O, S, R, H, J…).</summary>
    public void SetMarkerAtCursor(CueMarker marker)
    {
        SelectMarker(marker);
        MoveMarker(marker, PlayheadMs);
        Status = $"{SelectedMarkerLabel} au curseur : {CueTime.Format(MarkerValue(marker) ?? PlayheadMs)}";
    }

    /// <summary>N : pose le prochain point d'intro libre (INTRO, puis INTRO 2, puis INTRO 3 ; ensuite INTRO 3 est deplace).</summary>
    public void NextIntroAtCursor()
    {
        var target = IntroEndMs is null ? CueMarker.IntroEnd : Intro2Ms is null ? CueMarker.Intro2 : CueMarker.Intro3;
        SetMarkerAtCursor(target);
    }

    /// <summary>L : premiere pression = debut de boucle au curseur, seconde = fin de boucle au curseur.</summary>
    public void LoopAtCursor()
    {
        if (LoopArmed && LoopInMs is not null)
        {
            SetMarkerAtCursor(CueMarker.LoopOut);
            LoopArmed = false;
            Status = $"Boucle : {LoopText}";
        }
        else
        {
            SetMarkerAtCursor(CueMarker.LoopIn);
            LoopArmed = true;
            Status = "Début de boucle posé · L pose la fin de boucle au curseur";
        }
    }

    /// <summary>
    /// F : le fondu de sortie s'arrete au curseur. Le moteur fait demarrer le fondu au segue : sa duree devient (curseur − segue),
    /// bornee de 0 a 30 s ; un curseur avant le segue donne une coupe nette.
    /// </summary>
    public void FadeOutToCursor()
    {
        int segue = SegueMs ?? CueOutMs;
        int len = Math.Clamp(PlayheadMs - segue, CueRules.MinFadeMs, CueRules.MaxFadeMs);
        SetFadeOut(len);
        Status = len > 0 ? $"Fondu de sortie : {TimeText.Seconds(len)} (de l'enchaînement au curseur)" : "Aucun fondu : arrêt net à l'enchaînement (curseur avant l'enchaînement)";
    }

    // ------------------------------------------------------------------
    // Clavier : gestes texte, table unique pour l'aide et les tests
    // ------------------------------------------------------------------

    private readonly Dictionary<string, (string Description, Action Run)> _keys;

    /// <summary>
    /// Table unique des gestes (aide, tests) ; elle suit le sens commun des touches du poste (ShortcutCatalog.Meanings, regle T6) :
    /// ← → au pas de 100 ms, Maj ×10, Ctrl ÷10 comme les poignees du mix ; une lettre pose le marqueur, Maj + sa lettre l'ecoute (intro,
    /// enchainement, fin) ; P ecoute autour du marqueur choisi, Maj+P exactement depuis lui ; jamais Ctrl+I / Ctrl+O / Ctrl+E (importer, ouvrir, editeur de cue ailleurs).
    /// </summary>
    private Dictionary<string, (string Description, Action Run)> BuildKeyMap() => new(StringComparer.Ordinal)
    {
        ["Space"] = ("Écouter / pause depuis le curseur (PFL)", () => TogglePlay()),
        ["Escape"] = ("Fermer (la pré-écoute s'arrête)", () => Close()),
        ["Return"] = ("Enregistrer et fermer", () => _ = SaveAndCloseAsync()),
        ["Ctrl+S"] = ("Enregistrer", () => { if (SaveCommand.CanExecute(null)) _ = SaveCommand.ExecuteAsync(null); else if (HasErrors) Status = "Corrigez les marqueurs avant d'enregistrer : " + ErrorsText; else if (!IsDirty) Status = "Rien à enregistrer"; }
        ),
        ["Ctrl+Z"] = ("Annuler la dernière modification", () => Undo()),
        ["Left"] = ("Curseur −100 ms", () => NudgeCursor(-CursorStepMs)),
        ["Right"] = ("Curseur +100 ms", () => NudgeCursor(CursorStepMs)),
        ["Shift+Left"] = ("Curseur −1 s", () => NudgeCursor(-CursorBigStepMs)),
        ["Shift+Right"] = ("Curseur +1 s", () => NudgeCursor(CursorBigStepMs)),
        ["Ctrl+Left"] = ("Curseur −10 ms", () => NudgeCursor(-CursorFineStepMs)),
        ["Ctrl+Right"] = ("Curseur +10 ms", () => NudgeCursor(CursorFineStepMs)),
        ["Home"] = ("Curseur sur le début", () => Seek(CueInMs)),
        ["End"] = ("Curseur sur la fin", () => Seek(CueOutMs)),
        ["Ctrl+Home"] = ("Curseur au début du fichier", () => Seek(0)),
        ["Ctrl+End"] = ("Curseur à la fin du fichier", () => Seek(DurationMs)),
        ["Up"] = ("Marqueur précédent", () => SelectAdjacentMarker(-1)),
        ["Down"] = ("Marqueur suivant", () => SelectAdjacentMarker(1)),
        ["I"] = ("Début au curseur", () => SetMarkerAtCursor(CueMarker.CueIn)),
        ["O"] = ("Fin au curseur", () => SetMarkerAtCursor(CueMarker.CueOut)),
        ["S"] = ("Enchaînement au curseur", () => SetMarkerAtCursor(CueMarker.Segue)),
        ["N"] = ("Fin d'intro au curseur (puis Intro 2, Intro 3)", () => NextIntroAtCursor()),
        ["R"] = ("Début d'outro au curseur", () => SetMarkerAtCursor(CueMarker.OutroStart)),
        ["H"] = ("Début d'extrait au curseur", () => SetMarkerAtCursor(CueMarker.HookIn)),
        ["J"] = ("Fin d'extrait au curseur", () => SetMarkerAtCursor(CueMarker.HookOut)),
        ["L"] = ("Début puis fin de boucle au curseur", () => LoopAtCursor()),
        ["A"] = ("Ancre au curseur", () => SetMarkerAtCursor(CueMarker.Anchor)),
        ["F"] = ("Fin du fondu de sortie au curseur", () => FadeOutToCursor()),
        ["Delete"] = ("Supprimer le marqueur choisi (intro, outro, enchaînement : même si l'analyse en propose un ; les autres : retour à l'automatique)", () => RemoveSelected()),
        ["Back"] = ($"Comme {ShortcutCatalog.Display("Delete")} : supprimer le marqueur choisi", () => RemoveSelected()),
        ["Shift+Delete"] = ("Marqueur choisi : revenir à l'automatique", () => ResetSelected()),
        ["Shift+Back"] = ($"Comme {ShortcutCatalog.Display("Shift+Delete")} : revenir à l'automatique", () => ResetSelected()),
        ["P"] = ("Écouter autour du marqueur choisi", () => PlaySelected()),
        ["Shift+P"] = ("Écouter exactement depuis le marqueur choisi", () => PlayFromSelected()),
        ["Shift+N"] = ("Écouter l'intro (du début à la fin d'intro)", () => PlayIntro()),
        ["Shift+S"] = ("Écouter l'enchaînement (3 s avant, jusqu'à la fin)", () => PlaySegue()),
        ["Shift+O"] = ("Écouter la fin (les 5 dernières secondes)", () => PlayEnd()),
        ["1"] = ("Choisir Début", () => SelectMarker(CueMarker.CueIn)),
        ["2"] = ("Choisir Intro", () => SelectMarker(CueMarker.IntroEnd)),
        ["3"] = ("Choisir Outro", () => SelectMarker(CueMarker.OutroStart)),
        ["4"] = ("Choisir Enchaînement", () => SelectMarker(CueMarker.Segue)),
        ["5"] = ("Choisir Fin", () => SelectMarker(CueMarker.CueOut)),
        ["+"] = ("Zoom avant autour du curseur", () => ZoomIn()),
        ["-"] = ("Zoom arrière", () => ZoomOut()),
        ["0"] = ("Ajuster : tout le fichier", () => ZoomAll()),
        ["Z"] = ("Zoom sur le marqueur choisi (20 s)", () => ZoomSelected()),
    };

    /// <summary>
    /// Traite un geste clavier ecrit (« I », « Ctrl+S », « Shift+Left »…). Retourne false si le geste n'est pas un raccourci de l'editeur.
    /// La fenetre n'appelle pas cette methode quand la saisie est dans un champ texte.
    /// </summary>
    public bool HandleKey(string gesture)
    {
        if (!_keys.TryGetValue(gesture, out var k)) return false;
        k.Run();
        return true;
    }

    // ------------------------------------------------------------------
    // Pre-ecoute
    // ------------------------------------------------------------------

    [RelayCommand]
    private void PlayFromPlayhead() => Play(PlayheadMs, null);

    /// <summary>
    /// « ▶ Depuis » (Maj+P) : ecoute exactement a partir du marqueur choisi, sans avance ; P garde l'extrait autour du marqueur
    /// (<see cref="TestMarker"/>). La lecture continue comme depuis le curseur, Espace l'arrete.
    /// </summary>
    [RelayCommand]
    private void PlayFromSelected()
    {
        if (MarkerValue(SelectedMarker) is not { } v) { Status = "Marqueur non posé"; return; }
        Play(v, null);
    }

    /// <summary>Ecoute l'intro : du cue-in a la fin d'intro.</summary>
    [RelayCommand]
    private void PlayIntro() => Play(CueInMs, IntroEndMs ?? CueOutMs);

    /// <summary>« ▶ Enchaînement » (Maj+S) : la sortie comme a l'antenne, 3 s avant l'enchainement jusqu'a la fin.</summary>
    [RelayCommand]
    private void PlaySegue()
    {
        int segue = SegueMs ?? CueOutMs;
        Play(Math.Max(CueInMs, segue - EndingPreviewMs), CueOutMs);
    }

    /// <summary>Ecoute la fin : les 5 dernieres secondes avant la fin (Maj+O).</summary>
    [RelayCommand]
    private void PlayEnd() => Play(Math.Max(CueInMs, CueOutMs - SeguePreviewMs), CueOutMs);

    /// <summary>Arret simple : le curseur reste ou il est (pause). Utilise par Espace.</summary>
    [RelayCommand]
    private void Stop() => StopAudition();

    /// <summary>
    /// Arrete la pre-ecoute sans condition, que l'editeur la croie en cours ou non : Espace, chargement d'un autre element et toutes les
    /// fermetures de la fenetre (Échap, Fermer, Entrée, croix, sortie du poste). L'auditionneur est idempotent.
    /// </summary>
    public void StopAudition()
    {
        _audition.Stop();
        IsPlaying = false;
    }

    /// <summary>Fermeture de la fenetre : pre-ecoute arretee sans condition, horloge lachee (plus aucun tic sur un editeur ferme). Idempotent.</summary>
    public void Dispose()
    {
        if (_disposed) return;
        _disposed = true;
        _clock.Tick -= OnTick;
        StopAudition();
    }

    /// <summary>⏹ : arrete la pre-ecoute et ramene le curseur la ou la derniere lecture a demarre.</summary>
    [RelayCommand]
    private void ReturnToStart()
    {
        Stop();
        PlayheadMs = Math.Clamp(_playStartMs, 0, Math.Max(0, DurationMs));
        EnsureVisible(PlayheadMs);
    }

    /// <summary>Espace : lecture depuis le curseur ; en lecture, pause (le curseur reste ou il est : une seconde pression reprend la).</summary>
    [RelayCommand]
    private void TogglePlay()
    {
        if (IsPlaying) Stop(); else PlayFromPlayhead();
    }

    private void Play(int startMs, int? endMs)
    {
        if (_downloading) { Status = "Téléchargement du fichier en cours, pré-écoute dans un instant"; return; }
        if (!CanAudition) { Status = "Pré-écoute indisponible : " + UnavailableReason; return; }
        _audition.Play(FilePath, startMs, endMs, (float)GainDb);
        PlayheadMs = startMs;
        _playStartMs = startMs;
        IsPlaying = true;
        Status = "";
    }

    public void Seek(int ms)
    {
        PlayheadMs = Math.Clamp(ms, 0, Math.Max(0, DurationMs));
        if (IsPlaying) Play(PlayheadMs, null);
        EnsureVisible(PlayheadMs);
    }

    /// <summary>Glisser du curseur a la souris : deplace la tete sans relancer la lecture a chaque pixel.</summary>
    public void Scrub(int ms) => PlayheadMs = Math.Clamp(ms, 0, Math.Max(0, DurationMs));

    private void OnTick(TimeSpan delta, DateTime now)
    {
        if (_disposed) return;
        if (IsPlaying && !_audition.IsPlaying) IsPlaying = false;
        if (!IsPlaying)
        {
            if (!Meter.IsSilent) Meter.Update((0f, 0f), delta); // les barres retombent
            return;
        }
        Meter.Update(_audition.Peak, delta);
        PlayheadMs = _audition.PositionMs;
        // Defilement automatique : quand la tete depasse 90 % de la fenetre, la fenetre saute pour la remettre a 10 %.
        if (PlayheadMs > ViewStartMs + ViewLengthMs * 0.9) ViewStartMs = Math.Clamp(PlayheadMs - ViewLengthMs / 10, 0, Math.Max(0, DurationMs - ViewLengthMs));
    }

    /// <summary>Si le curseur sort de la fenetre visible (touches, Home/End), la fenetre se recale sans changer le zoom.</summary>
    private void EnsureVisible(int ms)
    {
        if (ViewLengthMs <= 0) return;
        if (ms < ViewStartMs || ms > ViewStartMs + ViewLengthMs)
            ViewStartMs = Math.Clamp(ms - ViewLengthMs / 10, 0, Math.Max(0, DurationMs - ViewLengthMs));
    }

    // ------------------------------------------------------------------
    // Zoom
    // ------------------------------------------------------------------

    public void Zoom(double factor, int anchorMs)
    {
        int newLength = (int)Math.Clamp(ViewLengthMs / factor, 2000, Math.Max(2000, DurationMs));
        double rel = ViewLengthMs == 0 ? 0.5 : Math.Clamp((anchorMs - ViewStartMs) / (double)ViewLengthMs, 0, 1);
        ViewLengthMs = newLength;
        ViewStartMs = (int)Math.Clamp(anchorMs - rel * newLength, 0, Math.Max(0, DurationMs - newLength));
    }

    public void Scroll(int deltaMs) => ViewStartMs = Math.Clamp(ViewStartMs + deltaMs, 0, Math.Max(0, DurationMs - ViewLengthMs));

    /// <summary>Vue d'ensemble : centre la fenetre visible sur un instant (clic ou glisser dans la bande de survol).</summary>
    public void CenterView(int ms) => ViewStartMs = Math.Clamp(ms - ViewLengthMs / 2, 0, Math.Max(0, DurationMs - ViewLengthMs));

    [RelayCommand] private void ZoomIn() => Zoom(2, PlayheadMs);
    [RelayCommand] private void ZoomOut() => Zoom(0.5, PlayheadMs);
    [RelayCommand] private void ZoomAll() { ViewStartMs = 0; ViewLengthMs = Math.Max(1000, DurationMs); }

    /// <summary>Zoom sur les 20 s autour du marqueur selectionne.</summary>
    [RelayCommand]
    private void ZoomSelected()
    {
        int center = MarkerValue(SelectedMarker) ?? PlayheadMs;
        ViewLengthMs = Math.Min(20_000, Math.Max(1000, DurationMs));
        ViewStartMs = Math.Clamp(center - ViewLengthMs / 2, 0, Math.Max(0, DurationMs - ViewLengthMs));
    }

    // Commandes utilisees par le controle de forme d'onde (souris)
    [RelayCommand] private void MoveMarkerTo(MarkerMove m) => MoveMarker(m.Marker, m.Ms, m.Continuing);
    [RelayCommand] private void EndDrag() => EndGesture();
    [RelayCommand] private void SeekTo(int ms) => Seek(ms);
    [RelayCommand] private void ScrubTo(int ms) => Scrub(ms);
    [RelayCommand] private void ZoomAt(ZoomRequest z) => Zoom(z.Factor, z.AnchorMs);
    [RelayCommand] private void ScrollBy(int ms) => Scroll(ms);
    [RelayCommand] private void CenterViewAt(int ms) => CenterView(ms);
}

/// <summary>Deplacement d'un marqueur par la souris ; Continuing = un pas d'un glisser en cours (une seule annulation par glisser).</summary>
public sealed record MarkerMove(CueMarker Marker, int Ms, bool Continuing = false);

/// <summary>Une ligne de la liste des marqueurs : libelle, valeur editable (mm:ss.mmm), origine, erreur eventuelle et les boutons.</summary>
public sealed partial class MarkerRowViewModel : ObservableObject
{
    private readonly CueEditorViewModel _owner;

    public MarkerRowViewModel(CueEditorViewModel owner, CueMarker marker)
    {
        _owner = owner;
        Marker = marker;
        // Vocabulaire du glossaire (docs/ux/vocabulaire.md) : debut, fin d'intro (bouton « Intro »), outro, enchainement, fin, extrait,
        // boucle, ancre ; jamais CUE-IN, SEGUE, HOOK a l'ecran. Lettres inchangees (I N R S O H J L A).
        (Label, Noun, Hint, ColorKey, Key) = marker switch
        {
            CueMarker.CueIn => ("Début", "le début", "premier instant audible", "Brush.Ready", "I"),
            CueMarker.IntroEnd => ("Intro", "la fin d'intro", "fin d'intro : on peut parler jusque-là", "Brush.Mode.Auto", "N"),
            CueMarker.Intro2 => ("Intro 2", "Intro 2", "deuxième point de parole", "Brush.Mode.Auto", "N"),
            CueMarker.Intro3 => ("Intro 3", "Intro 3", "troisième point de parole", "Brush.Mode.Auto", "N"),
            CueMarker.HookIn => ("Extrait", "le début d'extrait", "début du passage teaser (extraits à venir)", "Brush.Type.Ad", "H"),
            CueMarker.HookOut => ("Fin d'extrait", "la fin d'extrait", "fin du passage teaser", "Brush.Type.Ad", "J"),
            CueMarker.LoopIn => ("Boucle", "le début de boucle", "début de boucle (tapis)", "Brush.Type.Bed", "L"),
            CueMarker.LoopOut => ("Fin de boucle", "la fin de boucle", "retour au début de boucle", "Brush.Type.Bed", "L"),
            CueMarker.OutroStart => ("Outro", "le début d'outro", "début de la partie finale : parole possible jusqu'à la fin", "Brush.Type.Voicetrack", "R"),
            CueMarker.Segue => ("Enchaînement", "l'enchaînement", "le suivant démarre ici", "Brush.Alert", "S"),
            CueMarker.Anchor => ("Ancre", "l'ancre", "tombe pile sur l'heure fixe", "Brush.Focus", "A"),
            _ => ("Fin", "la fin", "dernier instant utile", "Brush.OnAir", "O"),
        };
    }

    public CueMarker Marker { get; }
    /// <summary>Nom du marqueur a l'ecran (bouton, table, drapeau) : « Début », « Intro », « Enchaînement », « Fin »…</summary>
    public string Label { get; }
    /// <summary>Le meme avec son article, pour une phrase : « le début », « l'enchaînement », « la fin d'intro ».</summary>
    public string Noun { get; }
    public string Hint { get; }
    public string ColorKey { get; }
    /// <summary>Touche qui pose ce marqueur au curseur (ecrite sur le bouton ◉).</summary>
    public string Key { get; }
    /// <summary>Libelle des boutons de la rangee principale : le nom lui-meme (Début, Intro, Outro, Enchaînement, Fin).</summary>
    public string ShortLabel => Label;

    public int? ValueMs => _owner.MarkerValue(Marker);
    public bool HasValue => ValueMs is not null;
    /// <summary>Valeur au format unique du cue (« 0:00.18 ») ; « — » quand le marqueur n'est pas pose.</summary>
    public string ValueText => ValueMs is { } v ? CueTime.Format(v) : "—";
    public bool IsManual => _owner.IsManual(Marker);
    public bool IsSelected => _owner.SelectedMarker == Marker;
    /// <summary>Supprime pour de bon (« aucun », contrat 1.37).</summary>
    public bool IsNone => _owner.IsNone(Marker);
    public string OriginText => IsNone ? "supprimé" : IsManual ? "manuel" : HasValue ? (_owner.AutoValue(Marker) is not null ? "auto" : "") : "non posé";
    /// <summary>« Auto » quand l'analyse propose une valeur (ou que le marqueur est supprime), « Effacer » sinon (tous suppriment la surcharge manuelle).</summary>
    public string ResetLabel => _owner.AutoValue(Marker) is not null || IsNone ? "Auto" : "Effacer";
    /// <summary>Meme action, pour le menu contextuel des boutons : « Automatique » ou « Effacer ».</summary>
    public string ResetMenuLabel => _owner.AutoValue(Marker) is not null || IsNone ? "Automatique" : "Effacer";
    /// <summary>Aussi quand le marqueur manque alors que l'analyse en propose un (ligne de playlist sans ce marqueur) : « Auto » le remet.</summary>
    public bool CanReset => IsManual || IsNone || (HasValue && _owner.AutoValue(Marker) is null) || (!HasValue && _owner.AutoValue(Marker) is not null);
    /// <summary>Infobulle du bouton « Auto » / « Effacer ».</summary>
    public string ResetHint => (_owner.AutoValue(Marker) is not null || IsNone ? "Revenir à la valeur automatique" : "Effacer la valeur posée à la main") + $" ({ShortcutCatalog.Display("Shift+Delete")})";
    /// <summary>Le bouton « Supprimer » existe pour ce marqueur : fin d'intro, outro, enchainement (jamais le debut ni la fin).</summary>
    public bool CanBeNone => CueEditorViewModel.CanBeNone(Marker);
    public bool CanRemove => _owner.CanRemoveMarker(Marker);
    /// <summary>Nom accessible de la corbeille : « Supprimer l'enchaînement », « Supprimer le début d'outro »…</summary>
    public string RemoveName => $"Supprimer {Noun}";
    /// <summary>Infobulle de « Supprimer » : ce que fait le geste, ou pourquoi il n'est pas offert (serveur trop ancien), ou qu'il est deja fait.</summary>
    public string RemoveHint => _owner.NoneUnavailableReason is { } reason ? reason
        : IsNone ? CueEditorViewModel.RemovedText(Marker) + (Marker == CueMarker.Segue ? " : « Auto » le remet" : " : « Auto » la remet")
        : !HasValue ? $"{Label} : aucun marqueur à supprimer"
        : $"Supprimer {Noun}, même si l'analyse en propose une valeur ({ShortcutCatalog.Display("Delete")})";
    /// <summary>Message de CueRules qui concerne cette ligne, dans le vocabulaire du poste ; vide si elle est coherente.</summary>
    public string ErrorText => string.Join(" ", _owner.Errors.Where(e => CueEditorViewModel.MarkersOf(e).Contains(Marker)).Select(CueEditorViewModel.Say));
    public bool HasError => ErrorText.Length > 0;
    public string SetHereHint => $"Poser {Noun} au curseur ({Key})";

    /// <summary>Champ de saisie mm:ss.mmm ; Entree ou perte de focus valide, Echap remet la valeur.</summary>
    [ObservableProperty] private string _editText = "";

    public void Refresh()
    {
        OnPropertyChanged(nameof(ValueMs)); OnPropertyChanged(nameof(HasValue)); OnPropertyChanged(nameof(ValueText)); OnPropertyChanged(nameof(IsManual));
        OnPropertyChanged(nameof(IsSelected)); OnPropertyChanged(nameof(OriginText)); OnPropertyChanged(nameof(ResetLabel)); OnPropertyChanged(nameof(ResetMenuLabel)); OnPropertyChanged(nameof(CanReset));
        OnPropertyChanged(nameof(IsNone)); OnPropertyChanged(nameof(ResetHint)); OnPropertyChanged(nameof(CanRemove)); OnPropertyChanged(nameof(RemoveHint));
        OnPropertyChanged(nameof(ErrorText)); OnPropertyChanged(nameof(HasError));
        EditText = ValueMs is { } v ? CueTime.Format(v) : "";
    }

    /// <summary>Le champ montre-t-il la valeur courante telle qu'elle s'ecrit ? (un temps au centieme ne doit pas deplacer un marqueur pose a la milliseconde)</summary>
    private bool ShowsCurrentValue(string text) => ValueMs is { } v && string.Equals(text, CueTime.Format(v), StringComparison.Ordinal);

    /// <summary>Valide la saisie : vrai si le marqueur a ete deplace. Un texte vide efface le marqueur ; un texte invalide est remis a la valeur courante.</summary>
    public bool CommitEdit()
    {
        string text = EditText.Trim();
        if (text.Length == 0)
        {
            if (HasValue && CanReset) { _owner.SelectMarkerCommand.Execute(Marker); _owner.ResetMarker(Marker); return true; }
            Refresh();
            return false;
        }
        if (ShowsCurrentValue(text)) { Refresh(); return false; }
        if (!CueTime.TryParse(text, out int ms))
        {
            _owner.Status = $"{Label} : temps illisible « {text} » (attendu m:ss.cc, par exemple 2:35.12)";
            Refresh();
            return false;
        }
        if (ValueMs == ms) { Refresh(); return false; }
        _owner.SelectMarkerCommand.Execute(Marker);
        _owner.MoveMarker(Marker, ms);
        if (ValueMs != ms) _owner.Status = $"{Label} ramené à {CueTime.Format(ValueMs ?? ms)} (entre ses voisins)";
        return true;
    }

    public void CancelEdit() => Refresh();

    [RelayCommand] private void Select() => _owner.SelectMarkerCommand.Execute(Marker);
    [RelayCommand] private void Nudge(int deltaMs) { _owner.SelectMarkerCommand.Execute(Marker); _owner.MoveMarker(Marker, (ValueMs ?? _owner.PlayheadMs) + deltaMs); }
    [RelayCommand] private void SetHere() { _owner.SelectMarkerCommand.Execute(Marker); _owner.MoveMarker(Marker, _owner.PlayheadMs); }
    [RelayCommand] private void Reset() { _owner.SelectMarkerCommand.Execute(Marker); _owner.ResetMarker(Marker); }
    /// <summary>« Supprimer » (contrat 1.37) : fin d'intro, outro, enchainement.</summary>
    [RelayCommand] private void Remove() { _owner.SelectMarkerCommand.Execute(Marker); _owner.RemoveMarker(Marker); }
    /// <summary>« écouter » : l'extrait autour du marqueur, comme a l'antenne (voir <see cref="CueEditorViewModel.TestMarker"/>).</summary>
    [RelayCommand] private void Test() { _owner.SelectMarkerCommand.Execute(Marker); _owner.TestMarker(Marker); }
    /// <summary>Place le curseur sur le marqueur (clic sur la valeur).</summary>
    [RelayCommand] private void GoTo() { _owner.SelectMarkerCommand.Execute(Marker); if (ValueMs is { } v) _owner.Seek(v); }
}
public sealed record ZoomRequest(double Factor, int AnchorMs);
