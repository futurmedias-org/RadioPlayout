using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Antenne;

/// <summary>Une ligne du choix d'un son : nom de l'element, nature, duree jouee.</summary>
public sealed class CartPickRow
{
    public CartPickRow(MediaItemDto item)
    {
        Id = item.Id;
        Headline = TimeText.ItemLabel(item.Artist, item.Title);
        KindLabel = Wording.KindName(item.Kind);
        DurationText = TimeText.Duration(TimeSpan.FromMilliseconds(Math.Max(0, (item.Cues.CueOutMs ?? item.DurationMs) - item.Cues.CueInMs)));
    }

    public long Id { get; }
    public string Headline { get; }
    public string KindLabel { get; }
    public string DurationText { get; }
}

/// <summary>
/// Choisir le son d'une case du cartoucheur, sans quitter l'ecran : une recherche dans la mediatheque (elle peut compter des milliers d'elements : le serveur cherche, seule une page
/// arrive), par nature, au clavier (la frappe reste au champ, ↑ ↓ choisissent, Entrée place, Échap ferme). Un refus reste ecrit dans le choix ; la case ne change qu'une fois enregistree.
/// </summary>
public sealed partial class CartPickerViewModel : ObservableObject
{
    /// <summary>Lignes demandees a la fois : au-dela, la phrase demande de preciser la recherche.</summary>
    public const int PageSize = 60;

    private readonly CartwallViewModel _wall;
    private readonly Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>> _search;
    private CancellationTokenSource? _searchCts;

    public CartPickerViewModel(CartwallViewModel wall, CartCellViewModel cell, Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>> search)
    {
        _wall = wall;
        _search = search;
        Cell = cell;
        KindChips[0].IsSelected = true;
        SearchTask = SearchAsync(delay: false);
    }

    public CartCellViewModel Cell { get; }
    public string Title => Cell.HasContent ? $"Remplacer « {Cell.Label} » ({Cell.Place})" : $"Choisir un son pour {Cell.Place}";
    public string ConfirmLabel => Cell.HasContent ? "Remplacer" : "Placer sur la case";

    /// <summary>Delai avant de chercher apres une frappe.</summary>
    public int SearchDelayMs { get; set; } = 200;
    /// <summary>Derniere recherche lancee (tests).</summary>
    public Task SearchTask { get; private set; }

    public ObservableCollection<CartPickRow> Results { get; } = new();

    /// <summary>Les natures qu'on met sur un cart, avant la musique ; le reste par la recherche dans « Tout ».</summary>
    public IReadOnlyList<KindChip> KindChips { get; } = new[] { new KindChip("Tout", null) }
        .Concat(new[] { ItemKind.Jingle, ItemKind.Ad, ItemKind.Bed, ItemKind.News, ItemKind.Music }.Select(k => new KindChip(Wording.KindPlural(k), k))).ToArray();

    [ObservableProperty] private string _query = "";
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand))] private CartPickRow? _selected;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand))] private bool _isPlacing;
    [ObservableProperty] private string _status = "recherche…";
    /// <summary>Le statut est un refus (recherche ou placement) : ecrit en ambre.</summary>
    [ObservableProperty] private bool _isRefused;

    partial void OnQueryChanged(string value) => SearchTask = SearchAsync(delay: true);

    [RelayCommand]
    private void SetKind(KindChip chip)
    {
        foreach (var c in KindChips) c.IsSelected = ReferenceEquals(c, chip);
        SearchTask = SearchAsync(delay: false);
    }

    private async Task SearchAsync(bool delay)
    {
        _searchCts?.Cancel();
        var cts = _searchCts = new CancellationTokenSource();
        try
        {
            if (delay && SearchDelayMs > 0) await Task.Delay(SearchDelayMs, cts.Token);
            string text = Query.Trim();
            var kind = KindChips.FirstOrDefault(c => c.IsSelected)?.Kind;
            var page = await _search(new MediaQueryDto(Text: text.Length == 0 ? null : text, Kind: kind, Take: PageSize), cts.Token);
            if (cts.IsCancellationRequested) return;
            var rows = page.Items.Where(i => !i.IsMissing).Select(i => new CartPickRow(i)).ToList();
            Results.Clear();
            foreach (var r in rows) Results.Add(r);
            Selected = rows.FirstOrDefault();
            IsRefused = false;
            Status = rows.Count == 0 ? (text.Length > 0 ? $"Rien pour « {text} ». Effacez un mot, ou changez de nature." : "Aucun élément de cette nature dans la médiathèque.")
                : page.Total > rows.Count ? $"{rows.Count} premiers sur {page.Total.ToString("N0", MediaBrowserFormat.Fr)} : précisez la recherche"
                : $"{rows.Count} élément{(rows.Count > 1 ? "s" : "")}";
        }
        catch (OperationCanceledException) { }
        catch (Exception ex)
        {
            if (cts.IsCancellationRequested) return;
            IsRefused = true;
            Status = "Recherche impossible : " + ex.Message;
        }
    }

    /// <summary>↑ ↓ depuis le champ de recherche : la frappe reste au champ, la ligne choisie change.</summary>
    public void MoveSelection(int delta)
    {
        if (Results.Count == 0) return;
        int index = Selected is { } s ? Results.IndexOf(s) : delta > 0 ? -1 : Results.Count;
        Selected = Results[Math.Clamp(index + delta, 0, Results.Count - 1)];
    }

    private bool CanConfirm() => Selected is not null && !IsPlacing;

    /// <summary>Place la ligne choisie, referme et le dit ; un refus reste ecrit ici, le choix reste ouvert.</summary>
    [RelayCommand(CanExecute = nameof(CanConfirm))]
    private async Task ConfirmAsync()
    {
        if (Selected is not { } row) return;
        IsPlacing = true;
        Status = "Le son arrive sur ce poste…";
        IsRefused = false;
        string? refusal = await _wall.PlaceMediaAsync(Cell, row.Id);
        IsPlacing = false;
        if (refusal is not null)
        {
            Status = refusal;
            IsRefused = true;
            return;
        }
        _wall.Notify?.Invoke($"« {Cell.Label} » placé sur {Cell.Place}", Severity.Ok, null);
        _wall.ClosePicker();
    }

    [RelayCommand]
    private void Cancel()
    {
        _searchCts?.Cancel();
        _wall.ClosePicker();
    }
}
