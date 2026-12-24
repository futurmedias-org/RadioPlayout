using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Library;

/// <summary>Une destination de « Déplacer vers… » : une categorie ou un dossier, dans l'ordre de l'arbre.</summary>
public sealed class MoveTargetRow
{
    public MoveTargetRow(MediaNodeViewModel node, MediaMoveTarget target, string label, double indent, bool isCurrent)
    {
        Node = node;
        Target = target;
        Label = label;
        Indent = indent;
        IsCurrent = isCurrent;
    }

    public MediaNodeViewModel Node { get; }
    public MediaMoveTarget Target { get; }
    /// <summary>Le nom sous son parent ; le chemin complet quand un filtre aplatit la liste.</summary>
    public string Label { get; }
    public double Indent { get; }
    /// <summary>La selection y est deja : on la montre, on ne peut pas y deposer.</summary>
    public bool IsCurrent { get; }
    public bool IsFolder => Target.IsFolder;
    public bool IsCategory => !Target.IsFolder;
    public string? Color => Node.Color;
    public string CountText => Node.CountText;
    public bool IsEmpty => Node.IsEmptySubtree;
    public string Hint => Node.PathLabel;
}

/// <summary>
/// « Déplacer vers… » (F6, clic droit) : toutes les categories et tous les dossiers, vides compris, dans l'ordre de l'arbre, avec un filtre et la phrase de ce
/// que le geste fera. Un sous-menu de cent lignes ne se lit pas : c'est une liste qu'on filtre au clavier (Entrée, ↑ ↓, Échap).
/// </summary>
public sealed partial class MoveTargetPickerViewModel : ObservableObject
{
    private readonly MediaBrowserViewModel _browser;
    private readonly Action _close;
    private List<MoveTargetRow> _all = new();

    /// <param name="also">« Ajouter aussi à… » (contrat 1.33) : des categories seulement, le titre garde la sienne ; faux : « Déplacer vers… ».</param>
    /// <param name="folder">
    /// « Déplacer le dossier vers… » (contrat 1.36) : ce dossier, avec ses sous-dossiers et ses elements ; les destinations sont la racine
    /// (« Dossiers ») et les autres dossiers, sauf lui-meme et ses sous-dossiers. <paramref name="rows"/> est alors vide.
    /// </param>
    public MoveTargetPickerViewModel(MediaBrowserViewModel browser, IReadOnlyList<MediaRowViewModel> rows, Action close, bool also = false, MediaNodeViewModel? folder = null)
    {
        _browser = browser;
        Rows = rows;
        _close = close;
        IsAlso = also;
        Folder = folder;
        Reload();
    }

    /// <summary>Dossier a deplacer (« Déplacer le dossier vers… ») ; null : des lignes a ranger.</summary>
    public MediaNodeViewModel? Folder { get; }
    public bool IsFolderMove => Folder is not null;
    /// <summary>« Nouveau dossier… » se propose pour ranger des lignes, pas pour ajouter aussi ni pour deplacer un dossier.</summary>
    public bool ShowsNewFolder => !IsAlso && !IsFolderMove;

    public IReadOnlyList<MediaRowViewModel> Rows { get; }
    /// <summary>« Ajouter aussi à… » : la categorie choisie s'ajoute a celles du titre, rien n'est deplace.</summary>
    public bool IsAlso { get; }
    public string Title => Folder is { } moving ? $"Déplacer le dossier « {moving.DisplayLabel} » vers…"
        : IsAlso
        ? Rows.Count == 1 ? $"Ajouter « {Rows[0].Headline} » aussi à…" : $"Ajouter {Rows.Count.ToString("N0", MediaBrowserFormat.Fr)} éléments aussi à…"
        : Rows.Count == 1 ? $"Déplacer « {Rows[0].Headline} » vers…" : $"Déplacer {Rows.Count.ToString("N0", MediaBrowserFormat.Fr)} éléments vers…";
    public ObservableCollection<MoveTargetRow> Targets { get; } = new();

    [ObservableProperty] private string _filter = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Preview), nameof(CanConfirm), nameof(ConfirmLabel))][NotifyCanExecuteChangedFor(nameof(ConfirmCommand))] private MoveTargetRow? _selected;
    [ObservableProperty] private bool _isBusy;

    public bool HasNoMatch => Targets.Count == 0;
    public string NoMatchText => $"Rien pour « {Filter.Trim()} ». Effacez un mot, ou créez un dossier.";
    /// <summary>Ce que le geste fera ; avant tout choix, ce que veut dire ranger.</summary>
    public string Preview => Folder is { } moving
        ? Selected is { } d ? _browser.FolderMoveRefusal(moving, d.Node) ?? _browser.FolderMovePreview(moving, d.Node) : "Le dossier part avec ses sous-dossiers et ses éléments ; choisissez où il va."
        : Selected is { IsCurrent: true } current ? $"Déjà dans « {current.Target.Name} »."
        : Selected is { } s ? (IsAlso ? _browser.AlsoAddPreview(Rows, s.Target) : _browser.MovePreview(Rows, s.Target))
        : IsAlso ? "La catégorie choisie s'ajoute à celles du titre : il reste rangé où il est."
        : "Une catégorie remplace la précédente ; un dossier s'ajoute à ce que l'élément a déjà.";
    public const string FileSentence = "Classement seulement : les fichiers restent à leur place sur le disque.";
    public string FileNote => FileSentence;
    public bool CanConfirm => Selected is { IsCurrent: false } s && !IsBusy && (Folder is null || _browser.FolderMoveRefusal(Folder, s.Node) is null);
    public string ConfirmLabel => IsFolderMove ? "Déplacer le dossier" : IsAlso ? "Ajouter aussi" : Selected is { IsFolder: true } && _browser.CurrentFolder is null ? "Ajouter au dossier" : "Déplacer";

    partial void OnFilterChanged(string value) => ApplyFilter();
    partial void OnIsBusyChanged(bool value) { OnPropertyChanged(nameof(CanConfirm)); ConfirmCommand.NotifyCanExecuteChanged(); }

    /// <summary>Relit les destinations de l'arbre courant (un dossier vient d'etre cree) ; <paramref name="select"/> devient la ligne choisie.</summary>
    public void Reload(MediaMoveTarget? select = null)
    {
        var list = new List<MoveTargetRow>();
        if (Folder is { } moving)
        {
            // La racine (« Dossiers »), puis les dossiers, sauf celui qui part et ses sous-dossiers ; ICI : son dossier actuel.
            int? from = MediaBrowserViewModel.ParentFolderId(moving);
            foreach (var node in _browser.Nodes)
            {
                if (!MediaBrowserViewModel.IsFolderDestination(node, out var parentId) || ReferenceEquals(node, moving) || node.IsDescendantOf(moving)) continue;
                var target = new MediaMoveTarget(true, parentId ?? 0, node.IsFolder ? node.DisplayLabel : "Dossiers");
                list.Add(new MoveTargetRow(node, target, node.IsFolder ? node.DisplayLabel : "Dossiers (racine)", node.Indent, parentId == from));
            }
            _all = list;
            ApplyFilter();
            return;
        }
        foreach (var node in _browser.Nodes)
        {
            if (!node.IsMoveTarget || MediaBrowserViewModel.TargetOf(node) is not { } target || (IsAlso && target.IsFolder)) continue;
            bool current = target.IsFolder ? _browser.CurrentFolder?.Id == target.Id
                : IsAlso ? Rows.All(r => r.Dto.CategoryId == target.Id || (r.Dto.SecondaryCategoryIds?.Contains(target.Id) ?? false))
                : Rows.All(r => r.Dto.CategoryId == target.Id);
            list.Add(new MoveTargetRow(node, target, node.DisplayLabel, node.Indent, current));
        }
        _all = list;
        ApplyFilter();
        if (select is not null) Selected = Targets.FirstOrDefault(t => t.Target.IsFolder == select.IsFolder && t.Target.Id == select.Id);
    }

    private void ApplyFilter()
    {
        string filter = Filter.Trim();
        var shown = filter.Length == 0
            ? _all
            : _all.Where(t => CategoryOrder.MatchesFilter(t.Node.SearchKey, filter)).Select(t => new MoveTargetRow(t.Node, t.Target, t.Node.PathLabel, 0, t.IsCurrent)).ToList();
        Targets.Clear();
        foreach (var t in shown) Targets.Add(t);
        OnPropertyChanged(nameof(HasNoMatch));
        OnPropertyChanged(nameof(NoMatchText));
        // Avec un filtre, la premiere destination possible est prete pour Entrée ; sans filtre, rien n'est choisi d'avance.
        Selected = filter.Length == 0 ? null : Targets.FirstOrDefault(t => !t.IsCurrent) ?? Targets.FirstOrDefault();
    }

    /// <summary>↑ ↓ depuis le champ de filtre : la frappe reste au champ, la destination change.</summary>
    public void MoveSelection(int delta)
    {
        if (Targets.Count == 0) return;
        int index = Selected is { } s ? Targets.IndexOf(s) : delta > 0 ? -1 : Targets.Count;
        Selected = Targets[Math.Clamp(index + delta, 0, Targets.Count - 1)];
    }

    [RelayCommand(CanExecute = nameof(CanConfirm))]
    private async Task Confirm()
    {
        if (Selected is not { IsCurrent: false } target) return;
        IsBusy = true;
        try { if (await (Folder is { } moving ? _browser.MoveFolderAsync(moving, target.Node) : IsAlso ? _browser.AlsoAddRowsAsync(Rows, target.Target) : _browser.MoveRowsAsync(Rows, target.Target))) _close(); }
        finally { IsBusy = false; }
    }

    [RelayCommand]
    private void Cancel() => _close();
}
