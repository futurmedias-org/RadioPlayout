using CommunityToolkit.Mvvm.ComponentModel;
using Fmt = Radio.Client.Presentation.ViewModels.TimeText;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Une ligne de playlist. Aucune dependance a un framework d'interface : testable sans UI.</summary>
public sealed partial class PlaylistItemViewModel : ObservableObject
{
    public PlaylistItemViewModel(long id, ItemType type, string artist, string title, TimeSpan duration, TimeSpan intro, TimeSpan outro, string category)
    {
        Id = id;
        Type = type;
        Artist = artist;
        Title = title;
        Duration = duration;
        Intro = intro;
        Outro = outro;
        Category = category;
        AirLength = duration > DemoMix ? duration - DemoMix : duration;
    }

    /// <summary>Point de mix de la demonstration (sans serveur) : sa simulation enchaine 3 s avant la fin.</summary>
    public static readonly TimeSpan DemoMix = TimeSpan.FromSeconds(3);

    /// <summary>
    /// Temps d'antenne jusqu'au depart du suivant (complement ADR-0011 du 2026-09-29) : relie a un serveur, la mesure du moteur et du
    /// generateur (<see cref="Radio.Automation.AirTime"/> : segue, sinon cue-out, 0 pour une commande) ; en demonstration, la duree moins
    /// le point de mix de la simulation.
    /// </summary>
    public TimeSpan AirLength { get; set; }

    /// <summary>Heure de depart imposee (heure fixe, ancre comprise, ou heure souple), heure locale ; null = enchainee ou inconnue.</summary>
    public DateTime? FixedAt { get; set; }

    public long Id { get; }
    /// <summary>Identifiant du media en base (null en demonstration : l'identifiant de ligne en tient lieu).</summary>
    public long? MediaItemId { get; init; }
    /// <summary>Chemin du fichier tel que connu du serveur (vide en demonstration).</summary>
    public string FilePath { get; init; } = "";
    /// <summary>Marqueurs de la ligne tels que le serveur les joue (null en demonstration : ceux du media font foi).</summary>
    public Radio.Contracts.CuePointsDto? Cues { get; set; }
    public ItemType Type { get; }
    public string TypeLabel => Labels.Type(Type);
    public string Artist { get; }
    public string Title { get; }
    public TimeSpan Duration { get; }
    public TimeSpan Intro { get; }
    public TimeSpan Outro { get; }
    public string Category { get; }

    /// <summary>Nom de l'element, partout le meme (regle T7) : « Artiste — Titre », le titre seul sans artiste.</summary>
    public string ItemLabel => Fmt.ItemLabel(Artist, Title);

    /// <summary>Nom de l'element entre guillemets, pour une phrase ou une confirmation.</summary>
    public string ItemQuoted => Fmt.ItemQuoted(Artist, Title);

    public string DurationText => Fmt.Duration(Duration);
    public string IntroText => Intro > TimeSpan.Zero ? Fmt.Duration(Intro) : "";
    public string OutroText => Outro > TimeSpan.Zero ? Fmt.Duration(Outro) : "";

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(TimingLabel), nameof(IsHardTime), nameof(IsSoftTime))]
    private ItemTiming _timing;

    /// <summary>Heure fixe (H) : la ligne part a son heure, ce qui precede est coupe ; marqueur ecrit dans la playlist.</summary>
    public bool IsHardTime => Timing == ItemTiming.Hard;
    /// <summary>Heure souple (S) : la ligne attend son heure, jamais avant.</summary>
    public bool IsSoftTime => Timing == ItemTiming.Soft;

    /// <summary>La ligne est le suivant (deck pret) : la playlist du nouveau poste la marque en vert. Posee par l'ecran d'antenne.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasAirStateLabel))] private bool _isNextUp;

    /// <summary>
    /// Puce d'etat d'antenne de la ligne a venir, en capitales : « PART » (engagee ou depart dans moins de 20 s : elle ne se
    /// retire ni ne se deplace plus), « PRÊT » (chargee sur un deck), « SUIVANT » (le suivant, pas encore charge) ; null sinon. Posee par
    /// <see cref="MainViewModel.RefreshEditGuards"/>.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasAirStateLabel), nameof(IsLeaving), nameof(IsReadyState))] private string? _airStateLabel;

    /// <summary>Infobulle de la puce : ce qu'elle veut dire pour les gestes.</summary>
    [ObservableProperty] private string? _airStateTip;

    public bool HasAirStateLabel => AirStateLabel is not null;
    /// <summary>La puce dit « PART » : ton d'alerte (le libelle reste ecrit).</summary>
    public bool IsLeaving => AirStateLabel == "PART";
    /// <summary>La puce dit « PRÊT » ou « SUIVANT » : ton du suivant.</summary>
    public bool IsReadyState => AirStateLabel is not null && !IsLeaving;

    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsPlaying), nameof(IsPlayed), nameof(IsMissing), nameof(TimeText), nameof(TimeIsReal), nameof(RemainingText), nameof(HasIntroCountdown), nameof(IntroCountdownText), nameof(ShowOnAirBadge))]
    private ItemStatus _status;

    /// <summary>Heure de passage projetee (backtiming) ; recalculee par le ViewModel principal.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(TimeText))]
    private DateTime _scheduledAt;

    /// <summary>Heure reelle de depart pour les elements deja joues.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(TimeText), nameof(TimeIsReal))]
    private DateTime? _playedAt;

    /// <summary>Reste a jouer (uniquement pour l'element en cours).</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(RemainingText))]
    private TimeSpan _remaining;

    /// <summary>Intro restante de l'element a l'antenne (compte a rebours de parole) ; zero hors intro.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IntroCountdownText), nameof(HasIntroCountdown), nameof(ShowOnAirBadge))]
    private TimeSpan _introRemaining;

    /// <summary>« INTRO », ou « INTRO 2 » quand plusieurs points de parole existent : le libelle du deck a l'antenne, pose par le ViewModel principal.</summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IntroCountdownText))]
    private string _introLabel = "INTRO";

    public bool HasIntroCountdown => Status == ItemStatus.Playing && IntroRemaining > TimeSpan.Zero;
    /// <summary>« INTRO 0:07 » : le meme decompte que la puce du deck, a la seconde superieure (TimeText.Countdown).</summary>
    public string IntroCountdownText => HasIntroCountdown ? IntroLabel + " " + Fmt.Countdown(IntroRemaining) : "";
    /// <summary>Colonne d'etat de la playlist : ON AIR sur la ligne a l'antenne, sauf pendant l'intro ou le decompte prend sa place.</summary>
    public bool ShowOnAirBadge => IsPlaying && !HasIntroCountdown;

    public string TimingLabel => Labels.Timing(Timing);
    public bool IsPlaying => Status == ItemStatus.Playing;
    public bool IsPlayed => Status == ItemStatus.Played;
    public bool IsMissing => Status == ItemStatus.Missing;
    public bool TimeIsReal => PlayedAt is not null;
    public string TimeText => Fmt.TimeOfDay(PlayedAt ?? ScheduledAt);
    /// <summary>Reste de la ligne a l'antenne, au format du deck : « −3:03 », dixiemes sous 10 s ; vide ailleurs.</summary>
    public string RemainingText => IsPlaying ? Fmt.Remaining(Remaining) : "";

    /// <summary>Heure de log d'origine (UTC) quand la ligne vient du log principal (contrat 1.4) ; null sinon (ecran, insertion, demonstration).</summary>
    public DateTime? LogHourUtc { get; set; }

    /// <summary>
    /// Heure de fin projetee (colonne « Fin », complement ADR-0011 du 2026-09-30) : depart plus temps d'antenne (<see cref="AirLength"/>, la
    /// mesure du moteur), c'est-a-dire le depart du suivant enchaine ; a l'antenne, maintenant plus le reste. Null pour une ligne passee.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(EndText))]
    private DateTime? _endAt;

    public string EndText => EndAt is { } e ? Fmt.TimeOfDay(e) : "";

    /// <summary>
    /// Ligne de synthese non jouable sous la derniere ligne de l'heure : « Fin de l'heure 01:59:54 · top 02:00:00 », suivie du trou comble
    /// par le bouche-trou ou du debordement coupe en fondu ; null sur les autres lignes.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasHourEnd))]
    private string? _hourEndText;

    /// <summary>La fin de l'heure sort de la fenetre du top (trou de plus de 5 s, debordement de plus de 10 s) : ecrite en ambre.</summary>
    [ObservableProperty] private bool _isHourEndAlert;

    public bool HasHourEnd => HourEndText is not null;

    /// <summary>
    /// Nom de l'ecran (liste separee) auquel la ligne appartient, « Écran pub H15 » (contrat 1.5, complement ADR-0011 du 2026-09-30) : ecran
    /// integre a l'heure par un creneau Ecran, ou insere par son evenement. Null hors ecran (ou serveur plus ancien : pas de groupe).
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(IsInScreen))]
    private string? _screen;

    public bool IsInScreen => !string.IsNullOrEmpty(Screen);

    /// <summary>
    /// En-tete du groupe, pose sur la premiere ligne d'un ecran : « ÉCRAN PUB H15 · 1:35 » (nom en capitales, temps d'antenne du groupe) ;
    /// null sur les autres lignes. Bande non jouable au-dessus de la ligne, dans la couleur de la categorie pub.
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasScreenHeader))]
    private string? _screenHeaderText;

    public bool HasScreenHeader => ScreenHeaderText is not null;

    /// <summary>
    /// En-tete d'heure de log, pose sur la premiere ligne de chaque heure presente dans la playlist : « 22H · 14 À VENIR », « 22H » quand plus rien
    /// n'est a venir ; null sur les autres lignes. Bande non jouable, d'ou l'on retire l'heure entiere (contrat 1.17).
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasHourHeader))]
    private string? _hourHeaderText;

    public bool HasHourHeader => HourHeaderText is not null;

    /// <summary>L'en-tete propose de retirer l'heure : il lui reste des lignes a venir.</summary>
    [ObservableProperty] private bool _canRemoveHour;

    /// <summary>
    /// En-tete d'heure : le LOG de l'heure a ete modifie depuis son chargement (contrat 1.35) ; la playlist passe telle qu'elle etait chargee.
    /// L'en-tete porte la puce « LOG MODIFIÉ » et le bouton « RECHARGER… ».
    /// </summary>
    [ObservableProperty] private bool _hourLogChanged;

    /// <summary>
    /// Voix posee pendant la ligne (contrat 1.6, complement ADR-0014 du 2026-10-01) : « 🎙 voix 0:12 à 1:30 · −12 dB » sous le titre ; null
    /// sans voix (ou serveur plus ancien).
    /// </summary>
    [ObservableProperty]
    [NotifyPropertyChangedFor(nameof(HasOverlay), nameof(OverlayText), nameof(OverlayDetail))]
    private Radio.Contracts.VoiceOverlayDto? _overlay;

    public bool HasOverlay => Overlay is not null;
    public string OverlayText => Overlay is { } o ? VoiceOverlayText.Badge(o) : "";
    public string OverlayDetail => Overlay is { } o ? VoiceOverlayText.Detail(o, (int)AirLength.TotalMilliseconds) : "";

    /// <summary>La ligne peut porter une voix posee : un fichier audio (pas une commande, un flux, un voice track ni une ligne d'ecran).</summary>
    public bool CanHostVoice => !IsInScreen && Type is not (ItemType.Command or ItemType.Stream or ItemType.Voicetrack);

    /// <summary>
    /// En-tetes des groupes d'ecran d'une liste de lignes : chaque suite de lignes consecutives du meme ecran recoit un en-tete sur sa premiere
    /// ligne, avec le temps d'antenne total du groupe ; les autres lignes n'en ont pas. Partage par la playlist d'antenne.
    /// </summary>
    public static void ApplyScreenHeaders(IReadOnlyList<PlaylistItemViewModel> items)
    {
        for (int i = 0; i < items.Count; i++)
        {
            var item = items[i];
            string? header = null;
            if (item.IsInScreen && (i == 0 || items[i - 1].Screen != item.Screen))
            {
                long ms = 0;
                for (int k = i; k < items.Count && items[k].Screen == item.Screen; k++) ms += (long)items[k].AirLength.TotalMilliseconds;
                header = Radio.Contracts.ScreenGroupText.Header(item.Screen!, ms);
            }
            if (item.ScreenHeaderText != header) item.ScreenHeaderText = header;
        }
    }

    /// <summary>Libelle d'une heure de log dans le fuseau de la station : « 22h ».</summary>
    public static string HourLabel(DateTime hourUtc, TimeZoneInfo tz) => $"{TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hourUtc, DateTimeKind.Utc), tz):HH}h";

    /// <summary>
    /// En-tetes d'heure d'une liste de lignes : la premiere ligne de chaque heure de log recoit l'en-tete, avec le nombre de lignes encore a venir,
    /// meme si une insertion a la main coupe l'heure en deux. Vrai quand une heure a gagne ou perdu sa possibilite d'etre retiree.
    /// </summary>
    public static bool ApplyHourHeaders(IReadOnlyList<PlaylistItemViewModel> items, TimeZoneInfo tz, IReadOnlySet<DateTime>? logChanged = null)
    {
        var upcoming = new Dictionary<DateTime, int>();
        foreach (var item in items)
            if (item.LogHourUtc is { } h && item.Status == ItemStatus.Queued) upcoming[h] = upcoming.GetValueOrDefault(h) + 1;
        var seen = new HashSet<DateTime>();
        bool changed = false;
        foreach (var item in items)
        {
            string? header = null;
            bool canRemove = false;
            bool changedLog = false;
            if (item.LogHourUtc is { } h && seen.Add(h))
            {
                int n = upcoming.GetValueOrDefault(h);
                string hour = HourLabel(h, tz).ToUpperInvariant();
                header = n > 0 ? $"{hour} · {n} À VENIR" : hour;
                canRemove = n > 0;
                changedLog = logChanged?.Contains(h) == true;
            }
            if (item.HourHeaderText != header) item.HourHeaderText = header;
            if (item.CanRemoveHour != canRemove) { item.CanRemoveHour = canRemove; changed = true; }
            if (item.HourLogChanged != changedLog) { item.HourLogChanged = changedLog; changed = true; }
        }
        return changed;
    }
}
