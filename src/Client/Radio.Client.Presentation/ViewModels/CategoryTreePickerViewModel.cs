using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Une categorie dans l'arbre du selecteur : rangee sous sa categorie parente (<see cref="CategoryDto.ParentId"/>), avec sa nature (pastille MUS,
/// JIN, PUB…), sa couleur et son chemin (« Genres › Électro › Club »). Le chevron deplie ou replie ses sous-categories.
/// </summary>
public sealed partial class CategoryTreeRow : ObservableObject
{
    internal CategoryTreeRow(CategoryDto category, int level, CategoryTreeRow? parent)
    {
        Category = category;
        Level = level;
        Parent = parent;
        Path = parent is null ? category.Name : parent.Path + CategoryOrder.Separator + category.Name;
        SearchKey = CategoryOrder.Fold(Path + " " + category.Code);
        parent?.Children.Add(this);
    }

    public CategoryDto Category { get; }
    public int Id => Category.Id;
    public string Code => Category.Code;
    public string Name => Category.Name;
    public string? Color => Category.Color;
    public ItemKind Kind => Category.Kind;
    public bool IsMusic => Kind == ItemKind.Music;
    /// <summary>Nature de la categorie, pour la pastille (couleur de la nature, toujours libellee : MUS, JIN, PUB…).</summary>
    public ItemType Type => MediaRowViewModel.ToType(Kind);
    public string TypeLabel => Kind == ItemKind.Other ? "AUT" : Labels.Type(Type);
    public string KindName => Kind == ItemKind.Other ? "Autre" : Wording.KindName(Kind);
    public int Level { get; }
    public double Indent => Level * MediaNodeViewModel.IndentStep;
    public CategoryTreeRow? Parent { get; }
    public List<CategoryTreeRow> Children { get; } = new();
    /// <summary>Chemin depuis la racine : « Genres › Électro › Club ».</summary>
    public string Path { get; }
    /// <summary>Chemin et code sans casse ni accents, pour la recherche.</summary>
    public string SearchKey { get; }
    /// <summary>Infobulle : le chemin, le code et la nature.</summary>
    public string Hint => $"{Path} · code {Code} · {KindName}";

    /// <summary>Deplie : ses sous-categories se voient (choix de l'operateur, garde tant que le selecteur vit).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ExpandLabel))] private bool _isExpanded;
    /// <summary>Au moins une sous-categorie a montrer : la ligne porte un chevron.</summary>
    [ObservableProperty] private bool _isExpandable;
    /// <summary>Ligne de contexte (parent d'un resultat de la recherche, ou categorie d'une autre nature que la musique au-dessus d'une categorie de musique) : attenuee.</summary>
    [ObservableProperty] private bool _isDimmed;
    /// <summary>Se prend : elle est dans ce que le filtre montre (musique, ou toutes).</summary>
    [ObservableProperty] private bool _isPickable = true;
    /// <summary>La categorie deja choisie (creneau d'horloge, cas) : marquee « ACTUELLE ».</summary>
    [ObservableProperty] private bool _isCurrent;
    /// <summary>La pastille de nature se montre : avec « Toutes », ou sur une categorie qui n'est pas de la musique (en « Musique », MUS partout ne dirait rien).</summary>
    [ObservableProperty] private bool _showsType;

    /// <summary>Libelle du chevron (infobulle, lecteur d'ecran) : « Déplier Genres » ou « Replier Genres ».</summary>
    public string ExpandLabel => (IsExpanded ? "Replier " : "Déplier ") + Name;

    public bool IsDescendantOf(CategoryTreeRow ancestor)
    {
        for (var p = Parent; p is not null; p = p.Parent) if (ReferenceEquals(p, ancestor)) return true;
        return false;
    }
}

/// <summary>
/// Selecteur de categorie en arbre : les categories rangees comme dans la mediatheque (categorie parente, tri naturel, nature),
/// repliables, avec une recherche qui deplie les dossiers ou elle trouve quelque chose. Par defaut seules les categories de musique se montrent
/// (« Musique ») ; « Toutes » ajoute jingles, pubs, bruitages et le reste. Clavier : ↓ depuis la recherche descend sur le resultat actif, ↑ ↓
/// le deplacent, → deplie, ← replie ou remonte au parent, Entrée prend la categorie active (a defaut la premiere trouvee), Échap ferme.
/// Sert au volet et a la fenetre d'ajout de l'onglet SÉQUENCES, a la source d'un « titre tiré » et aux cas d'un creneau Condition des horloges.
/// Ne rend jamais « aucune » : un choix est toujours une categorie de la liste.
/// </summary>
public sealed partial class CategoryTreePickerViewModel : ObservableObject
{
    private readonly Func<IEnumerable<CategoryDto>>? _source;
    private readonly Func<CategoryDto?>? _current;
    private List<CategoryTreeRow> _all = new();
    private readonly HashSet<int> _expanded = new();
    private bool _refreshing;

    /// <param name="source">Ou relire les categories a chaque ouverture (les listes de choix de l'editeur) ; sans source, <see cref="SetCategories"/>.</param>
    /// <param name="current">La categorie deja choisie, montree et marquee a l'ouverture.</param>
    public CategoryTreePickerViewModel(Func<IEnumerable<CategoryDto>>? source = null, Func<CategoryDto?>? current = null)
    {
        _source = source;
        _current = current;
    }

    /// <summary>
    /// Selecteur d'une categorie choisie dans un editeur (creneau d'horloge, cas d'une condition) : relit les categories dans <paramref name="source"/>
    /// a chaque ouverture, montre la categorie deja choisie, et pose la categorie prise par <paramref name="set"/> (jamais null).
    /// </summary>
    public static CategoryTreePickerViewModel ForChoice(Func<IEnumerable<CategoryDto>> source, Func<CategoryDto?> current, Action<CategoryDto> set)
    {
        var picker = new CategoryTreePickerViewModel(source, current);
        picker.Picked += set;
        return picker;
    }

    /// <summary>Texte du bouton d'un choix de categorie : « HIT · Genres › Hits » (code et chemin), ou « Choisir une catégorie… ».</summary>
    public static string ChoiceText(CategoryDto? category, IEnumerable<CategoryDto> all)
        => category is null ? ChooseText : $"{category.Code} · {CategoryOrder.Path(category, all)}";

    public const string ChooseText = "Choisir une catégorie…";

    /// <summary>Une categorie vient d'etre prise (clic, double-clic, Entrée). Jamais null.</summary>
    public event Action<CategoryDto>? Picked;
    /// <summary>Le selecteur se ferme sans rien prendre (Échap, Annuler).</summary>
    public event Action? Cancelled;

    /// <summary>Lignes affichees, dans l'ordre de l'arbre (parents d'abord).</summary>
    public ObservableCollection<CategoryTreeRow> Rows { get; } = new();
    /// <summary>Toutes les categories, dans l'ordre de l'arbre.</summary>
    public IReadOnlyList<CategoryTreeRow> AllRows => _all;

    [ObservableProperty] private string _search = "";
    /// <summary>Faux : seules les categories de musique (par defaut) ; vrai : toutes les natures.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsMusicOnly))] private bool _showAll;
    /// <summary>Ligne active : celle qu'Entrée prend (filet a gauche).</summary>
    [ObservableProperty][NotifyCanExecuteChangedFor(nameof(AcceptActiveCommand))] private CategoryTreeRow? _selected;
    /// <summary>Selecteur deplie (en ligne dans le volet d'une horloge, fenetre d'ajout d'une sequence).</summary>
    [ObservableProperty] private bool _isOpen;
    [ObservableProperty] private string _summary = "";
    [ObservableProperty] private bool _hasNoMatch;
    [ObservableProperty] private string _noMatchText = "";
    /// <summary>La recherche ne trouve rien en musique, mais dans les autres natures : un clic sur « Toutes » les montre.</summary>
    [ObservableProperty] private bool _othersHaveMatches;

    /// <summary>Bascule « Musique » (le contraire de <see cref="ShowAll"/>) ; un faux venu de la vue ne change rien (bouton a bascule de groupe).</summary>
    public bool IsMusicOnly { get => !ShowAll; set { if (value) ShowAll = false; else OnPropertyChanged(nameof(IsMusicOnly)); } }
    /// <summary>Bascule « Toutes » ; un faux venu de la vue ne change rien.</summary>
    public bool IsAll { get => ShowAll; set { if (value) ShowAll = true; else OnPropertyChanged(nameof(IsAll)); } }

    /// <summary>La categorie deja choisie, marquee dans l'arbre.</summary>
    public CategoryDto? Current { get; private set; }

    partial void OnSearchChanged(string value) => Refresh(selectFirstMatch: true);
    partial void OnSelectedChanged(CategoryTreeRow? value) => OnPropertyChanged(nameof(ActiveRow));
    partial void OnShowAllChanged(bool value) { OnPropertyChanged(nameof(IsAll)); Refresh(selectFirstMatch: Search.Trim().Length > 0); }

    /// <summary>
    /// Remplace les categories (liste relue). Les dossiers deplies, la recherche, le filtre et la ligne active restent (retrouves par numero).
    /// </summary>
    public void SetCategories(IEnumerable<CategoryDto> categories)
    {
        int? keep = Selected?.Id;
        var ordered = CategoryOrder.PreOrder(categories);
        var byId = new Dictionary<int, CategoryTreeRow>();
        var rows = new List<CategoryTreeRow>(ordered.Count);
        foreach (var c in ordered)
        {
            if (byId.ContainsKey(c.Id)) continue;
            var parent = c.ParentId is { } p && p != c.Id && byId.TryGetValue(p, out var pr) ? pr : null;
            var row = new CategoryTreeRow(c, parent is null ? 0 : parent.Level + 1, parent) { IsExpanded = _expanded.Contains(c.Id) };
            byId[c.Id] = row;
            rows.Add(row);
        }
        _all = rows;
        _refreshing = true;
        try { Rows.Clear(); }
        finally { _refreshing = false; }
        MarkCurrent();
        Refresh(selectFirstMatch: false);
        if (keep is { } id && Rows.FirstOrDefault(r => r.Id == id) is { } again) Selected = again;
    }

    /// <summary>Marque la categorie deja choisie (et la rend active si rien d'autre ne l'est).</summary>
    public void SetCurrent(CategoryDto? current)
    {
        Current = current;
        MarkCurrent();
    }

    private void MarkCurrent()
    {
        foreach (var r in _all) r.IsCurrent = Current is { } c && r.Id == c.Id;
    }

    /// <summary>Ouvre le selecteur : categories relues, recherche videe, la categorie deja choisie montree (dossiers deplies) et active.</summary>
    [RelayCommand]
    public void Open()
    {
        if (_source is not null) SetCategories(_source());
        Current = _current?.Invoke();
        MarkCurrent();
        Search = "";
        ShowAll = false; // chaque ouverture repart sur la musique ; une categorie actuelle d'une autre nature fait passer a « Toutes »
        Selected = null;
        if (Current is { } c && _all.FirstOrDefault(r => r.Id == c.Id) is { } row) Reveal(row);
        IsOpen = true;
    }

    /// <summary>Referme sans rien prendre.</summary>
    [RelayCommand]
    public void Close()
    {
        if (!IsOpen) return;
        IsOpen = false;
        Cancelled?.Invoke();
    }

    /// <summary>Croix du champ, Échap dans une recherche : l'arbre revient tel que l'operateur l'avait deplie.</summary>
    [RelayCommand]
    private void ClearSearch() => Search = "";

    /// <summary>« Choisir… » : ouvre, ou referme s'il est deja ouvert.</summary>
    [RelayCommand]
    private void Toggle()
    {
        if (IsOpen) Close(); else Open();
    }

    /// <summary>Montre une categorie : ses dossiers se deplient, le filtre passe a « Toutes » si elle n'est pas de la musique ; elle devient active.</summary>
    public void Reveal(CategoryTreeRow row)
    {
        if (!row.IsMusic && !ShowAll && !HasMusicDescendant(row)) ShowAll = true;
        for (var p = row.Parent; p is not null; p = p.Parent) { p.IsExpanded = true; _expanded.Add(p.Id); }
        Refresh(selectFirstMatch: false);
        if (Rows.Contains(row)) Selected = row;
    }

    private static bool HasMusicDescendant(CategoryTreeRow row) => row.Children.Any(c => c.IsMusic || HasMusicDescendant(c));

    /// <summary>Chevron, double-clic sur un dossier hors filtre, → et ← : deplie ou replie.</summary>
    [RelayCommand]
    private void ToggleExpand(CategoryTreeRow? row)
    {
        if (row is not null) SetExpanded(row, !row.IsExpanded);
    }

    public void SetExpanded(CategoryTreeRow row, bool expanded)
    {
        if (!row.IsExpandable || row.IsExpanded == expanded) return;
        row.IsExpanded = expanded;
        if (expanded) _expanded.Add(row.Id); else _expanded.Remove(row.Id);
        // Replier le dossier de la ligne active la ramene sur le dossier.
        if (!expanded && Selected is { } s && s.IsDescendantOf(row)) Selected = row;
        Refresh(selectFirstMatch: false);
    }

    /// <summary>→ : deplie la ligne active, ou passe a son premier enfant si elle l'est deja. Faux : rien a faire.</summary>
    public bool Right()
    {
        if (Selected is not { IsExpandable: true } row) return false;
        if (!row.IsExpanded) { SetExpanded(row, true); return true; }
        if (row.Children.FirstOrDefault(Rows.Contains) is not { } first) return false;
        Selected = first;
        return true;
    }

    /// <summary>← : replie la ligne active, sinon remonte a sa categorie parente. Faux : rien a faire.</summary>
    public bool Left()
    {
        if (Selected is not { } row) return false;
        if (row.IsExpandable && row.IsExpanded) { SetExpanded(row, false); return true; }
        if (row.Parent is { } parent && Rows.Contains(parent)) { Selected = parent; return true; }
        return false;
    }

    /// <summary>↑ ↓ depuis la recherche : la frappe reste au champ, la ligne active change.</summary>
    public void MoveSelection(int delta)
    {
        if (Rows.Count == 0) return;
        int index = Selected is { } s && Rows.IndexOf(s) is var i and >= 0 ? i : delta > 0 ? -1 : Rows.Count;
        Selected = Rows[Math.Clamp(index + delta, 0, Rows.Count - 1)];
    }

    /// <summary>Ligne active, a defaut la premiere qui se prend (resultat de la recherche) : ce qu'Entrée prendrait.</summary>
    public CategoryTreeRow? ActiveRow => Selected ?? Rows.FirstOrDefault(r => r.IsPickable && !r.IsDimmed);

    private bool CanAccept() => ActiveRow is not null;

    /// <summary>
    /// Entrée : prend la ligne active (a defaut la premiere trouvee). Sur un dossier d'une autre nature que la musique (contexte, attenue), Entrée
    /// le deplie ou le replie. Vrai si quelque chose s'est passe.
    /// </summary>
    public bool Accept()
    {
        if (ActiveRow is not { } row) return false;
        if (!row.IsPickable)
        {
            if (!row.IsExpandable) return false;
            SetExpanded(row, !row.IsExpanded);
            return true;
        }
        Pick(row);
        return true;
    }

    /// <summary>Bouton « Ajouter » de la fenetre d'ajout : comme Entrée.</summary>
    [RelayCommand(CanExecute = nameof(CanAccept))]
    private void AcceptActive() => Accept();

    /// <summary>Clic sur une ligne, double-clic, Entrée : la categorie est prise (le selecteur en ligne se referme).</summary>
    [RelayCommand]
    public void Pick(CategoryTreeRow? row)
    {
        if (row is not { IsPickable: true }) return;
        Selected = row;
        IsOpen = false;
        Picked?.Invoke(row.Category);
    }

    private bool InScope(CategoryTreeRow r) => ShowAll || r.IsMusic;

    /// <summary>
    /// Recalcule les lignes affichees : le filtre (musique ou toutes), la recherche (ce qui correspond, ses parents pour le situer, dossiers deplies),
    /// les dossiers deplies par l'operateur. La liste change par retraits et insertions : la ligne active et le defilement restent.
    /// </summary>
    private void Refresh(bool selectFirstMatch)
    {
        if (_refreshing) return;
        string search = Search.Trim();
        bool filtering = search.Length > 0;
        var matched = new HashSet<CategoryTreeRow>();
        var shown = new HashSet<CategoryTreeRow>();
        int othersMatching = 0;
        foreach (var r in _all)
        {
            bool hit = !filtering || CategoryOrder.MatchesFilter(r.SearchKey, search);
            if (hit && !InScope(r)) othersMatching++;
            if (!hit || !InScope(r)) continue;
            matched.Add(r);
            for (var p = r; p is not null && shown.Add(p); p = p.Parent) { }
        }
        var target = new List<CategoryTreeRow>(shown.Count);
        var hidden = new HashSet<CategoryTreeRow>();
        foreach (var r in _all)
        {
            r.IsExpandable = !filtering && r.Children.Any(shown.Contains);
            r.IsDimmed = !matched.Contains(r);
            r.IsPickable = InScope(r);
            r.ShowsType = ShowAll || !r.IsMusic;
            bool parentOpen = r.Parent is not { } p || (!hidden.Contains(p) && (filtering || p.IsExpanded));
            if (parentOpen && shown.Contains(r)) target.Add(r); else hidden.Add(r);
        }

        _refreshing = true;
        try
        {
            var keep = new HashSet<CategoryTreeRow>(target);
            for (int i = Rows.Count - 1; i >= 0; i--) if (!keep.Contains(Rows[i])) Rows.RemoveAt(i);
            for (int i = 0; i < target.Count; i++)
                if (i >= Rows.Count || !ReferenceEquals(Rows[i], target[i])) Rows.Insert(i, target[i]);
        }
        finally { _refreshing = false; }

        int count = matched.Count;
        string scope = ShowAll ? "" : " de musique";
        HasNoMatch = target.Count == 0;
        OthersHaveMatches = !ShowAll && count == 0 && othersMatching > 0;
        NoMatchText = !filtering
            ? (ShowAll ? "Aucune catégorie sur cette station." : "Aucune catégorie de musique : choisissez « Toutes ».")
            : OthersHaveMatches ? $"Rien en musique pour « {search} » : {Plural(othersMatching, "catégorie")} dans les autres natures (« Toutes »)."
            : $"Aucune catégorie{scope} pour « {search} ». Effacez un mot.";
        int others = ShowAll ? 0 : _all.Count(r => !InScope(r));
        Summary = filtering
            ? (count == 0 ? "" : $"{Plural(count, "catégorie")} trouvée{(count > 1 ? "s" : "")}{(othersMatching > 0 && !ShowAll ? $" · {othersMatching} hors musique" : "")}")
            : ShowAll ? Plural(_all.Count, "catégorie") : $"{Plural(_all.Count - others, "catégorie")} de musique{(others > 0 ? $" · {others} autres avec « Toutes »" : "")}";

        if (Selected is { } s && !Rows.Contains(s)) Selected = null;
        if (selectFirstMatch) Selected = filtering ? Rows.FirstOrDefault(r => matched.Contains(r)) : null;
        OnPropertyChanged(nameof(ActiveRow));
        AcceptActiveCommand.NotifyCanExecuteChanged();
    }

    private static string Plural(int n, string word) => n == 1 ? $"1 {word}" : $"{n} {word}s";
}
