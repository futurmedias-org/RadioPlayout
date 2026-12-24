using System.Collections.ObjectModel;
using System.Collections.Specialized;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Programming;

/// <summary>Une rangee de la liste du jour : en-tete d'heure, en-tete d'ecran pub, ou ligne.</summary>
public abstract class LogRow { }

/// <summary>En-tete d'un bloc horaire (repliable) : heure, horloge, etat ecrit, resume, conflits, ligne d'audit.</summary>
public sealed class LogHourRow : LogRow
{
    public LogHourRow(LogHourViewModel hour) => Hour = hour;
    public LogHourViewModel Hour { get; }
}

/// <summary>En-tete d'un groupe d'ecran pub integre a l'heure (« ÉCRAN PUB H15 · 1:35 »).</summary>
public sealed class LogScreenRow : LogRow
{
    public LogScreenRow(string text, LogEntryViewModel first) { Text = text; First = first; }
    public string Text { get; }
    public LogEntryViewModel First { get; }
    /// <summary>Infobulle de « Retirer de l'heure… » : ce qu'il fera, ou pourquoi il est grise.</summary>
    public string RemoveHint { get; init; } = "";
}

/// <summary>Une ligne d'une heure, avec son etat de selection (la liste du jour est une seule liste virtualisee).</summary>
public sealed partial class LogLineRow : LogRow, INotifyPropertyChanged
{
    public LogLineRow(LogEntryViewModel entry) => Entry = entry;
    public LogEntryViewModel Entry { get; }
    private bool _isSelected;
    /// <summary>Ligne choisie (les actions portent sur elle).</summary>
    public bool IsSelected { get => _isSelected; set { if (_isSelected == value) return; _isSelected = value; PropertyChanged?.Invoke(this, new PropertyChangedEventArgs(nameof(IsSelected))); } }
    public event PropertyChangedEventHandler? PropertyChanged;
    /// <summary>Ligne d'un ecran pub integre : filet de groupe a gauche, et la phrase qui dit ou la modifier.</summary>
    public bool IsInScreen => Entry.IsInScreen;
    /// <summary>« H » / « S » : heure fixe ou souple, ecrit et nomme en infobulle (jamais la couleur seule).</summary>
    public bool HasTiming => Entry.TimingLabel.Length > 0;
}

/// <summary>
/// Programmation › LOG du poste Avalonia (lot 3) : compose <see cref="LogEditorViewModel"/> (journee, heures, conflits, actions, regenerer,
/// voice track libre, import / export) et ajoute ce que l'ecran demande : la liste du jour aplatie en une seule liste virtualisee (en-tetes
/// d'heure repliables, en-tetes d'ecran pub, lignes, badge de voix posee sous la ligne hote), la selection synchronisee, le volet de droite
/// (conflits de l'heure avec phrase et conseil, ou mediatheque ciblee sur l'heure), l'aide par nature de conflit.
/// </summary>
public sealed partial class LogPageViewModel : ObservableObject
{
    private readonly Dictionary<LogEntryViewModel, LogLineRow> _lineRows = new(ReferenceEqualityComparer.Instance);
    private readonly Dictionary<LogHourViewModel, LogHourRow> _hourRows = new(ReferenceEqualityComparer.Instance);
    private bool _syncing;
    private LogLineRow? _selectedLine;

    public LogPageViewModel(LogEditorViewModel log, MediaBrowserViewModel? media)
    {
        Log = log;
        if (media is not null) log.MediaBrowser = media;
        log.PropertyChanged += OnLogChanged;
        log.Hours.CollectionChanged += OnHoursChanged;
        log.DayEntries.CollectionChanged += OnDayEntriesChanged;
        log.MarksChanged += SyncMarks; // selection de plusieurs lignes
        log.Conflicts.CollectionChanged += (_, _) => OnPropertyChanged(nameof(ConflictsTitle));
        HelpRows = ConflictHelpRowViewModel.All();
    }

    public LogEditorViewModel Log { get; }
    public MediaBrowserViewModel? Media => Log.MediaBrowser;

    /// <summary>La journee aplatie : en-tete de chaque heure, puis (bloc deplie) ses lignes, les en-tetes d'ecran pub a leur place.</summary>
    public BulkObservableCollection<LogRow> Rows { get; } = new();

    /// <summary>Rangee choisie dans la liste (ligne, ou en-tete d'heure).</summary>
    [ObservableProperty] private LogRow? _selectedRow;

    /// <summary>La liste a ete reconstruite (les tests et la vue s'y fient pour remettre la ligne choisie a l'ecran).</summary>
    public event Action? RowsRebuilt;

    // ------------------------------------------------------------------ liste du jour

    private void OnHoursChanged(object? sender, NotifyCollectionChangedEventArgs e)
    {
        if (e.NewItems is not null) foreach (LogHourViewModel h in e.NewItems) h.PropertyChanged += OnHourChanged;
        if (e.OldItems is not null) foreach (LogHourViewModel h in e.OldItems) h.PropertyChanged -= OnHourChanged;
        if (e.Action == NotifyCollectionChangedAction.Reset) _hourRows.Clear();
    }

    private void OnHourChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(LogHourViewModel.IsExpanded)) RebuildIfConsistent();
    }

    private void OnDayEntriesChanged(object? sender, NotifyCollectionChangedEventArgs e) => RebuildIfConsistent();

    /// <summary>
    /// Reconstruit la liste quand le LOG est stable : pas pendant un chargement ou une operation (la fin de l'operation reconstruit), ni au milieu
    /// d'un remplacement d'heure (les nouvelles lignes entrent avant que les anciennes sortent).
    /// </summary>
    private void RebuildIfConsistent()
    {
        if (Log.IsBusy) return;
        if (Log.DayEntries.Count != Log.Hours.Sum(h => h.Lines.Count)) return;
        Rebuild();
    }

    /// <summary>Reconstruit la liste aplatie (une seule notification) et y remet la ligne choisie.</summary>
    public void Rebuild()
    {
        var rows = new List<LogRow>(Log.DayEntries.Count + Log.Hours.Count + 8);
        var liveLines = new HashSet<LogEntryViewModel>(ReferenceEqualityComparer.Instance);
        foreach (var hour in Log.Hours)
        {
            if (!_hourRows.TryGetValue(hour, out var hr)) _hourRows[hour] = hr = new LogHourRow(hour);
            rows.Add(hr);
            if (!hour.IsExpanded) continue;
            foreach (var line in hour.Lines)
            {
                if (line.ScreenHeaderText is { } header) rows.Add(new LogScreenRow(header, line) { RemoveHint = Log.ScreenRemoveHint(line) });
                if (!_lineRows.TryGetValue(line, out var lr)) _lineRows[line] = lr = new LogLineRow(line);
                liveLines.Add(line);
                rows.Add(lr);
            }
        }
        foreach (var stale in _lineRows.Keys.Where(k => !liveLines.Contains(k) && !Log.DayEntries.Contains(k)).ToList()) _lineRows.Remove(stale);
        foreach (var stale in _hourRows.Keys.Where(k => !Log.Hours.Contains(k)).ToList()) _hourRows.Remove(stale);
        _syncing = true;
        try
        {
            Rows.ReplaceAll(rows);
            SyncSelection();
            SyncMarks();
        }
        finally { _syncing = false; }
        OnPropertyChanged(nameof(IsDayEmpty));
        RowsRebuilt?.Invoke();
    }

    /// <summary>Rangee de la ligne choisie du LOG (ou de l'heure choisie quand aucune ligne ne l'est), cochee comme choisie.</summary>
    private void SyncSelection()
    {
        // En-tete d'ecran choisi : c'est lui la rangee choisie, aucune ligne n'est cochee.
        var screenRow = Log.SelectedScreen is { } s ? Rows.OfType<LogScreenRow>().FirstOrDefault(x => ReferenceEquals(x.First, s)) : null;
        LogLineRow? row = screenRow is null && Log.SelectedEntry is { } e && _lineRows.TryGetValue(e, out var r) && Rows.Contains(r) ? r : null;
        if (!ReferenceEquals(_selectedLine, row))
        {
            if (_selectedLine is not null) _selectedLine.IsSelected = false;
            _selectedLine = row;
            if (row is not null) row.IsSelected = true;
        }
        LogRow? target = screenRow is not null ? screenRow : (row is not null ? row : Log.SelectedHour is { } h && _hourRows.TryGetValue(h, out var hr) ? hr : (LogRow?)null);
        if (!ReferenceEquals(SelectedRow, target)) SelectedRow = target;
    }

    partial void OnSelectedRowChanged(LogRow? value)
    {
        if (_syncing) return;
        _syncing = true;
        try
        {
            switch (value)
            {
                case LogLineRow line:
                    Log.SelectedEntry = line.Entry;
                    Log.SelectedScreen = null;
                    break;
                case LogHourRow hour:
                    if (!ReferenceEquals(Log.SelectedHour, hour.Hour)) Log.SelectedHour = hour.Hour;
                    Log.SelectedScreen = null;
                    break;
                case LogScreenRow screen:
                    // L'en-tete d'un ecran est une selection a part entiere : Suppr retire l'ecran, Ctrl+↑ / ↓ le deplace.
                    Log.SelectedEntry = screen.First;
                    Log.SelectedScreen = screen.First;
                    break;
            }
        }
        finally { _syncing = false; }
        SyncLineMark();
    }

    private void SyncLineMark()
    {
        var row = Log.SelectedScreen is null && Log.SelectedEntry is { } e && _lineRows.TryGetValue(e, out var r) ? r : null;
        if (ReferenceEquals(_selectedLine, row)) return;
        if (_selectedLine is not null) _selectedLine.IsSelected = false;
        _selectedLine = row;
        if (row is not null) row.IsSelected = true;
    }

    private void OnLogChanged(object? sender, PropertyChangedEventArgs e)
    {
        switch (e.PropertyName)
        {
            case nameof(LogEditorViewModel.IsBusy):
                if (!Log.IsBusy) RebuildIfConsistent();
                OnPropertyChanged(nameof(ShowLoading));
                break;
            case nameof(LogEditorViewModel.SelectedEntry):
            case nameof(LogEditorViewModel.SelectedScreen):
            case nameof(LogEditorViewModel.SelectedHour):
                if (!_syncing) { _syncing = true; try { SyncSelection(); } finally { _syncing = false; } }
                else SyncLineMark();
                OnPropertyChanged(nameof(InsertTargetText));
                OnPropertyChanged(nameof(CanInsertHere));
                OnPropertyChanged(nameof(SelectedLineText));
                OnPropertyChanged(nameof(HasSelectedLine));
                OnPropertyChanged(nameof(ConflictsTitle));
                OnPropertyChanged(nameof(HourAuditText));
                Media?.InsertNextCommand.NotifyCanExecuteChanged();
                Media?.InsertEndCommand.NotifyCanExecuteChanged();
                break;
            case nameof(LogEditorViewModel.IsMediaOpen):
                OnPropertyChanged(nameof(ShowConflictsPane));
                OnPropertyChanged(nameof(ShowMediaPane));
                if (Log.IsMediaOpen) _ = EnsureMediaAsync();
                break;
            case nameof(LogEditorViewModel.HasNoGeneratedHour):
            case nameof(LogEditorViewModel.HasError):
                OnPropertyChanged(nameof(IsDayEmpty));
                OnPropertyChanged(nameof(ShowError));
                break;
        }
    }

    private Task? _mediaInit;

    /// <summary>Premiere ouverture du volet Médiathèque : arbre et premiere page (une fois).</summary>
    public Task EnsureMediaAsync() => Media is null ? Task.CompletedTask : _mediaInit ??= Media.InitializeAsync();
    /// <summary>Le volet Médiathèque a deja ete lu (contrat 1.14 : il se relit alors quand la mediatheque change ailleurs).</summary>
    public bool IsMediaLoaded => _mediaInit is not null;

    /// <summary>Premier chargement de la journee : squelette a la place de la liste.</summary>
    public bool ShowLoading => Log.IsBusy && Log.Hours.Count == 0;
    /// <summary>Aucune heure generee pour ce jour : etat vide utile (generer la journee, ou le dialogue Régénérer).</summary>
    public bool IsDayEmpty => !Log.IsBusy && Log.Hours.Count > 0 && Log.HasNoGeneratedHour;
    /// <summary>Le LOG n'a pas pu etre lu (serveur injoignable…) : etat d'erreur avec « Réessayer ».</summary>
    public bool ShowError => Log.HasError && Log.Hours.Count == 0;

    /// <summary>Plie ou deplie un bloc horaire (chevron de l'en-tete, Entrée sur l'en-tete).</summary>
    [RelayCommand]
    private void ToggleHour(LogHourRow? row)
    {
        if (row is null) return;
        Log.ToggleHourCommand.Execute(row.Hour);
    }

    // ------------------------------------------------------------------ ligne choisie, cible d'insertion

    public bool HasSelectedLine => Log.SelectedEntry is not null;
    /// <summary>« 12:04:34 · Daft Punk — Get Lucky » : la ligne visee par les actions.</summary>
    public string SelectedLineText => Log.SelectedEntry switch
    {
        null => "Aucune ligne choisie",
        _ when Log.HasMultiSelection => Log.MarkedText,
        { IsEmptyVoiceSlot: true } e => $"{e.TimeText} · voix à enregistrer" + (e.SlotLabel.Length > 0 ? $" · {e.SlotLabel}" : ""),
        var e => $"{e.TimeText} · {e.Label}",
    };
    /// <summary>Ligne d'audit de l'heure choisie : « modifiée par démo le jeu. 30/10 à 14:05 », « générée le … ».</summary>
    public string HourAuditText => Log.SelectedHour is { AuditText.Length: > 0 } h ? h.AuditText : "";

    /// <summary>« Insérer dans : heure 12:00 · après la ligne 5 » (volet Médiathèque), ou pourquoi l'heure n'accepte rien.</summary>
    public string InsertTargetText => Log.SelectedHour switch
    {
        null => "Choisissez une heure dans la colonne des heures.",
        { IsLoaded: true, LoadedEditable: false } h => $"Heure {h.Label} chargée dans la playlist : elle se modifie à l'antenne.",
        { IsGenerated: false } h => $"Heure {h.Label} non générée : régénérez-la avant d'y insérer.",
        _ => "Insérer dans : " + Log.HourInsertTarget.Label,
    };
    public bool CanInsertHere => Log.HourInsertTarget.CanInsert;

    // ------------------------------------------------------------------ volet de droite : conflits ou mediatheque

    public bool ShowMediaPane => Log.IsMediaOpen;
    public bool ShowConflictsPane => !Log.IsMediaOpen;
    /// <summary>« Conflits de 12:00 (3) ».</summary>
    public string ConflictsTitle => Log.SelectedHour is { } h ? (Log.Conflicts.Count == 0 ? $"Conflits de {h.Label}" : $"Conflits de {h.Label} ({Log.Conflicts.Count})") : "Conflits";

    [RelayCommand] private void ShowConflicts() => Log.IsMediaOpen = false;
    [RelayCommand] private void ShowMedia() { if (Media is not null) Log.IsMediaOpen = true; }

    /// <summary>Le focus clavier est dans le volet Médiathèque (pose par la vue) : Entrée y insere, au lieu d'agir sur la liste du jour.</summary>
    public bool FocusInMedia { get; set; }
    /// <summary>La vue donne le focus a la recherche du volet Médiathèque (Ctrl+F, Ctrl+M).</summary>
    public event Action? FocusMediaSearchRequested;
    public void RequestMediaSearch() => FocusMediaSearchRequested?.Invoke();

    // ------------------------------------------------------------------ aide par nature de conflit

    /// <summary>Tout le vocabulaire des conflits (gravite, libelle, explication, conseil).</summary>
    public IReadOnlyList<ConflictHelpRowViewModel> HelpRows { get; }
    [ObservableProperty] private bool _showConflictHelp;
    /// <summary>Entree de l'aide amenee a l'ecran (celle du conflit sur lequel l'aide a ete ouverte).</summary>
    [ObservableProperty] private ConflictHelpRowViewModel? _focusedHelp;

    /// <summary>« ? » d'un conflit : l'aide s'ouvre sur la nature de ce conflit ; sans conflit, sur tout le vocabulaire.</summary>
    [RelayCommand]
    private void OpenConflictHelp(LogConflictViewModel? conflict)
    {
        foreach (var r in HelpRows) r.IsFocused = false;
        FocusedHelp = conflict is null ? null : ConflictHelpRowViewModel.Find(HelpRows, conflict.Dto.Kind, conflict.Dto.Severity);
        if (FocusedHelp is not null) FocusedHelp.IsFocused = true;
        ShowConflictHelp = true;
    }

    [RelayCommand] private void CloseConflictHelp() => ShowConflictHelp = false;

    /// <summary>Clic sur un conflit : sa ligne est choisie (et amenee a l'ecran par la vue).</summary>
    [RelayCommand]
    private void GoToConflict(LogConflictViewModel? conflict)
    {
        if (conflict is null) return;
        Log.SelectedConflict = conflict;
    }
}
