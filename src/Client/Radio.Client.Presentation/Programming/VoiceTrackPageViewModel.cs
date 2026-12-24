using System.ComponentModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>Une rangee de la liste des voix : en-tete de jour (periode de plusieurs jours), en-tete d'heure, ou voix.</summary>
public abstract class VoiceTrackRow { }

/// <summary>En-tete d'une journee de la periode : « mardi 3 novembre », ses totaux, ou pourquoi elle n'a rien (pas encore generee, aucune voix).</summary>
public sealed class VoiceTrackDayRow : VoiceTrackRow
{
    public VoiceTrackDayRow(VoiceTrackScheduleDayDto dto)
    {
        Dto = dto;
        Title = Capitalize(dto.Date.ToDateTime(TimeOnly.MinValue).ToString("dddd d MMMM", CultureInfo.GetCultureInfo("fr-FR")));
        Summary = dto.GeneratedHours == 0 ? "pas encore de programmation : la génération automatique la prépare chaque nuit"
            : dto.ToRecord + dto.Recorded == 0 ? "aucune voix prévue ce jour"
            : VoiceTrackPageViewModel.CountsText(dto.ToRecord, dto.Recorded);
    }

    public VoiceTrackScheduleDayDto Dto { get; }
    public string Title { get; }
    public string Summary { get; }

    private static string Capitalize(string s) => s.Length == 0 ? s : char.ToUpperInvariant(s[0]) + s[1..];
}

/// <summary>En-tete d'une heure qui porte des voix : heure, horloge, nombre, et « LECTURE SEULE » ecrit quand elle ne se prepare plus.</summary>
public sealed class VoiceTrackHourRow : VoiceTrackRow
{
    public VoiceTrackHourRow(VoiceTrackScheduleHourDto dto, string? clockName)
    {
        Dto = dto;
        Label = $"{dto.Hour:00}:00";
        ClockName = clockName ?? "";
        int n = dto.Items.Count;
        CountText = (n == 1 ? "1 voix" : $"{n} voix") + (dto.ToRecord > 0 ? $" · {dto.ToRecord} à enregistrer" : " · tout est enregistré");
        ReadOnlyText = dto.Editable ? "" : "LECTURE SEULE : " + ReasonShort(dto.ReadOnlyReason).ToUpperInvariant();
        ReadOnlyDetail = dto.Editable ? "" : $"Lecture seule : {dto.ReadOnlyReason ?? "heure verrouillée"}. Une voix ne s'y prépare plus ; une heure chargée se modifie dans la playlist d'antenne.";
    }

    public VoiceTrackScheduleHourDto Dto { get; }
    public string Label { get; }
    public string ClockName { get; }
    public bool HasClockName => ClockName.Length > 0;
    public string CountText { get; }
    public bool IsReadOnly => !Dto.Editable;
    /// <summary>« LECTURE SEULE : HEURE CHARGÉE ».</summary>
    public string ReadOnlyText { get; }
    public string ReadOnlyDetail { get; }

    /// <summary>« heure chargée dans la playlist d'antenne » → « heure chargée ».</summary>
    public static string ReasonShort(string? reason) => reason switch
    {
        null or "" => "heure verrouillée",
        var r when r.Contains("chargée", StringComparison.OrdinalIgnoreCase) => "heure chargée",
        var r when r.Contains("commencée", StringComparison.OrdinalIgnoreCase) => "heure commencée",
        var r when r.Contains("passée", StringComparison.OrdinalIgnoreCase) => "heure passée",
        var r => r,
    };
}

/// <summary>
/// Une voix de la liste : heure prevue, libelle, etat ecrit en puce (À ENREGISTRER / ENREGISTRÉE), qui et quand, duree (prevue ou de la voix),
/// et ce qui l'entoure (« fin de A → début de B », ou « pendant B » pour une voix posee).
/// </summary>
public sealed class VoiceTrackItemRow : VoiceTrackRow, INotifyPropertyChanged
{
    public VoiceTrackItemRow(VoiceTrackScheduleItemDto dto, string hourLabel, TimeZoneInfo tz)
    {
        Dto = dto;
        HourLabel = hourLabel;
        var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(dto.ScheduledAtUtc, DateTimeKind.Utc), tz);
        TimeText = ViewModels.TimeText.TimeOfDay(local);
        Label = dto.Label is { Length: > 0 } l ? l : dto.Kind switch
        {
            VoiceTrackScheduleKind.Free => dto.Title is { Length: > 0 } ft ? ft : "Voix libre",
            VoiceTrackScheduleKind.Overlay => dto.Title is { Length: > 0 } ot ? ot : "Voix posée",
            _ => "Voice track",
        };
        KindText = dto.Kind switch { VoiceTrackScheduleKind.Free => "VOIX LIBRE", VoiceTrackScheduleKind.Overlay => "VOIX POSÉE", _ => "" };
        StateText = IsToRecord ? "À ENREGISTRER" : "ENREGISTRÉE";
        RecordedText = IsToRecord ? "" : (dto.RecordedBy is { Length: > 0 } by ? $"par {by}" : "enregistrée")
            + (dto.RecordedAtUtc is { } at ? " · " + When(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(at, DateTimeKind.Utc), tz)) : "");
        DurationText = IsToRecord ? $"{ViewModels.TimeText.Duration(dto.DurationMs)} prévues"
            : ViewModels.TimeText.Duration(dto.DurationMs) + (dto.NominalMs is { } n ? $" sur {ViewModels.TimeText.Duration(n)}" : "");
        if (dto.Kind == VoiceTrackScheduleKind.Overlay)
        {
            PreviousTitle = "";
            NextTitle = dto.Host?.Title ?? "";
            ContextText = $"pendant « {NextTitle} »" + (dto.OverlayOffsetMs is { } off ? $" à {ViewModels.TimeText.Duration(off)}" : "");
        }
        else
        {
            PreviousTitle = dto.Previous?.Title ?? "";
            NextTitle = dto.Next?.Title ?? "";
            ContextText = (dto.Previous is null ? "rien avant" : $"fin de « {PreviousTitle} »") + " → " + (dto.Next is null ? "rien après" : $"début de « {NextTitle} »");
        }
        ContextDetail = Detail(dto);
    }

    public VoiceTrackScheduleItemDto Dto { get; }
    public long LogEntryId => Dto.LogEntryId;
    /// <summary>Heure de log de la voix (« 15:00 »), ecrite dans les phrases d'etat.</summary>
    public string HourLabel { get; }
    /// <summary>Depart prevu « 15:19:49 ».</summary>
    public string TimeText { get; }
    public string Label { get; }
    /// <summary>« VOIX LIBRE », « VOIX POSÉE » ; vide pour un emplacement prevu par l'horloge.</summary>
    public string KindText { get; }
    public bool HasKindText => KindText.Length > 0;
    public bool IsSlot => Dto.Kind == VoiceTrackScheduleKind.Slot;
    public bool IsToRecord => Dto.State == VoiceTrackScheduleState.ToRecord;
    public bool IsRecorded => !IsToRecord;
    public bool IsEditable => Dto.Editable;
    public string StateText { get; }
    /// <summary>« par julie · dim. 01/11 à 17:12 » ; vide a enregistrer.</summary>
    public string RecordedText { get; }
    public bool HasRecordedText => RecordedText.Length > 0;
    /// <summary>« 0:20 prévues » a enregistrer ; « 0:18 sur 0:20 » enregistree.</summary>
    public string DurationText { get; }
    public bool IsOverlay => Dto.Kind == VoiceTrackScheduleKind.Overlay;
    public bool HasPrevious => PreviousTitle.Length > 0;
    public bool HasNext => NextTitle.Length > 0;
    public string PreviousTitle { get; }
    public string NextTitle { get; }
    /// <summary>« fin de « A » → début de « B » », « pendant « B » à 1:30 ».</summary>
    public string ContextText { get; }
    /// <summary>Infobulle : artistes, intro de B, outro de A, enchainement.</summary>
    public string ContextDetail { get; }

    private bool _isSelected;
    public bool IsSelected { get => _isSelected; set { if (_isSelected == value) return; _isSelected = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsSelected))); } }
    private bool _isListening;
    /// <summary>La voix s'ecoute au casque.</summary>
    public bool IsListening { get => _isListening; set { if (_isListening == value) return; _isListening = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsListening))); } }
    public event PropertyChangedEventHandler? PropertyChanged;

    private static string When(DateTime local) => $"{ViewModels.TimeText.Day(local)} à {ViewModels.TimeText.HourMinute(local)}";

    private static string Detail(VoiceTrackScheduleItemDto d)
    {
        var parts = new List<string>();
        if (d.Previous is { } p)
        {
            string outro = p.OutroMs is { } o ? $", outro {ViewModels.TimeText.Duration(o)}" : "";
            parts.Add($"Avant : {ViewModels.TimeText.ItemLabel(p.Artist, p.Title)} ({ViewModels.TimeText.Duration(p.AirLengthMs)}{outro})");
        }
        if (d.Host is { } h) parts.Add($"Sous la voix : {ViewModels.TimeText.ItemLabel(h.Artist, h.Title)}");
        if (d.Next is { } n)
        {
            string intro = n.IntroMs is { } i ? $"intro {ViewModels.TimeText.Duration(i)}" : "sans intro connue";
            parts.Add($"Après : {ViewModels.TimeText.ItemLabel(n.Artist, n.Title)} ({intro})");
        }
        if (d.Title is { Length: > 0 } t) parts.Add($"Voix : {t}");
        return string.Join("\n", parts);
    }
}

/// <summary>Une periode proposee dans la barre du jour (« 1 jour » a « 7 jours »).</summary>
public sealed record VoiceTrackPeriod(int Days, string Label);

/// <summary>
/// Programmation › VOICE TRACK (contrat 1.13, complement ADR-0014 du 2026-11-02) : les voix a preparer a l'avance, pour que l'animateur les
/// enregistre depuis la Programmation plutot qu'en direct. Barre du jour (‹ date ›, Aujourd'hui, Demain, periode de 1 a 7 jours, totaux
/// « 12 à enregistrer · 3 enregistrées · 4:00 de voix »), liste groupee par heure (horloge, nombre, « LECTURE SEULE » ecrit), filtre « seulement
/// à enregistrer », actions : Enregistrer (Entrée : l'ecran Voice track entre ce qui precede et ce qui suit ; sur une voix enregistree,
/// reenregistrer depuis les marqueurs d'avant la prise), Écouter (au casque), Vider (Suppr, confirme), Ouvrir dans le LOG, et la suite
/// (Ctrl+Entrée : la premiere voix a faire, puis la suivante apres chaque validation). Droits du serveur : l'animateur enregistre et vide,
/// l'observateur lit.
/// </summary>
public sealed partial class VoiceTrackPageViewModel : ObservableObject
{
    private readonly ILogStore _store;
    private readonly IDialogService _dialogs;
    private readonly IUiClock? _clock;
    private readonly int _stationId;
    private readonly TimeZoneInfo _tz;
    private readonly Func<DateTime> _utcNow;
    private readonly Dictionary<DateTime, string> _clockNames = new();
    private int _loadVersion;
    private bool _listenTick;

    public VoiceTrackPageViewModel(ILogStore store, IDialogService dialogs, int stationId, bool canRecord, TimeZoneInfo? tz = null, Func<DateTime>? utcNow = null, IUiClock? clock = null)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        _clock = clock;
        _tz = tz ?? TimeZoneInfo.Local;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        CanRecordRole = canRecord;
        _date = Today;
        Periods = Enumerable.Range(1, 7).Select(n => new VoiceTrackPeriod(n, n == 1 ? "1 jour" : $"{n} jours")).ToList();
        _period = Periods[0];
    }

    /// <summary>Le compte enregistre et vide (droit voix.enregistrer) ; sinon il lit.</summary>
    public bool CanRecordRole { get; }
    /// <summary>Le LOG est visible : « Ouvrir dans le LOG » y mene.</summary>
    public bool CanOpenLog => OpenInLogRequested is not null;
    public bool ShowsRoleHint => !CanRecordRole;
    public string RoleHint => $"La liste se lit : enregistrer et vider demandent le droit « {PermissionCatalog.LabelOf(Perm.VoixEnregistrer)} ».";

    /// <summary>Ouvre l'ecran Voice track sur une voix ou sur la suite (pose par l'ecran Programmation) ; null = enregistrement indisponible.</summary>
    public Func<VoiceSlotRecording, Task<bool>>? OpenRecorder { get; set; }
    /// <summary>« Ouvrir dans le LOG » (pose par l'ecran Programmation).</summary>
    public Action<VoiceTrackScheduleItemDto>? OpenInLogRequested { get; set; }
    /// <summary>Fichier lisible d'une voix enregistree (« Écouter ») : rapatrie du serveur, ou fichier de demonstration ; null = introuvable.</summary>
    public Func<VoiceTrackScheduleItemDto, Task<string?>>? ResolveVoiceFile { get; set; }
    /// <summary>Pre-ecoute du poste (bus casque) ; null = pas d'ecoute.</summary>
    public Radio.Client.Core.ICueAudition? Audition { get; set; }

    /// <summary>Volume de l'ecoute d'une voix enregistree : celui de la pre-ecoute.</summary>
    public ListenVolumeViewModel? ListenVolume { get; init; }
    /// <summary>Une voix vient d'etre enregistree ou videe : l'heure modifiee (le LOG la reprend s'il l'affiche).</summary>
    public event Action<LogHourDto>? HourChanged;

    // ------------------------------------------------------------------ periode

    private DateOnly Today => DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(_utcNow(), _tz));

    [ObservableProperty][NotifyPropertyChangedFor(nameof(DateText), nameof(IsToday), nameof(IsTomorrow))] private DateOnly _date;
    public IReadOnlyList<VoiceTrackPeriod> Periods { get; }
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Days), nameof(DateText))] private VoiceTrackPeriod _period;
    public int Days => Period.Days;
    public bool IsToday => Date == Today;
    public bool IsTomorrow => Date == Today.AddDays(1);

    /// <summary>« lundi 2 novembre 2026 », « du lundi 2 au mercredi 4 novembre 2026 ».</summary>
    public string DateText
    {
        get
        {
            var fr = CultureInfo.GetCultureInfo("fr-FR");
            var start = Date.ToDateTime(TimeOnly.MinValue);
            if (Days == 1) return start.ToString("dddd d MMMM yyyy", fr);
            var end = Date.AddDays(Days - 1).ToDateTime(TimeOnly.MinValue);
            return $"du {start.ToString(start.Month == end.Month ? "dddd d" : "dddd d MMMM", fr)} au {end.ToString("dddd d MMMM yyyy", fr)}";
        }
    }

    partial void OnPeriodChanged(VoiceTrackPeriod value) { if (_loaded) _ = LoadAsync(); }

    [RelayCommand] private Task PreviousDay() { Date = Date.AddDays(-1); return LoadAsync(); }
    [RelayCommand] private Task NextDay() { Date = Date.AddDays(1); return LoadAsync(); }
    [RelayCommand] private Task GoToday() { Date = Today; return LoadAsync(); }
    [RelayCommand] private Task GoTomorrow() { Date = Today.AddDays(1); return LoadAsync(); }
    [RelayCommand] private Task Refresh() => LoadAsync();

    // ------------------------------------------------------------------ chargement

    private bool _loaded;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowLoading), nameof(ShowEmpty), nameof(ShowAllDone), nameof(ShowError))] private bool _isBusy;
    partial void OnIsBusyChanged(bool value) => NotifyCommands();
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowError), nameof(ShowEmpty), nameof(ShowAllDone))] private string _errorText = "";
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(TotalsText), nameof(TotalsDetail), nameof(ToRecord), nameof(ShowEmpty), nameof(ShowAllDone), nameof(EmptyMessage), nameof(HasChain))] private VoiceTrackScheduleDto? _schedule;

    /// <summary>La liste aplatie : en-tetes de jour (periode de plusieurs jours), d'heure, voix ; le filtre s'y applique.</summary>
    public BulkObservableCollection<VoiceTrackRow> Rows { get; } = new();

    /// <summary>Premiere visite : la periode courante (une fois).</summary>
    public Task EnsureLoadedAsync() => _loaded ? Task.CompletedTask : LoadAsync();
    /// <summary>La liste des voix a deja ete lue (contrat 1.14 : elle se relit alors quand les voix changent ailleurs).</summary>
    public bool IsLoaded => _loaded;

    /// <summary>Lit les voix de la periode (et les horloges de ses heures) ; la voix choisie reste choisie.</summary>
    public async Task LoadAsync(string? status = null)
    {
        _loaded = true;
        int version = ++_loadVersion;
        long? keep = SelectedItem?.LogEntryId;
        IsBusy = true;
        try
        {
            var schedule = await _store.GetVoiceTrackScheduleAsync(_stationId, Date, Days);
            if (version != _loadVersion) return;
            await ReadClockNamesAsync(version);
            if (version != _loadVersion) return;
            Schedule = schedule;
            ErrorText = "";
            Rebuild(keep);
            SetStatus(status ?? $"Voix lues à {ViewModels.TimeText.TimeOfDay(TimeZoneInfo.ConvertTimeFromUtc(_utcNow(), _tz))}", false);
        }
        catch (NotSupportedException)
        {
            if (version != _loadVersion) return;
            Fail("Ce serveur ne prépare pas encore les voix à l'avance (contrat 1.13) : mettez-le à jour, ou enregistrez les voix depuis la playlist d'antenne.");
        }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound)
        {
            if (version != _loadVersion) return;
            Fail("Ce serveur ne connaît pas les voix préparées à l'avance (contrat antérieur à 1.13) : mettez-le à jour.");
        }
        catch (Exception ex)
        {
            if (version != _loadVersion) return;
            Fail("Les voix à préparer n'ont pas pu être lues : " + ex.Message);
        }
        finally { if (version == _loadVersion) IsBusy = false; }

        void Fail(string text)
        {
            Schedule = null;
            ErrorText = text;
            Rows.ReplaceAll(Array.Empty<VoiceTrackRow>());
            SetStatus(text, true);
        }
    }

    /// <summary>Nom de l'horloge de chaque heure de la periode (en-tetes d'heure) ; une erreur ici ne bloque pas la liste.</summary>
    private async Task ReadClockNamesAsync(int version)
    {
        try
        {
            var from = LocalMidnightUtc(Date);
            var to = LocalMidnightUtc(Date.AddDays(Days));
            var hours = await _store.GetHoursAsync(_stationId, from, to);
            if (version != _loadVersion) return;
            _clockNames.Clear();
            foreach (var h in hours) if (h.ClockName is { Length: > 0 } n) _clockNames[h.HourStartUtc] = n;
        }
        catch (Exception) { /* sans les horloges, les en-tetes d'heure ecrivent l'heure seule */ }
    }

    private DateTime LocalMidnightUtc(DateOnly d)
    {
        var local = d.ToDateTime(TimeOnly.MinValue);
        if (_tz.IsInvalidTime(local)) local = local.AddHours(1);
        if (_tz.IsAmbiguousTime(local)) return DateTime.SpecifyKind(local - _tz.GetAmbiguousTimeOffsets(local).Max(), DateTimeKind.Utc);
        return TimeZoneInfo.ConvertTimeToUtc(local, _tz);
    }

    // ------------------------------------------------------------------ liste, filtre, selection

    /// <summary>« seulement à enregistrer » : les voix enregistrees et les heures sans voix a faire sont masquees.</summary>
    [ObservableProperty] private bool _onlyToRecord;
    partial void OnOnlyToRecordChanged(bool value) => Rebuild(SelectedItem?.LogEntryId);

    [ObservableProperty] private VoiceTrackRow? _selectedRow;
    public VoiceTrackItemRow? SelectedItem => SelectedRow as VoiceTrackItemRow;
    private VoiceTrackItemRow? _marked;

    partial void OnSelectedRowChanged(VoiceTrackRow? value)
    {
        if (_marked is not null) _marked.IsSelected = false;
        _marked = value as VoiceTrackItemRow;
        if (_marked is not null) _marked.IsSelected = true;
        OnPropertyChanged(nameof(SelectedItem));
        OnPropertyChanged(nameof(SelectedText));
        OnPropertyChanged(nameof(ActionHint));
        OnPropertyChanged(nameof(RecordLabel));
        NotifyCommands();
    }

    /// <summary>La liste a ete reconstruite (la vue y ramene la voix choisie).</summary>
    public event Action? RowsRebuilt;

    private void Rebuild(long? keepEntryId)
    {
        var rows = new List<VoiceTrackRow>();
        if (Schedule is { } s)
        {
            bool showDays = s.Days.Count > 1;
            foreach (var day in s.Days)
            {
                var hours = day.Hours.Where(h => !OnlyToRecord || h.ToRecord > 0).ToList();
                if (showDays) rows.Add(new VoiceTrackDayRow(day));
                foreach (var hour in hours)
                {
                    var hr = new VoiceTrackHourRow(hour, _clockNames.GetValueOrDefault(hour.HourStartUtc));
                    rows.Add(hr);
                    foreach (var item in hour.Items.Where(i => !OnlyToRecord || i.State == VoiceTrackScheduleState.ToRecord))
                        rows.Add(new VoiceTrackItemRow(item, hr.Label, _tz));
                }
            }
        }
        _marked = null;
        Rows.ReplaceAll(rows);
        var itemRows = rows.OfType<VoiceTrackItemRow>().ToList();
        SelectedRow = itemRows.FirstOrDefault(r => r.LogEntryId == keepEntryId)
            ?? itemRows.FirstOrDefault(r => r.IsToRecord && r.IsEditable)
            ?? itemRows.FirstOrDefault();
        if (SelectedRow is VoiceTrackItemRow sel) { sel.IsSelected = true; _marked = sel; }
        OnPropertyChanged(nameof(ShowEmpty));
        OnPropertyChanged(nameof(ShowAllDone));
        OnPropertyChanged(nameof(EmptyMessage));
        OnPropertyChanged(nameof(HasChain));
        OnPropertyChanged(nameof(ToRecord));
        NotifyCommands();
        RowsRebuilt?.Invoke();
    }

    // ------------------------------------------------------------------ totaux, etats

    /// <summary>Voix encore a enregistrer et modifiables de la periode (compte de l'onglet).</summary>
    public int ToRecord => Schedule?.ToRecord ?? 0;
    /// <summary>« 12 à enregistrer · 3 enregistrées · 4:00 de voix » (la duree prevue des voix a enregistrer).</summary>
    public string TotalsText => Schedule is not { } s ? "" : $"{CountsText(s.ToRecord, s.Recorded)} · {ViewModels.TimeText.Duration(s.ToRecordMs)} de voix";
    public string TotalsDetail => Schedule is not { } s ? "" : $"À enregistrer : {s.ToRecord} voix, {ViewModels.TimeText.Duration(s.ToRecordMs)} prévues au total. Enregistrées : {s.Recorded} voix, {ViewModels.TimeText.Duration(s.RecordedMs)}.";

    /// <summary>« 12 à enregistrer · 3 enregistrées ».</summary>
    public static string CountsText(int toRecord, int recorded) => $"{toRecord} à enregistrer · {(recorded == 1 ? "1 enregistrée" : $"{recorded} enregistrées")}";

    public bool ShowLoading => IsBusy && Schedule is null && ErrorText.Length == 0;
    public bool ShowError => !IsBusy && ErrorText.Length > 0;
    /// <summary>Aucune voix sur la periode : etat vide qui dit quoi faire.</summary>
    public bool ShowEmpty => !IsBusy && ErrorText.Length == 0 && Schedule is { } s && s.ToRecord + s.Recorded == 0;
    /// <summary>Filtre « seulement à enregistrer » et tout est fait : etat positif.</summary>
    public bool ShowAllDone => !IsBusy && ErrorText.Length == 0 && OnlyToRecord && Schedule is { ToRecord: 0, Recorded: > 0 };
    public string EmptyMessage => Schedule is { } s && s.Days.All(d => d.GeneratedHours == 0)
        ? "Rien n'est encore généré sur cette période : la génération automatique du serveur prépare chaque nuit les jours à venir. Les voix apparaîtront avec les heures."
        : "Ajoutez un créneau Voice track dans une horloge (onglet HORLOGES), puis régénérez les heures concernées : chaque créneau devient une voix à enregistrer ici.";

    // ------------------------------------------------------------------ actions

    /// <summary>« 15:19:49 · VT après l'ouverture » : la voix visee par les actions.</summary>
    public string SelectedText => SelectedItem is { } i ? $"{i.TimeText} · {i.Label}" : "Aucune voix choisie";
    /// <summary>« Enregistrer » sur une voix a faire, « Réenregistrer » sur un emplacement deja rempli.</summary>
    public string RecordLabel => SelectedItem is { IsRecorded: true, IsSlot: true } ? "Réenregistrer" : "Enregistrer";

    /// <summary>Pourquoi l'action principale est indisponible sur la voix choisie (ecrit sous la liste) ; vide sinon.</summary>
    public string ActionHint => SelectedItem switch
    {
        null => "",
        _ when !CanRecordRole => RoleHint,
        { IsSlot: false, IsOverlay: true } => "Voix posée pendant une ligne : elle se règle depuis le LOG (« Voice track pendant cette ligne »).",
        { IsSlot: false } => "Voix libre posée avant ou après une ligne : elle se modifie dans le LOG.",
        { IsEditable: false } i => $"Heure {i.HourLabel} en lecture seule ({VoiceTrackHourRow.ReasonShort(HourOf(i)?.ReadOnlyReason)}) : la voix ne se prépare plus ici ; une heure chargée se modifie dans la playlist d'antenne.",
        _ => "",
    };
    public bool HasActionHint => ActionHint.Length > 0;

    private VoiceTrackScheduleHourDto? HourOf(VoiceTrackItemRow row)
        => Schedule?.Days.SelectMany(d => d.Hours).FirstOrDefault(h => h.HourStartUtc == row.Dto.HourStartUtc);

    private void NotifyCommands()
    {
        RecordCommand.NotifyCanExecuteChanged();
        ClearCommand.NotifyCanExecuteChanged();
        ListenCommand.NotifyCanExecuteChanged();
        OpenInLogCommand.NotifyCanExecuteChanged();
        RecordNextCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(ActionHint));
        OnPropertyChanged(nameof(HasActionHint));
        OnPropertyChanged(nameof(RecordLabel));
    }

    private VoiceTrackItemRow? Target(VoiceTrackItemRow? row) => row ?? SelectedItem;

    private bool CanRecord(VoiceTrackItemRow? row) => CanRecordRole && OpenRecorder is not null && !IsBusy && Target(row) is { IsSlot: true, IsEditable: true };

    /// <summary>
    /// Entrée : l'ecran Voice track s'ouvre sur la voix, A et B pris dans son contexte ; sur un emplacement deja rempli, c'est reenregistrer
    /// (la prise se cale sur les marqueurs d'avant la precedente). A la validation, l'emplacement est rempli et la liste relue.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRecord))]
    private async Task Record(VoiceTrackItemRow? row)
    {
        if (Target(row) is not { } item || OpenRecorder is not { } open) return;
        if (!ReferenceEquals(item, SelectedRow)) SelectedRow = item;
        StopListening();
        bool opened = await open(new VoiceSlotRecording(item.Dto, item.HourLabel, null, Applied, reason => SetStatus("Voice track impossible : " + reason, true)));
        if (opened) SetStatus($"{(item.IsRecorded ? "Reprise" : "Prise")} de la voix de {item.TimeText} ({item.Label}) dans l'écran Voice track.", false);
    }

    /// <summary>Une voix vient d'etre posee : la liste est relue, l'heure part au LOG, la phrase s'ecrit.</summary>
    private void Applied(LogHourDto hour, string message)
    {
        HourChanged?.Invoke(hour);
        SetStatus(message, false);
        _ = LoadAsync(message);
    }

    /// <summary>Il reste au moins une voix a enregistrer et modifiable sur la periode : la suite peut partir.</summary>
    public bool HasChain => ChainItems().Count > 0;

    private bool CanRecordNext() => CanRecordRole && OpenRecorder is not null && !IsBusy && HasChain;

    /// <summary>
    /// Ctrl+Entrée, « Enregistrer la suite » : la premiere voix a faire de la periode (a partir de la voix choisie si elle est a faire), puis,
    /// apres chaque validation, la suivante, avec la barre « 3 / 12 » ; passer ou arreter a tout moment.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRecordNext))]
    private async Task RecordNext()
    {
        if (OpenRecorder is not { } open) return;
        var items = ChainItems();
        if (items.Count == 0) return;
        int start = SelectedItem is { IsToRecord: true, IsEditable: true, IsSlot: true } sel ? Math.Max(0, items.FindIndex(i => i.Id == sel.LogEntryId)) : 0;
        var chain = new VoiceTrackChain(items.Skip(start).Concat(items.Take(start)).ToList(), ResolveAsync);
        StopListening();
        bool opened = await open(new VoiceSlotRecording(null, "", chain, Applied, reason => SetStatus("Voice track impossible : " + reason, true),
            summary => _ = LoadAsync(summary)));
        if (opened) SetStatus($"Suite de {chain.Count} voix ouverte dans l'écran Voice track.", false);
    }

    /// <summary>Voix de la suite : emplacements a enregistrer et modifiables, dans l'ordre de passage, avec leur jour local.</summary>
    private List<(long Id, DateOnly Day)> ChainItems()
        => Schedule is not { } s ? new()
            : s.Days.SelectMany(d => d.Hours.SelectMany(h => h.Items.Where(i => i.Kind == VoiceTrackScheduleKind.Slot && i.State == VoiceTrackScheduleState.ToRecord && i.Editable)
                    .Select(i => (Item: i, d.Date))))
                .OrderBy(x => x.Item.ScheduledAtUtc).Select(x => (x.Item.LogEntryId, x.Date)).ToList();

    /// <summary>Relit une voix au serveur (la journee qui la porte) : son contexte a jour, juste avant sa prise.</summary>
    public async Task<VoiceTrackScheduleItemDto?> ResolveAsync(long logEntryId, DateOnly day)
    {
        var fresh = await _store.GetVoiceTrackScheduleAsync(_stationId, day, 1);
        return fresh.Days.SelectMany(d => d.Hours).SelectMany(h => h.Items).FirstOrDefault(i => i.LogEntryId == logEntryId && i.Kind == VoiceTrackScheduleKind.Slot);
    }

    private bool CanClear(VoiceTrackItemRow? row) => CanRecordRole && !IsBusy && Target(row) is { IsSlot: true, IsRecorded: true, IsEditable: true };

    /// <summary>Suppr, « Vider » : confirme en nommant la voix ; l'emplacement redevient « à enregistrer », ce qui precede retrouve sa fin.</summary>
    [RelayCommand(CanExecute = nameof(CanClear))]
    private async Task Clear(VoiceTrackItemRow? row)
    {
        if (Target(row) is not { } item) return;
        if (!await _dialogs.ConfirmAsync($"Vider la voix de {item.TimeText} ?",
                $"« {item.Dto.Title ?? item.Label} » ({ViewModels.TimeText.Duration(item.Dto.DurationMs)}) ne passera plus à cette place : l'emplacement « {item.Label} » redevient à enregistrer et ce qui le précède retrouve sa fin. Le fichier de la voix reste dans la médiathèque.",
                "Vider la voix", ConfirmSeverity.Destructive, "Garder la voix")) return;
        StopListening();
        IsBusy = true;
        NotifyCommands();
        string? done = null;
        try
        {
            var hour = await _store.ClearVoiceSlotAsync(_stationId, item.LogEntryId);
            HourChanged?.Invoke(hour);
            done = $"Voix de {item.TimeText} vidée (heure {item.HourLabel}) : elle est de nouveau à enregistrer.";
            SetStatus(done, false);
        }
        catch (Exception ex) { SetStatus("Vider refusé : " + ex.Message, true); }
        finally { IsBusy = false; NotifyCommands(); }
        if (done is not null) await LoadAsync(done);
    }

    private bool CanListen(VoiceTrackItemRow? row) => Audition is { IsAvailable: true } && ResolveVoiceFile is not null && (ListeningRow is not null || Target(row) is { IsRecorded: true, Dto.MediaItemId: not null });

    /// <summary>La voix qui s'ecoute au casque ; null sinon.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsListening), nameof(ListenLabel))] private VoiceTrackItemRow? _listeningRow;
    public bool IsListening => ListeningRow is not null;
    public string ListenLabel => IsListening ? "Arrêter" : "Écouter";

    /// <summary>Ctrl+P, « Écouter » : la voix enregistree au casque (jamais a l'antenne) ; un second appui arrete.</summary>
    [RelayCommand(CanExecute = nameof(CanListen))]
    private async Task Listen(VoiceTrackItemRow? row)
    {
        if (IsListening) { StopListening(); return; }
        if (Target(row) is not { } item || Audition is not { } audition || ResolveVoiceFile is not { } resolve) return;
        string? path = null;
        try { path = await resolve(item.Dto); } catch (Exception) { }
        if (string.IsNullOrEmpty(path)) { SetStatus($"Écoute impossible : le fichier de la voix de {item.TimeText} est introuvable depuis ce poste.", true); return; }
        audition.Play(path, 0, null, 0);
        ListeningRow = item;
        item.IsListening = true;
        if (_clock is not null && !_listenTick) { _clock.Tick += OnListenTick; _listenTick = true; }
        SetStatus($"Écoute au casque : {item.Dto.Title ?? item.Label} · {ShortcutCatalog.Display("Ctrl+P")} pour arrêter", false);
        NotifyCommands();
    }

    private void OnListenTick(TimeSpan delta, DateTime now)
    {
        if (ListeningRow is not null && Audition is { IsPlaying: false }) StopListening();
    }

    /// <summary>Arrete l'ecoute en cours (changement d'ecran, enregistrement, vidage).</summary>
    public void StopListening()
    {
        if (_listenTick && _clock is not null) { _clock.Tick -= OnListenTick; _listenTick = false; }
        if (ListeningRow is not { } row) return;
        try { Audition?.Stop(); } catch (Exception) { }
        row.IsListening = false;
        ListeningRow = null;
        NotifyCommands();
    }

    private bool CanOpenInLog(VoiceTrackItemRow? row) => CanOpenLog && Target(row) is not null;

    /// <summary>« Ouvrir dans le LOG » : l'onglet LOG sur la journee et la ligne de la voix.</summary>
    [RelayCommand(CanExecute = nameof(CanOpenInLog))]
    private void OpenInLog(VoiceTrackItemRow? row)
    {
        if (Target(row) is { } item) OpenInLogRequested?.Invoke(item.Dto);
    }

    private void SetStatus(string text, bool error)
    {
        Status = text;
        HasError = error;
    }
}

/// <summary>
/// Demande d'enregistrement d'emplacements voice track (Programmation › VOICE TRACK ou LOG) : une voix (<see cref="Item"/>) ou la suite
/// (<see cref="Chain"/>). <see cref="Applied"/> recoit l'heure modifiee et la phrase de statut apres chaque validation, <see cref="Failed"/> le motif
/// quand rien ne s'ouvre, <see cref="Finished"/> le bilan de la suite (« 11 voix enregistrées, 1 passée »).
/// </summary>
public sealed record VoiceSlotRecording(VoiceTrackScheduleItemDto? Item, string HourLabel, VoiceTrackChain? Chain, Action<LogHourDto, string> Applied,
    Action<string>? Failed = null, Action<string>? Finished = null);
