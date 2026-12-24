using System.IO;
using System.Collections.ObjectModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Onglets de la fenetre Programmation, dans l'ordre du metier (refonte 2026-10, audit § 3) : on lit le LOG, on affecte la GRILLE, on
/// construit les HORLOGES qu'elle affecte, puis les SÉQUENCES, les RÈGLES et les CAMPAGNES. Les onglets se designent par leur nom, jamais
/// par un index code en dur (l'index de <see cref="LogEditorViewModel.SelectedTabIndex"/> suit cet ordre).
/// VoiceTracks (contrat 1.13, poste Avalonia seulement) : les voix a preparer a l'avance ; l'ancienne fenetre Windows n'a pas cet onglet.
/// </summary>
public enum ProgrammingTab { Log = 0, Grid = 1, Clocks = 2, Sequences = 3, Rules = 4, Campaigns = 5, VoiceTracks = 6 }

/// <summary>Noms des onglets et arguments de lancement qui ouvrent la fenetre Programmation sur un onglet.</summary>
public static class ProgrammingTabs
{
    /// <summary>Nom affiche dans la barre d'onglets : LOG, GRILLE, HORLOGES, SÉQUENCES, RÈGLES, CAMPAGNES, VOICE TRACK.</summary>
    public static string Name(ProgrammingTab tab) => tab switch
    {
        ProgrammingTab.Log => "LOG",
        ProgrammingTab.Grid => "GRILLE",
        ProgrammingTab.Clocks => "HORLOGES",
        ProgrammingTab.Sequences => "SÉQUENCES",
        ProgrammingTab.Rules => "RÈGLES",
        ProgrammingTab.VoiceTracks => "VOICE TRACK",
        _ => "CAMPAGNES",
    };

    /// <summary>Argument de lancement de chaque onglet (« --grid »…) ; « --log-editor » ouvre le LOG.</summary>
    public static readonly IReadOnlyDictionary<string, ProgrammingTab> Arguments = new Dictionary<string, ProgrammingTab>(StringComparer.OrdinalIgnoreCase)
    {
        ["--log-editor"] = ProgrammingTab.Log,
        ["--grid"] = ProgrammingTab.Grid,
        ["--clocks"] = ProgrammingTab.Clocks,
        ["--sequences"] = ProgrammingTab.Sequences,
        ["--rules"] = ProgrammingTab.Rules,
        ["--campaigns"] = ProgrammingTab.Campaigns,
    };

    /// <summary>Onglet demande par la ligne de commande (le dernier argument d'onglet l'emporte), null si aucun.</summary>
    public static ProgrammingTab? FromArguments(IEnumerable<string> args)
    {
        ProgrammingTab? tab = null;
        foreach (var a in args) if (Arguments.TryGetValue(a, out var t)) tab = t;
        return tab;
    }
}

/// <summary>
/// Une heure de la journee dans l'editeur : generee ou non, planifiee ou deja chargee, conflits, ecart de duree, et ses lignes (un bloc
/// repliable dans la liste du jour, comme les blocs horaires de mAirList).
/// </summary>
public sealed partial class LogHourViewModel : ObservableObject
{
    /// <summary>Tolerance de fin d'heure (audit § 4) : en dessous de −5 s l'heure laisse un trou, au-dela de +10 s le dernier titre est coupe.</summary>
    public const int ShortToleranceMs = 5_000, LongToleranceMs = 10_000;

    private readonly TimeZoneInfo _tz;

    public LogHourViewModel(DateTime hourStartUtc, TimeZoneInfo tz)
    {
        HourStartUtc = hourStartUtc;
        _tz = tz;
        Label = TimeText.HourMinute(TimeZoneInfo.ConvertTimeFromUtc(hourStartUtc, tz));
    }

    public DateTime HourStartUtc { get; }
    public string Label { get; }
    public LogHourDto? Dto { get; private set; }

    /// <summary>Lignes de l'heure, dans l'ordre (vide si l'heure n'est pas generee). Reconstruites a chaque <see cref="Apply"/>.</summary>
    public IReadOnlyList<LogEntryViewModel> Lines { get; private set; } = Array.Empty<LogEntryViewModel>();

    [ObservableProperty] private string _clockName = "—";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateLabel), nameof(IsGenerated), nameof(IsLoaded), nameof(IsEditable), nameof(IsLogEditable), nameof(DeltaText), nameof(CountText), nameof(IsShort), nameof(IsLong), nameof(SummaryText))] private int _state = -1;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasErrors), nameof(HasWarnings), nameof(ConflictText), nameof(HasConflicts), nameof(BadgeText))] private int _errors;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasWarnings), nameof(ConflictText), nameof(HasConflicts), nameof(BadgeText))] private int _warnings;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DeltaText), nameof(IsShort), nameof(IsLong), nameof(SummaryText))] private int _deltaMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CountText), nameof(SummaryText))] private int _count;
    /// <summary>Audit (ADR-0031) : « modifiée par julie (10.0.0.12) le mar. 22/09 à 14:05 », « générée le jeu. 01/10 à 03:30 ».</summary>
    [ObservableProperty] private string _auditText = "";
    /// <summary>Bloc deplie dans la liste du jour (l'heure choisie l'est toujours).</summary>
    [ObservableProperty] private bool _isExpanded;
    /// <summary>Heure choisie (rail et en-tete de bloc mis en evidence).</summary>
    [ObservableProperty] private bool _isCurrent;
    /// <summary>Le nom de l'horloge change a cette heure : le rail l'ecrit au-dessus (jamais repete sur 24 lignes).</summary>
    [ObservableProperty] private bool _showClockName;
    /// <summary>Temps d'antenne total des lignes : « 1:01:20 ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText))] private string _totalText = "";

    /// <summary>-1 non generee, 0 planifiee (editable), 1 chargee dans la playlist (se modifie dans la playlist), 2 heure d'ecran integree a l'heure principale (editable : la copie suit).</summary>
    public string StateLabel => State switch { < 0 => "NON GÉNÉRÉE", 0 => "PLANIFIÉE", 2 => "INTÉGRÉE", _ => "CHARGÉE" };
    public bool IsGenerated => State >= 0;
    public bool IsLoaded => State == 1;
    public bool IsEditable => State is 0 or 2;
    /// <summary>
    /// Log d'une heure chargee modifiable (contrat 1.35) : pose par l'editeur (serveur assez recent, liste principale, heure ni libre ni
    /// passee). Remplacer, retirer, deplacer et inserer suivent <see cref="IsLogEditable"/> ; les voix et l'import restent sur <see cref="IsEditable"/>.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsLogEditable))] private bool _loadedEditable;
    /// <summary>Les lignes de l'heure se modifient ici : heure planifiee, ou chargee et modifiable (<see cref="LoadedEditable"/>).</summary>
    public bool IsLogEditable => IsEditable || (IsLoaded && LoadedEditable);
    /// <summary>Le log de l'heure chargee a change depuis son chargement : la playlist d'antenne ne le suit pas encore (puce « LOG MODIFIÉ »).</summary>
    [ObservableProperty] private bool _isLogChanged;
    /// <summary>« LOG MODIFIÉ » : la puce de l'heure.</summary>
    public static readonly string LogChangedLabel = LoadedHourReload.ChangedChip;
    public bool HasErrors => Errors > 0;
    public bool HasWarnings => Errors == 0 && Warnings > 0;
    public bool HasConflicts => Errors > 0 || Warnings > 0;
    /// <summary>Trou : l'heure finit plus de 5 s avant 60:00 (silence possible, ecrit en ambre gras).</summary>
    public bool IsShort => IsGenerated && DeltaMs < -ShortToleranceMs;
    /// <summary>
    /// Heure libre (contrat 1.29) : elle passe en entier, rien n'y est coupe, l'heure suivante reprend calee sur l'heure a sa fin.
    /// Ecrit « HEURE LIBRE » dans le resume et sur une puce ; son debordement n'est pas un defaut.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsLong), nameof(SummaryText))] private bool _isFree;
    /// <summary>Debordement : l'heure depasse 60:00 de plus de 10 s (le dernier titre sera coupe, ecrit en ambre) ; jamais pour une heure libre.</summary>
    public bool IsLong => IsGenerated && !IsFree && DeltaMs > LongToleranceMs;
    /// <summary>Ecart signe « +1:20 », « −0:24 » ; vide quand l'heure n'est pas generee.</summary>
    public string DeltaText => IsGenerated ? TimeText.Signed(DeltaMs) : "";
    public string CountText => !IsGenerated ? "" : Count == 1 ? "1 élément" : $"{Count} éléments";
    /// <summary>« 2 à corriger · 1 à vérifier », « 1 à vérifier », vide quand l'heure est propre.</summary>
    public string ConflictText => ScheduleConflictText.Counts(Errors, Warnings);
    /// <summary>Pastille du rail, une seule gravite : « 2 à corriger » s'il y a a corriger, sinon « 1 à vérifier » (le detail en infobulle).</summary>
    public string BadgeText => Errors > 0 ? ScheduleConflictText.Counts(Errors, 0) : ScheduleConflictText.Counts(0, Warnings);
    /// <summary>Emplacements voice track encore vides de l'heure (contrat 1.13).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText))] private int _voicesToRecord;
    /// <summary>
    /// Resume de l'en-tete de bloc : « PLANIFIÉE · 30 éléments · 1:01:20 · écart +1:20 », suivi de « · 2 voix à enregistrer » quand des
    /// emplacements voice track attendent leur voix.
    /// </summary>
    public string SummaryText => !IsGenerated ? StateLabel : $"{StateLabel}{(IsFree ? " · " + FreeLabel : "")} · {CountText} · {TotalText} · écart {DeltaText}" + (VoicesToRecord > 0 ? $" · {VoicesToRecord} voix à enregistrer" : "");

    /// <summary>« HEURE LIBRE » : l'etat ecrit dans le resume et sur la puce de l'heure.</summary>
    public static readonly string FreeLabel = FreeHourRules.Label.ToUpperInvariant();

    private IReadOnlyDictionary<int, IReadOnlyList<ScheduleConflictDto>?> _screenConflicts = new Dictionary<int, IReadOnlyList<ScheduleConflictDto>?>();

    /// <summary>
    /// Conflits a montrer pour l'heure : les siens, puis ceux (a corriger, a verifier) des heures d'ecran integrees a cette heure de la liste
    /// principale. Le serveur ecrit le conflit d'un ecran dans l'heure de l'ecran (une condition dans l'horloge d'un ecran, un spot manquant…) :
    /// sans eux, l'heure principale qui joue cet ecran se disait propre. Leur phrase nomme l'ecran ; ils n'ont pas de position dans cette heure.
    /// </summary>
    public IReadOnlyList<ScheduleConflictDto> Conflicts { get; private set; } = Array.Empty<ScheduleConflictDto>();

    /// <summary>
    /// Applique le contenu serveur de l'heure (null = non generee) et reconstruit ses lignes. <paramref name="screenConflicts"/> : conflits des heures
    /// d'ecran de la meme heure, par liste (null : ceux deja connus, apres une operation sur l'heure) ; seuls ceux des ecrans integres a l'heure comptent.
    /// </summary>
    public void Apply(LogHourDto? dto, DateTime? nowUtc = null, IReadOnlyDictionary<int, IReadOnlyList<ScheduleConflictDto>?>? screenConflicts = null)
    {
        Dto = dto;
        if (screenConflicts is not null) _screenConflicts = screenConflicts;
        Conflicts = dto is null ? Array.Empty<ScheduleConflictDto>() : dto.Conflicts.Concat(ScreenConflictsOf(dto)).ToList();
        if (dto is null)
        {
            Lines = Array.Empty<LogEntryViewModel>();
            State = -1; ClockName = "—"; Errors = 0; Warnings = 0; DeltaMs = 0; Count = 0; AuditText = ""; TotalText = ""; VoicesToRecord = 0; IsFree = false; IsLogChanged = false;
            return;
        }
        AuditText = Audit(dto, _tz);
        IsFree = dto.IsFree;
        State = dto.State;
        IsLogChanged = LoadedHourReload.ChangedSinceLoad(dto);
        ClockName = dto.ClockName ?? "—";
        Errors = Conflicts.Count(c => c.Severity == ConflictSeverity.Error);
        Warnings = Conflicts.Count(c => c.Severity == ConflictSeverity.Warning);
        DeltaMs = dto.DeltaMs;
        Count = dto.Entries.Count;
        VoicesToRecord = dto.Entries.Count(e => e.IsEmptyVoiceSlot);
        var relaxed = dto.Conflicts.Where(c => c.Kind == ScheduleConflictKind.RuleRelaxed && c.Position is not null).Select(c => c.Position!.Value).ToHashSet();
        var ordered = dto.Entries.OrderBy(e => e.Position).ToList();
        var headers = LogEntryViewModel.ScreenHeaders(ordered);
        Lines = ordered.Select((e, i) => new LogEntryViewModel(e, _tz, relaxed.Contains(e.Position), headers[i], this, nowUtc)).ToList();
        TotalText = TimeText.Duration(ordered.Sum(e => (long)e.AirLengthMs));
    }

    /// <summary>Conflits a corriger ou a verifier des ecrans integres a l'heure (copies presentes dans ses lignes), « Écran « Écran pub H15 » : … ».</summary>
    /// <summary>Detail du conflit pose par le poste quand l'heure d'un ecran integre n'a pas pu etre lue (libelle « Écran non lu »).</summary>
    public const string UnreadScreenDetail = "heure de l'écran non lue par le poste";

    private IEnumerable<ScheduleConflictDto> ScreenConflictsOf(LogHourDto dto)
    {
        foreach (var screen in dto.Entries.Where(e => e.ScreenListId is not null).GroupBy(e => e.ScreenListId!.Value))
        {
            if (!_screenConflicts.TryGetValue(screen.Key, out var list)) continue;
            string name = screen.First().ScreenName is { Length: > 0 } n ? n : $"liste #{screen.Key}";
            if (list is null)
            {
                // Heure de l'ecran non lue (pas de reponse, ou une reponse qui n'est pas celle de cette liste) : jamais « rien à corriger » en silence.
                yield return new ScheduleConflictDto(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Warning, dto.HourStartUtc, null,
                    $"Écran « {name} » : ses conflits n'ont pas pu être lus ; cette heure peut avoir des problèmes que le poste ne voit pas.",
                    "Rechargez la journée, ou ouvrez la liste de l'écran pour voir ses conflits.", UnreadScreenDetail);
                continue;
            }
            foreach (var c in list.Where(c => c.Severity != ConflictSeverity.Info))
                yield return c with { Message = $"Écran « {name} » : {c.Message}", Position = null };
        }
    }

    /// <summary>« modifiée par julie (10.0.0.12) le mar. 22/09 à 14:05 » ; sans editeur, « générée le jeu. 01/10 à 03:30 » (jamais « v3 »).</summary>
    public static string Audit(LogHourDto dto, TimeZoneInfo tz)
    {
        static string When(DateTime utc, TimeZoneInfo tz)
        {
            var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), tz);
            return $"le {TimeText.Day(local)} à {TimeText.HourMinute(local)}";
        }
        if (dto.EditedBy is { Length: > 0 } by)
            return $"modifiée par {by}{(dto.EditedFrom is { Length: > 0 } from ? $" ({from})" : "")}" + (dto.EditedAtUtc is { } at ? " " + When(at, tz) : "");
        return dto.GeneratedAtUtc is { } gen ? "générée " + When(gen, tz) : "";
    }
}

/// <summary>Une ligne d'une heure. Immuable : les lignes d'une heure sont reconstruites apres chaque operation.</summary>
public sealed class LogEntryViewModel
{
    public LogEntryViewModel(LogEntryDto dto, TimeZoneInfo tz, bool relaxed, string? screenHeader = null, LogHourViewModel? hour = null, DateTime? nowUtc = null)
    {
        Dto = dto;
        Hour = hour;
        ScreenHeaderText = screenHeader;
        var start = TimeZoneInfo.ConvertTimeFromUtc(dto.ScheduledAtUtc, tz);
        TimeText = ViewModels.TimeText.TimeOfDay(start);
        EndText = ViewModels.TimeText.TimeOfDay(start.AddMilliseconds(dto.AirLengthMs));
        TimingLabel = dto.Timing switch { 1 => "H", 2 => "S", _ => "" };
        TimingName = dto.Timing switch { 1 => "Heure fixe : coupe ce qui précède", 2 => "Heure souple : attend la fin de ce qui précède", _ => "" };
        Type = dto.Kind switch
        {
            ItemKind.Music => ItemType.Music,
            ItemKind.Jingle or ItemKind.Id or ItemKind.Sweeper => ItemType.Jingle,
            ItemKind.Ad => ItemType.Ad,
            ItemKind.News => ItemType.News,
            ItemKind.Voicetrack => ItemType.Voicetrack,
            ItemKind.Bed => ItemType.Bed,
            ItemKind.Hook => ItemType.Hook,
            ItemKind.Stream => ItemType.Stream,
            ItemKind.Command => ItemType.Command,
            _ => ItemType.Music,
        };
        TypeLabel = Wording.TypeCode(Type);
        DurationText = ViewModels.TimeText.Duration(dto.AirLengthMs);
        HasNote = !string.IsNullOrEmpty(dto.Note);
        IsRelaxed = relaxed;
        IsPast = nowUtc is { } now && dto.ScheduledAtUtc.AddMilliseconds(dto.AirLengthMs) <= now;
    }

    public LogEntryDto Dto { get; }
    /// <summary>Heure a laquelle la ligne appartient (bloc de la liste du jour) ; null hors editeur.</summary>
    public LogHourViewModel? Hour { get; }
    public long Id => Dto.Id;
    public int Position => Dto.Position;
    /// <summary>Heure de depart prevue « 12:04:34 ».</summary>
    public string TimeText { get; }
    /// <summary>Fin prevue « 12:08:16 » (depart + temps d'antenne).</summary>
    public string EndText { get; }
    public string TimingLabel { get; }
    /// <summary>Infobulle du repere H / S, en mots.</summary>
    public string TimingName { get; }
    public ItemType Type { get; }
    public string TypeLabel { get; }
    public string Title => Dto.Title;
    public string Artist => Dto.Artist;
    /// <summary>Nom de l'element, partout le meme : « Artiste — Titre », le titre seul sans artiste.</summary>
    public string Label => ViewModels.TimeText.ItemLabel(Dto.Artist, Dto.Title);
    public string DurationText { get; }
    public string Source => Dto.SourceLabel ?? "";
    public string Note => Dto.Note ?? "";
    public bool HasNote { get; }
    /// <summary>Une regle a ete assouplie pour cette ligne : elle est marquee dans la liste.</summary>
    public bool IsRelaxed { get; }
    /// <summary>La ligne est deja passee (fin prevue avant maintenant) : grisee.</summary>
    public bool IsPast { get; }

    /// <summary>
    /// Ligne d'un ecran integre a l'heure par un creneau Ecran (complement ADR-0011 du 2026-09-30) : copie de la liste de l'ecran, elle se
    /// modifie dans cette liste (selecteur Liste), pas ici.
    /// </summary>
    public bool IsInScreen => Dto.ScreenListId is not null;
    public string? ScreenName => Dto.ScreenName;
    /// <summary>En-tete du groupe sur la premiere ligne d'un ecran : « ÉCRAN PUB H15 · 1:35 » ; null ailleurs.</summary>
    public string? ScreenHeaderText { get; }
    public bool HasScreenHeader => ScreenHeaderText is not null;

    // ---- Voice track libre (complement ADR-0014 du 2026-10-01)

    /// <summary>Voix posee pendant la ligne (badge sous la ligne) ; null sinon.</summary>
    public VoiceOverlayDto? Overlay => Dto.Overlay;
    public bool HasOverlay => Dto.Overlay is not null;
    /// <summary>« 🎙 voix 0:12 à 1:30 · −12 dB ».</summary>
    public string OverlayText => Dto.Overlay is { } o ? VoiceOverlayText.Badge(o) : "";
    /// <summary>« voix 0:12 à 1:30 · −12 dB » (sans pictogramme : l'icone du micro est dessinee a cote).</summary>
    public string OverlayShortText => Dto.Overlay is { } o ? VoiceOverlayText.Short(o) : "";
    public string OverlayDetail => Dto.Overlay is { } o ? VoiceOverlayText.Detail(o, Dto.AirLengthMs) : "";
    /// <summary>La ligne peut porter une voix posee (ni commande, ni voice track, ni spot d'un ecran integre).</summary>
    public bool CanHostVoice => !IsInScreen && VoiceOverlayRules.CanHost(Dto.Kind, Dto.FilePath);
    /// <summary>Ligne voice track avec sa baisse : puce « dessous −12 dB ».</summary>
    public bool HasDuck => Dto.Duck is { IsActive: true };
    public string DuckText => Dto.Duck is { } d ? VoiceOverlayText.DuckChip(d) : "";
    public string DuckDetail => Dto.Duck is { } d ? VoiceOverlayText.DuckChipDetail(d) : "";

    // ---- Emplacement voice track prevu par l'horloge (contrat 1.13, complement ADR-0014 du 2026-11-02)

    /// <summary>Puce ambre d'un emplacement encore vide, ecrite a la place du titre.</summary>
    public const string EmptySlotChip = "VOICE TRACK À ENREGISTRER";
    /// <summary>Emplacement voice track (vide ou rempli).</summary>
    public bool IsVoiceSlot => Dto.IsVoiceSlot;
    /// <summary>Emplacement encore « à enregistrer » : puce ambre, action « Enregistrer la voix » ; retire (jamais diffuse) s'il est vide au chargement de l'heure.</summary>
    public bool IsEmptyVoiceSlot => Dto.IsEmptyVoiceSlot;
    /// <summary>Emplacement rempli : il se lit comme une voix, avec « Réenregistrer » et « Vider ».</summary>
    public bool IsFilledVoiceSlot => Dto.IsVoiceSlot && !Dto.IsEmptyVoiceSlot;
    /// <summary>Le titre se lit normalement (tout sauf un emplacement vide, qui ecrit sa puce et son libelle).</summary>
    public bool ShowsTitle => !Dto.IsEmptyVoiceSlot;
    /// <summary>Libelle de l'emplacement (« VT avant le flash ») ; vide sans libelle.</summary>
    public string SlotLabel => Dto.SourceLabel ?? "";
    /// <summary>Infobulle de l'emplacement : ce qu'il attend, sa duree prevue, et ce qui se passe s'il reste vide.</summary>
    public string SlotDetail => !Dto.IsVoiceSlot ? ""
        : Dto.IsEmptyVoiceSlot
            ? $"Emplacement prévu par l'horloge : une voix de {ViewModels.TimeText.Duration(VoiceSlotRules.Nominal(Dto.VoiceSlotMs))} à enregistrer (Programmation › VOICE TRACK, ou « Enregistrer la voix »). Encore vide quand l'heure sera chargée à l'antenne, il sera retiré : rien ne passe à sa place."
            : $"Emplacement prévu par l'horloge ({ViewModels.TimeText.Duration(VoiceSlotRules.Nominal(Dto.VoiceSlotMs))} prévues), rempli{(Dto.Note is { Length: > 0 } n ? " : " + n : "")}. « Réenregistrer » refait la prise, « Vider » le rend à enregistrer.";

    /// <summary>En-tetes de groupe des lignes d'une heure : premiere ligne de chaque suite de lignes du meme ecran, temps d'antenne du groupe.</summary>
    public static IReadOnlyList<string?> ScreenHeaders(IReadOnlyList<LogEntryDto> entries)
    {
        var headers = new string?[entries.Count];
        for (int i = 0; i < entries.Count; i++)
        {
            if (entries[i].ScreenListId is not { } id || (i > 0 && entries[i - 1].ScreenListId == id)) continue;
            long ms = 0;
            for (int k = i; k < entries.Count && entries[k].ScreenListId == id; k++) ms += entries[k].AirLengthMs;
            headers[i] = ScreenGroupText.Header(entries[i].ScreenName ?? "Écran", ms);
        }
        return headers;
    }
}

/// <summary>Ou poser la voix par rapport a la ligne choisie (complement ADR-0014 du 2026-10-01).</summary>
public enum LogVoicePlacement { Before, After, Over }

/// <summary>Demande d'ouverture d'une fenetre de voice track depuis la Programmation : placement, ligne visee, libelle de son heure.</summary>
public sealed record LogVoiceTrackRequest(LogVoicePlacement Placement, LogEntryDto Line, string HourLabel);

/// <summary>
/// Ouverture des fenetres de voice track depuis la Programmation (racine de composition : magasins, micro, fichiers rendus lisibles sur ce
/// poste). <c>applied</c> recoit l'heure modifiee et la phrase de statut quand la voix est posee, <c>failed</c> le motif quand la fenetre ne
/// peut pas s'ouvrir ; les deux sur le thread d'interface.
/// </summary>
public interface ILogVoiceTrackOpener
{
    void Open(LogVoiceTrackRequest request, Action<LogHourDto, string> applied, Action<string>? failed = null);

    /// <summary>L'ouvreur sait enregistrer une voix dans un emplacement prevu par l'horloge (contrat 1.13 ; l'ancien client Windows ne le sait pas).</summary>
    bool SupportsSlots => false;

    /// <summary>
    /// Enregistrer (ou reenregistrer) la voix d'un emplacement voice track de l'heure <paramref name="hourLabel"/> : l'ecran Voice track s'ouvre
    /// entre ce qui s'entend avant et apres l'emplacement ; la validation remplit l'emplacement (heure modifiee vers <paramref name="applied"/>).
    /// </summary>
    void OpenSlot(LogEntryDto slot, string hourLabel, Action<LogHourDto, string> applied, Action<string>? failed = null)
        => failed?.Invoke("emplacements voice track non pris en charge par ce poste");
}

/// <summary>Conflit de l'heure affichee : libelle, phrase, conseil, detail (voir <see cref="ConflictRowViewModel"/>) ; clic = aller a la ligne.</summary>
public sealed class LogConflictViewModel : ConflictRowViewModel
{
    public LogConflictViewModel(ScheduleConflictDto dto) : base(dto)
    {
        // Pose par le poste (heure d'un ecran integre non lue) : son propre libelle, pas celui d'un ecran non genere.
        if (dto.Detail == LogHourViewModel.UnreadScreenDetail) Label = "Écran non lu";
    }
}

/// <summary>
/// Fenetre Programmation, onglet LOG : une journee, ses heures (generees ou non, planifiees ou chargees), les lignes de la journee groupees
/// par heure (un bloc repliable par heure, l'heure choisie depliee), les conflits de l'heure choisie ; remplacer / retirer / deplacer une
/// ligne, regenerer une heure ou la journee (confirmation qui nomme l'action). Porte aussi les ViewModels des cinq autres onglets, charges a
/// leur premiere ouverture. Sans dependance a un framework d'interface. Une heure deja chargee dans la playlist n'est plus editable ici (elle l'est dans la playlist).
/// Les heures sont affichees dans le fuseau donne (celui du studio par defaut).
/// </summary>
public sealed partial class LogEditorViewModel : ObservableObject
{
    private readonly ILogStore _store;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private readonly TimeZoneInfo _tz;
    private readonly Func<DateTime> _utcNow;

    public LogEditorViewModel(ILogStore store, IDialogService dialogs, int stationId, string stationLabel = "", TimeZoneInfo? tz = null, Func<DateTime>? utcNow = null, IMediaStore? media = null)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        _tz = tz ?? TimeZoneInfo.Local;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        StationLabel = stationLabel;
        _date = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(_utcNow(), _tz));
        GridEditor = new GridEditorViewModel(store, dialogs, stationId);
        SequenceEditor = new SequenceEditorViewModel(store, dialogs, stationId);
        SequenceEditor.Saved += saved => { if (_gridLoaded) _ = GridEditor.RefreshSequencesAsync(); };
        CampaignEditor = new CampaignEditorViewModel(store, dialogs, stationId, media, _tz);
        RulesEditor = new RulesEditorViewModel(store, dialogs, stationId);
        ClockEditor = new ClockEditorViewModel(store, dialogs, stationId, media);
        // Une sequence supprimee quitte aussitot les listes de choix de la grille et des horloges ; une horloge modifiee garde ses
        // modifications (seules ses listes de choix sont relues, un creneau qui la citerait le dirait).
        SequenceEditor.Deleted += id =>
        {
            if (_gridLoaded) _ = GridEditor.RefreshSequencesAsync();
            if (_clocksLoaded) _ = ClockEditor.IsDirty || ClockEditor.HasPendingInput ? ClockEditor.RefreshSequencesAsync() : ClockEditor.ReloadFromServerAsync();
        };
        // La grille ou une exception ecrite ici change ce qui retient une sequence : l'onglet SÉQUENCES le relit sans attendre la synchronisation.
        GridEditor.Written += () => { if (_sequencesLoaded) _ = SequenceEditor.RefreshUsageAsync(); };
        // Ce que les onglets HORLOGES et GRILLE de ce poste font d'une sequence sans l'avoir enregistre : « Supprimer… »
        // reste grise tant qu'une horloge ou une case modifiee la cite ; le bouton se relit quand ces onglets changent d'etat.
        SequenceEditor.UnsavedUses = UnsavedUsesOf;
        ClockEditor.PropertyChanged += (_, e) => { if (e.PropertyName is nameof(ClockEditorViewModel.IsDirty)) SequenceEditor.RefreshDeleteState(); };
        GridEditor.PropertyChanged += (_, e) => { if (e.PropertyName is nameof(GridEditorViewModel.DirtyCount)) SequenceEditor.RefreshDeleteState(); };
        // Aller-retour grille ↔ horloges : la grille ouvre une horloge, l'editeur d'horloges renvoie a la grille, un enregistrement rafraichit la grille.
        GridEditor.EditClockRequested += id => _ = OpenClockAsync(id);
        ClockEditor.GridRequested += () => SelectedTab = ProgrammingTab.Grid;
        ClockEditor.Saved += saved => { if (_gridLoaded) _ = GridEditor.RefreshClocksAsync(); if (_sequencesLoaded) _ = SequenceEditor.RefreshUsageAsync(); };
        ClockEditor.Deleted += id => { if (_gridLoaded) _ = GridEditor.RefreshClocksAsync(); if (_sequencesLoaded) _ = SequenceEditor.RefreshUsageAsync(); };
    }

    /// <summary>Raisons de ce poste de ne pas supprimer une sequence : l'horloge affichee ou des cases de la grille, modifiees sans etre enregistrees, la citent.</summary>
    private IReadOnlyList<string> UnsavedUsesOf(int sequenceId)
    {
        var reasons = new List<string>();
        if (_clocksLoaded && ClockEditor.IsDirty && ClockEditor.CitesSequence(sequenceId))
            reasons.Add(SequenceEditorViewModel.UnsavedClockCites(ClockEditor.IsNew ? null : ClockEditor.Code));
        if (_gridLoaded && GridEditor.UnsavedCellsWith(sequenceId) is > 0 and var cells)
            reasons.Add(SequenceEditorViewModel.UnsavedGridCites(cells));
        return reasons;
    }

    /// <summary>Index des onglets GRILLE et HORLOGES (ordre de <see cref="ProgrammingTab"/>), pour la navigation entre les deux.</summary>
    public const int GridTab = (int)ProgrammingTab.Grid, ClocksTab = (int)ProgrammingTab.Clocks;

    /// <summary>Éditeur d'horloges (onglet HORLOGES), charge a la premiere ouverture de l'onglet ou depuis la grille.</summary>
    public ClockEditorViewModel ClockEditor { get; }

    private async Task OpenClockAsync(int clockId)
    {
        _clocksLoaded = true;
        SelectedTab = ProgrammingTab.Clocks;
        await ClockEditor.OpenAsync(clockId);
    }

    /// <summary>Des modifications non enregistrees existent dans un des onglets (fermeture de la fenetre).</summary>
    public bool HasUnsavedChanges => GridEditor.DirtyCount > 0 || ClockEditor.IsDirty || ClockEditor.HasPendingInput || SequenceEditor.IsDirty || CampaignEditor.IsDirty || RulesEditor.IsDirty;

    /// <summary>Ce qui n'est pas enregistre, nomme : « la grille (3 cases) », « l'horloge MATIN », « la séquence JOURNEE », « les règles », « la campagne « Soldes » ».</summary>
    public IReadOnlyList<string> UnsavedParts()
    {
        var what = new List<string>();
        if (GridEditor.DirtyCount > 0) what.Add(GridEditor.DirtyCount == 1 ? "la grille (1 case)" : $"la grille ({GridEditor.DirtyCount} cases)");
        if (ClockEditor.IsDirty || ClockEditor.HasPendingInput) what.Add(ClockEditor.IsNew || string.IsNullOrWhiteSpace(ClockEditor.Code) ? "une nouvelle horloge" : $"l'horloge {ClockEditor.Code.Trim().ToUpperInvariant()}");
        if (SequenceEditor.IsDirty) what.Add(SequenceEditor.IsNew || string.IsNullOrWhiteSpace(SequenceEditor.Code) ? "une nouvelle séquence" : $"la séquence {SequenceEditor.Code.Trim().ToUpperInvariant()}");
        if (RulesEditor.IsDirty) what.Add("les règles");
        if (CampaignEditor.IsDirty) what.Add(CampaignEditor.IsNew || string.IsNullOrWhiteSpace(CampaignEditor.Name) ? "une nouvelle campagne" : $"la campagne « {CampaignEditor.Name.Trim()} »");
        return what;
    }

    /// <summary>Avant de fermer : confirmation qui nomme ce qui serait perdu, focus sur « Continuer l'édition ».</summary>
    public bool ConfirmClose()
    {
        if (!HasUnsavedChanges) return true;
        var what = UnsavedParts();
        return _dialogs.Confirm("Fermer la programmation sans enregistrer ?", $"Non enregistré : {string.Join(", ", what)}. Ces modifications seront perdues.",
            "Fermer sans enregistrer", ConfirmSeverity.Destructive, "Continuer l'édition");
    }

    // ------------------------------------------------------------------
    // Listes separees, onglets, dialogue Régénérer, navigation, import / export
    // ------------------------------------------------------------------

    /// <summary>Listes de la station (principale + ecrans pub…) ; le LOG montre une liste a la fois.</summary>
    public ObservableCollection<LogListDto> Lists { get; } = new();
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ListName))] private LogListDto? _selectedList;
    public int ListId => SelectedList?.Id ?? LogListDto.MainId;
    /// <summary>Nom de la liste affichee (« Liste principale », « Écran pub H15 »).</summary>
    public string ListName => SelectedList?.Name ?? "Liste principale";
    /// <summary>Plusieurs listes : le selecteur de liste est utile (sinon il est masque).</summary>
    public bool HasSeveralLists => Lists.Count > 1;

    /// <summary>Éditeur de grille jour × heure (onglet GRILLE), charge a la premiere ouverture de l'onglet.</summary>
    public GridEditorViewModel GridEditor { get; }
    /// <summary>Éditeur des sequences musicales (onglet SÉQUENCES), charge a la premiere ouverture de l'onglet.</summary>
    public SequenceEditorViewModel SequenceEditor { get; }
    /// <summary>Campagnes publicitaires (onglet CAMPAGNES), chargees a la premiere ouverture de l'onglet.</summary>
    public CampaignEditorViewModel CampaignEditor { get; }
    /// <summary>Regles de rotation et assouplissement (onglet RÈGLES), chargees a la premiere ouverture de l'onglet.</summary>
    public RulesEditorViewModel RulesEditor { get; }
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectedTab), nameof(IsLogTab))] private int _selectedTabIndex;
    private bool _gridLoaded, _sequencesLoaded, _campaignsLoaded, _rulesLoaded, _clocksLoaded;

    /// <summary>Onglet affiche, par son nom.</summary>
    public ProgrammingTab SelectedTab
    {
        get => Enum.IsDefined(typeof(ProgrammingTab), SelectedTabIndex) ? (ProgrammingTab)SelectedTabIndex : ProgrammingTab.Log;
        set => SelectedTabIndex = (int)value;
    }

    public bool IsLogTab => SelectedTab == ProgrammingTab.Log;

    /// <summary>« n éléments · total 1:01:20 » de l'heure affichee (pied de liste, comme mAirList).</summary>
    [ObservableProperty] private string _hourSummary = "";

    /// <summary>La fenetre ouvre le dialogue Régénérer avec ce ViewModel ; a la fin, la journee est rechargee.</summary>
    public event Action<GenerateViewModel>? GenerateRequested;

    partial void OnSelectedListChanged(LogListDto? value) { if (value is not null && !_loadingLists) { SelectedHour = null; _ = LoadAsync(); } }
    private bool _loadingLists;

    partial void OnSelectedTabIndexChanged(int value)
    {
        switch (SelectedTab)
        {
            case ProgrammingTab.Grid when !_gridLoaded: _gridLoaded = true; _ = GridEditor.LoadAsync(); break;
            case ProgrammingTab.Clocks when !_clocksLoaded: _clocksLoaded = true; _ = ClockEditor.LoadAsync(); break;
            case ProgrammingTab.Sequences when !_sequencesLoaded: _sequencesLoaded = true; _ = SequenceEditor.LoadAsync(); break;
            case ProgrammingTab.Rules when !_rulesLoaded: _rulesLoaded = true; _ = RulesEditor.LoadAsync(); break;
            case ProgrammingTab.Campaigns when !_campaignsLoaded: _campaignsLoaded = true; _ = CampaignEditor.LoadAsync(); break;
        }
        // Retour dans SÉQUENCES : une horloge ou une grille modifiee entre-temps (creneau change sans enregistrer) compte pour « Supprimer… ».
        if (SelectedTab == ProgrammingTab.Sequences) SequenceEditor.RefreshDeleteState();
    }

    /// <summary>L'onglet a deja ete lu (contrat 1.14 : un onglet jamais ouvert n'a rien a relire, sa premiere ouverture lira la version du serveur).</summary>
    public bool IsTabLoaded(ProgrammingTab tab) => tab switch
    {
        ProgrammingTab.Grid => _gridLoaded,
        ProgrammingTab.Clocks => _clocksLoaded,
        ProgrammingTab.Sequences => _sequencesLoaded,
        ProgrammingTab.Rules => _rulesLoaded,
        ProgrammingTab.Campaigns => _campaignsLoaded,
        _ => false,
    };

    /// <summary>
    /// La journee a change ailleurs (contrat 1.14 : generation, retouche d'un autre poste, heure chargee) : relue en gardant l'heure, la ligne et
    /// les blocs deplies ; <paramref name="lists"/> : les listes aussi (creees, renommees ou supprimees ailleurs), celle affichee gardee.
    /// </summary>
    public async Task ReloadFromServerAsync(bool lists)
    {
        if (lists && Lists.Count > 0)
        {
            try
            {
                var fresh = (await _store.GetListsAsync(_stationId)).ToList();
                if (!fresh.SequenceEqual(Lists))
                {
                    int keep = ListId;
                    _loadingLists = true;
                    try
                    {
                        Lists.Clear();
                        foreach (var l in fresh) Lists.Add(l);
                        SelectedList = Lists.FirstOrDefault(l => l.Id == keep) ?? Lists.FirstOrDefault();
                        OnPropertyChanged(nameof(HasSeveralLists));
                    }
                    finally { _loadingLists = false; }
                }
            }
            catch (Exception) { /* la journee se relit quand meme ; les listes le seront a la prochaine synchronisation */ }
        }
        await LoadAsync();
    }

    private async Task EnsureListsAsync()
    {
        if (Lists.Count > 0) return;
        _loadingLists = true;
        try
        {
            foreach (var l in await _store.GetListsAsync(_stationId)) Lists.Add(l);
            SelectedList ??= Lists.FirstOrDefault();
            OnPropertyChanged(nameof(HasSeveralLists));
        }
        finally { _loadingLists = false; }
    }

    private void UpdateHourSummary()
    {
        if (SelectedHour is not { IsGenerated: true }) { HourSummary = ""; return; }
        long total = Entries.Sum(e => (long)e.Dto.AirLengthMs);
        HourSummary = $"{Entries.Count} élément{(Entries.Count > 1 ? "s" : "")} · total {TimeText.Duration(total)}";
        // Ecrans dans l'heure (creneaux Ecran) : leurs lignes sont comptees dans le total.
        var screens = Entries.Where(e => e.IsInScreen).ToList();
        if (screens.Count > 0)
        {
            int groups = Entries.Count(e => e.HasScreenHeader);
            HourSummary += $" · {groups} écran{(groups > 1 ? "s" : "")} intégré{(groups > 1 ? "s" : "")} {TimeText.Duration(screens.Sum(e => (long)e.Dto.AirLengthMs))}";
        }
        // Liste principale (complement ADR-0011 du 2026-09-30) : la place des ecrans est reservee, l'heure fait 60:00 ecrans compris.
        if (SelectedHour.Dto is { ScreensMs: > 0 } dto)
            HourSummary += $" · écrans réservés {TimeText.Duration(dto.ScreensMs)} · heure {TimeText.Duration(dto.PlannedMs)}";
    }

    public GenerateViewModel CreateGenerate() => new(_store, _stationId, _tz, Lists.ToList(), ListId, Date);

    /// <summary>
    /// « Régénérer… » : le dialogue a apercu obligatoire (periode, plage d'heures, liste, options). Rouvert pendant sa generation (fermee entre-temps),
    /// c'est le meme dialogue : une seule generation suivie, une seule interrogation du serveur.
    /// </summary>
    [RelayCommand]
    private void OpenGenerate()
    {
        if (_generate is { IsRunning: true } running) { GenerateRequested?.Invoke(running); return; }
        var vm = CreateGenerate();
        vm.Completed += () => _ = ReloadAfterGenerationAsync(vm);
        _generate = vm;
        GenerateRequested?.Invoke(vm);
    }

    /// <summary>Le dernier dialogue Générer ouvert (retrouve tant que sa generation tourne).</summary>
    private GenerateViewModel? _generate;

    /// <summary>Fin d'une generation du dialogue (meme ferme entre-temps) : la journee est relue, puis le resultat s'ecrit dans la barre du LOG.</summary>
    private async Task ReloadAfterGenerationAsync(GenerateViewModel vm)
    {
        await LoadAsync();
        if (vm.Status.Length > 0) SetStatus(vm.Status, vm.HasError);
    }

    [RelayCommand]
    private async Task PreviousHour()
    {
        int i = SelectedHour is null ? -1 : Hours.IndexOf(SelectedHour);
        if (i > 0) { SelectedHour = Hours[i - 1]; return; }
        Date = Date.AddDays(-1);
        SelectedHour = null;
        await LoadAsync();
        SelectedHour = Hours.LastOrDefault();
    }

    [RelayCommand]
    private async Task NextHour()
    {
        int i = SelectedHour is null ? -1 : Hours.IndexOf(SelectedHour);
        if (i >= 0 && i < Hours.Count - 1) { SelectedHour = Hours[i + 1]; return; }
        Date = Date.AddDays(1);
        SelectedHour = null;
        await LoadAsync();
        SelectedHour = Hours.FirstOrDefault();
    }

    /// <summary>Aller à maintenant : la journee et l'heure courantes de la station.</summary>
    [RelayCommand]
    private async Task GoToNow()
    {
        var now = _utcNow();
        Date = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(now, _tz));
        await LoadAsync(FloorHour(now));
    }

    [RelayCommand]
    private void GoToHour(int index) { if (index >= 0 && index < Hours.Count) SelectedHour = Hours[index]; }

    /// <summary>
    /// En-tete d'un bloc horaire : un bloc replie se deplie et devient l'heure choisie ; un bloc deplie se replie (l'heure reste choisie,
    /// le rail la garde en evidence).
    /// </summary>
    [RelayCommand]
    private void ToggleHour(LogHourViewModel? hour)
    {
        if (hour is null) return;
        if (hour.IsExpanded) { hour.IsExpanded = false; return; }
        hour.IsExpanded = true;
        SelectedHour = hour;
    }

    /// <summary>Deplie tous les blocs generes de la journee (lecture de la journee entiere, comme une playlist).</summary>
    [RelayCommand]
    private void ExpandAllHours() { foreach (var h in Hours.Where(h => h.IsGenerated)) h.IsExpanded = true; }

    /// <summary>Replie tous les blocs sauf l'heure choisie.</summary>
    [RelayCommand]
    private void CollapseOtherHours() { foreach (var h in Hours) h.IsExpanded = ReferenceEquals(h, SelectedHour); }

    private bool CanExport() => SelectedHour is { IsGenerated: true } && !IsBusy;

    /// <summary>Exporte l'heure affichee : « xml » (reimportable) ou « m3u ».</summary>
    [RelayCommand(CanExecute = nameof(CanExport))]
    private async Task ExportHour(string? format)
    {
        if (SelectedHour is not { } hour) return;
        format = format?.ToLowerInvariant() == "m3u" ? "m3u" : "xml";
        string suggested = $"log-{StationLabel}-{TimeZoneInfo.ConvertTimeFromUtc(hour.HourStartUtc, _tz):yyyyMMdd-HH}h.{format}".Replace(' ', '_');
        string? path = await _dialogs.SaveFileAsync(format == "m3u" ? "Liste M3U|*.m3u" : "Log XML Radio|*.xml", suggested);
        if (path is null) return;
        await RunAsync(async () =>
        {
            string body = await _store.ExportHourAsync(_stationId, hour.HourStartUtc, format, ListId);
            await File.WriteAllTextAsync(path, body);
            SetStatus($"Heure {hour.Label} exportée ({format.ToUpperInvariant()}) : {path}", false);
        });
    }

    private bool CanImport() => SelectedHour is { } h && !h.IsLoaded && !IsBusy;

    /// <summary>Remplace le contenu de l'heure affichee par un fichier XML Radio ou M3U.</summary>
    [RelayCommand(CanExecute = nameof(CanImport))]
    private async Task ImportHour()
    {
        if (SelectedHour is not { } hour) return;
        string? path = await _dialogs.PickFileAsync("Log XML Radio ou M3U|*.xml;*.m3u|Tous les fichiers|*.*");
        if (path is null) return;
        if (hour.IsGenerated && !await _dialogs.ConfirmAsync($"Remplacer l'heure {hour.Label} par le fichier ?", $"Les {hour.CountText} de l'heure sont remplacés par ceux de « {Path.GetFileName(path)} ».",
                "Remplacer l'heure", ConfirmSeverity.Destructive)) return;
        await RunAsync(async () =>
        {
            var dto = await _store.ImportHourAsync(_stationId, hour.HourStartUtc, await File.ReadAllTextAsync(path), ListId);
            ApplyHour(dto);
            SetStatus($"Heure {hour.Label} importée : {dto.Entries.Count} élément{(dto.Entries.Count > 1 ? "s" : "")}", false);
        });
    }

    public string StationLabel { get; }

    /// <summary>Navigateur de mediatheque integre sous le log (fourni par la racine de composition ; null en l'absence de magasin).</summary>
    public MediaBrowserViewModel? MediaBrowser
    {
        get => _mediaBrowser;
        set { if (SetProperty(ref _mediaBrowser, value)) { OnPropertyChanged(nameof(HasMediaBrowser)); ToggleMediaCommand.NotifyCanExecuteChanged(); } }
    }
    private MediaBrowserViewModel? _mediaBrowser;
    public bool HasMediaBrowser => MediaBrowser is not null;
    /// <summary>Volet de la mediatheque deplie sous la journee (Ctrl+M).</summary>
    [ObservableProperty] private bool _isMediaOpen;

    [RelayCommand(CanExecute = nameof(HasMediaBrowser))]
    private void ToggleMedia() => IsMediaOpen = !IsMediaOpen;

    /// <summary>Cible d'insertion « heure selectionnee » pour le navigateur : apres la ligne selectionnee, sinon en fin d'heure.</summary>
    public IMediaInsertTarget HourInsertTarget => _hourTarget ??= new HourTarget(this);
    private HourTarget? _hourTarget;

    private sealed class HourTarget : IMediaInsertTarget
    {
        private readonly LogEditorViewModel _vm;
        public HourTarget(LogEditorViewModel vm) => _vm = vm;
        /// <summary>« heure 12:00 · après la ligne 5 », « heure 12:00 · en fin d'heure » : ou l'element ira, dit en mots.</summary>
        public string Label => _vm.SelectedHour is not { } h ? "heure choisie"
            : _vm.SelectedEntry is { } e ? $"heure {h.Label} · après la ligne {e.Position + 1}" : $"heure {h.Label} · en fin d'heure";
        public bool CanInsert => _vm.SelectedHour is { IsLogEditable: true } && !_vm.IsBusy;
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd, CancellationToken ct = default) => _vm.InsertMediaAsync(mediaItemId, atEnd);
    }

    /// <summary>Insere un element de la mediatheque dans l'heure selectionnee (apres la ligne selectionnee, ou en fin).</summary>
    public async Task<string?> InsertMediaAsync(long mediaItemId, bool atEnd)
    {
        if (SelectedHour is not { IsLogEditable: true } hour) return _store.EditsLoadedHours ? "Choisissez une heure à venir dans la colonne des heures" : "Choisissez une heure planifiée (non chargée) dans la colonne des heures";
        int position = atEnd || SelectedEntry is null ? int.MaxValue : SelectedEntry.Position + 1;
        string? error = null;
        await RunAsync(async () =>
        {
            try
            {
                var dto = await _store.InsertEntryAsync(_stationId, hour.HourStartUtc, position, mediaItemId, ListId);
                ApplyHour(dto);
                SetStatus($"Élément ajouté à l'heure {hour.Label} ({dto.Entries.Count} éléments)", false);
            }
            catch (Exception ex) { error = ex.Message; SetStatus("Insertion : " + ex.Message, true); }
        });
        return error;
    }

    public ObservableCollection<LogHourViewModel> Hours { get; } = new();
    /// <summary>Lignes de l'heure choisie (les commandes de ligne portent sur elles).</summary>
    public ObservableCollection<LogEntryViewModel> Entries { get; } = new();
    /// <summary>Toutes les lignes de la journee, heure par heure : la vue les groupe en blocs horaires repliables.</summary>
    public ObservableCollection<LogEntryViewModel> DayEntries { get; } = new();
    public ObservableCollection<LogConflictViewModel> Conflicts { get; } = new();

    [ObservableProperty][NotifyPropertyChangedFor(nameof(DateText))] private DateOnly _date;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HourTitle), nameof(SelectedHourHint), nameof(HasSelectedHourHint))] private LogHourViewModel? _selectedHour;
    [ObservableProperty] private LogEntryViewModel? _selectedEntry;
    /// <summary>Conflit choisi dans la liste des conflits : sa ligne est choisie, son detail s'affiche.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(DetailConflict))] private LogConflictViewModel? _selectedConflict;
    [ObservableProperty] private string _status = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasNoError))] private bool _hasError;
    [ObservableProperty] private bool _isBusy;
    [ObservableProperty] private string _daySummary = "";
    /// <summary>Aucune heure generee pour cette journee (etat vide de la liste du jour).</summary>
    [ObservableProperty] private bool _hasNoGeneratedHour;

    public bool HasNoError => !HasError;
    /// <summary>Heure generee sans aucun conflit : la vue l'ecrit en toutes lettres.</summary>
    public bool HasNoConflicts => Conflicts.Count == 0 && SelectedHour is { IsGenerated: true };
    public bool HasConflicts => Conflicts.Count > 0;
    /// <summary>Conflit dont le detail est affiche : celui choisi, sinon le premier de l'heure.</summary>
    public LogConflictViewModel? DetailConflict => SelectedConflict ?? Conflicts.FirstOrDefault();
    public string DateText => Date.ToDateTime(TimeOnly.MinValue).ToString("dddd d MMMM yyyy", CultureInfo.GetCultureInfo("fr-FR"));
    public string TimeZoneLabel => _tz.Id;
    /// <summary>Titre de la barre de la liste : « Heure 12:00 · Standard musique + habillage ».</summary>
    public string HourTitle => SelectedHour is not { } h ? "Aucune heure choisie" : h.IsGenerated ? $"Heure {h.Label} · {h.ClockName}" : $"Heure {h.Label}";

    /// <summary>
    /// Rappel sous la barre de la liste : heure chargee (lecture seule), heure non generee (la generation automatique la preparera) ;
    /// vide sinon.
    /// </summary>
    public string SelectedHourHint => SelectedHour switch
    {
        { IsLoaded: true, LoadedEditable: true, IsLogChanged: true }
            => "Heure chargée, LOG modifié : la playlist d'antenne passe telle qu'elle était chargée. « Recharger l'heure » y applique le LOG ; ce qui joue, ce qui est préchargé et ce qui part bientôt ne bougent pas.",
        { IsLoaded: true, LoadedEditable: true }
            => "Heure chargée : son LOG se modifie ici, la playlist d'antenne ne change pas avant « Recharger l'heure »"
               + (_store.RegeneratesLoadedHours ? " ; « Régénérer la suite » tire à nouveau ce qui reste à venir" : "") + ". Les lignes déjà passées et les voix ne se modifient plus.",
        { IsLoaded: true } when IsLoadedHourSelected && _store.RegeneratesLoadedHours
            => "Heure chargée dans la playlist : ses lignes se modifient dans la playlist d'antenne ; « Régénérer la suite » tire à nouveau ce qui reste à venir (ce qui joue et les retouches à la main ne bougent pas).",
        { IsLoaded: true } => "Heure chargée dans la playlist : lecture seule ici, elle se modifie dans la playlist d'antenne.",
        { IsGenerated: false } h => $"Heure {h.Label} non générée : la génération automatique du serveur prépare chaque nuit les jours à venir ; « Régénérer… » la produit maintenant.",
        _ => "",
    };
    public bool HasSelectedHourHint => SelectedHourHint.Length > 0;

    partial void OnSelectedHourChanged(LogHourViewModel? oldValue, LogHourViewModel? newValue)
    {
        if (oldValue is not null) oldValue.IsCurrent = false;
        if (newValue is not null) { newValue.IsCurrent = true; if (newValue.IsGenerated) newValue.IsExpanded = true; }
        ShowHour(newValue);
        NotifyRegenerate();
        NotifyEntryCommands();
    }

    partial void OnSelectedEntryChanged(LogEntryViewModel? value)
    {
        // Ligne choisie dans un autre bloc de la liste du jour : son heure devient l'heure choisie (les commandes portent sur elle).
        if (value?.Hour is { } hour && !ReferenceEquals(hour, SelectedHour) && Hours.Contains(hour)) SelectedHour = hour;
        if (!ReferenceEquals(value, SelectedScreen)) SelectedScreen = null; // une autre ligne choisie : plus l'en-tete d'un ecran
        OnSelectionMoved(value); // selection de plusieurs lignes
        NotifyEntryCommands();
        OnPropertyChanged(nameof(SelectedScreenHint));
        OnPropertyChanged(nameof(SelectedEntryBlock));
    }

    partial void OnSelectedConflictChanged(LogConflictViewModel? value) => SelectConflict(value);

    /// <summary>
    /// Ecran choisi (en-tete ou ligne d'ecran) dans une heure modifiable : ce que font Suppr et Ctrl+↑ / ↓ ici, ou pourquoi ils sont grises
    /// (<see cref="ScreenSelectionHint"/>) ; vide sinon.
    /// </summary>
    public string SelectedScreenHint => ScreenSelectionHint();

    /// <summary>
    /// Ligne d'une heure chargee qui ne se modifie plus dans le LOG (contrat 1.35), avec la raison ; null sinon. Seulement ce qui est sur
    /// d'apres le LOG : ligne sautee ou trop tardive, voix. Deja passee, a l'antenne ou preparee : l'heure prevue du LOG ne le dit pas (antenne en retard ou
    /// en avance), le serveur en juge sur sa playlist et refuse en disant pourquoi.
    /// </summary>
    public string? LoadedLineBlock(LogEntryViewModel? entry)
    {
        if (entry?.Hour is not { IsLoaded: true, LoadedEditable: true }) return null;
        var d = entry.Dto;
        if (d.State == 3) return "Ligne non passée à l'antenne (sautée ou trop tardive) : elle ne se modifie plus.";
        if (d.Kind == ItemKind.Voicetrack || d.Overlay is not null) return "Heure déjà chargée : les voix de son LOG ne se modifient plus. Retouchez-les dans la playlist d'antenne.";
        return null;
    }

    /// <summary>Raison pour laquelle la ligne choisie ne se modifie pas (sous la barre des gestes de ligne) ; vide sinon.</summary>
    public string SelectedEntryBlock => LoadedLineBlock(SelectedEntry) ?? "";

    private void NotifyEntryCommands()
    {
        ExportHourCommand.NotifyCanExecuteChanged();
        ImportHourCommand.NotifyCanExecuteChanged();
        ReplaceSelectedCommand.NotifyCanExecuteChanged();
        RemoveSelectedCommand.NotifyCanExecuteChanged();
        MoveUpCommand.NotifyCanExecuteChanged();
        MoveDownCommand.NotifyCanExecuteChanged();
        VoiceTrackBeforeCommand.NotifyCanExecuteChanged();
        VoiceTrackAfterCommand.NotifyCanExecuteChanged();
        VoiceTrackOverCommand.NotifyCanExecuteChanged();
        RemoveOverlayCommand.NotifyCanExecuteChanged();
        RecordSlotCommand.NotifyCanExecuteChanged();
        ClearSlotCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(RecordSlotLabel));
        OnPropertyChanged(nameof(IsSlotSelected));
        NotifyScreenGestures();
    }

    // ------------------------------------------------------------------
    // Voice track libre (complement ADR-0014 du 2026-10-01) : avant, apres ou pendant une ligne d'une heure planifiee
    // ------------------------------------------------------------------

    /// <summary>Fenetres de voice track (fournies par la racine de composition) ; null = menus « Voice track… » grises.</summary>
    public ILogVoiceTrackOpener? VoiceTracks
    {
        get => _voiceTracks;
        set { if (SetProperty(ref _voiceTracks, value)) NotifyEntryCommands(); }
    }
    private ILogVoiceTrackOpener? _voiceTracks;

    private LogEntryViewModel? Target(LogEntryViewModel? entry) => entry ?? SelectedEntry;
    // Un emplacement encore vide ne sert pas d'appui a une voix libre (le serveur le refuse) : il se remplit.
    private bool CanVoiceTrack(LogEntryViewModel? entry) => VoiceTracks is not null && Target(entry) is { IsInScreen: false, IsEmptyVoiceSlot: false } && SelectedHour is { IsEditable: true } && !IsBusy;
    private bool CanVoiceOver(LogEntryViewModel? entry) => CanVoiceTrack(entry) && Target(entry)!.CanHostVoice;
    private bool CanRemoveOverlay(LogEntryViewModel? entry) => Target(entry) is { HasOverlay: true, IsInScreen: false } && SelectedHour is { IsEditable: true } && !IsBusy;

    /// <summary>« Voice track avant… » : la voix part avant la ligne, qui demarre sous elle (elle reprend son heure si la ligne en avait une).</summary>
    [RelayCommand(CanExecute = nameof(CanVoiceTrack))]
    private void VoiceTrackBefore(LogEntryViewModel? entry) => OpenVoice(LogVoicePlacement.Before, entry);

    /// <summary>« Voice track après… » : la voix part sur la fin de la ligne ; la suite enchaine a la fin de la voix.</summary>
    [RelayCommand(CanExecute = nameof(CanVoiceTrack))]
    private void VoiceTrackAfter(LogEntryViewModel? entry) => OpenVoice(LogVoicePlacement.After, entry);

    /// <summary>« Voice track pendant… » : une voix posee par-dessus la ligne (ou la voix existante, a deplacer, regler ou retirer).</summary>
    [RelayCommand(CanExecute = nameof(CanVoiceOver))]
    private void VoiceTrackOver(LogEntryViewModel? entry) => OpenVoice(LogVoicePlacement.Over, entry);

    private void OpenVoice(LogVoicePlacement placement, LogEntryViewModel? entry)
    {
        if (VoiceTracks is null || Target(entry) is not { } e || SelectedHour is not { } hour) return;
        if (!ReferenceEquals(e, SelectedEntry)) SelectedEntry = e;
        long id = e.Id;
        var before = hour.Lines.Select(l => l.Id).ToHashSet();
        VoiceTracks.Open(new LogVoiceTrackRequest(placement, e.Dto, hour.Label), (dto, message) =>
        {
            // Avant / apres : la ligne voice track ajoutee est selectionnee ; pendant : la ligne hote reste selectionnee.
            long select = placement == LogVoicePlacement.Over ? id : dto.Entries.FirstOrDefault(x => !before.Contains(x.Id))?.Id ?? id;
            ApplyEditedHour(dto, select);
            SetStatus(message, false);
        }, reason => SetStatus("Voice track impossible : " + reason, true));
    }

    /// <summary>
    /// Va a une ligne (Programmation › VOICE TRACK, « Ouvrir dans le LOG ») : la journee locale de son heure, l'heure choisie et depliee, la ligne
    /// choisie.
    /// </summary>
    public async Task GoToEntryAsync(DateTime hourStartUtc, long entryId)
    {
        Date = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc), _tz));
        await LoadAsync(hourStartUtc);
        if (SelectedHour is { } h && h.HourStartUtc == hourStartUtc)
        {
            h.IsExpanded = true;
            SelectedEntry = Entries.FirstOrDefault(e => e.Id == entryId) ?? SelectedEntry;
        }
    }

    /// <summary>Remplace l'heure modifiee hors de l'editeur (fenetre de voice track) et selectionne la ligne indiquee.</summary>
    public void ApplyEditedHour(LogHourDto dto, long? selectEntryId = null)
    {
        if (Hours.Any(h => h.HourStartUtc == dto.HourStartUtc)) ApplyHour(dto, selectEntryId);
    }

    /// <summary>Retire la voix posee pendant la ligne (confirmation qui nomme la ligne) ; le fichier reste dans la mediatheque.</summary>
    [RelayCommand(CanExecute = nameof(CanRemoveOverlay))]
    private async Task RemoveOverlay(LogEntryViewModel? entry)
    {
        if (Target(entry) is not { Overlay: { } overlay } e) return;
        if (!await _dialogs.ConfirmAsync($"Retirer la voix posée pendant {TimeText.ItemQuoted(e.Artist, e.Title)} ?",
                $"La voix de {TimeText.Duration(overlay.VoiceMs)} à {TimeText.Duration(overlay.OffsetMs)} ne passera plus sur cette ligne ; son fichier reste dans la médiathèque.",
                "Retirer la voix", ConfirmSeverity.Destructive, "Garder la voix")) return;
        await RunAsync(async () =>
        {
            var hour = await _store.SetOverlayAsync(_stationId, e.Id, null);
            ApplyHour(hour, e.Id);
            SetStatus($"Voix retirée de {TimeText.ItemQuoted(e.Artist, e.Title)}", false);
        });
    }

    // ------------------------------------------------------------------
    // Emplacements voice track prevus par l'horloge (contrat 1.13, complement ADR-0014 du 2026-11-02)
    // ------------------------------------------------------------------

    /// <summary>La ligne choisie est un emplacement voice track (vide ou rempli) : ses actions remplacent le menu des voix libres.</summary>
    public bool IsSlotSelected => SelectedEntry is { IsVoiceSlot: true };
    /// <summary>« Enregistrer la voix… » sur un emplacement vide, « Réenregistrer… » sur un emplacement rempli.</summary>
    public string RecordSlotLabel => SelectedEntry is { IsFilledVoiceSlot: true } ? "Réenregistrer…" : "Enregistrer la voix…";

    private bool CanRecordSlot(LogEntryViewModel? entry) => VoiceTracks is { SupportsSlots: true } && Target(entry) is { IsVoiceSlot: true } && SelectedHour is { IsEditable: true } && !IsBusy;
    private bool CanClearSlot(LogEntryViewModel? entry) => Target(entry) is { IsFilledVoiceSlot: true } && SelectedHour is { IsEditable: true } && !IsBusy;

    /// <summary>
    /// « Enregistrer la voix » (emplacement vide) ou « Réenregistrer » (rempli) : l'ecran Voice track s'ouvre entre ce qui s'entend avant et
    /// apres l'emplacement ; la validation le remplit, l'heure revient a jour ici.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRecordSlot))]
    private void RecordSlot(LogEntryViewModel? entry)
    {
        if (VoiceTracks is null || Target(entry) is not { IsVoiceSlot: true } e || SelectedHour is not { } hour) return;
        if (!ReferenceEquals(e, SelectedEntry)) SelectedEntry = e;
        long id = e.Id;
        VoiceTracks.OpenSlot(e.Dto, hour.Label, (dto, message) =>
        {
            ApplyEditedHour(dto, id);
            SetStatus(message, false);
        }, reason => SetStatus("Voice track impossible : " + reason, true));
    }

    /// <summary>
    /// « Vider » un emplacement rempli (confirmation qui nomme la voix) : il redevient « à enregistrer », le titre d'avant retrouve sa fin ; le
    /// fichier de la voix reste dans la mediatheque.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanClearSlot))]
    private async Task ClearSlot(LogEntryViewModel? entry)
    {
        if (Target(entry) is not { IsFilledVoiceSlot: true } e || SelectedHour is not { } hour) return;
        if (!await _dialogs.ConfirmAsync($"Vider l'emplacement voice track de {e.TimeText} ?",
                $"La voix « {e.Title} » ({TimeText.Duration(e.Dto.AirLengthMs)}) ne passera plus à cette place : l'emplacement redevient « à enregistrer » et ce qui le précède retrouve sa fin. Le fichier de la voix reste dans la médiathèque.",
                "Vider l'emplacement", ConfirmSeverity.Destructive, "Garder la voix")) return;
        await RunAsync(async () =>
        {
            var dto = await _store.ClearVoiceSlotAsync(_stationId, e.Id);
            ApplyHour(dto, e.Id);
            SetStatus($"Emplacement de {e.TimeText} vidé (heure {hour.Label}) : voix à enregistrer", false);
        });
    }

    // ------------------------------------------------------------------
    // Chargement
    // ------------------------------------------------------------------

    private (DateTime FromUtc, DateTime ToUtc) DayRangeUtc()
    {
        var from = LocalMidnightUtc(Date);
        var to = LocalMidnightUtc(Date.AddDays(1));
        return (from, to);
    }

    private DateTime LocalMidnightUtc(DateOnly d)
    {
        var local = new DateTime(d.Year, d.Month, d.Day, 0, 0, 0, DateTimeKind.Unspecified);
        if (_tz.IsInvalidTime(local)) local = local.AddHours(1);
        if (_tz.IsAmbiguousTime(local)) return DateTime.SpecifyKind(local - _tz.GetAmbiguousTimeOffsets(local).Max(), DateTimeKind.Utc);
        return TimeZoneInfo.ConvertTimeToUtc(local, _tz);
    }

    public async Task LoadAsync(DateTime? selectHourUtc = null)
    {
        var (from, to) = DayRangeUtc();
        long? keepEntry = SelectedEntry?.Id;
        var keepHour = selectHourUtc ?? SelectedHour?.HourStartUtc;
        var expanded = Hours.Where(h => h.IsExpanded).Select(h => h.HourStartUtc).ToHashSet();
        IsBusy = true;
        try
        {
            await EnsureListsAsync();
            var dtos = (await _store.GetHoursAsync(_stationId, from, to, ListId)).ToDictionary(h => h.HourStartUtc);
            var screenConflicts = await IntegratedScreenConflictsAsync(dtos.Values, from, to);
            // Liste d'un ecran affichee : les heures principales deja chargees (l'ecran ne s'y retire plus d'ici, le serveur refuserait).
            _mainLoaded.Clear();
            if (ShowRemoveThisScreen)
            {
                try { foreach (var m in await _store.GetHoursAsync(_stationId, from, to, LogListDto.MainId)) if (m.State == 1) _mainLoaded.Add(m.HourStartUtc); }
                catch (Exception) { } // sans reponse, le serveur dira son refus
            }
            // Heure libre en fin de journee : le bandeau dit ce que deviendra la premiere heure du lendemain (une lecture de plus, seulement dans ce cas).
            _afterDay = null;
            if (ListId == LogListDto.MainId && dtos.Values.Any(h => h.IsFree && h.HourStartUtc.AddHours(1) == to))
            {
                try { _afterDay = (await _store.GetHoursAsync(_stationId, to, to.AddHours(1), ListId)).FirstOrDefault(); }
                catch (Exception) { _afterDay = null; } // le bandeau dira seulement l'heure de reprise
            }
            var now = _utcNow();
            SelectedConflict = null;
            Hours.Clear();
            DayEntries.Clear();
            string? previousClock = null;
            for (var t = from; t < to; t = t.AddHours(1))
            {
                var vm = new LogHourViewModel(t, _tz);
                vm.Apply(dtos.GetValueOrDefault(t), now, ScreenConflictsAt(screenConflicts, t));
                MarkLoadedEditable(vm, now);
                vm.ShowClockName = vm.IsGenerated && vm.ClockName != previousClock;
                if (vm.IsGenerated) previousClock = vm.ClockName;
                vm.IsExpanded = expanded.Contains(t);
                Hours.Add(vm);
                foreach (var line in vm.Lines) DayEntries.Add(line);
            }
            RefreshSummary(); // conflits des ecrans integres compris
            SetStatus($"Journée chargée à {TimeText.TimeOfDay(TimeZoneInfo.ConvertTimeFromUtc(now, _tz))}", false);

            var nowHour = FloorHour(now);
            SelectedHour = Hours.FirstOrDefault(h => h.HourStartUtc == keepHour)
                ?? Hours.FirstOrDefault(h => h.HourStartUtc == nowHour)
                ?? Hours.FirstOrDefault(h => h.IsGenerated)
                ?? Hours.FirstOrDefault();
            if (keepEntry is { } id) SelectedEntry = Entries.FirstOrDefault(e => e.Id == id) ?? SelectedEntry;
        }
        catch (Exception ex)
        {
            SetStatus("Log indisponible : " + ex.Message, true);
        }
        finally { IsBusy = false; }
    }

    private static readonly IReadOnlyDictionary<int, IReadOnlyList<ScheduleConflictDto>?> NoScreenConflicts = new Dictionary<int, IReadOnlyList<ScheduleConflictDto>?>();

    /// <summary>
    /// Liste principale affichee : conflits des heures d'ecran integrees a ses heures, par liste puis par heure. Le serveur les ecrit dans l'heure de
    /// l'ecran ; l'heure principale doit les compter. Une lecture par ecran present dans la journee, toutes en meme temps. Une liste non lue (pas de
    /// reponse, ou des heures qui ne sont pas les siennes) vaut null : chaque heure qui l'integre le dit (« Écran non lu »), jamais « rien à corriger ».
    /// </summary>
    private async Task<Dictionary<int, Dictionary<DateTime, IReadOnlyList<ScheduleConflictDto>>?>> IntegratedScreenConflictsAsync(IEnumerable<LogHourDto> hours, DateTime from, DateTime to)
    {
        var result = new Dictionary<int, Dictionary<DateTime, IReadOnlyList<ScheduleConflictDto>>?>();
        if (ListId != LogListDto.MainId) return result;
        var lists = hours.SelectMany(h => h.Entries).Select(e => e.ScreenListId).OfType<int>().Distinct().ToList();
        var reads = await Task.WhenAll(lists.Select(async listId =>
        {
            try
            {
                var screenHours = await _store.GetHoursAsync(_stationId, from, to, listId);
                if (screenHours.Any(h => h.LogListId != listId)) return (listId, (Dictionary<DateTime, IReadOnlyList<ScheduleConflictDto>>?)null);
                return (listId, screenHours.GroupBy(h => h.HourStartUtc).ToDictionary(g => g.Key, g => (IReadOnlyList<ScheduleConflictDto>)g.SelectMany(h => h.Conflicts).ToList()));
            }
            catch (Exception) { return (listId, null); }
        }));
        foreach (var (listId, byHour) in reads) result[listId] = byHour;
        return result;
    }

    /// <summary>Conflits des ecrans pour une heure : par liste, la liste des conflits de l'heure de l'ecran, ou null si l'ecran n'a pas ete lu.</summary>
    private static IReadOnlyDictionary<int, IReadOnlyList<ScheduleConflictDto>?> ScreenConflictsAt(Dictionary<int, Dictionary<DateTime, IReadOnlyList<ScheduleConflictDto>>?> all, DateTime hourUtc)
    {
        if (all.Count == 0) return NoScreenConflicts;
        var at = new Dictionary<int, IReadOnlyList<ScheduleConflictDto>?>();
        foreach (var (listId, byHour) in all) at[listId] = byHour is null ? null : byHour.GetValueOrDefault(hourUtc) ?? Array.Empty<ScheduleConflictDto>();
        return at;
    }

    private static DateTime FloorHour(DateTime utc) => new(utc.Year, utc.Month, utc.Day, utc.Hour, 0, 0, DateTimeKind.Utc);

    private void ShowHour(LogHourViewModel? hour)
    {
        long? keep = SelectedEntry?.Id;
        Entries.Clear();
        Conflicts.Clear();
        SelectedConflict = null;
        if (hour?.Dto is not { } dto)
        {
            SelectedEntry = null; HourSummary = "";
            OnPropertyChanged(nameof(HasNoConflicts)); OnPropertyChanged(nameof(HasConflicts)); OnPropertyChanged(nameof(DetailConflict));
            return;
        }
        foreach (var line in hour.Lines) Entries.Add(line);
        foreach (var c in hour.Conflicts.OrderByDescending(c => c.Severity).ThenBy(c => c.Position ?? int.MaxValue)) Conflicts.Add(new LogConflictViewModel(c));
        SelectedEntry = Entries.FirstOrDefault(e => e.Id == keep) ?? Entries.FirstOrDefault();
        OnPropertyChanged(nameof(HasNoConflicts)); OnPropertyChanged(nameof(HasConflicts)); OnPropertyChanged(nameof(DetailConflict));
        OnPropertyChanged(nameof(HourTitle));
        UpdateHourSummary();
    }

    /// <summary>Remplace le contenu d'une heure (operation serveur) : ses lignes dans la liste du jour, et l'affichage si c'est l'heure choisie.</summary>
    private void ApplyHour(LogHourDto dto, long? selectEntryId = null)
    {
        var vm = Hours.FirstOrDefault(h => h.HourStartUtc == dto.HourStartUtc);
        if (vm is null) return;
        var old = vm.Lines;
        vm.Apply(dto, _utcNow());
        MarkLoadedEditable(vm, _utcNow());
        ReplaceDayLines(vm, old);
        if (ReferenceEquals(vm, SelectedHour))
        {
            ShowHour(vm);
            if (selectEntryId is { } id) SelectedEntry = Entries.FirstOrDefault(e => e.Id == id) ?? SelectedEntry;
        }
        RefreshSummary();
        NotifyEntryCommands();
        NotifyRegenerate();
    }

    /// <summary>
    /// Les nouvelles lignes entrent avant les anciennes, puis les anciennes sortent : le bloc de l'heure n'est jamais vide entre les deux
    /// (la vue garde son groupe, sa place et son defilement).
    /// </summary>
    private void ReplaceDayLines(LogHourViewModel hour, IReadOnlyList<LogEntryViewModel> old)
    {
        int index = old.Count > 0 ? DayEntries.IndexOf(old[0]) : -1;
        if (index < 0) index = Math.Min(Hours.TakeWhile(h => !ReferenceEquals(h, hour)).Sum(h => h.Lines.Count), DayEntries.Count);
        foreach (var line in hour.Lines) DayEntries.Insert(index++, line);
        foreach (var line in old) DayEntries.Remove(line);
    }

    private void RefreshSummary()
    {
        var gen = Hours.Where(h => h.IsGenerated).ToList();
        int errors = gen.Sum(h => h.Errors), warnings = gen.Sum(h => h.Warnings), entries = gen.Sum(h => h.Count);
        DaySummary = gen.Count == 0 ? "Aucune heure générée pour cette journée" : DaySummaryText(gen.Count, Hours.Count, entries, errors, warnings);
        HasNoGeneratedHour = gen.Count == 0;
    }

    /// <summary>« 2/24 heures · 6 éléments · 1 à corriger · 1 à vérifier » ; « rien à corriger » quand la journee est propre.</summary>
    public static string DaySummaryText(int generated, int total, int entries, int errors, int warnings)
    {
        string counts = ScheduleConflictText.Counts(errors, warnings);
        return $"{generated}/{total} heures · {entries} élément{(entries > 1 ? "s" : "")} · {(counts.Length == 0 ? "rien à corriger" : counts)}";
    }

    private void SetStatus(string text, bool error)
    {
        Status = text;
        HasError = error;
    }

    /// <summary>Choisit la ligne d'un conflit (clic dans la liste des conflits).</summary>
    public void SelectConflict(LogConflictViewModel? conflict)
    {
        if (conflict?.Position is { } p) SelectedEntry = Entries.FirstOrDefault(e => e.Position == p) ?? SelectedEntry;
    }

    // ------------------------------------------------------------------
    // Navigation
    // ------------------------------------------------------------------

    [RelayCommand]
    private Task PreviousDay() { Date = Date.AddDays(-1); SelectedHour = null; return LoadAsync(); }

    [RelayCommand]
    private Task NextDay() { Date = Date.AddDays(1); SelectedHour = null; return LoadAsync(); }

    [RelayCommand]
    private Task Today() { Date = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(_utcNow(), _tz)); SelectedHour = null; return LoadAsync(); }

    [RelayCommand]
    private Task Refresh() => LoadAsync();

    // ------------------------------------------------------------------
    // Generation
    // ------------------------------------------------------------------

    /// <summary>
    /// Générer la journee affichee (etat vide de la liste, journee sans aucune heure) : sans heure planifiee, rien n'est perdu et la journee
    /// part tout de suite ; des heures planifiees seraient ecrasees : la confirmation le dit et nomme le nombre d'heures.
    /// </summary>
    [RelayCommand]
    private async Task GenerateDay()
    {
        var (from, to) = DayRangeUtc();
        bool overwrite = false;
        // Liste principale affichee : toutes les listes de la journee, les ecrans d'abord (la principale reserve leur place) ; un ecran affiche : lui seul.
        bool all = ListId == LogListDto.MainId;
        int planned = Hours.Count(h => h.IsEditable);
        if (planned > 0)
        {
            string what = all ? "écrans compris" : "de cet écran seulement";
            if (!await _dialogs.ConfirmAsync($"Régénérer les heures planifiées du {DateText} ?",
                    $"{planned} heure{(planned > 1 ? "s" : "")} planifiée{(planned > 1 ? "s" : "")} ({what}) seront tirées à nouveau : leurs modifications à la main sont perdues. Les heures déjà chargées dans la playlist ne sont pas touchées.",
                    planned == 1 ? "Régénérer 1 heure" : $"Régénérer {planned} heures", ConfirmSeverity.Destructive))
                return;
            overwrite = true;
        }
        await RunAsync(async () =>
        {
            // Suivie heure par heure quand le serveur le permet (contrat 1.27) ; sans reponse, jamais « refusée » : la journee est relue.
            var progress = new Reporter<GenerationProgress>(p => SetStatus((p.Reconnecting ? TrackedGeneration.Reconnecting + " " : "")
                + (p.Job.HoursTotal > 0 ? "Génération de la journée · " + TrackedGeneration.Progress(p.Job, _tz) : "Génération de la journée…"), false));
            try
            {
                var report = await _store.RunGenerationAsync(_stationId, new GenerationRequestDto(from, to, overwrite, false, null, ListId, AllLists: all), progress);
                await LoadAsync();
                SetStatus(Describe(report), report.Errors > 0);
            }
            catch (GenerationOutcomeUnknownException unknown)
            {
                await LoadAsync();
                SetStatus(unknown.Message, false);
            }
            catch (GenerationInterruptedException stopped)
            {
                await LoadAsync();
                SetStatus("Génération interrompue sur le serveur : " + (stopped.Job.Error ?? "raison inconnue"), true);
            }
        });
    }

    private bool CanRegenerateHour() => !IsBusy && CanGenerate && (SelectedHour is { IsEditable: true } || (IsLoadedHourSelected && CanLoadHours && _store.RegeneratesLoadedHours && SelectedHour is not { IsLogChanged: true }));

    /// <summary>
    /// « Régénérer l'heure » (heure planifiee : tiree a nouveau en entier) ou « Régénérer la suite » (heure chargee dans la playlist d'antenne et pas
    /// encore finie, contrat 1.26) : ce qui reste a venir est tire a nouveau et remplace dans la playlist, apres l'apercu du serveur et une confirmation.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRegenerateHour))]
    private async Task RegenerateHour()
    {
        if (SelectedHour is not { } hour) return;
        if (IsLoadedHourSelected) { await RegenerateLoadedHourAsync(hour); return; }
        if (!await _dialogs.ConfirmAsync($"Régénérer l'heure {hour.Label} ?", "Ses lignes sont tirées à nouveau avec la grille et les règles actuelles : les modifications à la main de cette heure sont perdues."
                + (hour.IsFree ? " Elle redevient une heure ordinaire : la marque « Heure libre » disparaît." : ""),
                "Régénérer l'heure", ConfirmSeverity.Destructive)) return;
        var at = hour.HourStartUtc;
        await RunAsync(async () =>
        {
            try
            {
                var report = await _store.RegenerateHourAsync(_stationId, at, ListId);
                await LoadAsync(at);
                SetStatus(Describe(report), report.Errors > 0);
            }
            catch (GenerationOutcomeUnknownException unknown)
            {
                // Sans reponse, l'heure a pu etre regeneree : elle est relue, jamais declaree refusee.
                await LoadAsync(at);
                SetStatus(unknown.Message, false);
            }
        });
    }

    // ------------------------------------------------------------------
    // Regenerer la suite d'une heure chargee (contrat 1.26, complement ADR-0011 du 2026-11-08)
    // ------------------------------------------------------------------

    /// <summary>Le compte a le droit « Générer » sur la station (pose par l'ecran depuis la session) ; vrai par defaut (ancien client Windows, tests sans session).</summary>
    public bool CanGenerate
    {
        get => _canGenerate;
        set { if (SetProperty(ref _canGenerate, value)) NotifyRegenerate(); }
    }
    private bool _canGenerate = true;

    /// <summary>
    /// Le compte a le droit de charger les heures dans la playlist d'antenne sur la station (pose par l'ecran depuis la session) : « Régénérer la suite »
    /// le demande en plus de « Générer », la suite tiree entrant dans la playlist d'antenne. Vrai par defaut (ancien client Windows, tests sans session).
    /// </summary>
    public bool CanLoadHours
    {
        get => _canLoadHours;
        set { if (SetProperty(ref _canLoadHours, value)) NotifyRegenerate(); }
    }
    private bool _canLoadHours = true;

    /// <summary>
    /// L'heure choisie de la liste principale est chargee dans la playlist d'antenne et pas encore finie : le geste de l'heure regenere sa suite. Une
    /// heure d'ecran pub se regenere par son ecran (liste separee), pas dans la playlist.
    /// </summary>
    public bool IsLoadedHourSelected => ListId == LogListDto.MainId && SelectedHour is { IsLoaded: true } h && h.HourStartUtc.AddHours(1) > _utcNow();

    /// <summary>« Régénérer la suite » sur une heure chargee, « Régénérer l'heure » sinon.</summary>
    public string RegenerateHourLabel => IsLoadedHourSelected ? "Régénérer la suite" : "Régénérer l'heure";

    /// <summary>Infobulle du geste : ce qu'il fera, ou pourquoi il est grise (droit, serveur trop ancien, heure passee ou non generee).</summary>
    public string RegenerateHourHint
    {
        get
        {
            if (!CanGenerate) return $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.ProgrammationGenerer)} » sur cette station.";
            if (IsLoadedHourSelected)
            {
                if (!_store.RegeneratesLoadedHours) return Capitalize(LoadedHourRegeneration.TooOld);
                if (SelectedHour is { IsLogChanged: true }) return Capitalize(LoadedHourReload.RegenerateAfterEdit) + ".";
                if (!CanLoadHours)
                    return $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.AntenneHeures)} » sur cette station : la suite régénérée entre dans la playlist d'antenne.";
                return "Tirer à nouveau ce qui reste à venir de l'heure, après ce qui joue et ce qui est déjà préchargé, jusqu'à la première ligne gardée, avec la grille "
                    + "et les règles actuelles. Ce qui joue, ce qui est passé, les ajouts et retouches à la main ne bougent pas (aperçu puis confirmation).";
            }
            return SelectedHour switch
            {
                { IsLoaded: true } when ListId != LogListDto.MainId => "Écran déjà chargé à l'antenne : il ne se régénère plus ici.",
                { IsLoaded: true } => "Heure passée : plus rien à régénérer.",
                { IsGenerated: false } => "Heure non générée : « Régénérer… » la produit.",
                null => "Choisissez une heure.",
                _ => "Tirer à nouveau l'heure choisie avec la grille et les règles actuelles (confirmation)",
            };
        }
    }

    private static string Capitalize(string s) => s.Length == 0 ? s : char.ToUpperInvariant(s[0]) + s[1..];

    // Fin d'une lecture de la journee (LoadAsync) : le geste de l'heure, grise pendant l'attente, se re-evalue sans attendre un autre clic.
    partial void OnIsBusyChanged(bool value) { NotifyRegenerate(); if (!value) ReconcileAfterReread(); } // relecture finie : la selection gardee se remet d'accord

    private void NotifyRegenerate()
    {
        RegenerateHourCommand.NotifyCanExecuteChanged();
        ReloadHourCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(ShowReloadHour));
        OnPropertyChanged(nameof(ReloadHourHint));
        OnPropertyChanged(nameof(IsLoadedHourSelected));
        OnPropertyChanged(nameof(RegenerateHourLabel));
        OnPropertyChanged(nameof(RegenerateHourHint));
        OnPropertyChanged(nameof(SelectedHourHint));
        OnPropertyChanged(nameof(HasSelectedHourHint));
        NotifyFreeHour();
    }

    /// <summary>
    /// Apercu du serveur (rien n'est ecrit) : un refus s'ecrit tel quel, sinon la confirmation en rouge reprend ses phrases (a partir de quand, combien,
    /// avec quelle horloge, ce qui reste en place et pourquoi) ; confirmee, la suite est regeneree et la journee relue.
    /// </summary>
    private Task RegenerateLoadedHourAsync(LogHourViewModel hour) => RunAsync(async () =>
    {
        // Jamais la route d'un serveur qui ne la connait pas (raccourci clavier, commande executee alors que le bouton est grise).
        if (!_store.RegeneratesLoadedHours) { SetStatus(Capitalize(LoadedHourRegeneration.TooOld), true); return; }
        if (!CanGenerate || !CanLoadHours) { SetStatus(RegenerateHourHint, true); return; }
        var at = hour.HourStartUtc;
        var preview = await _store.RegenerateLoadedHourAsync(_stationId, at, confirmed: false);
        if (preview.Refusal is { } why)
        {
            SetStatus($"Suite de l'heure {hour.Label} non régénérée : {why}", true);
            await _dialogs.InfoAsync($"Régénérer la suite de l'heure {hour.Label}", Capitalize(why) + ".");
            return;
        }
        if (!await _dialogs.ConfirmAsync(preview.ConfirmQuestion ?? LoadedHourRegeneration.Question(hour.Label), preview.ConfirmDetail ?? "",
                "Régénérer la suite", ConfirmSeverity.Destructive, "Garder la playlist"))
            return;
        // Le jeton de l'apercu : si la playlist a change depuis (ligne partie, retouchee, ajoutee), le serveur refuse au lieu de remplacer autre chose.
        LoadedHourRegenerationDto done;
        try { done = await _store.RegenerateLoadedHourAsync(_stationId, at, confirmed: true, preview.PreviewToken); }
        catch (GenerationOutcomeUnknownException unknown)
        {
            // Sans reponse, la suite a pu etre remplacee (le serveur ne revient jamais en arriere) : l'heure est relue, jamais declaree refusee.
            await LoadAsync(at);
            SetStatus(unknown.Message, false);
            return;
        }
        await LoadAsync(at);
        if (done.Refusal is { } refused)
        {
            SetStatus($"Suite de l'heure {hour.Label} non régénérée : {refused}", true);
            await _dialogs.InfoAsync($"Régénérer la suite de l'heure {hour.Label}", Capitalize(refused) + ".");
            return;
        }
        string conflicts = ScheduleConflictText.Counts(done.Errors, done.Warnings);
        SetStatus(Capitalize(done.Message ?? $"suite de l'heure {hour.Label} régénérée") + (conflicts.Length == 0 ? "" : " · " + conflicts), done.Errors > 0);
    });

    // ------------------------------------------------------------------
    // Log d'une heure chargee et « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17)
    // ------------------------------------------------------------------

    /// <summary>
    /// Le log d'une heure chargee se modifie ici : serveur 1.34 ou plus recent, liste principale, heure ni libre ni passee. Face a un serveur plus ancien,
    /// l'heure chargee reste en lecture seule, comme avant.
    /// </summary>
    private void MarkLoadedEditable(LogHourViewModel vm, DateTime now)
        => vm.LoadedEditable = vm.IsLoaded && ListId == LogListDto.MainId && _store.EditsLoadedHours && !vm.IsFree && vm.HourStartUtc.AddHours(1) > now;

    /// <summary>« Recharger l'heure » est propose : heure chargee de la liste principale dont le log a change depuis son chargement, serveur 1.34.</summary>
    public bool ShowReloadHour => IsLoadedHourSelected && _store.EditsLoadedHours && SelectedHour is { IsLogChanged: true };

    private bool CanReloadHour() => ShowReloadHour && CanLoadHours && !IsBusy;

    /// <summary>Infobulle du geste : ce qu'il fera, ou pourquoi il est grise.</summary>
    public string ReloadHourHint => !_store.EditsLoadedHours ? Capitalize(LoadedHourReload.TooOld)
        : !CanLoadHours ? $"Votre compte n'a pas le droit « {PermissionCatalog.LabelOf(Perm.AntenneHeures)} » sur cette station : la playlist d'antenne changerait."
        : "Appliquer le LOG modifié à la playlist d'antenne de l'heure : ce qui joue, ce qui est préchargé et ce qui part bientôt ne bougent pas, les ajouts à la main restent, "
          + "les lignes retirées à la main ne reviennent pas (aperçu puis confirmation).";

    [RelayCommand(CanExecute = nameof(CanReloadHour))]
    private Task ReloadHour() => SelectedHour is { } hour ? ReloadLoadedHourAsync(hour) : Task.CompletedTask;

    /// <summary>
    /// Apercu du serveur (rien n'est ecrit) : un refus s'ecrit tel quel, sinon la confirmation reprend ses phrases (ce qui entre, sort, bouge, ne passe pas,
    /// les avertissements), en rouge quand un spot sort ; confirmee, la playlist d'antenne est rechargee et la journee relue. Sans reponse : « peut-être ».
    /// </summary>
    private Task ReloadLoadedHourAsync(LogHourViewModel hour) => RunAsync(async () =>
    {
        if (!_store.EditsLoadedHours) { SetStatus(Capitalize(LoadedHourReload.TooOld), true); return; }
        if (!CanLoadHours) { SetStatus(ReloadHourHint, true); return; }
        var at = hour.HourStartUtc;
        var preview = await _store.ReloadLoadedHourAsync(_stationId, at, confirmed: false);
        if (preview.Refusal is { } why)
        {
            SetStatus($"Heure {hour.Label} non rechargée : {why}", true);
            await _dialogs.InfoAsync(LoadedHourReload.Label, Capitalize(why) + ".");
            await LoadAsync(at);
            return;
        }
        if (!await _dialogs.ConfirmAsync(preview.ConfirmQuestion ?? LoadedHourReload.Question(hour.Label), preview.ConfirmDetail ?? "",
                LoadedHourReload.Label, preview.RemovesSpot ? ConfirmSeverity.Destructive : ConfirmSeverity.Normal, "Garder la playlist"))
            return;
        LoadedHourReloadDto done;
        try { done = await _store.ReloadLoadedHourAsync(_stationId, at, confirmed: true, preview.PreviewToken); }
        catch (GenerationOutcomeUnknownException unknown)
        {
            await LoadAsync(at);
            SetStatus(unknown.Message, false);
            return;
        }
        await LoadAsync(at);
        if (done.Refusal is { } refused)
        {
            SetStatus($"Heure {hour.Label} non rechargée : {refused}", true);
            await _dialogs.InfoAsync(LoadedHourReload.Label, Capitalize(refused) + ".");
            return;
        }
        SetStatus(Capitalize(done.Message ?? $"heure {hour.Label} rechargée"), false);
    });

    /// <summary>« 24 heures générées, 933 éléments · 2 problèmes à corriger · 5 points à vérifier · 1,2 s » (vocabulaire du catalogue).</summary>
    public static string Describe(GenerationReportDto r) => ScheduleConflictText.Describe(r);

    // ------------------------------------------------------------------
    // Heure libre et retrait d'un ecran (contrat 1.29, complement ADR-0011 du 2026-11-11)
    // ------------------------------------------------------------------

    /// <summary>Premiere heure du lendemain (liste principale), lue quand la derniere heure du jour est libre : le bandeau dit ce qu'elle deviendra.</summary>
    private LogHourDto? _afterDay;

    /// <summary>
    /// Les gestes de l'heure libre et « Retirer l'écran de cette heure » sont proposes : serveur 1.29 ou plus recent (masques face a un serveur plus ancien),
    /// liste principale affichee (ou un ecran, pour le retirer de son heure).
    /// </summary>
    public bool ShowFreeHourGestures => _store.SupportsFreeHours && ListId == LogListDto.MainId;
    /// <summary>Un ecran pub est affiche (selecteur Liste) et le serveur sait le retirer d'une heure.</summary>
    public bool ShowRemoveThisScreen => _store.SupportsFreeHours && ListId != LogListDto.MainId;

    private bool HourNotPast(LogHourViewModel h) => h.HourStartUtc.AddHours(1) > _utcNow();
    private bool CanToggleFreeHour() => ShowFreeHourGestures && SelectedHour is { } h && (h.State == 0 || LoadedNotStarted(h)) && HourNotPast(h) && !IsBusy;

    /// <summary>
    /// Heure chargee qu'un serveur 1.31 marque encore : son top est a plus de 20 s. Le serveur juge sur la playlist (une heure chargee « en
    /// suivant » part avant son heure, une ligne peut etre engagee) et dit la raison d'un refus.
    /// </summary>
    private bool LoadedNotStarted(LogHourViewModel h) => h.IsLoaded && _store.SupportsLoadedFreeHours && FreeHourOnAirRules.BeforeItsStart(h.HourStartUtc, _utcNow());

    /// <summary>« Heure libre » sur une heure ordinaire, « Rendre ordinaire » sur une heure libre.</summary>
    public string FreeHourLabel => SelectedHour is { IsFree: true } ? "Rendre ordinaire" : FreeHourRules.Label;

    /// <summary>Infobulle du geste : ce qu'il fera, ou pourquoi il est grise.</summary>
    public string FreeHourHint => SelectedHour switch
    {
        null => "Choisissez une heure.",
        { IsGenerated: false } => "Heure non générée : générez-la d'abord.",
        { IsLoaded: true } when !_store.SupportsLoadedFreeHours
            => "Heure déjà chargée dans la playlist d'antenne : ce serveur ne la marque plus (contrat 1.31 requis pour marquer une heure chargée). Mettez le serveur à jour.",
        { IsLoaded: true } h when !LoadedNotStarted(h) => "L'heure a commencé à l'antenne (ou part dans moins de 20 secondes) : elle ne peut plus être marquée ni rendue ordinaire.",
        { IsLoaded: true, IsFree: true } => "Rendre l'heure ordinaire : déjà chargée, elle garde ses lignes telles qu'elles sont dans la playlist d'antenne ; l'heure suivante partira à son top.",
        { IsLoaded: true } => "Déjà chargée : elle passera en entier, ses heures fixes internes sont retirées aussi dans la playlist d'antenne (son top reste). L'heure suivante reprendra à sa fin (confirmation).",
        var h when !HourNotPast(h) => "Heure passée.",
        { IsFree: true } => "Rendre l'heure ordinaire : l'heure suivante partira de nouveau à son top et coupera ce qui joue encore. Les heures fixes retirées ne reviennent pas.",
        _ => "L'heure passera en entier, même au-delà de 60:00 : rien n'y sera coupé ni sauté. L'heure suivante reprendra à sa fin, sur ce qu'elle prévoit à cet instant (confirmation).",
    };

    /// <summary>
    /// Bandeau de l'heure libre choisie : sa duree, et ce que fera l'heure suivante (reprise a la fin, sur la ligne prevue a cet instant, lignes qui ne
    /// passeront pas), calcule avec la regle du chargeur (<see cref="FreeHourRules.ResumeIndex"/> : jamais au milieu d'un ecran) sur le plan de l'heure. Vide hors heure libre.
    /// </summary>
    public string FreeHourBanner
    {
        get
        {
            if (ListId != LogListDto.MainId || SelectedHour is not { IsFree: true, Dto: { } dto } hour) return "";
            var next = hour.HourStartUtc.AddHours(1);
            string nextLabel = TimeZoneInfo.ConvertTimeFromUtc(next, _tz).ToString("HH", CultureInfo.InvariantCulture) + " h";
            var length = TimeSpan.FromMilliseconds(Math.Max(0, dto.PlannedMs));
            var end = hour.HourStartUtc + length;
            if (end <= next) return FreeHourRules.Banner(length, nextLabel, null, null, Array.Empty<string>(), 0);
            string resumeLocal = TimeZoneInfo.ConvertTimeFromUtc(new DateTime((end.Ticks + TimeSpan.TicksPerSecond / 2) / TimeSpan.TicksPerSecond * TimeSpan.TicksPerSecond, DateTimeKind.Utc), _tz)
                .ToString("HH:mm:ss", CultureInfo.InvariantCulture);
            var after = Hours.FirstOrDefault(h => h.HourStartUtc == next)?.Dto ?? (_afterDay?.HourStartUtc == next ? _afterDay : null);
            if (after is null || after.Entries.Count == 0) return FreeHourRules.Banner(length, nextLabel, resumeLocal, null, Array.Empty<string>(), 0);
            if (after.IsFree) return FreeHourRules.Banner(length, nextLabel, resumeLocal, null, Array.Empty<string>(), after.Entries.Count, nextFree: true);
            var lines = after.Entries.OrderBy(e => e.Position).ToList();
            int n = FreeHourRules.ResumeIndex(lines.Select(e => (e.ScheduledAtUtc, e.AirLengthMs > 0 ? e.AirLengthMs : e.DurationMs, e.ScreenListId)).ToList(), end);
            // Un emplacement voice track encore vide n'est jamais diffuse : la reprise se fait sur la ligne d'apres, comme au chargement.
            var resume = lines.Skip(n).FirstOrDefault(e => !e.IsEmptyVoiceSlot);
            var skipped = lines.Take(n).Select(e => TimeText.ItemLabel(e.Artist, e.Title)).ToList();
            return FreeHourRules.Banner(length, nextLabel, resumeLocal, resume is null ? null : TimeText.ItemLabel(resume.Artist, resume.Title), skipped, lines.Count);
        }
    }
    public bool HasFreeHourBanner => FreeHourBanner.Length > 0;

    private void NotifyFreeHour()
    {
        ToggleFreeHourCommand.NotifyCanExecuteChanged();
        RemoveScreenFromHourCommand.NotifyCanExecuteChanged();
        RemoveThisScreenCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(ShowFreeHourGestures));
        OnPropertyChanged(nameof(ShowRemoveThisScreen));
        OnPropertyChanged(nameof(FreeHourLabel));
        OnPropertyChanged(nameof(FreeHourHint));
        OnPropertyChanged(nameof(FreeHourBanner));
        OnPropertyChanged(nameof(HasFreeHourBanner));
        OnPropertyChanged(nameof(SelectedScreenHint));
    }

    /// <summary>
    /// « Heure libre » / « Rendre ordinaire » sur l'heure planifiee choisie. Marquer demande une confirmation (ses heures fixes internes sont retirees et
    /// ne reviennent pas) ; demarquer, non. Jamais la route d'un serveur qui ne la connait pas.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanToggleFreeHour))]
    private async Task ToggleFreeHour()
    {
        if (SelectedHour is not { } hour) return;
        if (!_store.SupportsFreeHours) { SetStatus(Capitalize(FreeHourRules.TooOld), true); return; }
        bool free = !hour.IsFree;
        if (free)
        {
            int fixedTimes = hour.Lines.Skip(1).Count(l => l.Dto.Timing != 0);
            string times = fixedTimes switch
            {
                0 => "",
                1 => " Son heure fixe interne est retirée (elle ne reviendra pas si vous la rendez ordinaire).",
                _ => $" Ses {fixedTimes} heures fixes ou souples internes sont retirées (elles ne reviendront pas si vous la rendez ordinaire).",
            };
            // Serveur 1.31 : un evenement a heure fixe ne coupe plus une heure libre (son ecran passe apres la ligne a l'antenne) ; avant, si.
            string events = _store.SupportsLoadedFreeHours
                ? " Un événement à heure fixe ne la coupe pas non plus : un écran pub inséré à heure fixe passe après la ligne à l'antenne (retirez-le de l'heure s'il ne doit pas passer)."
                : " Seul un événement à heure fixe (un écran pub inséré par son événement à heure fixe) coupe encore l'heure libre : retirez-le de l'heure.";
            string loaded = hour.IsLoaded ? " Elle est déjà dans la playlist d'antenne : la règle s'applique tout de suite à ses lignes à venir." : "";
            if (!await _dialogs.ConfirmAsync($"Passer l'heure {hour.Label} en heure libre ?",
                    "Elle partira à son top et passera en entier, même au-delà de 60:00 : ni le top ni les heures fixes de l'heure suivante ne la couperont." + times + loaded
                    + " L'heure suivante reprendra à sa fin réelle, sur ce qu'elle prévoit à cet instant : ce qu'elle prévoyait avant, top compris, ne passera pas. "
                    + "Si la fin change (titre ajouté ou retiré, pause), le serveur recale l'heure suivante en AUTO seulement : en ASSIST, en LIVE, en pause ou "
                    + "quand un studio local tient l'antenne, elle garde son dernier calage." + events,
                    "Passer en heure libre", fixedTimes > 0 ? ConfirmSeverity.Destructive : ConfirmSeverity.Normal, "Garder l'heure ordinaire"))
                return;
        }
        var at = hour.HourStartUtc;
        bool wasLoaded = hour.IsLoaded;
        await RunAsync(async () =>
        {
            var dto = await _store.SetHourFreeAsync(_stationId, at, free);
            ApplyHour(dto);
            string onAir = wasLoaded ? " (la playlist d'antenne suit)" : "";
            SetStatus(free ? $"Heure {hour.Label} passée en heure libre : elle passera en entier{onAir}" : $"Heure {hour.Label} redevenue ordinaire{onAir}", false);
        });
    }

    /// <summary>Ecran pub dont <paramref name="first"/> est la premiere ligne, dans une heure planifiee de la liste principale.</summary>
    private bool CanRemoveScreenFromHour(LogEntryViewModel? first)
        => ShowFreeHourGestures && first is { IsInScreen: true, Hour: { State: 0 } h } && HourNotPast(h) && !IsBusy;

    /// <summary>
    /// « Retirer l'écran de cette heure » (en-tete d'un ecran pub integre) : confirmation qui nomme l'ecran et ses lignes ; l'ecran est vide pour cette
    /// heure dans sa liste, son evenement n'insere plus rien, l'heure principale est relue.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRemoveScreenFromHour))]
    private async Task RemoveScreenFromHour(LogEntryViewModel? first)
    {
        if (first is not { Dto.ScreenListId: { } listId, Hour: { } hour }) return;
        var lines = hour.Lines.Where(l => l.Dto.ScreenListId == listId).Select(l => l.Label).ToList();
        await RemoveScreenAsync(hour, listId, first.ScreenName ?? "écran", lines);
    }

    /// <summary>Heures principales chargees du jour affiche, lues quand la liste d'un ecran est affichee : on n'y retire plus l'ecran d'ici.</summary>
    private readonly HashSet<DateTime> _mainLoaded = new();

    private bool CanRemoveThisScreen() => ShowRemoveThisScreen && SelectedHour is { IsEditable: true, IsGenerated: true } h && HourNotPast(h) && !_mainLoaded.Contains(h.HourStartUtc) && !IsBusy;

    /// <summary>« Retirer cet écran de l'heure » quand la liste d'un ecran est affichee (ecran insere par son evenement compris).</summary>
    [RelayCommand(CanExecute = nameof(CanRemoveThisScreen))]
    private Task RemoveThisScreen()
        => SelectedHour is { } hour ? RemoveScreenAsync(hour, ListId, ListName, hour.Lines.Select(l => l.Label).ToList()) : Task.CompletedTask;

    /// <summary><paramref name="confirmed"/> : la confirmation a deja ete donnee (dernier spot d'un ecran).</summary>
    private async Task RemoveScreenAsync(LogHourViewModel hour, int listId, string name, IReadOnlyList<string> lines, bool confirmed = false)
    {
        if (!_store.SupportsFreeHours) { SetStatus(Capitalize(FreeHourRules.TooOld), true); return; }
        string shown = string.Join(", ", lines.Take(4).Select(l => $"« {l} »")) + (lines.Count > 4 ? $" et {lines.Count - 4} autre{(lines.Count - 4 > 1 ? "s" : "")}" : "");
        string what = lines.Count switch { 0 => "Il ne passera pas", 1 => $"Sa ligne ({shown}) ne passera pas", _ => $"Ses {lines.Count} lignes ({shown}) ne passeront pas" };
        if (!confirmed && !await _dialogs.ConfirmAsync($"Retirer l'écran « {name} » de l'heure {hour.Label} ?",
                $"{what} à {hour.Label} : l'écran est vidé pour cette heure dans sa liste, son événement n'insérera rien. Les autres heures de l'écran ne changent pas ; "
                + "les campagnes gardent leurs réservations (le relevé comptera un passage de moins).",
                "Retirer l'écran", ConfirmSeverity.Destructive, "Garder l'écran"))
            return;
        var at = hour.HourStartUtc;
        await RunAsync(async () =>
        {
            LogHourDto main;
            // Sans reponse, l'ecran a peut-etre ete retire : jamais « refusé », l'heure est relue.
            try { main = await _store.RemoveScreenFromHourAsync(_stationId, at, listId); }
            catch (LogEditOutcomeUnknownException unknown) { await LoadAsync(at); SetStatus(unknown.Message, false); return; }
            if (ListId == LogListDto.MainId) ApplyHour(main);
            else await LoadAsync(at); // la liste de l'ecran est affichee : son heure, videe, est relue
            SetStatus($"Écran « {name} » retiré de l'heure {hour.Label}", false);
        });
    }

    // ------------------------------------------------------------------
    // Edition de l'heure selectionnee
    // ------------------------------------------------------------------

    // Une ligne d'ecran integre (creneau Ecran) se modifie dans la liste de l'ecran : remplacer, retirer, deplacer restent grises.
    // Plusieurs lignes choisies : seul « Retirer » porte sur elles, les gestes d'une ligne sont grises.
    private bool CanEditEntry() => SelectedEntry is { IsInScreen: false } && SelectedHour is { IsLogEditable: true } && LoadedLineBlock(SelectedEntry) is null && !IsBusy && !HasMultiSelection;
    // Un ecran choisi (en-tete ou ligne d'ecran) : Suppr et Ctrl+↑ / ↓ portent sur l'ecran (LogEditorViewModel.Screens.cs).
    private bool CanMoveUp() => IsScreenSelection ? !HasMultiSelection && CanMoveScreen(-1) : CanEditEntry() && SelectedEntry!.Position > 0;
    private bool CanMoveDown() => IsScreenSelection ? !HasMultiSelection && CanMoveScreen(1) : CanEditEntry() && SelectedEntry!.Position < Entries.Count - 1;

    [RelayCommand(CanExecute = nameof(CanEditEntry))]
    private async Task ReplaceSelected()
    {
        if (SelectedEntry is not { } e) return;
        int position = e.Position;
        await RunAsync(async () =>
        {
            var hour = await _store.ReplaceEntryAsync(_stationId, e.Id);
            ApplyHour(hour, hour.Entries.FirstOrDefault(x => x.Position == position)?.Id);
            var fresh = hour.Entries.FirstOrDefault(x => x.Position == position);
            SetStatus(fresh is null ? "Remplacé" : $"Remplacé par {TimeText.ItemLabel(fresh.Artist, fresh.Title)}" + (fresh.Note is { } n && n.Contains(':') ? $" ({n})" : ""), false);
        });
    }

    [RelayCommand(CanExecute = nameof(CanRemoveSelection))]
    private async Task RemoveSelected()
    {
        if (HasMultiSelection) { await RemoveMarkedAsync(); return; }
        if (IsScreenSelection) { await RemoveScreenSelectionAsync(); return; }
        if (SelectedEntry is not { } e) return;
        if (!await _dialogs.ConfirmAsync($"Retirer {TimeText.ItemQuoted(e.Artist, e.Title)} de l'heure {SelectedHour?.Label} ?", "La ligne quitte le log ; les lignes suivantes avancent d'autant.",
                "Retirer", ConfirmSeverity.Destructive)) return;
        int position = e.Position;
        await RunAsync(async () =>
        {
            var hour = await _store.RemoveEntryAsync(_stationId, e.Id);
            ApplyHour(hour, hour.Entries.FirstOrDefault(x => x.Position == Math.Min(position, Math.Max(0, hour.Entries.Count - 1)))?.Id);
            SetStatus($"Retiré : {e.Label}", false);
        });
    }

    [RelayCommand(CanExecute = nameof(CanMoveUp))]
    private Task MoveUp() => MoveBy(-1);

    [RelayCommand(CanExecute = nameof(CanMoveDown))]
    private Task MoveDown() => MoveBy(1);

    /// <summary>Une ligne de l'heure peut-elle partir a la souris ? Memes regles que Monter / Descendre : heure planifiee, hors ecran.</summary>
    public bool CanDragEntry(LogEntryViewModel? entry) => !IsBusy && !HasMultiSelection && entry is { IsInScreen: false, Hour.IsLogEditable: true } && LoadedLineBlock(entry) is null; // plusieurs lignes : pas de glisser

    /// <summary>
    /// Position finale d'une ligne lachee avant (<paramref name="after"/> faux) ou apres la ligne <paramref name="target"/> (glisser-deposer,
    /// 2026-11-07) ; -1 si le depot est refuse (autre heure, heure deja chargee) ou sans effet. Une ligne visee dans un ecran compte pour l'ecran
    /// entier : avant ou apres lui (voir l'autre surcharge).
    /// </summary>
    public int DropPositionFor(LogEntryViewModel? entry, LogEntryViewModel? target, bool after) => DropPositionFor(entry, false, target, false, after);

    /// <summary>Deplace une ligne a une position de son heure (glisser-deposer) : meme appel au serveur que Monter / Descendre.</summary>
    public async Task MoveEntryToAsync(LogEntryViewModel entry, int position)
    {
        if (!CanDragEntry(entry)) return;
        await RunAsync(async () =>
        {
            var hour = await _store.MoveEntryAsync(_stationId, entry.Id, position);
            ApplyHour(hour, entry.Id);
            SetStatus(MovedText(hour, entry.Id, position), false);
        });
    }

    private async Task MoveBy(int delta)
    {
        if (IsScreenSelection) { await MoveScreenAsync(delta); return; }
        if (SelectedEntry is not { } e) return;
        // Un ecran se saute en entier : la position envoyee est deja au bord de l'ecran.
        int target = LineStep(e, delta);
        await RunAsync(async () =>
        {
            var hour = await _store.MoveEntryAsync(_stationId, e.Id, target);
            ApplyHour(hour, e.Id);
            SetStatus(MovedText(hour, e.Id, target), false);
        });
    }

    /// <summary>Statut d'un deplacement : la position ou la ligne est vraiment (lue dans la reponse du serveur), jamais celle demandee.</summary>
    private static string MovedText(LogHourDto hour, long entryId, int asked)
    {
        int real = hour.Entries.FirstOrDefault(x => x.Id == entryId)?.Position ?? asked;
        return $"Déplacé en position {real + 1}";
    }

    private async Task RunAsync(Func<Task> action)
    {
        if (IsBusy) return;
        IsBusy = true;
        NotifyEntryCommands();
        NotifyRegenerate();
        try { await action(); }
        catch (Exception ex) { SetStatus(ex.Message, true); }
        finally
        {
            IsBusy = false;
            NotifyEntryCommands();
            NotifyRegenerate();
        }
    }
}
