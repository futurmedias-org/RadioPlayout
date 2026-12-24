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
/// Une case jour × heure de la grille, pour la rotation affichee (refonte 2026-10, lot C) : le CODE de l'horloge ecrit sur sa couleur
/// (comme le planning mAirList), la sequence en petit seulement quand elle differe de celle que l'horloge recoit d'habitude ; le nom,
/// la sequence et le resume de l'horloge sont dans l'infobulle.
/// </summary>
public sealed partial class GridCellViewModel : ObservableObject
{
    public GridCellViewModel(int dayOfWeek, int hour) { DayOfWeek = dayOfWeek; Hour = hour; }

    /// <summary>System.DayOfWeek (0 dimanche .. 6 samedi).</summary>
    public int DayOfWeek { get; }
    public int Hour { get; }
    /// <summary>Colonne d'affichage (0 lundi .. 6 dimanche).</summary>
    public int Column => Array.IndexOf(GridEditorViewModel.DisplayDays, DayOfWeek);

    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasClock), nameof(Tooltip))] private int _clockId;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip))] private string _clockName = "";
    /// <summary>Code de l'horloge, ecrit dans la case (« STD », « MATIN ») ; « — » pour une case vide.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip))] private string _clockCode = "";
    [ObservableProperty] private string? _clockColor;
    /// <summary>Texte clair sur la couleur de l'horloge (contraste), sinon sombre.</summary>
    [ObservableProperty] private bool _isLightText;
    /// <summary>Sequence musicale de la case ; null = l'horloge doit porter ses propres sources.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasSequence), nameof(Tooltip))] private int? _sequenceId;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip))] private string _sequenceCode = "";
    /// <summary>Sequence ecrite dans la case : seulement quand elle differe de la sequence habituelle de l'horloge (vide sinon).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasSequenceBadge))] private string _sequenceBadge = "";
    /// <summary>Resume de l'horloge (creneaux, ecart) dans l'infobulle de survol.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip))] private string _clockSummary = "";
    [ObservableProperty] private bool _isSelected;
    /// <summary>Case courante du clavier (fleches) : liseret pointille.</summary>
    [ObservableProperty] private bool _isCursor;
    /// <summary>La case n'a pas de valeur pour la rotation affichee : elle montre celle de « toutes les semaines ».</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Tooltip))] private bool _isInherited;
    [ObservableProperty] private bool _isDirty;

    public bool HasClock => ClockId != 0;
    public bool HasSequence => SequenceId is not null;
    public bool HasSequenceBadge => SequenceBadge.Length > 0;
    public string HourText => GridEditorViewModel.HourLabel(Hour);
    public string Tooltip
    {
        get
        {
            string head = $"{GridEditorViewModel.DayName(DayOfWeek)} {HourText} : {(HasClock ? $"{ClockCode} · {ClockName}" : "aucune horloge")}{(HasSequence ? " · séquence " + SequenceCode : HasClock ? " · sans séquence" : "")}{(IsInherited ? " (toutes les semaines)" : "")}";
            return ClockSummary.Length > 0 ? head + "\n" + ClockSummary : head;
        }
    }
}

/// <summary>Une ligne d'heure : 7 cases, lundi en premier.</summary>
public sealed class GridRowViewModel
{
    public GridRowViewModel(int hour, IReadOnlyList<GridCellViewModel> cells) { Hour = hour; Cells = cells; }
    public int Hour { get; }
    /// <summary>« 08:00 » (format unique des heures de grille, TimeText).</summary>
    public string Label => GridEditorViewModel.HourLabel(Hour);
    public IReadOnlyList<GridCellViewModel> Cells { get; }
}

public sealed class GridExceptionRowViewModel
{
    public GridExceptionRowViewModel(GridExceptionDto dto, string clockName, string sequenceName = "")
    {
        Dto = dto;
        ClockName = clockName;
        SequenceName = sequenceName;
        var date = dto.Date.ToDateTime(TimeOnly.MinValue);
        DateText = TimeText.Day(date) + (date.Year != DateTime.Today.Year ? " " + date.Year.ToString(CultureInfo.InvariantCulture) : "");
        HourText = dto.Hour is { } h ? GridEditorViewModel.HourLabel(h) : "toute la journée";
    }
    public GridExceptionDto Dto { get; }
    /// <summary>« ven. 25/12 » (l'annee seulement si ce n'est pas l'annee en cours).</summary>
    public string DateText { get; }
    /// <summary>« 08:00 » ou « toute la journée ».</summary>
    public string HourText { get; }
    public string ClockName { get; }
    /// <summary>Sequence de l'exception (vide = aucune : l'horloge doit porter ses sources, la grille n'est pas consultee).</summary>
    public string SequenceName { get; }
    public string SequenceText => SequenceName.Length == 0 ? "" : "· " + SequenceName;
    /// <summary>Ce qui passe a la place de la grille : « Week-end (mix long) · Week-end ».</summary>
    public string WhatText => ClockName + (SequenceName.Length == 0 ? "" : " · " + SequenceName);
    public string Note => Dto.Note ?? "";
}

public sealed record RotationChoice(string Key, string Label);

/// <summary>Choix de sequence musicale dans les listes (Id null = « aucune »).</summary>
public sealed record SequenceChoice(int? Id, string Code, string Name, bool IsDeleted = false)
{
    public static readonly SequenceChoice None = new(null, "", "Aucune séquence");
    /// <summary>
    /// Sequence citee par un creneau en cours d'edition mais supprimee depuis : le creneau le dit au lieu d'afficher
    /// un numero ; l'enregistrer serait refuse par le serveur.
    /// </summary>
    public static SequenceChoice Deleted(int id) => new(id, DeletedCode, "choisissez-en une autre", IsDeleted: true);
    public const string DeletedCode = "séquence supprimée";
    public string Label => Id is null ? Name : IsDeleted ? $"{Code} : {Name}" : $"{Code} · {Name}";
}

/// <summary>
/// Une horloge de la liste affichee, dans la palette de droite : couleur et code, nom, nombre de cases sur la couche affichee, sequence
/// habituelle, resume du compteur de temps. Un clic en fait le pinceau (et l'affecte aux cases selectionnees).
/// </summary>
public sealed class ClockLegendItem
{
    public ClockLegendItem(ClockDto clock, int cellCount, string summary, bool isBrush = false, string usualSequence = "")
    {
        Clock = clock;
        CellCount = cellCount;
        Summary = summary;
        IsBrush = isBrush;
        UsualSequence = usualSequence;
        IsLightText = GridEditorViewModel.IsLightOn(clock.Color);
    }
    public ClockDto Clock { get; }
    public string Code => Clock.Code;
    public string Name => Clock.Name;
    public string? Color => Clock.Color;
    public int CellCount { get; }
    public string CountText => CellCount == 0 ? "aucune case" : $"{CellCount} case{(CellCount > 1 ? "s" : "")}";
    public string Summary { get; }
    /// <summary>L'horloge est le pinceau (ce qu'Entrée, le clic en mode pinceau et « Affecter » posent).</summary>
    public bool IsBrush { get; }
    /// <summary>Code de la sequence que l'horloge recoit le plus souvent sur la couche affichee (vide : aucune).</summary>
    public string UsualSequence { get; }
    /// <summary>Ligne secondaire : « 70 cases · séquence JOURNEE · à l'heure ».</summary>
    public string DetailText => $"{CountText}{(UsualSequence.Length > 0 ? " · séquence " + UsualSequence : "")} · {Summary}";
    public bool IsLightText { get; }
    public string Tooltip => $"{Code} · {Name}\n{DetailText}\nClic : prendre comme pinceau (et l'affecter aux cases sélectionnées)";
}

/// <summary>
/// Éditeur de grille jour × heure (refonte 2026-10 lot C) : selection de cases (clic, Ctrl+clic, Maj+clic, glisser, clavier),
/// pinceau (clic ou glisser affecte directement l'horloge choisie), affectation d'une horloge et d'une sequence musicale,
/// copier / coller une journee, rotations multi-semaines (une couche par rotation, la couche « toutes les semaines » visible en
/// filigrane), exceptions datees, une grille par liste, palette des horloges de la liste affichee. Sans framework d'interface : tout est testable.
/// </summary>
public sealed partial class GridEditorViewModel : ObservableObject
{
    /// <summary>Valeur d'une case : horloge (0 = effacee) et sequence musicale.</summary>
    public readonly record struct CellValue(int ClockId, int? SequenceId)
    {
        public static readonly CellValue Empty = new(0, null);
        public bool IsEmpty => ClockId == 0;
    }

    private readonly ILogStore _store;
    private readonly IDialogService _dialogs;
    private readonly int _stationId;
    private readonly Dictionary<(int Day, int Hour, string Rotation), CellValue> _loaded = new();
    private readonly Dictionary<(int Day, int Hour, string Rotation), CellValue> _edited = new();
    private readonly Dictionary<int, string> _summaries = new();
    private Dictionary<(int Hour, string Rotation), CellValue>? _clipboard;
    private GridCellViewModel? _anchor;
    private bool _loading;

    public static readonly int[] DisplayDays = { 1, 2, 3, 4, 5, 6, 0 }; // lundi .. dimanche

    public GridEditorViewModel(ILogStore store, IDialogService dialogs, int stationId)
    {
        _store = store;
        _dialogs = dialogs;
        _stationId = stationId;
        Rotations = GridRotation.All.Select(k => new RotationChoice(k, GridRotation.Label(k))).ToList();
        _selectedRotation = Rotations[0];
        for (int h = 0; h < 24; h++)
        {
            var cells = DisplayDays.Select(d => new GridCellViewModel(d, h)).ToList();
            Rows.Add(new GridRowViewModel(h, cells));
        }
        _newExceptionDate = DateOnly.FromDateTime(DateTime.Today.AddDays(1));
        Sequences.Add(SequenceChoice.None);
        _selectedSequence = SequenceChoice.None;
        _newExceptionSequence = SequenceChoice.None;
        Exceptions.CollectionChanged += (_, _) => { OnPropertyChanged(nameof(HasExceptions)); OnPropertyChanged(nameof(ExceptionsHeader)); };
    }

    /// <summary>Le programmateur veut modifier une horloge (onglet HORLOGES) : identifiant de l'horloge (0 : ouvrir l'onglet, sans horloge precise).</summary>
    public event Action<int>? EditClockRequested;
    /// <summary>Des cases ou une exception viennent d'etre ecrites sur le serveur (l'onglet SÉQUENCES relit qui se sert de chaque sequence et ce qui la retient).</summary>
    public event Action? Written;

    public static string DayName(int dayOfWeek) => dayOfWeek switch { 0 => "Dimanche", 1 => "Lundi", 2 => "Mardi", 3 => "Mercredi", 4 => "Jeudi", 5 => "Vendredi", _ => "Samedi" };
    public static string DayShort(int dayOfWeek) => DayName(dayOfWeek)[..3].ToUpperInvariant();
    /// <summary>Heure d'une rangee : « 08:00 » (TimeText, format unique des heures de grille).</summary>
    public static string HourLabel(int hour) => TimeText.HourMinute(DateTime.MinValue.AddHours(hour));
    public IReadOnlyList<string> DayHeaders { get; } = DisplayDays.Select(DayShort).ToList();

    public ObservableCollection<GridRowViewModel> Rows { get; } = new();
    public ObservableCollection<ClockDto> Clocks { get; } = new();
    /// <summary>Palette : une entree par horloge de la liste affichee (et toute horloge deja posee sur la couche), avec son nombre de cases.</summary>
    public ObservableCollection<ClockLegendItem> ClockLegend { get; } = new();
    /// <summary>Sequences musicales de la station, precedees de « Aucune séquence ».</summary>
    public ObservableCollection<SequenceChoice> Sequences { get; } = new();
    public ObservableCollection<LogListDto> Lists { get; } = new();
    public ObservableCollection<GridExceptionRowViewModel> Exceptions { get; } = new();
    public IReadOnlyList<RotationChoice> Rotations { get; }
    public IEnumerable<GridCellViewModel> AllCells => Rows.SelectMany(r => r.Cells);

    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowsListChoice))] private LogListDto? _selectedList;
    [ObservableProperty] private RotationChoice _selectedRotation;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(AssignCommand), nameof(EditSelectedClockCommand))][NotifyPropertyChangedFor(nameof(BrushText), nameof(PaintText), nameof(ContextAssignText))] private ClockDto? _selectedClock;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(BrushText), nameof(PaintText), nameof(ContextAssignText), nameof(ContextSequenceText))] private SequenceChoice _selectedSequence;
    [ObservableProperty] private string _status = "";
    [ObservableProperty] private bool _hasError;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand), nameof(AssignCommand), nameof(AssignSequenceCommand), nameof(ClearCellsCommand), nameof(CopyDayCommand))] private bool _isBusy;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(SaveCommand), nameof(RevertCommand))][NotifyPropertyChangedFor(nameof(DirtyText), nameof(IsDirty))] private int _dirtyCount;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(SelectionText))][NotifyCanExecuteChangedFor(nameof(AssignCommand), nameof(AssignSequenceCommand), nameof(ClearCellsCommand))] private int _selectedCount;
    [ObservableProperty] private int _copyFromDay = 1;
    [ObservableProperty] private int _copyToDay = 2;
    /// <summary>Mode pinceau (Ctrl+B) : un clic ou un glisser sur les cases affecte directement l'horloge et la sequence choisies.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(PaintText))] private bool _isPaintMode;
    /// <summary>Case courante du clavier.</summary>
    [ObservableProperty] private GridCellViewModel? _cursorCell;
    /// <summary>Case sous le clic droit (menu contextuel) : les libelles du menu la nomment.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ContextCopyText), nameof(ContextPasteText), nameof(ContextEditClockText), nameof(HasContextClock))][NotifyCanExecuteChangedFor(nameof(EditContextClockCommand), nameof(PasteContextDayCommand))] private GridCellViewModel? _contextCell;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasClipboard), nameof(ContextPasteText))][NotifyCanExecuteChangedFor(nameof(PasteContextDayCommand), nameof(PasteCursorDayCommand))] private string _clipboardText = "";
    /// <summary>Aucune case affectee sur la couche affichee (etat vide de la grille).</summary>
    [ObservableProperty] private bool _isGridEmpty;

    // Nouvelle exception
    [ObservableProperty] private DateOnly _newExceptionDate;
    [ObservableProperty] private int? _newExceptionHour;
    [ObservableProperty] private ClockDto? _newExceptionClock;
    [ObservableProperty] private SequenceChoice _newExceptionSequence;
    [ObservableProperty] private string _newExceptionNote = "";

    public int ListId => SelectedList?.Id ?? LogListDto.MainId;
    /// <summary>Le choix de liste n'a d'interet que s'il y a plusieurs listes (ecrans pub) : sinon il n'est pas montre.</summary>
    public bool ShowsListChoice => Lists.Count > 1;
    public bool IsDirty => DirtyCount > 0;
    public string DirtyText => DirtyCount == 0 ? "" : $"{DirtyCount} case{(DirtyCount > 1 ? "s" : "")} modifiée{(DirtyCount > 1 ? "s" : "")}, non enregistrée{(DirtyCount > 1 ? "s" : "")}";
    public string SelectionText => SelectedCount == 0 ? "aucune case sélectionnée" : $"{SelectedCount} case{(SelectedCount > 1 ? "s" : "")} sélectionnée{(SelectedCount > 1 ? "s" : "")}";
    /// <summary>« 168 cases sur 168 affectées · 168 avec séquence » pour la couche affichee.</summary>
    public string CoverageText { get; private set; } = "";
    public bool HasLegend => ClockLegend.Count > 0;
    public bool HasExceptions => Exceptions.Count > 0;
    public string ExceptionsHeader => Exceptions.Count == 0 ? "Exceptions de date" : $"Exceptions de date ({Exceptions.Count})";
    /// <summary>« MATIN + JOURNEE » : ce que le clic en mode pinceau, Entrée et « Affecter » posent.</summary>
    public string BrushText => SelectedClock is null ? "aucune horloge choisie" : SelectedClock.Code + (SelectedSequence.Id is null ? "" : " + " + SelectedSequence.Code);
    public string PaintText => IsPaintMode ? $"PINCEAU : {BrushText} · cliquez ou glissez sur les cases ({ShortcutCatalog.Display("Escape")} ou {ShortcutCatalog.Display("Ctrl+B")} pour arrêter)" : "";
    public bool HasClipboard => _clipboard is not null;
    public bool HasContextClock => ContextCell is { HasClock: true };
    public string ContextAssignText => $"Affecter : {BrushText}";
    public string ContextSequenceText => SelectedSequence.Id is null ? "Retirer la séquence (horloge gardée)" : $"Séquence seule : {SelectedSequence.Code} (horloge gardée)";
    public string ContextCopyText => $"Copier la journée · {DayName(ContextCell?.DayOfWeek ?? CopyFromDay)}";
    public string ContextPasteText => HasClipboard ? $"Coller {ClipboardText} sur {DayName(ContextCell?.DayOfWeek ?? CopyToDay)}" : "Coller la journée (rien de copié)";
    public string ContextEditClockText => ContextCell is { HasClock: true } c ? $"Modifier l'horloge {c.ClockCode}…" : "Modifier l'horloge… (case vide)";

    partial void OnSelectedListChanged(LogListDto? value) { if (!_loading && value is not null) _ = LoadAsync(); }
    partial void OnSelectedRotationChanged(RotationChoice value) { if (!_loading) Render(); }
    partial void OnSelectedClockChanged(ClockDto? value) { if (!_loading) RenderLegend(); }
    partial void OnCursorCellChanged(GridCellViewModel? oldValue, GridCellViewModel? newValue) { if (oldValue is not null) oldValue.IsCursor = false; if (newValue is not null) newValue.IsCursor = true; }

    private static string Cases(int n) => $"{n} case{(n > 1 ? "s" : "")}";

    // ------------------------------------------------------------------ chargement

    public async Task LoadAsync()
    {
        if (DirtyCount > 0 && !await _dialogs.ConfirmAsync("Abandonner les cases modifiées ?", $"{Cases(DirtyCount)} de la grille {(DirtyCount > 1 ? "ne sont pas enregistrées" : "n'est pas enregistrée")} : elles reprendront leur valeur enregistrée.",
                "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition")) return;
        IsBusy = true;
        _loading = true;
        try
        {
            if (Lists.Count == 0)
            {
                foreach (var l in await _store.GetListsAsync(_stationId)) Lists.Add(l);
                SelectedList ??= Lists.FirstOrDefault();
                OnPropertyChanged(nameof(ShowsListChoice));
            }
            await LoadClocksAsync();
            await RefillSequencesAsync();
            _loaded.Clear();
            _edited.Clear();
            foreach (var g in await _store.GetGridAsync(_stationId, ListId)) _loaded[(g.DayOfWeek, g.Hour, g.Rotation.ToLowerInvariant())] = new CellValue(g.ClockId, g.MusicTemplateId);
            Exceptions.Clear();
            foreach (var x in (await _store.GetExceptionsAsync(_stationId, ListId)).OrderBy(x => x.Date).ThenBy(x => x.Hour))
                Exceptions.Add(new GridExceptionRowViewModel(x, ClockName(x.ClockId), SequenceName(x.MusicTemplateId)));
            DirtyCount = 0;
            Render();
            if (SelectedClock is { } brush && SelectedSequence.Id is null) UseUsualSequence(brush.Id);
            SetStatus("", false);
        }
        catch (Exception ex) { SetStatus("Grille indisponible : " + ex.Message, true); }
        finally { _loading = false; IsBusy = false; }
        RenderLegend();
    }

    /// <summary>« Recharger » apres un changement ailleurs (contrat 1.14, confirme par l'ecran) : les cases modifiees sont abandonnees sans redemander.</summary>
    public void DiscardEdits()
    {
        _edited.Clear();
        DirtyCount = 0;
    }

    /// <summary>
    /// La grille, ses horloges, ses sequences ou les listes ont change ailleurs (contrat 1.14) : relue sans modification en attente (l'appelant
    /// le verifie), curseur et cases choisies gardes ; <paramref name="lists"/> : les listes aussi, celle affichee gardee.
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
                    _loading = true;
                    try
                    {
                        Lists.Clear();
                        foreach (var l in fresh) Lists.Add(l);
                        SelectedList = Lists.FirstOrDefault(l => l.Id == keep) ?? Lists.FirstOrDefault();
                        OnPropertyChanged(nameof(ShowsListChoice));
                    }
                    finally { _loading = false; }
                }
            }
            catch (Exception) { }
        }
        await LoadAsync();
    }

    private async Task LoadClocksAsync()
    {
        int? keep = SelectedClock?.Id, keepEx = NewExceptionClock?.Id;
        Clocks.Clear();
        _summaries.Clear();
        foreach (var c in await _store.GetClocksAsync(_stationId))
        {
            Clocks.Add(c);
            _summaries[c.Id] = ClockPlanner.Summary(c, Lists.FirstOrDefault(l => l.Id == c.LogListId));
        }
        SelectedClock = Clocks.FirstOrDefault(c => c.Id == keep && c.LogListId == ListId) ?? Clocks.FirstOrDefault(c => c.LogListId == ListId) ?? Clocks.FirstOrDefault(c => c.Id == keep);
        NewExceptionClock = Clocks.FirstOrDefault(c => c.Id == keepEx) ?? Clocks.FirstOrDefault(c => c.LogListId == ListId) ?? Clocks.FirstOrDefault();
    }

    /// <summary>Recharge les horloges (apres un enregistrement dans l'onglet HORLOGES) : noms, codes, couleurs, resumes, en gardant le pinceau.</summary>
    public async Task RefreshClocksAsync()
    {
        try
        {
            await LoadClocksAsync();
            for (int i = 0; i < Exceptions.Count; i++) Exceptions[i] = new GridExceptionRowViewModel(Exceptions[i].Dto, ClockName(Exceptions[i].Dto.ClockId), Exceptions[i].SequenceName);
            Render();
        }
        catch (Exception ex) { SetStatus("Horloges non rechargées : " + ex.Message, true); }
    }

    /// <summary>
    /// Recharge la liste des sequences (apres une modification dans l'onglet Séquences) en conservant le choix courant. Sans reponse du serveur,
    /// la liste reste telle quelle et la barre d'etat le dit.
    /// </summary>
    public async Task RefreshSequencesAsync()
    {
        try { await RefillSequencesAsync(); }
        catch (Exception ex) { SetStatus("Séquences non rechargées : " + ex.Message, true); }
    }

    /// <summary>Cases modifiees, pas encore enregistrees, qui posent cette sequence (l'onglet SÉQUENCES ne la laisse pas supprimer).</summary>
    public int UnsavedCellsWith(int sequenceId) => _edited.Values.Count(v => !v.IsEmpty && v.SequenceId == sequenceId);

    private async Task RefillSequencesAsync()
    {
        int? keep = SelectedSequence.Id, keepEx = NewExceptionSequence.Id;
        var list = await _store.GetTemplatesAsync(_stationId);
        Sequences.Clear();
        Sequences.Add(SequenceChoice.None);
        foreach (var t in list.OrderBy(t => t.Code)) Sequences.Add(new SequenceChoice(t.Id, t.Code, t.Name));
        SelectedSequence = Sequences.FirstOrDefault(s => s.Id == keep) ?? SequenceChoice.None;
        NewExceptionSequence = Sequences.FirstOrDefault(s => s.Id == keepEx) ?? SequenceChoice.None;
        if (!_loading) Render();
    }

    private string ClockName(int clockId) => Clocks.FirstOrDefault(c => c.Id == clockId)?.Name ?? (clockId == 0 ? "" : $"horloge #{clockId}");
    private string ClockCode(int clockId) => Clocks.FirstOrDefault(c => c.Id == clockId)?.Code ?? (clockId == 0 ? "" : $"#{clockId}");
    private string? ClockColor(int clockId) => Clocks.FirstOrDefault(c => c.Id == clockId)?.Color;
    // Une sequence inconnue de la liste (supprimee depuis) se dit telle, jamais par son numero.
    private string SequenceCode(int? id) => id is null ? "" : Sequences.FirstOrDefault(s => s.Id == id)?.Code ?? "supprimée";
    private string SequenceName(int? id) => id is null ? "" : Sequences.FirstOrDefault(s => s.Id == id)?.Name ?? SequenceChoice.DeletedCode;

    private CellValue? Value(int day, int hour, string rotation)
    {
        if (_edited.TryGetValue((day, hour, rotation), out var e)) return e.IsEmpty ? null : e; // effacee : plus de valeur propre
        if (_loaded.TryGetValue((day, hour, rotation), out var l)) return l;
        return null;
    }

    private readonly Dictionary<int, int> _counts = new();
    private readonly Dictionary<int, int?> _usualSequence = new();

    /// <summary>Recalcule l'affichage des 168 cases pour la rotation choisie, la sequence habituelle de chaque horloge et la palette.</summary>
    private void Render()
    {
        string rot = SelectedRotation.Key;
        int covered = 0, withSequence = 0;
        _counts.Clear();
        var shownValues = new List<(GridCellViewModel Cell, CellValue? Own, CellValue? Shown)>(168);
        var seqCounts = new Dictionary<int, Dictionary<int, int>>(); // horloge -> (sequence ou -1 -> cases)
        foreach (var cell in AllCells)
        {
            var own = Value(cell.DayOfWeek, cell.Hour, rot);
            var shown = own ?? (rot == GridRotation.Default ? null : Value(cell.DayOfWeek, cell.Hour, GridRotation.Default));
            shownValues.Add((cell, own, shown));
            if (shown is { } v)
            {
                covered++;
                _counts[v.ClockId] = _counts.GetValueOrDefault(v.ClockId) + 1;
                if (v.SequenceId is not null) withSequence++;
                if (!seqCounts.TryGetValue(v.ClockId, out var byClock)) seqCounts[v.ClockId] = byClock = new();
                byClock[v.SequenceId ?? -1] = byClock.GetValueOrDefault(v.SequenceId ?? -1) + 1;
            }
        }
        _usualSequence.Clear();
        foreach (var (clock, bySeq) in seqCounts)
        {
            var best = bySeq.OrderByDescending(kv => kv.Value).ThenBy(kv => kv.Key).First().Key;
            _usualSequence[clock] = best < 0 ? null : best;
        }
        foreach (var (cell, own, shown) in shownValues)
        {
            cell.IsInherited = own is null && shown is not null;
            cell.ClockId = shown?.ClockId ?? 0;
            cell.ClockName = ClockName(cell.ClockId);
            cell.ClockCode = cell.HasClock ? ClockCode(cell.ClockId) : "—";
            cell.ClockColor = ClockColor(cell.ClockId);
            cell.IsLightText = IsLightOn(cell.ClockColor);
            cell.ClockSummary = _summaries.GetValueOrDefault(cell.ClockId, "");
            cell.SequenceId = shown?.SequenceId;
            cell.SequenceCode = SequenceCode(cell.SequenceId);
            int? usual = cell.HasClock ? _usualSequence.GetValueOrDefault(cell.ClockId) : null;
            cell.SequenceBadge = !cell.HasClock || cell.SequenceId == usual ? "" : cell.SequenceId is null ? "sans séq." : cell.SequenceCode;
            cell.IsDirty = _edited.ContainsKey((cell.DayOfWeek, cell.Hour, rot));
        }
        CoverageText = $"{covered} case{(covered > 1 ? "s" : "")} sur 168 affectée{(covered > 1 ? "s" : "")} · {withSequence} avec séquence";
        OnPropertyChanged(nameof(CoverageText));
        IsGridEmpty = covered == 0;
        RenderLegend();
    }

    /// <summary>
    /// Palette des horloges : celles de la liste affichee (une horloge d'ecran ne se pose pas sur la liste principale) et toute horloge
    /// deja posee sur la couche ; ordre stable par code (un tri par nombre de cases deplacait les entrees sous la souris pendant la peinture).
    /// </summary>
    private void RenderLegend()
    {
        ClockLegend.Clear();
        foreach (var c in Clocks.Where(c => c.LogListId == ListId || _counts.ContainsKey(c.Id)).OrderBy(c => c.Code, StringComparer.OrdinalIgnoreCase))
            ClockLegend.Add(new ClockLegendItem(c, _counts.GetValueOrDefault(c.Id), _summaries.GetValueOrDefault(c.Id, ""), c.Id == SelectedClock?.Id,
                _usualSequence.GetValueOrDefault(c.Id) is { } s ? SequenceCode(s) : ""));
        OnPropertyChanged(nameof(HasLegend));
    }

    /// <summary>Texte clair sur une couleur d'horloge « #RRGGBB » quand il y contraste mieux que le texte sombre (regle WCAG).</summary>
    public static bool IsLightOn(string? hex)
    {
        if (hex is not { Length: 7 } || hex[0] != '#' || !int.TryParse(hex.AsSpan(1), NumberStyles.HexNumber, CultureInfo.InvariantCulture, out int rgb)) return false;
        static double Lin(int v) { double s = v / 255.0; return s <= 0.03928 ? s / 12.92 : Math.Pow((s + 0.055) / 1.055, 2.4); }
        double l = 0.2126 * Lin((rgb >> 16) & 0xFF) + 0.7152 * Lin((rgb >> 8) & 0xFF) + 0.0722 * Lin(rgb & 0xFF);
        const double dark = 0.0039, light = 1.0; // Text.OnAccent (#0B0D10) et Text.OnDark (blanc)
        return (light + 0.05) / (l + 0.05) > (l + 0.05) / (dark + 0.05);
    }

    // ------------------------------------------------------------------ selection

    /// <summary>Ctrl+clic : bascule la case (l'ancre du prochain Maj+clic).</summary>
    [RelayCommand]
    private void ToggleCell(GridCellViewModel cell) { cell.IsSelected = !cell.IsSelected; _anchor = cell; CursorCell = cell; RecountSelection(); }

    /// <summary>Clic simple : cette case seule.</summary>
    [RelayCommand]
    private void SelectOnly(GridCellViewModel cell)
    {
        foreach (var c in AllCells) c.IsSelected = ReferenceEquals(c, cell);
        _anchor = cell;
        CursorCell = cell;
        RecountSelection();
    }

    /// <summary>Maj+clic ou glisser : le rectangle entre l'ancre et cette case (remplace la selection, ou s'y ajoute avec Ctrl).</summary>
    [RelayCommand]
    private void SelectRange(GridCellViewModel cell) => SelectRange(cell, add: false);

    public void SelectRange(GridCellViewModel cell, bool add)
    {
        var anchor = _anchor ?? cell;
        int c1 = Math.Min(anchor.Column, cell.Column), c2 = Math.Max(anchor.Column, cell.Column);
        int h1 = Math.Min(anchor.Hour, cell.Hour), h2 = Math.Max(anchor.Hour, cell.Hour);
        foreach (var c in AllCells)
        {
            bool inside = c.Column >= c1 && c.Column <= c2 && c.Hour >= h1 && c.Hour <= h2;
            c.IsSelected = inside || (add && c.IsSelected);
        }
        CursorCell = cell;
        RecountSelection();
    }

    [RelayCommand]
    private void SelectDay(int dayOfWeek)
    {
        bool all = AllCells.Where(c => c.DayOfWeek == dayOfWeek).All(c => c.IsSelected);
        foreach (var c in AllCells.Where(c => c.DayOfWeek == dayOfWeek)) c.IsSelected = !all;
        RecountSelection();
    }

    [RelayCommand]
    private void SelectHour(int hour)
    {
        bool all = AllCells.Where(c => c.Hour == hour).All(c => c.IsSelected);
        foreach (var c in AllCells.Where(c => c.Hour == hour)) c.IsSelected = !all;
        RecountSelection();
    }

    [RelayCommand]
    private void SelectAll() { bool all = AllCells.All(c => c.IsSelected); foreach (var c in AllCells) c.IsSelected = !all; RecountSelection(); }

    /// <summary>Échap : quitte d'abord le mode pinceau, sinon deselectionne toutes les cases.</summary>
    [RelayCommand]
    private void ClearSelection()
    {
        if (IsPaintMode) { IsPaintMode = false; return; }
        foreach (var c in AllCells) c.IsSelected = false;
        RecountSelection();
    }

    private void RecountSelection() => SelectedCount = AllCells.Count(c => c.IsSelected);

    public GridCellViewModel Cell(int dayOfWeek, int hour) => Rows[hour].Cells[Array.IndexOf(DisplayDays, dayOfWeek)];

    /// <summary>Fleches : deplace la case courante (selection simple) ; « up », « down », « left », « right ».</summary>
    [RelayCommand]
    private void MoveCursor(string direction) => Step(direction, extend: false);

    /// <summary>Maj+fleches : etend le rectangle de selection depuis l'ancre.</summary>
    [RelayCommand]
    private void ExtendCursor(string direction) => Step(direction, extend: true);

    private void Step(string direction, bool extend)
    {
        var from = CursorCell ?? AllCells.FirstOrDefault(c => c.IsSelected) ?? Cell(1, 0);
        int col = from.Column, hour = from.Hour;
        switch (direction.ToLowerInvariant())
        {
            case "up": hour--; break;
            case "down": hour++; break;
            case "left": col--; break;
            case "right": col++; break;
        }
        if (col < 0 || col > 6 || hour < 0 || hour > 23) { if (CursorCell is null) SelectOnly(from); return; }
        var to = Rows[hour].Cells[col];
        if (extend) SelectRange(to, add: false); else SelectOnly(to);
    }

    // ------------------------------------------------------------------ edition

    private bool CanAssign() => SelectedClock is not null && SelectedCount > 0 && !IsBusy;

    /// <summary>Affecte l'horloge et la sequence choisies aux cases selectionnees (Entrée), pour la rotation affichee.</summary>
    [RelayCommand(CanExecute = nameof(CanAssign))]
    private void Assign() { if (SelectedClock is { } c) SetSelected(_ => new CellValue(c.Id, SelectedSequence.Id), $"→ {c.Code}{(SelectedSequence.Id is null ? "" : " + " + SelectedSequence.Code)}"); }

    /// <summary>Affecte une horloge precise (palette, menu) aux cases selectionnees, sequence choisie comprise.</summary>
    [RelayCommand]
    private void AssignClock(ClockDto clock) { SelectedClock = clock; if (SelectedCount > 0) Assign(); }

    /// <summary>
    /// Palette : l'horloge devient le pinceau, avec la sequence qu'elle recoit d'habitude sur la couche affichee (peindre avec « Aucune
    /// séquence » retirerait sans le dire la sequence des cases) ; avec une selection, elle est affectee tout de suite.
    /// </summary>
    [RelayCommand]
    private void PickBrush(ClockLegendItem? item)
    {
        if (item is null) return;
        UseUsualSequence(item.Clock.Id);
        AssignClock(item.Clock);
    }

    /// <summary>La sequence choisie devient la sequence habituelle de l'horloge, si elle en a une sur la couche affichee.</summary>
    private void UseUsualSequence(int clockId)
    {
        if (_counts.ContainsKey(clockId) && Sequences.FirstOrDefault(s => s.Id == _usualSequence.GetValueOrDefault(clockId)) is { } usual) SelectedSequence = usual;
    }

    [RelayCommand]
    private void TogglePaintMode() => IsPaintMode = !IsPaintMode;

    /// <summary>Pinceau : affecte l'horloge et la sequence choisies a cette seule case (clic ou glisser), sans toucher la selection.</summary>
    [RelayCommand]
    private void Paint(GridCellViewModel? cell)
    {
        if (cell is null || SelectedClock is not { } c || IsBusy) return;
        CursorCell = cell;
        SetCells(new[] { cell }, _ => new CellValue(c.Id, SelectedSequence.Id), $"peinte{{s}} → {c.Code}");
    }

    private bool CanAssignSequence() => SelectedCount > 0 && !IsBusy;

    /// <summary>Change seulement la sequence des cases selectionnees qui ont une horloge ; « Aucune séquence » la retire.</summary>
    [RelayCommand(CanExecute = nameof(CanAssignSequence))]
    private void AssignSequence()
    {
        var seq = SelectedSequence;
        SetSelected(current => current is { } v ? v with { SequenceId = seq.Id } : null, seq.Id is null ? "sans séquence" : $"→ séquence {seq.Code}");
    }

    private bool CanClearCells() => SelectedCount > 0 && !IsBusy;

    /// <summary>Efface les cases selectionnees pour la rotation affichee (une rotation effacee retombe sur « toutes les semaines »).</summary>
    [RelayCommand(CanExecute = nameof(CanClearCells))]
    private void ClearCells() => SetSelected(_ => CellValue.Empty, "effacée{s}");

    private void SetSelected(Func<CellValue?, CellValue?> next, string what) => SetCells(AllCells.Where(c => c.IsSelected).ToList(), next, what);

    /// <summary>
    /// Applique <paramref name="next"/> a chaque case (null = laisser la case telle quelle) et ne garde en edition que les vrais changements.
    /// <paramref name="what"/> peut porter « {s} », remplace par le pluriel.
    /// </summary>
    private void SetCells(IReadOnlyList<GridCellViewModel> cells, Func<CellValue?, CellValue?> next, string what)
    {
        string rot = SelectedRotation.Key;
        int touched = 0;
        foreach (var cell in cells)
        {
            var key = (cell.DayOfWeek, cell.Hour, rot);
            var target = next(Value(cell.DayOfWeek, cell.Hour, rot));
            if (target is not { } t) continue;
            touched++;
            var loaded = _loaded.GetValueOrDefault(key, CellValue.Empty);
            if (loaded == t) _edited.Remove(key); else _edited[key] = t;
        }
        DirtyCount = _edited.Count;
        Render();
        SetStatus($"{Cases(touched)} {what.Replace("{s}", touched > 1 ? "s" : "")}", false);
    }

    private bool CanCopyDay() => !IsBusy && CopyFromDay != CopyToDay;

    /// <summary>Copie toutes les rotations d'un jour vers un autre (en memoire ; Enregistrer pour valider).</summary>
    [RelayCommand(CanExecute = nameof(CanCopyDay))]
    private void CopyDay() => CopyDayTo(CopyFromDay, CopyToDay);

    partial void OnCopyFromDayChanged(int value) => CopyDayCommand.NotifyCanExecuteChanged();
    partial void OnCopyToDayChanged(int value) => CopyDayCommand.NotifyCanExecuteChanged();

    private void CopyDayTo(int fromDay, int toDay)
    {
        foreach (var rot in GridRotation.All)
        {
            for (int h = 0; h < 24; h++)
            {
                var target = Value(fromDay, h, rot) ?? CellValue.Empty;
                PutEdited((toDay, h, rot), target);
            }
        }
        DirtyCount = _edited.Count;
        Render();
        SetStatus($"{DayName(fromDay)} copié sur {DayName(toDay).ToLowerInvariant()} (toutes rotations)", false);
    }

    private void PutEdited((int Day, int Hour, string Rotation) key, CellValue target)
    {
        var loaded = _loaded.GetValueOrDefault(key, CellValue.Empty);
        if (loaded == target) _edited.Remove(key); else _edited[key] = target;
    }

    /// <summary>Copie la journee (toutes rotations) dans le presse-papiers de la grille ; Coller la pose sur un autre jour.</summary>
    public void CopyDayOf(int dayOfWeek)
    {
        _clipboard = new Dictionary<(int Hour, string Rotation), CellValue>();
        foreach (var rot in GridRotation.All)
            for (int h = 0; h < 24; h++)
                if (Value(dayOfWeek, h, rot) is { } v) _clipboard[(h, rot)] = v;
        CopyFromDay = dayOfWeek;
        ClipboardText = DayName(dayOfWeek).ToLowerInvariant();
        SetStatus($"{DayName(dayOfWeek)} copié ({Cases(_clipboard.Count)}, toutes rotations) : Coller sur un autre jour ({ShortcutCatalog.Display("Ctrl+V")})", false);
    }

    public void PasteDayTo(int dayOfWeek)
    {
        if (_clipboard is null) { SetStatus($"Rien à coller : copier d'abord une journée ({ShortcutCatalog.Display("Ctrl+C")} ou clic droit)", true); return; }
        foreach (var rot in GridRotation.All)
            for (int h = 0; h < 24; h++)
                PutEdited((dayOfWeek, h, rot), _clipboard.GetValueOrDefault((h, rot), CellValue.Empty));
        DirtyCount = _edited.Count;
        Render();
        SetStatus($"{ClipboardText} collé sur {DayName(dayOfWeek).ToLowerInvariant()} (toutes rotations)", false);
    }

    /// <summary>Ctrl+C : copie la journee de la case courante.</summary>
    [RelayCommand]
    private void CopyCursorDay() { if ((CursorCell ?? AllCells.FirstOrDefault(c => c.IsSelected)) is { } c) CopyDayOf(c.DayOfWeek); else SetStatus("Choisir une case : sa journée sera copiée", true); }

    private bool CanPasteCursor() => HasClipboard;

    /// <summary>Ctrl+V : colle la journee copiee sur le jour de la case courante.</summary>
    [RelayCommand(CanExecute = nameof(CanPasteCursor))]
    private void PasteCursorDay() { if ((CursorCell ?? AllCells.FirstOrDefault(c => c.IsSelected)) is { } c) PasteDayTo(c.DayOfWeek); else SetStatus("Choisir une case : la journée copiée se colle sur son jour", true); }

    [RelayCommand]
    private void CopyContextDay() { if (ContextCell is { } c) CopyDayOf(c.DayOfWeek); }

    private bool CanPasteContext() => HasClipboard && ContextCell is not null;

    [RelayCommand(CanExecute = nameof(CanPasteContext))]
    private void PasteContextDay() { if (ContextCell is { } c) PasteDayTo(c.DayOfWeek); }

    /// <summary>Clic droit : la case devient la case de contexte et, si elle n'est pas deja selectionnee, la seule selectionnee.</summary>
    public void OpenContext(GridCellViewModel cell)
    {
        ContextCell = cell;
        if (!cell.IsSelected) SelectOnly(cell);
        else CursorCell = cell;
    }

    private bool CanEditContextClock() => ContextCell is { HasClock: true };

    [RelayCommand(CanExecute = nameof(CanEditContextClock))]
    private void EditContextClock() { if (ContextCell is { HasClock: true } c) EditClockRequested?.Invoke(c.ClockId); }

    private bool CanEditSelectedClock() => SelectedClock is not null;

    /// <summary>« Modifier l'horloge… » : ouvre le pinceau courant dans l'onglet HORLOGES.</summary>
    [RelayCommand(CanExecute = nameof(CanEditSelectedClock))]
    private void EditSelectedClock() { if (SelectedClock is { } c) EditClockRequested?.Invoke(c.Id); }

    /// <summary>Etat vide de la palette : ouvre l'onglet HORLOGES pour en creer une.</summary>
    [RelayCommand]
    private void OpenClocks() => EditClockRequested?.Invoke(0);

    private bool CanSave() => DirtyCount > 0 && !IsBusy;

    [RelayCommand(CanExecute = nameof(CanSave))]
    private async Task Save()
    {
        var cells = _edited.Select(kv => new GridAssignmentDto(kv.Key.Day, kv.Key.Hour, kv.Value.ClockId, kv.Key.Rotation, ListId, kv.Value.IsEmpty ? null : kv.Value.SequenceId)).ToList();
        IsBusy = true;
        try
        {
            await _store.SetGridAsync(_stationId, cells);
            foreach (var kv in _edited) { if (kv.Value.IsEmpty) _loaded.Remove(kv.Key); else _loaded[kv.Key] = kv.Value; }
            _edited.Clear();
            DirtyCount = 0;
            Render();
            SetStatus($"{Cases(cells.Count)} enregistrée{(cells.Count > 1 ? "s" : "")}", false);
            Written?.Invoke();
        }
        catch (Exception ex) { SetStatus("Enregistrement refusé : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    [RelayCommand(CanExecute = nameof(CanSave))]
    private void Revert() { _edited.Clear(); DirtyCount = 0; Render(); SetStatus("Modifications abandonnées", false); }

    [RelayCommand]
    private Task Reload() => LoadAsync();

    // ------------------------------------------------------------------ exceptions

    [RelayCommand]
    private async Task AddException()
    {
        if (NewExceptionClock is not { } clock) { SetStatus("Choisir une horloge pour l'exception", true); return; }
        if (NewExceptionHour is { } h && h is < 0 or > 23) { SetStatus("Heure d'exception entre 0 et 23 (vide = toute la journée)", true); return; }
        IsBusy = true;
        try
        {
            var dto = new GridExceptionDto(0, NewExceptionDate, NewExceptionHour, clock.Id, string.IsNullOrWhiteSpace(NewExceptionNote) ? null : NewExceptionNote.Trim(), ListId, NewExceptionSequence.Id);
            var saved = await _store.AddExceptionAsync(_stationId, dto);
            var existing = Exceptions.FirstOrDefault(x => x.Dto.Id == saved.Id || (x.Dto.Date == saved.Date && x.Dto.Hour == saved.Hour));
            if (existing is not null) Exceptions.Remove(existing);
            var row = new GridExceptionRowViewModel(saved, clock.Name, SequenceName(saved.MusicTemplateId));
            int idx = Exceptions.TakeWhile(x => x.Dto.Date < saved.Date || (x.Dto.Date == saved.Date && (x.Dto.Hour ?? -1) < (saved.Hour ?? -1))).Count();
            Exceptions.Insert(idx, row);
            NewExceptionNote = "";
            SetStatus($"Exception {row.DateText} {row.HourText} → {clock.Name}{(row.SequenceName.Length == 0 ? "" : " + " + row.SequenceName)}", false);
            Written?.Invoke();
        }
        catch (Exception ex) { SetStatus("Exception refusée : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    [RelayCommand]
    private async Task RemoveException(GridExceptionRowViewModel? row)
    {
        if (row is null) return;
        if (!await _dialogs.ConfirmAsync($"Supprimer l'exception du {row.DateText} ({row.HourText}) ?", $"{row.WhatText} ne remplacera plus la grille ce jour-là.", "Supprimer l'exception", ConfirmSeverity.Destructive)) return;
        IsBusy = true;
        try
        {
            await _store.RemoveExceptionAsync(_stationId, row.Dto.Id);
            Exceptions.Remove(row);
            SetStatus("Exception supprimée", false);
            Written?.Invoke();
        }
        catch (Exception ex) { SetStatus("Suppression refusée : " + ex.Message, true); }
        finally { IsBusy = false; }
    }

    private void SetStatus(string text, bool error) { Status = text; HasError = error; }
}
