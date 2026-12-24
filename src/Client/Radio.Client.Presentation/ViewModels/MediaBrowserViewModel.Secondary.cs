using CommunityToolkit.Mvvm.Input;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Un titre dans plusieurs categories (contrat 1.33, complement ADR-0006 du 2026-11-17 cote serveur) : « Ajouter aussi à… » le met dans une
/// categorie secondaire sans le deplacer, « Retirer de cette catégorie » l'en sort. La categorie principale (colonne Catégorie) ne bouge pas ; le serveur tire le
/// titre dans chacune de ses categories, avec des separations calculees sur le titre. Face a un serveur plus ancien, aucun des gestes n'est offert.
/// </summary>
public sealed partial class MediaBrowserViewModel
{
    /// <summary>Ce que le geste veut dire, en une phrase (« Ajouter aussi à… », glisser avec Ctrl).</summary>
    public const string AlsoSentence = "Il garde sa catégorie principale ; la rotation pourra le tirer dans chacune, sans le passer plus souvent (les séparations comptent pour le titre).";
    private const string AlsoSentenceMany = "Ils gardent leur catégorie principale ; la rotation pourra les tirer dans chacune, sans les passer plus souvent (les séparations comptent pour le titre).";
    public const string SecondaryTooOld = "Le serveur est trop ancien pour ranger un titre dans plusieurs catégories : mettez-le à jour.";

    /// <summary>Le magasin connait les categories secondaires et le compte a le droit de classer.</summary>
    public bool CanAlsoAdd => CanMove && _store.HasSecondaryCategories;
    /// <summary>Le menu « Ajouter aussi à… » existe (serveur 1.33) ; masque face a un serveur plus ancien.</summary>
    public bool ShowsSecondaryGestures => _store.HasSecondaryCategories && !IsDisabledView;
    public string AlsoAddDisabledReason => CanAlsoAdd ? "" : !_store.HasSecondaryCategories ? SecondaryTooOld : MoveDisabledReason;

    private bool CanAlsoAddRows() => CanAlsoAdd && !IsDisabledView && TargetRows().Count > 0;

    /// <summary>« Ajouter aussi à… » (clic droit) : l'ecran ouvre le choix de la categorie, comme « Déplacer vers… ».</summary>
    [RelayCommand(CanExecute = nameof(CanAlsoAddRows))]
    private void AlsoAddTo() => AlsoAddToRequested?.Invoke();

    public event Action? AlsoAddToRequested;

    /// <summary>Pourquoi ces lignes ne vont pas aussi dans cette categorie, ou null si c'est possible.</summary>
    public string? AlsoAddRefusal(IReadOnlyList<MediaRowViewModel> rows, MediaMoveTarget? target)
    {
        if (target is null || target.IsFolder) return "Déposez sur une catégorie : un dossier se range déjà sans rien remplacer.";
        if (!CanAlsoAdd) return AlsoAddDisabledReason;
        if (IsDisabledView) return "Remettez d'abord ces fiches en diffusion : une fiche hors diffusion ne se range pas.";
        if (rows.Count == 0) return "Choisissez d'abord des lignes.";
        if (rows.All(r => r.Dto.CategoryId == target.Id || (r.Dto.SecondaryCategoryIds?.Contains(target.Id) ?? false))) return $"Déjà dans « {target.Name} ».";
        return null;
    }

    /// <summary>Ce que « Ajouter aussi » va faire, avant que rien ne parte.</summary>
    public string AlsoAddPreview(IReadOnlyList<MediaRowViewModel> rows, MediaMoveTarget target)
    {
        bool one = rows.Count == 1;
        string what = one ? $"« {rows[0].Headline} »" : Count(rows.Count);
        return $"Ajouter {what} aussi à « {target.Name} ». {(one ? AlsoSentence : AlsoSentenceMany)}";
    }

    /// <summary>Met les lignes aussi dans une categorie : un seul appel ; les refus (nature, categorie principale) sont ecrits. Vrai si l'appel a abouti.</summary>
    public async Task<bool> AlsoAddRowsAsync(IReadOnlyList<MediaRowViewModel> rows, MediaMoveTarget target)
    {
        if (AlsoAddRefusal(rows, target) is { } refusal) { SetStatus(refusal, true); return false; }
        MediaCategoryMembershipResultDto result;
        try { result = await _store.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(rows.Select(r => r.Id).ToList(), target.Id)); }
        catch (Exception ex) { SetStatus("Ajout impossible : " + ex.Message + " Rien n'a changé.", true); return false; }
        SetStatus("", false);
        string summary = MediaCategoryRules.Summary(result, target.Name, false, rows.Count == 1 ? rows[0].Headline : null);
        // Ctrl+Z defait exactement ce que le serveur dit avoir ajoute ; un serveur qui ne le dit pas : ceux qui n'y etaient pas d'apres la liste.
        var added = result.ChangedIds?.ToList() ?? rows.Where(r => r.Dto.CategoryId != target.Id && !(r.Dto.SecondaryCategoryIds?.Contains(target.Id) ?? false)).Select(r => r.Id).ToList();
        if (result.Changed > 0) RememberMembership(new MembershipUndo(new() { (target.Id, added) }, true, target.Name));
        ShowMoveNotice(result.Changed > 0 ? $"{summary}. {(result.Changed == 1 ? AlsoSentence : AlsoSentenceMany)}" : summary + ".");
        await SearchAsync();
        await RefreshTreeAsync();
        return true;
    }

    /// <summary>Les etiquettes de la fiche ont change : liste (marque AUSSI ICI, « +1 ») et compteurs de l'arbre relus ; la ligne reste choisie.</summary>
    public async Task OnSecondaryChangedInSheetAsync(long id)
    {
        await SearchAsync();
        if (Items.FirstOrDefault(r => r.Id == id) is { } row) SelectedItem = row;
        await RefreshTreeAsync();
    }

    // ------------------------------------------------------------------ retirer de cette categorie

    /// <summary>Lignes visees qui sont dans la categorie affichee par une categorie secondaire (marque « AUSSI ICI »).</summary>
    private List<MediaRowViewModel> SecondaryHereRows() => TargetRows().Where(r => r.IsSecondaryHere).ToList();

    private bool CanRemoveFromCategory() => CanAlsoAdd && !IsDisabledView && TargetCategoryId is not null && SecondaryHereRows().Count > 0;

    /// <summary>Menu « Retirer de « Danse » » : visible dans une categorie, actif sur une ligne marquee « AUSSI ICI ».</summary>
    public string RemoveFromCategoryLabel => TargetCategoryId is { } id && _categories.GetValueOrDefault(id) is { } c ? $"Retirer de « {c.Name} »" : "Retirer de cette catégorie";
    public bool ShowsRemoveFromCategory => ShowsSecondaryGestures && TargetCategoryId is not null;

    /// <summary>
    /// Sort les lignes marquees « AUSSI ICI » de la categorie affichee (et de ses sous-categories, ou elles peuvent etre) ; elles restent dans leur categorie
    /// principale et quittent la liste. Les lignes rangees ici ne bougent pas : on les deplace.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanRemoveFromCategory))]
    private async Task RemoveFromCategory()
    {
        if (TargetCategoryId is not { } shown) return;
        var rows = SecondaryHereRows();
        int skipped = TargetRows().Count - rows.Count;
        string name = _categories.GetValueOrDefault(shown)?.Name ?? "cette catégorie";
        // Une ligne peut etre la par une sous-categorie : on la retire de chaque categorie secondaire du sous-arbre affiche, un appel par categorie.
        var byCategory = rows.SelectMany(r => (r.Dto.SecondaryCategoryIds ?? Array.Empty<int>()).Where(c => IsInCategory(c, shown)).Select(c => (Category: c, Row: r)))
            .GroupBy(x => x.Category).ToList();
        int changed = 0;
        var refused = new List<MediaCategoryRefusalDto>();
        try
        {
            foreach (var g in byCategory)
            {
                var r = await _store.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(g.Select(x => x.Row.Id).Distinct().ToList(), g.Key, Remove: true));
                changed += r.Changed;
                refused.AddRange(r.Refused);
            }
        }
        catch (Exception ex) { SetStatus("Retrait impossible : " + ex.Message, true); await SearchAsync(); return; }
        SetStatus("", false);
        string text = MediaCategoryRules.Summary(new MediaCategoryMembershipResultDto(changed, 0, 0, refused), name, true, rows.Count == 1 ? rows[0].Headline : null);
        if (changed > 0) text += rows.Count == 1 ? " : il reste dans sa catégorie principale." : " : ils restent dans leur catégorie principale.";
        if (skipped > 0) text += skipped == 1 ? " 1 élément rangé ici n'a pas bougé : déplacez-le pour l'en sortir." : $" {skipped} éléments rangés ici n'ont pas bougé : déplacez-les pour les en sortir.";
        if (changed > 0) RememberMembership(new MembershipUndo(byCategory.Select(g => (g.Key, g.Select(x => x.Row.Id).Where(id => !refused.Any(r => r.Id == id)).Distinct().ToList())).ToList(), false, name));
        ShowMoveNotice(text);
        var refusedIds = refused.Select(r => r.Id).ToHashSet();
        RemoveRows(rows.Where(r => !refusedIds.Contains(r.Id)).Select(r => r.Id).ToList());
        await RefreshTreeAsync();
    }

    /// <summary>Etat des gestes de categories secondaires quand la vue ou la selection change.</summary>
    private void NotifySecondaryCommands()
    {
        AlsoAddToCommand.NotifyCanExecuteChanged();
        RemoveFromCategoryCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(RemoveFromCategoryLabel));
        OnPropertyChanged(nameof(ShowsRemoveFromCategory));
        OnPropertyChanged(nameof(ShowsSecondaryGestures));
    }

    // ------------------------------------------------------------------ annuler (Ctrl+Z, « Annuler » de la phrase)

    /// <summary>Le dernier ajout ou retrait : les categories touchees et leurs elements ; l'annulation fait le geste inverse.</summary>
    private sealed record MembershipUndo(List<(int Category, List<long> Ids)> Groups, bool WasAdd, string Name);

    private MembershipUndo? _lastMembership;

    private void RememberMembership(MembershipUndo undo)
    {
        _lastMembership = undo;
        _lastMove = null; // un seul geste a defaire : le dernier
        UndoLastCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(UndoLabel));
    }

    private async Task UndoMembershipAsync()
    {
        if (_lastMembership is not { } undo) return;
        _lastMembership = null;
        UndoLastCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(UndoLabel));
        MoveNotice = "";
        try
        {
            foreach (var (category, ids) in undo.Groups.Where(g => g.Ids.Count > 0))
                await _store.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(ids, category, Remove: undo.WasAdd));
        }
        catch (Exception ex) { SetStatus("Annulation impossible : " + ex.Message, true); return; }
        await SearchAsync();
        SetStatus(undo.WasAdd ? $"Ajout annulé : plus dans « {undo.Name} »" : $"Retrait annulé : de nouveau dans « {undo.Name} »", false);
        await RefreshTreeAsync();
    }
}
