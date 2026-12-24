using System.Collections.ObjectModel;
using System.ComponentModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>
/// « Ajouter des éléments » du LOG (Inser, bouton « Ajouter… »), calquee sur « Ajouter un élément… » de l'Antenne
/// (<see cref="PlaylistAddPickerViewModel"/>) : recherche dans la mediatheque (le serveur cherche, une page arrive), par nature et par categorie.
/// La frappe reste au champ, ↑ ↓ choisissent, Entrée insere apres la ligne choisie du LOG (Maj+Entrée en fin d'heure), Échap ferme. Pour
/// composer une heure, la fenetre reste ouverte : la ligne inseree devient la ligne choisie, l'insertion suivante se pose apres elle. Ses lignes
/// se glissent aussi dans l'heure, a la place voulue (la vue). Une recherche tapee pas encore revenue n'insere rien ; un refus reste ecrit ici.
/// </summary>
public sealed partial class LogAddPickerViewModel : ObservableObject
{
    public const int PageSize = 60;

    private readonly LogEditorViewModel _log;
    private readonly Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>> _search;
    private readonly Action _close;
    private CancellationTokenSource? _searchCts;
    private IReadOnlyList<CartPickRow> _selectedRows = Array.Empty<CartPickRow>();

    private IReadOnlyList<CategoryDto> _categories = Array.Empty<CategoryDto>();

    /// <param name="categories">Les categories de la mediatheque ; null : pas de choix de categorie.</param>
    public LogAddPickerViewModel(LogEditorViewModel log, Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>> search,
        Func<CancellationToken, Task<IReadOnlyList<CategoryDto>>>? categories, Action close)
    {
        _log = log;
        _search = search;
        _close = close;
        KindChips[0].IsSelected = true;
        // Arbre des categories rangees par dossier, le meme que dans SÉQUENCES et HORLOGES : il limite la recherche a une categorie.
        CategoryPicker = CategoryTreePickerViewModel.ForChoice(() => _categories, () => Category, c => Category = c);
        CategoryPicker.Picked += _ => FocusSearchRequested?.Invoke();
        CategoryPicker.Cancelled += () => FocusSearchRequested?.Invoke();
        log.PropertyChanged += OnLogChanged;
        TreeTask = categories is null ? Task.CompletedTask : LoadCategoriesAsync(categories);
        SearchTask = SearchAsync(delay: false);
    }

    /// <summary>L'arbre des categories s'est ferme (choix ou Échap) : la vue rend le clavier a la recherche.</summary>
    public event Action? FocusSearchRequested;

    /// <summary>Arbre des categories (« Toute la médiathèque » ▾) : recherche, Musique / Toutes, dossiers repliables.</summary>
    public CategoryTreePickerViewModel CategoryPicker { get; }
    /// <summary>Categorie qui limite la recherche ; null : toute la mediatheque.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(CategoryText), nameof(HasCategory))] private CategoryDto? _category;
    public bool HasCategory => Category is not null;
    /// <summary>Texte du bouton de l'arbre : « Toute la médiathèque », ou « HIT · Genres › Hits ».</summary>
    public string CategoryText => Category is null ? AllMedia : CategoryTreePickerViewModel.ChoiceText(Category, _categories);
    public const string AllMedia = "Toute la médiathèque";
    /// <summary>Les categories sont lues (le bouton de l'arbre est utile).</summary>
    public bool HasCategories => _categories.Count > 0;

    partial void OnCategoryChanged(CategoryDto? value) => SearchTask = SearchAsync(delay: false);

    /// <summary>« × » du bouton de l'arbre : de nouveau toute la mediatheque.</summary>
    [RelayCommand]
    private void ClearCategory() => Category = null;

    public string Title => "Ajouter des éléments";
    public string ConfirmLabel => "Insérer";

    /// <summary>« Heure 14:00 · après « Titre » », ou pourquoi l'heure choisie n'accepte rien (suit la ligne choisie du LOG).</summary>
    public string WhereText => _log.SelectedHour is not { } hour ? "Choisissez une heure dans la colonne des heures."
        : RefusalNow(hour) is { } why ? "Rien ne peut entrer : " + why
        : $"Heure {hour.Label} · {LogEditorViewModel.WhereText(LogEditorViewModel.PlaceAfter(hour, _log.SelectedEntry))}";
    /// <summary>L'heure choisie n'accepte rien (ecrit en ambre sous le titre).</summary>
    public bool IsWhereRefused => _log.SelectedHour is not { } h || RefusalNow(h) is not null;

    /// <summary>Refus de l'heure, hors « modification en cours » (passager : pas la peine de l'ecrire sous le titre).</summary>
    private string? RefusalNow(LogHourViewModel hour) => _log.IsBusy ? null : _log.MediaInsertRefusal(hour);

    /// <summary>Delai avant de chercher apres une frappe.</summary>
    public int SearchDelayMs { get; set; } = 200;
    /// <summary>Derniere recherche lancee (tests).</summary>
    public Task SearchTask { get; private set; }
    /// <summary>Lecture des categories (tests).</summary>
    public Task TreeTask { get; }
    /// <summary>Derniere insertion lancee (tests).</summary>
    public Task? ConfirmTask { get; private set; }

    public ObservableCollection<CartPickRow> Results { get; } = new();

    /// <summary>Natures proposees : tout, puis la musique et l'habillage.</summary>
    public IReadOnlyList<KindChip> KindChips { get; } = new[] { new KindChip("Tout", null) }
        .Concat(new[] { ItemKind.Music, ItemKind.Jingle, ItemKind.Ad, ItemKind.News, ItemKind.Bed }.Select(k => new KindChip(Wording.KindPlural(k), k))).ToArray();

    [ObservableProperty] private string _query = "";
    /// <summary>Resultat actif (filet a gauche) : celui qu'Entrée insere, ↑ ↓ le changent.</summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand), nameof(ConfirmEndCommand))] private CartPickRow? _selected;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand), nameof(ConfirmEndCommand))] private bool _isPlacing;
    /// <summary>Une recherche est partie et n'est pas revenue : Entrée n'insere rien (la ligne choisie serait celle d'une recherche perimee).</summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand), nameof(ConfirmEndCommand))] private bool _isSearching = true;
    [ObservableProperty] private string _status = "recherche…";
    /// <summary>Le statut est un refus (recherche ou insertion) : ecrit en ambre.</summary>
    [ObservableProperty] private bool _isRefused;
    /// <summary>« 3 choisis · 11 min 20 s » quand plusieurs lignes sont choisies (Ctrl ou Maj + clic) ; vide sinon.</summary>
    [ObservableProperty] private string _selectionText = "";

    partial void OnQueryChanged(string value) => SearchTask = SearchAsync(delay: true);

    [RelayCommand]
    private void SetKind(KindChip chip)
    {
        foreach (var c in KindChips) c.IsSelected = ReferenceEquals(c, chip);
        SearchTask = SearchAsync(delay: false);
    }

    private async Task LoadCategoriesAsync(Func<CancellationToken, Task<IReadOnlyList<CategoryDto>>> categories)
    {
        try
        {
            _categories = await categories(CancellationToken.None);
            CategoryPicker.SetCategories(_categories);
            OnPropertyChanged(nameof(HasCategories));
        }
        catch (Exception) { /* sans categories, la recherche et les natures restent */ }
    }

    private async Task SearchAsync(bool delay)
    {
        _searchCts?.Cancel();
        var cts = _searchCts = new CancellationTokenSource();
        IsSearching = true;
        try
        {
            if (delay && SearchDelayMs > 0) await Task.Delay(SearchDelayMs, cts.Token);
            string text = Query.Trim();
            var kind = KindChips.FirstOrDefault(c => c.IsSelected)?.Kind;
            var page = await _search(new MediaQueryDto(Text: text.Length == 0 ? null : text, Kind: kind, CategoryId: Category?.Id, Take: PageSize), cts.Token);
            if (cts.IsCancellationRequested) return;
            var rows = page.Items.Where(i => !i.IsMissing).Select(i => new CartPickRow(i)).ToList();
            Results.Clear();
            foreach (var r in rows) Results.Add(r);
            _selectedRows = Array.Empty<CartPickRow>();
            Selected = rows.FirstOrDefault();
            UpdateSelectionText();
            IsRefused = false;
            Status = rows.Count == 0 ? (text.Length > 0 ? $"Rien pour « {text} ». Effacez un mot, ou changez de nature ou de catégorie." : "Aucun élément de cette nature ici.")
                : page.Total > rows.Count ? $"{rows.Count} premiers sur {page.Total.ToString("N0", MediaBrowserFormat.Fr)} : précisez la recherche"
                : $"{rows.Count} élément{(rows.Count > 1 ? "s" : "")}";
            IsSearching = false;
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            if (cts.IsCancellationRequested) return;
            IsSearching = false;
            IsRefused = true;
            Status = "Recherche impossible : " + ex.Message;
        }
    }

    /// <summary>↑ ↓ depuis le champ de recherche : la frappe reste au champ, le resultat actif change (et lui seul est choisi).</summary>
    public void MoveSelection(int delta)
    {
        if (Results.Count == 0) return;
        int index = Selected is { } s ? Results.IndexOf(s) : delta > 0 ? -1 : Results.Count;
        _selectedRows = Array.Empty<CartPickRow>();
        Selected = Results[Math.Clamp(index + delta, 0, Results.Count - 1)];
        UpdateSelectionText();
    }

    /// <summary>Selection multiple transmise par la vue (Ctrl ou Maj + clic) ; l'ordre de la liste est retabli.</summary>
    public void SetSelectedRows(IEnumerable<CartPickRow> rows)
    {
        var set = rows.ToHashSet();
        _selectedRows = Results.Where(set.Contains).ToList();
        UpdateSelectionText();
        ConfirmCommand.NotifyCanExecuteChanged();
        ConfirmEndCommand.NotifyCanExecuteChanged();
    }

    /// <summary>Lignes qu'Insérer ou un glisser emportent, dans l'ordre de la liste : la selection multiple, sinon le resultat actif.</summary>
    public IReadOnlyList<CartPickRow> RowsToInsert() => _selectedRows.Count > 1 ? _selectedRows : Selected is { } s ? new[] { s } : Array.Empty<CartPickRow>();

    /// <summary>Lignes emportees par un glisser parti de <paramref name="pressed"/> : la selection si elle la contient, sinon elle seule.</summary>
    public IReadOnlyList<CartPickRow> RowsToDrag(CartPickRow pressed) => _selectedRows.Count > 1 && _selectedRows.Contains(pressed) ? _selectedRows : new[] { pressed };

    private void UpdateSelectionText()
        => SelectionText = _selectedRows.Count > 1 ? $"{_selectedRows.Count} choisis : Insérer ou un glisser les emporte dans cet ordre" : "";

    private bool CanConfirm() => RowsToInsert().Count > 0 && !IsPlacing && !IsSearching;

    /// <summary>Entrée, double-clic ou « Insérer » : insere apres la ligne choisie du LOG ; la fenetre reste ouverte, un refus y reste ecrit.</summary>
    [RelayCommand(CanExecute = nameof(CanConfirm))]
    private Task Confirm() => ConfirmTask = InsertAsync(atEnd: false);

    /// <summary>Maj+Entrée : en fin de l'heure choisie.</summary>
    [RelayCommand(CanExecute = nameof(CanConfirm))]
    private Task ConfirmEnd() => ConfirmTask = InsertAsync(atEnd: true);

    private async Task InsertAsync(bool atEnd)
    {
        var rows = RowsToInsert();
        if (rows.Count == 0) return;
        if (_log.MediaInsertRefusal(_log.SelectedHour) is { } refused)
        {
            Status = "Insertion refusée : " + refused;
            IsRefused = true;
            return;
        }
        var hour = _log.SelectedHour!;
        var place = LogEditorViewModel.PlaceAfter(hour, atEnd ? null : _log.SelectedEntry);
        IsPlacing = true;
        IsRefused = false;
        Status = "Insertion…";
        var outcome = await _log.InsertMediaRangeAsync(place, rows.Select(r => r.Id).ToList(), rows.Select(r => r.Headline).ToList());
        IsPlacing = false;
        IsRefused = outcome.Refusal is not null;
        Status = _log.Status;
    }

    /// <summary>Double-clic sur une ligne de resultat : elle devient le resultat actif, puis s'insere.</summary>
    [RelayCommand]
    private Task Pick(CartPickRow? row)
    {
        if (row is null || IsSearching || IsPlacing) return Task.CompletedTask;
        _selectedRows = Array.Empty<CartPickRow>();
        Selected = row;
        UpdateSelectionText();
        return Confirm();
    }

    [RelayCommand]
    private void Cancel()
    {
        _searchCts?.Cancel();
        _log.PropertyChanged -= OnLogChanged;
        _close();
    }

    private void OnLogChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName is nameof(LogEditorViewModel.SelectedHour) or nameof(LogEditorViewModel.SelectedEntry) or nameof(LogEditorViewModel.IsBusy))
        {
            OnPropertyChanged(nameof(WhereText));
            OnPropertyChanged(nameof(IsWhereRefused));
        }
    }
}
