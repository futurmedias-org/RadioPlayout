using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Antenne;

/// <summary>
/// « Ajouter un élément… » de l'ecran Antenne (Inser, menu de la ligne, « + » de la barre) : une recherche dans la mediatheque
/// sans quitter l'antenne, calquee sur le choix d'un son du cartoucheur (<see cref="CartPickerViewModel"/>) : le serveur cherche, une page arrive ;
/// la frappe reste au champ, ↑ ↓ choisissent, Entrée ou un clic insere apres la ligne choisie a l'ouverture (en fin de playlist sans ligne
/// choisie), Échap ferme. Une recherche tapee pas encore revenue n'insere rien. Un refus reste ecrit dans la recherche, qui reste ouverte.
/// </summary>
public sealed partial class PlaylistAddPickerViewModel : ObservableObject
{
    public const int PageSize = 60;

    private readonly MainViewModel _air;
    private readonly Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>> _search;
    private readonly Action _close;
    private CancellationTokenSource? _searchCts;

    public PlaylistAddPickerViewModel(MainViewModel air, PlaylistItemViewModel? anchor, Func<MediaQueryDto, CancellationToken, Task<MediaPageDto>> search, Action close)
    {
        _air = air;
        _search = search;
        _close = close;
        Anchor = anchor;
        KindChips[0].IsSelected = true;
        SearchTask = SearchAsync(delay: false);
    }

    /// <summary>La ligne apres laquelle l'element s'insere ; null = en fin de playlist ; une ligne deja passee = en suivant (<see cref="MainViewModel.InsertIndexAfter"/>).</summary>
    public PlaylistItemViewModel? Anchor { get; }

    public string Title => "Ajouter un élément";
    /// <summary>Ou l'element ira, ecrit sous le titre.</summary>
    public string WhereText => Where(Anchor) is { } w ? "Inséré " + w : "Inséré en fin de playlist";

    /// <summary>« après « Titre » », « après l'écran « Écran pub H15 » », « en suivant » ; null sans ancre (en fin).</summary>
    private static string? Where(PlaylistItemViewModel? anchor) => anchor switch
    {
        null => null,
        { Status: not (ItemStatus.Queued or ItemStatus.Playing) } => "en suivant",
        { Screen: { Length: > 0 } screen } => $"après l'écran « {screen} »",
        { } a => "après " + a.ItemQuoted,
    };
    public string ConfirmLabel => "Insérer";

    /// <summary>Delai avant de chercher apres une frappe.</summary>
    public int SearchDelayMs { get; set; } = 200;
    /// <summary>Derniere recherche lancee (tests).</summary>
    public Task SearchTask { get; private set; }
    /// <summary>Derniere insertion lancee (tests).</summary>
    public Task? ConfirmTask { get; private set; }

    public ObservableCollection<CartPickRow> Results { get; } = new();

    /// <summary>Natures proposees : tout, puis la musique et l'habillage.</summary>
    public IReadOnlyList<KindChip> KindChips { get; } = new[] { new KindChip("Tout", null) }
        .Concat(new[] { ItemKind.Music, ItemKind.Jingle, ItemKind.Ad, ItemKind.News, ItemKind.Bed }.Select(k => new KindChip(Wording.KindPlural(k), k))).ToArray();

    [ObservableProperty] private string _query = "";
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand))] private CartPickRow? _selected;
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand))] private bool _isPlacing;
    /// <summary>Une recherche est partie et n'est pas revenue : Entrée n'insere rien (la ligne choisie serait celle d'une recherche perimee).</summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(ConfirmCommand))] private bool _isSearching = true;
    [ObservableProperty] private string _status = "recherche…";
    /// <summary>Le statut est un refus (recherche ou insertion) : ecrit en ambre.</summary>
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
        IsSearching = true;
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

    /// <summary>↑ ↓ depuis le champ de recherche : la frappe reste au champ, la ligne choisie change.</summary>
    public void MoveSelection(int delta)
    {
        if (Results.Count == 0) return;
        int index = Selected is { } s ? Results.IndexOf(s) : delta > 0 ? -1 : Results.Count;
        Selected = Results[Math.Clamp(index + delta, 0, Results.Count - 1)];
    }

    private bool CanConfirm() => Selected is not null && !IsPlacing && !IsSearching;

    /// <summary>Entrée, clic ou double-clic : insere la ligne choisie a sa place, referme et le dit ; un refus reste ecrit ici.</summary>
    [RelayCommand(CanExecute = nameof(CanConfirm))]
    private Task Confirm() => ConfirmTask = ConfirmCoreAsync();

    /// <summary>Clic sur une ligne de resultat : elle devient la ligne choisie, puis s'insere.</summary>
    [RelayCommand]
    private Task Pick(CartPickRow? row)
    {
        if (row is null || IsSearching || IsPlacing) return Task.CompletedTask;
        Selected = row;
        return Confirm();
    }

    private async Task ConfirmCoreAsync()
    {
        if (Selected is not { } row) return;
        IsPlacing = true;
        IsRefused = false;
        Status = "Insertion…";
        var outcome = await _air.InsertMediaAfterAsync(row.Id, Anchor);
        IsPlacing = false;
        if (outcome.Refusal is { } refusal)
        {
            Status = "Insertion refusée : " + refusal;
            IsRefused = true;
            return;
        }
        // Recalee par les gardes du direct (ligne qui part, ecran, heure fixe imminente) : le bandeau dit ou elle est allee, et pourquoi.
        _air.LastInfo = outcome.Notice is { } moved ? $"« {row.Headline} » ajouté, {moved}" : $"« {row.Headline} » ajouté {Where(Anchor) ?? "en fin de playlist"}";
        Cancel();
    }

    [RelayCommand]
    private void Cancel()
    {
        _searchCts?.Cancel();
        _close();
    }
}
