using System.Collections.ObjectModel;
using System.Globalization;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Une case jour × heure × ecran de la grille de passages d'une campagne. Count = passages de cette campagne dans l'ecran ; Others /
/// OthersMs = spots des autres campagnes de la meme periode dans le meme ecran a la meme heure ; TargetMs = duree cible de l'ecran.
/// </summary>
public sealed partial class CampaignCellViewModel : ObservableObject
{
    public CampaignCellViewModel(int dayOfWeek, int hour, int listId = LogListDto.MainId, string listName = "")
    {
        DayOfWeek = dayOfWeek; Hour = hour; ListId = listId; ListName = listName;
    }

    public int DayOfWeek { get; }
    public int Hour { get; }
    public int ListId { get; }
    public string ListName { get; }
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsBooked), nameof(Text), nameof(Tooltip), nameof(IsOverfull))] private int _count;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(OthersText), nameof(Tooltip), nameof(IsOverfull))] private int _others;
    /// <summary>Temps d'antenne de tous les spots de la case (cette campagne comprise).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip), nameof(IsOverfull))] private long _fillMs;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip), nameof(IsOverfull))] private int? _targetMs;
    public bool IsBooked => Count > 0;
    public string Text => Count == 0 ? "" : Count == 1 ? "●" : $"×{Count}";
    /// <summary>« +2 » : spots des autres campagnes dans cet ecran a cette heure.</summary>
    public string OthersText => Others == 0 ? "" : $"+{Others}";
    /// <summary>Le remplissage depasse la duree cible de l'ecran (contour ambre).</summary>
    public bool IsOverfull => TargetMs is { } t && t > 0 && FillMs > t;
    /// <summary>« lundi 08h · Écran pub H15 : 3 spots · 1:25 sur 1:35 (dont 1 de cette campagne) ; clic = réserver… ».</summary>
    public string Tooltip
    {
        get
        {
            int spots = Count + Others;
            string head = $"{CampaignEditorViewModel.DayName(DayOfWeek)} {Hour:00}h{(ListName.Length > 0 ? " · " + ListName : "")}";
            string fill = spots == 0 ? "vide" : $"{spots} spot{(spots > 1 ? "s" : "")} · {TimeText.Duration(FillMs)}{(TargetMs is { } t and > 0 ? " sur " + TimeText.Duration(t) : "")}"
                + (Count > 0 && Others > 0 ? $" (dont {Count} de cette campagne)" : Count > 0 ? " (cette campagne)" : "");
            string shiftClick = ShortcutCatalog.DisplayText("Maj+clic");
            string how = Count == 0 ? $"clic = réserver, {shiftClick} = un passage de plus" : $"clic = libérer, {shiftClick} = un passage de plus";
            return $"{head} : {fill}{(IsOverfull ? " — dépasse la durée de l'écran" : "")}\n{how}";
        }
    }
}

/// <summary>Une rangee d'heure : les cases des sept jours, chaque jour decoupe en ecrans (lundi H15, lundi H45, mardi H15…).</summary>
public sealed class CampaignRowViewModel
{
    public CampaignRowViewModel(int hour, IReadOnlyList<CampaignCellViewModel> cells) { Hour = hour; Cells = cells; }
    public int Hour { get; }
    public string Label => $"{Hour:00}h";
    public IReadOnlyList<CampaignCellViewModel> Cells { get; }
}

/// <summary>Une colonne jour × ecran : son en-tete (code de l'ecran) reserve ou libere toute la colonne.</summary>
public sealed record CampaignColumnViewModel(int DayOfWeek, int ListId, string Label, string ListName)
{
    public string Tooltip => $"{CampaignEditorViewModel.DayName(DayOfWeek)} · {ListName} : réserver ou libérer toute la colonne";
}

/// <summary>Un spot de la mediatheque (elements de type Pub) proposable a une campagne.</summary>
public sealed record SpotChoice(long Id, string Title, int DurationMs)
{
    public string DurationText => TimeText.Duration(DurationMs);
    public string Label => $"{Title} ({DurationText})";
}

/// <summary>
/// Onglet CAMPAGNES de la fenetre Programmation (refonte 2026-10, audit § 7) : campagnes publicitaires de la station (annonceur,
/// spot, periode, priorite), grille des passages reserves jour × heure avec UNE COLONNE PAR ECRAN (H15 | H45), le remplissage de chaque ecran
/// par toutes les campagnes de la periode, compteurs, rapport de diffusion (preuve de passage). Sans framework d'interface : tout est testable.
/// </summary>
public sealed partial class CampaignEditorViewModel : ObservableObject
{
    /// <summary>Jours dans l'ordre d'affichage : lundi .. dimanche (System.DayOfWeek).</summary>
    public static readonly int[] DisplayDays = { 1, 2, 3, 4, 5, 6, 0 };
    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    public static string DayName(int dayOfWeek) => Fr.DateTimeFormat.GetDayName((DayOfWeek)dayOfWeek);
    public static string DayShort(int dayOfWeek) => Fr.TextInfo.ToUpper(Fr.DateTimeFormat.GetAbbreviatedDayName((DayOfWeek)dayOfWeek).TrimEnd('.'));

    private readonly ILogStore _store;
    private readonly IMediaStore? _media;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private readonly TimeZoneInfo _tz;
    private readonly Dictionary<(int List, int Day, int Hour), int> _slots = new();
    private bool _loadingSelection;

    public CampaignEditorViewModel(ILogStore store, IDialogService dialogs, int stationId, IMediaStore? media = null, TimeZoneInfo? tz = null)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        _media = media;
        _tz = tz ?? TimeZoneInfo.Local;
        var today = DateOnly.FromDateTime(DateTime.Today);
        _startDate = today;
        _endDate = today.AddDays(27);
        BuildGrid();
    }

    /// <summary>Une campagne vient d'etre enregistree ou supprimee.</summary>
    public event Action? Changed;

    public ObservableCollection<AdCampaignDto> Campaigns { get; } = new();
    public ObservableCollection<LogListDto> Lists { get; } = new();
    public ObservableCollection<SpotChoice> Spots { get; } = new();
    /// <summary>Ecrans en colonnes : les ecrans de la station (listes separees), plus toute liste ou la campagne reserve, plus l'ecran choisi.</summary>
    public ObservableCollection<LogListDto> Screens { get; } = new();
    public ObservableCollection<CampaignRowViewModel> Rows { get; } = new();
    /// <summary>En-tetes des colonnes jour × ecran, dans l'ordre des cases.</summary>
    public ObservableCollection<CampaignColumnViewModel> Columns { get; } = new();
    public ObservableCollection<string> ReportLines { get; } = new();
    public IReadOnlyList<string> DayHeaders => DisplayDays.Select(DayShort).ToList();
    /// <summary>Toutes les cases, tous ecrans confondus.</summary>
    public IEnumerable<CampaignCellViewModel> AllCells => Rows.SelectMany(r => r.Cells);
    /// <summary>Nombre de colonnes de cases (7 jours × ecrans).</summary>
    public int ColumnCount => DisplayDays.Length * Math.Max(1, Screens.Count);
    public int ScreenCount => Math.Max(1, Screens.Count);

    [ObservableProperty] private AdCampaignDto? _selected;
    /// <summary>Ecran courant : il est toujours en colonne ; « Effacer ses passages », les en-tetes de jour et d'heure agissent sur lui.</summary>
    [ObservableProperty] private LogListDto? _selectedList;
    [ObservableProperty] private bool _showEnded;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title), nameof(SummaryText))] private string _name = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SummaryText))] private string _advertiser = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SpotText), nameof(SummaryText))] private SpotChoice? _selectedSpot;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(BookingsText), nameof(PeriodText), nameof(SummaryText))] private DateOnly _startDate;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(BookingsText), nameof(PeriodText), nameof(SummaryText))] private DateOnly _endDate;
    [ObservableProperty] private int _priority;
    [ObservableProperty] private bool _isActive = true;
    [ObservableProperty] private string _notes = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Title))][NotifyCanExecuteChangedFor(nameof(DuplicateCommand), nameof(DeleteCommand), nameof(ReportCommand))] private bool _isNew = true;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))][NotifyPropertyChangedFor(nameof(DirtyText))] private bool _isDirty;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand), nameof(NewCommand), nameof(DuplicateCommand), nameof(DeleteCommand), nameof(ReportCommand))] private bool _isBusy;
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty] private bool _loaded;
    [ObservableProperty] private string _reportText = "";
    /// <summary>Premiere heure reservee par la campagne (tous ecrans) : la grille s'ouvre dessus ; null sans reservation.</summary>
    [ObservableProperty] private int? _firstBookedHour;

    public string Title => IsNew ? "Nouvelle campagne" : string.IsNullOrWhiteSpace(Name) ? "Campagne" : Name;
    public string DirtyText => IsDirty ? "NON ENREGISTRÉE" : "";
    public string SpotText => SelectedSpot is { } s ? s.Label : "aucun spot choisi";
    public string PeriodText => $"{PeriodDays} jour{(PeriodDays > 1 ? "s" : "")}";
    /// <summary>Contexte de l'en-tete : « Garage du centre · Spot Garage du centre (0:30) · du 28/09 au 25/10/2026 · 25 passages/semaine · 100 sur la période ».</summary>
    public string SummaryText => string.Join(" · ", new[] { Advertiser.Trim(), SpotText, $"du {StartDate:dd/MM} au {EndDate:dd/MM/yyyy}", BookingsText }.Where(s => s.Length > 0));
    public int PeriodDays => EndDate < StartDate ? 0 : EndDate.DayNumber - StartDate.DayNumber + 1;
    public int WeeklyBookings => _slots.Values.Sum();
    /// <summary>Passages sur toute la periode : pour chaque jour de la campagne, les cases de ce jour de semaine (tous ecrans).</summary>
    public int PeriodBookings
    {
        get
        {
            if (EndDate < StartDate) return 0;
            int total = 0;
            for (var d = StartDate; d <= EndDate; d = d.AddDays(1))
            {
                int dow = (int)d.DayOfWeek;
                foreach (var kv in _slots) if (kv.Key.Day == dow) total += kv.Value;
            }
            return total;
        }
    }
    public string BookingsText => WeeklyBookings == 0 ? "aucun passage réservé" : $"{WeeklyBookings} passage{(WeeklyBookings > 1 ? "s" : "")}/semaine · {PeriodBookings} sur la période";
    /// <summary>« 25 cases sur PUB15 » : cases reservees dans l'ecran courant.</summary>
    public string ListCoverageText { get; private set; } = "";

    partial void OnNameChanged(string value) => Touch();
    partial void OnAdvertiserChanged(string value) => Touch();
    partial void OnSelectedSpotChanged(SpotChoice? value) { Touch(); if (!_loadingSelection) Render(); }
    partial void OnStartDateChanged(DateOnly value) { Touch(); if (!_loadingSelection) Render(); }
    partial void OnEndDateChanged(DateOnly value) { Touch(); if (!_loadingSelection) Render(); }
    partial void OnPriorityChanged(int value) => Touch();
    partial void OnIsActiveChanged(bool value) => Touch();
    partial void OnNotesChanged(string value) => Touch();
    partial void OnSelectedListChanged(LogListDto? value) { if (!_loadingSelection) { BuildGrid(); Render(); } }
    partial void OnShowEndedChanged(bool value) { if (Loaded) _ = LoadAsync(); }
    private void Touch() { if (!_loadingSelection) IsDirty = true; }

    /// <summary>Abandonner les modifications en cours ? (changement de campagne, nouvelle campagne) ; vrai si rien n'est en cours.</summary>
    private Task<bool> ConfirmDiscardAsync() => !IsDirty ? Task.FromResult(true) : _dialogs.ConfirmAsync(
        IsNew ? "Abandonner la nouvelle campagne ?" : $"Abandonner les modifications de la campagne « {Name} » ?",
        "Elles ne sont pas enregistrées.", "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition");

    /// <summary>Changement de campagne en attente d'une reponse (client Avalonia) ; les tests l'attendent.</summary>
    public Task PendingSelection { get; private set; } = Task.CompletedTask;

    partial void OnSelectedChanged(AdCampaignDto? oldValue, AdCampaignDto? newValue)
    {
        if (_loadingSelection || newValue is null) return;
        var stayOn = IsNew ? null : oldValue;
        PendingSelection = SelectionGuard.Apply(ConfirmDiscardAsync(),
            () => { if (Campaigns.Contains(newValue)) { IsDirty = false; Edit(newValue, asNew: false); } },
            () => { _loadingSelection = true; try { Selected = stayOn; } finally { _loadingSelection = false; } });
    }

    // ------------------------------------------------------------------ chargement

    public async Task LoadAsync()
    {
        IsBusy = true;
        try
        {
            if (Lists.Count == 0)
            {
                foreach (var l in await _store.GetListsAsync(_stationId)) Lists.Add(l);
                // Par defaut : le premier ecran separe (PUB15…), sinon la liste principale
                _loadingSelection = true;
                try { SelectedList = Lists.FirstOrDefault(l => !l.IsMain) ?? Lists.FirstOrDefault(); } finally { _loadingSelection = false; }
            }
            if (Spots.Count == 0 && _media is not null)
            {
                var page = await _media.PageAsync(new MediaQueryDto(Kind: ItemKind.Ad, Take: 500));
                // La mediatheque liste aussi les elements perimes : un spot dont la date de fin est passee ne se reserve plus.
                var now = DateTime.UtcNow;
                foreach (var m in page.Items.Where(m => m.EndDate is not { } end || end >= now).OrderBy(m => m.Title, StringComparer.CurrentCultureIgnoreCase)) Spots.Add(new SpotChoice(m.Id, m.Title, m.DurationMs));
            }
            int? keep = Selected?.Id;
            Campaigns.Clear();
            foreach (var c in await _store.GetCampaignsAsync(_stationId, ShowEnded)) Campaigns.Add(c);
            var pick = Campaigns.FirstOrDefault(c => c.Id == keep) ?? Campaigns.FirstOrDefault();
            if (pick is not null) Edit(pick, asNew: false); else StartNew();
            Loaded = true;
            int n = Campaigns.Count;
            SetStatus($"{n} campagne{(n > 1 ? "s" : "")}{(ShowEnded ? " (terminées comprises)" : "")} · {Spots.Count} spot{(Spots.Count > 1 ? "s" : "")} disponible{(Spots.Count > 1 ? "s" : "")}", false);
        }
        catch (Exception ex) { SetStatus("Campagnes indisponibles : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    /// <summary>
    /// Change ailleurs (contrat 1.14), rien en attente ici : campagnes relues, campagne choisie gardee ; <paramref name="lists"/> : les ecrans
    /// aussi (celui affiche garde), <paramref name="spots"/> : la liste des spots de la mediatheque aussi.
    /// </summary>
    public async Task ReloadFromServerAsync(bool lists, bool spots)
    {
        _loadingSelection = true;
        try
        {
            if (lists && Lists.Count > 0)
            {
                try
                {
                    var fresh = (await _store.GetListsAsync(_stationId)).ToList();
                    if (!fresh.SequenceEqual(Lists))
                    {
                        int? keep = SelectedList?.Id;
                        Lists.Clear();
                        foreach (var l in fresh) Lists.Add(l);
                        SelectedList = Lists.FirstOrDefault(l => l.Id == keep) ?? Lists.FirstOrDefault(l => !l.IsMain) ?? Lists.FirstOrDefault();
                    }
                }
                catch (Exception) { }
            }
            if (spots) Spots.Clear();
        }
        finally { _loadingSelection = false; }
        await LoadAsync();
    }

    private SpotChoice EnsureSpot(long id, string? title, int? durationMs)
    {
        var existing = Spots.FirstOrDefault(s => s.Id == id) ?? (title is null ? null : Spots.FirstOrDefault(s => s.Title == title)); // meme titre : demo sans identifiants partages
        if (existing is not null) return existing;
        var added = new SpotChoice(id, title ?? $"élément #{id}", durationMs ?? 0);
        Spots.Add(added);
        return added;
    }

    private void Edit(AdCampaignDto dto, bool asNew)
    {
        _loadingSelection = true;
        try
        {
            Selected = asNew ? null : dto;
            IsNew = asNew;
            Name = asNew && dto.Id != 0 ? dto.Name + " (copie)" : dto.Name;
            Advertiser = dto.Advertiser ?? "";
            SelectedSpot = dto.MediaItemId == 0 ? null : EnsureSpot(dto.MediaItemId, dto.MediaTitle, dto.MediaDurationMs);
            StartDate = dto.StartDate; EndDate = dto.EndDate;
            Priority = dto.Priority; IsActive = dto.IsActive; Notes = dto.Notes ?? "";
            _slots.Clear();
            foreach (var s in dto.Slots) _slots[(s.LogListId, s.DayOfWeek, s.Hour)] = _slots.GetValueOrDefault((s.LogListId, s.DayOfWeek, s.Hour)) + s.Count;
            ReportText = ""; ReportLines.Clear();
            BuildGrid();
            Render();
            IsDirty = false;
        }
        finally { _loadingSelection = false; }
    }

    private int ListId => SelectedList?.Id ?? LogListDto.MainId;

    /// <summary>Colonnes affichees : les ecrans (listes separees) de la station, les listes ou la campagne reserve, l'ecran courant.</summary>
    private IReadOnlyList<LogListDto> ComputeScreens()
    {
        var used = _slots.Keys.Select(k => k.List).ToHashSet();
        var screens = Lists.Where(l => !l.IsMain || used.Contains(l.Id) || l.Id == ListId).ToList();
        if (screens.Count == 0) screens.Add(SelectedList ?? LogListDto.Main(_stationId));
        return screens;
    }

    /// <summary>Reconstruit les rangees quand les colonnes changent (ecrans) ; garde les cases sinon.</summary>
    private void BuildGrid()
    {
        var screens = ComputeScreens();
        if (Rows.Count == 24 && screens.Select(s => s.Id).SequenceEqual(Screens.Select(s => s.Id))) return;
        Screens.Clear();
        foreach (var s in screens) Screens.Add(s);
        Columns.Clear();
        foreach (int d in DisplayDays) foreach (var s in screens) Columns.Add(new CampaignColumnViewModel(d, s.Id, ScreenLabel(s), s.Name));
        Rows.Clear();
        for (int h = 0; h < 24; h++)
            Rows.Add(new CampaignRowViewModel(h, DisplayDays.SelectMany(d => screens.Select(s => new CampaignCellViewModel(d, h, s.Id, s.Name))).ToList()));
        OnPropertyChanged(nameof(ColumnCount)); OnPropertyChanged(nameof(ScreenCount));
    }

    /// <summary>Libelle court d'une colonne : le code de l'ecran (« PUB15 »), « Principale » pour la liste principale.</summary>
    public static string ScreenLabel(LogListDto list) => list.IsMain ? "Principale" : list.Code;

    private void Render()
    {
        int list = ListId, booked = 0;
        // Remplissage des ecrans par les autres campagnes actives qui chevauchent la periode de celle-ci.
        var others = Campaigns.Where(c => c.IsActive && (IsNew || Selected is null || c.Id != Selected.Id) && c.StartDate <= EndDate && c.EndDate >= StartDate).ToList();
        var otherCount = new Dictionary<(int, int, int), int>();
        var otherMs = new Dictionary<(int, int, int), long>();
        foreach (var c in others)
            foreach (var s in c.Slots)
            {
                var key = (s.LogListId, s.DayOfWeek, s.Hour);
                otherCount[key] = otherCount.GetValueOrDefault(key) + s.Count;
                otherMs[key] = otherMs.GetValueOrDefault(key) + (long)s.Count * (c.MediaDurationMs ?? 0);
            }
        long own = SelectedSpot?.DurationMs ?? 0;
        var targets = Lists.ToDictionary(l => l.Id, l => l.TargetMs);
        foreach (var cell in AllCells)
        {
            var key = (cell.ListId, cell.DayOfWeek, cell.Hour);
            cell.Count = _slots.GetValueOrDefault(key);
            cell.Others = otherCount.GetValueOrDefault(key);
            cell.FillMs = otherMs.GetValueOrDefault(key) + cell.Count * own;
            cell.TargetMs = targets.GetValueOrDefault(cell.ListId);
            if (cell.IsBooked && cell.ListId == list) booked++;
        }
        ListCoverageText = $"{booked} case{(booked > 1 ? "s" : "")} sur {SelectedList?.Code ?? "MAIN"}";
        FirstBookedHour = _slots.Count == 0 ? null : _slots.Keys.Min(k => k.Hour);
        OnPropertyChanged(nameof(ListCoverageText));
        OnPropertyChanged(nameof(WeeklyBookings));
        OnPropertyChanged(nameof(PeriodBookings));
        OnPropertyChanged(nameof(BookingsText));
        OnPropertyChanged(nameof(SummaryText));
    }

    // ------------------------------------------------------------------ grille de passages

    private void SetCell(int listId, int day, int hour, int count)
    {
        var key = (listId, day, hour);
        if (count <= 0) _slots.Remove(key); else _slots[key] = Math.Min(count, 10);
    }

    /// <summary>Clic : reserve la case (1 passage) ou la libere, dans l'ecran de la case.</summary>
    [RelayCommand]
    private void ToggleCell(CampaignCellViewModel cell) { SetCell(cell.ListId, cell.DayOfWeek, cell.Hour, cell.IsBooked ? 0 : 1); Render(); Touch(); }

    /// <summary>Maj+clic (ou menu) : un passage de plus dans le meme ecran (jusqu'a 5, puis retour a 1).</summary>
    [RelayCommand]
    private void AddPass(CampaignCellViewModel cell) { SetCell(cell.ListId, cell.DayOfWeek, cell.Hour, cell.Count >= 5 ? 1 : cell.Count + 1); Render(); Touch(); }

    /// <summary>En-tete jour × ecran : reserve toute la colonne, ou la libere si elle l'est deja entierement.</summary>
    [RelayCommand]
    private void ToggleColumn(CampaignColumnViewModel? column)
    {
        if (column is null) return;
        var col = AllCells.Where(c => c.DayOfWeek == column.DayOfWeek && c.ListId == column.ListId).ToList();
        bool all = col.All(c => c.IsBooked);
        foreach (var c in col) SetCell(c.ListId, c.DayOfWeek, c.Hour, all ? 0 : Math.Max(1, c.Count));
        Render(); Touch();
    }

    /// <summary>Toute la journee d'un jour dans l'ecran courant : reservee, ou liberee si elle l'est deja entierement.</summary>
    [RelayCommand]
    private void SelectDay(int dayOfWeek) => ToggleColumn(new CampaignColumnViewModel(dayOfWeek, ListId, ScreenLabel(SelectedList ?? LogListDto.Main(_stationId)), ""));

    /// <summary>Une heure des sept jours dans l'ecran de la case donnee (ou l'ecran courant) : reservee, ou liberee si elle l'est deja entierement.</summary>
    [RelayCommand]
    private void SelectHour(int hour) => ToggleRow(hour, ListId);

    /// <summary>Menu d'une case : toute la rangee de son ecran (les sept jours).</summary>
    [RelayCommand]
    private void ToggleRowOf(CampaignCellViewModel? cell) { if (cell is not null) ToggleRow(cell.Hour, cell.ListId); }

    private void ToggleRow(int hour, int listId)
    {
        var row = AllCells.Where(c => c.Hour == hour && c.ListId == listId).ToList();
        if (row.Count == 0) { foreach (int d in DisplayDays) SetCell(listId, d, hour, 1); Render(); Touch(); return; }
        bool all = row.All(c => c.IsBooked);
        foreach (var c in row) SetCell(c.ListId, c.DayOfWeek, c.Hour, all ? 0 : Math.Max(1, c.Count));
        Render(); Touch();
    }

    /// <summary>Efface les passages de cette campagne dans l'ecran courant (rien n'est ecrit avant « Enregistrer » ; « Annuler » les rend).</summary>
    [RelayCommand]
    private void ClearList()
    {
        int list = ListId;
        int removed = _slots.Where(k => k.Key.List == list).Sum(k => k.Value);
        foreach (var key in _slots.Keys.Where(k => k.List == list).ToList()) _slots.Remove(key);
        Render(); Touch();
        if (removed > 0) SetStatus($"{removed} passage{(removed > 1 ? "s" : "")} effacé{(removed > 1 ? "s" : "")} de {SelectedList?.Name ?? "la liste"} : « Annuler » les rend tant que rien n'est enregistré", false);
    }

    /// <summary>Menu d'une case : efface les passages de cette campagne dans l'ecran de la case.</summary>
    [RelayCommand]
    private void ClearScreenOf(CampaignCellViewModel? cell)
    {
        if (cell is null) return;
        if (Lists.FirstOrDefault(l => l.Id == cell.ListId) is { } list && !ReferenceEquals(list, SelectedList)) SelectedList = list;
        ClearList();
    }

    // ------------------------------------------------------------------ campagne

    private bool CanEdit() => !IsBusy;

    [RelayCommand(CanExecute = nameof(CanEdit))]
    private async Task New()
    {
        if (!await ConfirmDiscardAsync()) return;
        StartNew();
    }

    private void StartNew()
    {
        var today = DateOnly.FromDateTime(DateTime.Today);
        Edit(new AdCampaignDto(0, _stationId, "", null, 0, today, today.AddDays(27), 0, true, null, Array.Empty<AdCampaignSlotDto>()), asNew: true);
        SetStatus($"Nouvelle campagne : annonceur, nom, spot, période, puis les passages dans la grille ({ShortcutCatalog.DisplayText("Maj+clic")} = un passage de plus)", false);
    }

    private bool CanDuplicate() => !IsBusy && !IsNew && Selected is not null;

    [RelayCommand(CanExecute = nameof(CanDuplicate))]
    private void Duplicate()
    {
        if (Selected is not { } src) return;
        Edit(src, asNew: true);
        SetStatus($"Copie de « {src.Name} » : nouveau nom, même spot et mêmes passages", false);
    }

    [RelayCommand(CanExecute = nameof(CanDuplicate))]
    private async Task Delete()
    {
        if (Selected is not { } c) return;
        if (!await _dialogs.ConfirmAsync($"Supprimer la campagne « {c.Name} » ?", $"Ses passages réservés ({c.WeeklyBookings} par semaine) sont supprimés ; les heures déjà générées gardent leurs spots.",
                "Supprimer la campagne", ConfirmSeverity.Destructive)) return;
        IsBusy = true;
        try
        {
            await _store.DeleteCampaignAsync(_stationId, c.Id);
            _loadingSelection = true;
            try { Campaigns.Remove(c); Selected = null; } finally { _loadingSelection = false; }
            IsDirty = false;
            if (Campaigns.FirstOrDefault() is { } next) Edit(next, asNew: false); else StartNew();
            SetStatus($"Campagne « {c.Name} » supprimée", false);
            Changed?.Invoke();
        }
        catch (Exception ex) { SetStatus("Suppression refusée : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private bool CanSave() => IsDirty && !IsBusy;

    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Save()
    {
        if (Name.Trim().Length == 0) { SetStatus("Le nom de la campagne est obligatoire", true); return; }
        if (SelectedSpot is not { } spot) { SetStatus("Choisissez le spot (élément de type Pub de la médiathèque)", true); return; }
        if (EndDate < StartDate) { SetStatus("La fin de campagne précède son début", true); return; }
        if (_slots.Count == 0 && !await _dialogs.ConfirmAsync("Enregistrer une campagne sans passage ?", "Aucun passage n'est réservé : elle ne sera jamais diffusée.",
                "Enregistrer quand même", ConfirmSeverity.Normal, "Continuer l'édition")) return;
        var dto = new AdCampaignDto(IsNew ? 0 : Selected?.Id ?? 0, _stationId, Name.Trim(), string.IsNullOrWhiteSpace(Advertiser) ? null : Advertiser.Trim(), spot.Id, StartDate, EndDate, Priority, IsActive,
            string.IsNullOrWhiteSpace(Notes) ? null : Notes.Trim(), _slots.Select(kv => new AdCampaignSlotDto(kv.Key.Day, kv.Key.Hour, kv.Key.List, kv.Value)).ToList());
        IsBusy = true;
        try
        {
            var saved = await _store.SaveCampaignAsync(dto);
            _loadingSelection = true;
            try
            {
                var old = Campaigns.FirstOrDefault(c => c.Id == saved.Id);
                if (old is not null) Campaigns.Remove(old);
                int idx = Campaigns.TakeWhile(c => Order(c).CompareTo(Order(saved)) < 0).Count();
                Campaigns.Insert(idx, saved);
            }
            finally { _loadingSelection = false; }
            Edit(saved, asNew: false);
            SetStatus($"Campagne « {saved.Name} » enregistrée : {saved.WeeklyBookings} passage{(saved.WeeklyBookings > 1 ? "s" : "")}/semaine, {PeriodBookings} sur la période", false);
            Changed?.Invoke();
        }
        catch (Exception ex) { SetStatus("Enregistrement refusé : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private static (int Active, DateOnly End, string Name) Order(AdCampaignDto c) => (c.IsActive ? 0 : 1, c.EndDate, c.Name);

    [RelayCommand(CanExecute = nameof(CanSave))]
    private void Revert()
    {
        if (Selected is { } s) Edit(s, asNew: false); else { IsDirty = false; StartNew(); }
        IsDirty = false;
        SetStatus("Modifications abandonnées", false);
    }

    /// <summary>Preuve de passage sur la periode de la campagne : reservations et passages reels (historique de diffusion).</summary>
    [RelayCommand(CanExecute = nameof(CanDuplicate))]
    private async Task Report()
    {
        if (Selected is not { } c) return;
        IsBusy = true;
        try
        {
            var fromUtc = TimeZoneInfo.ConvertTimeToUtc(new DateTime(c.StartDate, TimeOnly.MinValue, DateTimeKind.Unspecified), _tz);
            var toUtc = TimeZoneInfo.ConvertTimeToUtc(new DateTime(c.EndDate.AddDays(1), TimeOnly.MinValue, DateTimeKind.Unspecified), _tz);
            var r = await _store.CampaignReportAsync(_stationId, c.Id, fromUtc, toUtc);
            ReportText = $"{r.Booked} passage{(r.Booked > 1 ? "s" : "")} réservé{(r.Booked > 1 ? "s" : "")} · {r.Played} diffusé{(r.Played > 1 ? "s" : "")} du {c.StartDate:dd/MM/yyyy} au {c.EndDate:dd/MM/yyyy}"
                + (r.Booked > 0 ? $" ({100 * r.Played / r.Booked} %)" : "");
            ReportLines.Clear();
            foreach (var p in r.Plays.OrderByDescending(p => p.StartedAtUtc).Take(200))
                ReportLines.Add($"{TimeText.DayAndTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(p.StartedAtUtc, DateTimeKind.Utc), _tz))}  {TimeText.Duration(p.PlayedMs)}  {p.Source}{(p.Note is null ? "" : "  " + p.Note)}");
            SetStatus("Rapport de diffusion calculé depuis l'historique de diffusion", false);
        }
        catch (Exception ex) { SetStatus("Rapport indisponible : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }
}
