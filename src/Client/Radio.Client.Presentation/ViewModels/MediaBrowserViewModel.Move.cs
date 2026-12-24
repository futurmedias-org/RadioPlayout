using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Ou ranger des elements : une categorie (unique par element) ou un dossier virtuel (une appartenance).</summary>
public sealed record MediaMoveTarget(bool IsFolder, int Id, string Name);

/// <summary>
/// Trouver et ranger (contrat 1.19, complement ADR-0035) : filtre de l'arbre, cibles pendant un glisser, deplacement en un seul appel, annulation, dossiers
/// virtuels. Le fichier ne bouge jamais : c'est un classement. La regle de confirmation est au serveur ; le poste pose la question qu'il rend.
/// </summary>
public sealed partial class MediaBrowserViewModel
{
    /// <summary>En dessous de ce nombre de categories et de dossiers, la liste se parcourt d'un coup d'oeil : pas de champ de filtre.</summary>
    public const int TreeFilterMinimum = 12;
    /// <summary>Temps de survol d'un dossier replie, pendant un glisser, avant qu'il se deplie.</summary>
    public static readonly TimeSpan DropHoverDelay = TimeSpan.FromMilliseconds(600);
    /// <summary>Combien de temps la phrase qui suit un deplacement reste ecrite ; l'annulation au clavier marche encore apres.</summary>
    public static readonly TimeSpan MoveNoticeLifetime = TimeSpan.FromSeconds(20);
    /// <summary>La phrase du geste : ce que la rotation fera, et ce qui ne bouge pas.</summary>
    public const string RotationSentence = "La rotation les tirera de là à la prochaine génération ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.";
    private const string RotationSentenceOne = "La rotation le tirera de là à la prochaine génération ; les heures déjà générées et les lignes déjà dans la playlist ne changent pas.";

    // ------------------------------------------------------------------ filtre de l'arbre

    /// <summary>Filtre de l'arbre : les categories et dossiers dont le chemin contient tous les mots, avec leurs parents ; vide = l'arbre normal.</summary>
    [ObservableProperty] private string _treeFilter = "";
    /// <summary>« 3 dossiers », ou « Aucun dossier pour « x » ».</summary>
    [ObservableProperty] private string _treeFilterSummary = "";
    /// <summary>La liste est assez longue pour qu'un filtre serve (ou un filtre est en cours).</summary>
    [ObservableProperty] private bool _showTreeFilter;

    public bool IsTreeFiltered => TreeFilter.Trim().Length > 0;
    private MediaNodeViewModel? _firstTreeMatch;

    partial void OnTreeFilterChanged(string value)
    {
        OnPropertyChanged(nameof(IsTreeFiltered));
        // Retour a l'arbre : le dossier choisi pendant le filtre reste visible, ses parents se deplient pour lui.
        bool opened = !IsTreeFiltered && SelectedNode is { } selected && ExpandAncestors(selected);
        SyncVisibleNodes();
        if (opened && !_silent) PreferencesChanged?.Invoke();
    }

    [RelayCommand]
    private void ClearTreeFilter() => TreeFilter = "";

    /// <summary>Entrée dans le filtre : le premier dossier trouve devient le dossier courant. Faux s'il n'y en a pas.</summary>
    public bool SelectFirstTreeMatch()
    {
        if (_firstTreeMatch is not { } node) return false;
        SelectedNode = node;
        return true;
    }

    // ------------------------------------------------------------------ cibles pendant un glisser

    private bool _rowsDragActive;
    private MediaNodeViewModel? _hoverNode;
    private DateTime _hoverSince;

    /// <summary>Un glisser de lignes commence ou finit : les categories vides sont des cibles comme les autres, elles se montrent le temps du geste.</summary>
    public void SetRowsDragActive(bool active)
    {
        if (_rowsDragActive == active) return;
        _rowsDragActive = active;
        _hoverNode = null;
        SyncVisibleNodes();
    }

    /// <summary>Survol d'un noeud pendant un glisser : un dossier replie se deplie apres <see cref="DropHoverDelay"/>, sinon ses sous-categories resteraient hors d'atteinte.</summary>
    public void DropHover(MediaNodeViewModel? node, DateTime utcNow)
    {
        if (!ReferenceEquals(_hoverNode, node)) { _hoverNode = node; _hoverSince = utcNow; return; }
        if (node is { IsExpandable: true, IsExpanded: false } && utcNow - _hoverSince >= DropHoverDelay) SetExpanded(node, true);
    }

    // ------------------------------------------------------------------ deplacer

    /// <summary>Le magasin sait ranger, et le compte a le droit de classer.</summary>
    public bool CanMove => CanEdit && _store.CanMoveMedia;
    public string MoveDisabledReason => CanMove ? "" : CanEdit ? "Indisponible sur ce poste" : "Votre compte n'a pas le droit de classer la médiathèque de cette station";
    /// <summary>Le dossier virtuel ouvert : c'est celui que la selection quitte quand elle part vers un autre dossier.</summary>
    public MediaMoveTarget? CurrentFolder => SelectedNode is { Dto.FolderId: { } id } node ? new MediaMoveTarget(true, id, node.DisplayLabel) : null;
    public bool ShowsFolder => SelectedNode?.Dto.FolderId is not null;
    /// <summary>Lignes visees par un menu ou une touche : la selection, sinon la ligne courante.</summary>
    public IReadOnlyList<MediaRowViewModel> MoveRows => TargetRows();
    public string TakeOutOfFolderLabel => CurrentFolder is { } f ? $"Retirer du dossier « {f.Name} »" : "";
    public string DeleteFolderLabel => CurrentFolder is { } f ? $"Supprimer le dossier « {f.Name} »…" : "";

    /// <summary>Un noeud de l'arbre qui peut recevoir des lignes ; null pour Tout, un groupe, un etat.</summary>
    public static MediaMoveTarget? TargetOf(MediaNodeViewModel node)
        => node.Dto.CategoryId is { } c ? new MediaMoveTarget(false, c, node.DisplayLabel) : node.Dto.FolderId is { } f ? new MediaMoveTarget(true, f, node.DisplayLabel) : null;

    private bool CanMoveRows() => CanMove && !IsDisabledView && TargetRows().Count > 0;

    /// <summary>« Déplacer vers… » (F6, clic droit) : l'ecran ouvre le choix de la destination.</summary>
    [RelayCommand(CanExecute = nameof(CanMoveRows))]
    private void MoveTo() => MoveToRequested?.Invoke();

    public event Action? MoveToRequested;

    private bool CanTakeOutOfFolder() => CanMoveRows() && ShowsFolder;

    /// <summary>Clic droit dans un dossier virtuel : la selection en sort, et reste en mediatheque.</summary>
    [RelayCommand(CanExecute = nameof(CanTakeOutOfFolder))]
    private Task TakeOutOfFolder()
    {
        if (CurrentFolder is not { } folder) return Task.CompletedTask;
        var rows = TargetRows().ToList();
        return ApplyMoveAsync(rows, new MediaMoveRequest(rows.Select(r => r.Id).ToList(), FromFolderId: folder.Id), null);
    }

    /// <summary>Pourquoi ces lignes ne vont pas sur cette cible, ou null si le depot est possible.</summary>
    public string? MoveRefusal(IReadOnlyList<MediaRowViewModel> rows, MediaMoveTarget? target)
    {
        if (target is null) return "Déposez sur une catégorie ou un dossier.";
        if (!CanMove) return MoveDisabledReason;
        if (IsDisabledView) return "Remettez d'abord ces fiches en diffusion : une fiche hors diffusion ne se range pas.";
        if (rows.Count == 0) return "Choisissez d'abord des lignes.";
        if (target.IsFolder && CurrentFolder is { } f && f.Id == target.Id) return $"Déjà dans le dossier « {target.Name} ».";
        if (!target.IsFolder && rows.All(r => r.Dto.CategoryId == target.Id)) return $"Déjà dans « {target.Name} ».";
        return null;
    }

    private static string Count(int n) => n == 1 ? "1 élément" : $"{n.ToString("N0", MediaBrowserFormat.Fr)} éléments";

    /// <summary>Ce que le geste va faire, en une phrase : ecrit pendant le glisser et dans « Déplacer vers… », avant que rien ne parte.</summary>
    public string MovePreview(IReadOnlyList<MediaRowViewModel> rows, MediaMoveTarget target)
    {
        bool one = rows.Count == 1;
        string what = one ? $"« {rows[0].Headline} »" : Count(rows.Count);
        if (!target.IsFolder) return $"Déplacer {what} vers « {target.Name} ». {(one ? RotationSentenceOne : RotationSentence)}";
        return CurrentFolder is { } from
            ? $"Déplacer {what} vers le dossier « {target.Name} » : {(one ? "il quitte" : "ils quittent")} « {from.Name} » et {(one ? "garde sa" : "gardent leur")} catégorie."
            : $"Ajouter {what} au dossier « {target.Name} » : {(one ? "il garde sa" : "ils gardent leur")} catégorie.";
    }

    /// <summary>Range des lignes sur une cible : un seul appel ; le serveur demande confirmation si le geste le justifie. Vrai si le geste a abouti (ou s'il n'y avait rien a faire).</summary>
    public Task<bool> MoveRowsAsync(IReadOnlyList<MediaRowViewModel> rows, MediaMoveTarget target)
    {
        if (MoveRefusal(rows, target) is { } refusal) { SetStatus(refusal, true); return Task.FromResult(false); }
        var ids = rows.Select(r => r.Id).ToList();
        var request = target.IsFolder
            ? new MediaMoveRequest(ids, FolderId: target.Id, FromFolderId: CurrentFolder?.Id)
            : new MediaMoveRequest(ids, CategoryId: target.Id);
        return ApplyMoveAsync(rows, request, target);
    }

    private async Task<bool> ApplyMoveAsync(IReadOnlyList<MediaRowViewModel> rows, MediaMoveRequest request, MediaMoveTarget? target)
    {
        MediaMoveResultDto result;
        try
        {
            result = await _store.MoveAsync(request);
            if (!result.Applied)
            {
                if (Dialogs is { } dlg && !await dlg.ConfirmAsync(result.ConfirmQuestion ?? "Déplacer ces éléments ?", result.ConfirmDetail ?? "", "Déplacer", ConfirmSeverity.Normal, "Annuler")) return false;
                result = await _store.MoveAsync(request with { Confirmed = true });
            }
        }
        catch (Exception ex) { SetStatus("Déplacement impossible : " + ex.Message + " Rien n'a changé.", true); return false; }

        SetStatus("", false);
        // Avant d'ecrire la phrase : la ligne deplacee sort peut-etre de la liste.
        string outcome = MoveOutcome(rows, request, target, result);
        if (result.Undo is { } undo)
        {
            _lastMove = undo;
            _lastMembership = null;
            _lastMoveRows = rows.Select(r => r.Id).ToList();
            UndoLastCommand.NotifyCanExecuteChanged();
            OnPropertyChanged(nameof(UndoLabel));
            ApplyMoveLocally(request, undo);
        }
        ShowMoveNotice(outcome);
        await RefreshTreeAsync();
        return true;
    }

    /// <summary>La phrase ecrite apres le geste : ce qui a change, ce qui ne bouge pas, ce qui reste a part.</summary>
    private string MoveOutcome(IReadOnlyList<MediaRowViewModel> rows, MediaMoveRequest request, MediaMoveTarget? target, MediaMoveResultDto r)
    {
        bool one = r.Moved == 1;
        string what = one && rows.Count == 1 ? $"« {rows[0].Headline} »" : Count(r.Moved);
        var parts = new List<string>();
        if (r.Moved == 0) parts.Add(target is null ? "Rien à retirer de ce dossier." : $"Rien à déplacer : déjà dans « {target.Name} ».");
        else if (target is null) parts.Add($"{what} {(one ? "retiré" : "retirés")} du dossier ; {(one ? "il reste" : "ils restent")} en médiathèque.");
        else if (target.IsFolder) parts.Add(request.FromFolderId is null ? $"{what} {(one ? "ajouté" : "ajoutés")} au dossier « {target.Name} »." : $"{what} {(one ? "déplacé" : "déplacés")} vers le dossier « {target.Name} ».");
        else
        {
            parts.Add($"{what} {(one ? "déplacé" : "déplacés")} vers « {target.Name} ».");
            parts.Add(one ? RotationSentenceOne : RotationSentence);
        }
        if (r.Moved > 0 && r.Unchanged > 0) parts.Add($"{Count(r.Unchanged)} {(r.Unchanged == 1 ? "y était" : "y étaient")} déjà.");
        if (r.KindChanged > 0 && request.CategoryId is { } c && _categories.GetValueOrDefault(c) is { } cat) parts.Add($"Nature : {(r.KindChanged == 1 ? "1 passe" : $"{r.KindChanged} passent")} en {Wording.KindName(cat.Kind)}.");
        if (r.SecondaryRemoved > 0) parts.Add(r.SecondaryRemoved == 1 ? "1 catégorie secondaire retirée : la nouvelle nature ne va plus avec elle." : $"{r.SecondaryRemoved} catégories secondaires retirées : la nouvelle nature ne va plus avec elles.");
        if (r.Ignored > 0) parts.Add($"{Count(r.Ignored)} {(r.Ignored == 1 ? "inconnu" : "inconnus")} du serveur.");
        return string.Join(" ", parts);
    }

    /// <summary>La liste suit tout de suite : ce qui n'a plus sa place dans la vue en sort (une ligne voisine devient courante), le reste ecrit sa nouvelle categorie. L'arbre et la synchronisation relisent derriere.</summary>
    private void ApplyMoveLocally(MediaMoveRequest request, MediaMoveUndoDto undo)
    {
        var query = BuildQuery(0);
        var leaving = new List<long>();
        if (query.FolderId is { } view && undo.FromFolderId == view) leaving.AddRange(undo.FolderRemoved);
        bool changed = false;
        if (request.CategoryId is { } target && _categories.GetValueOrDefault(target) is { } category)
        {
            var moved = undo.Categories.SelectMany(g => g.Ids).ToHashSet();
            for (int i = 0; i < _all.Count; i++)
            {
                var row = _all[i];
                if (!moved.Contains(row.Id)) continue;
                var kind = MediaMoveRules.KindAfterMove(row.Kind, category.Kind);
                bool stays = (query.CategoryId is not { } shown || IsInCategory(target, shown)) && (query.Kind is not { } filter || filter == kind);
                if (!stays) { leaving.Add(row.Id); continue; }
                _all[i] = ToRow(row.Dto with { CategoryId = target, Kind = kind, SecondaryCategoryIds = row.Dto.SecondaryCategoryIds?.Where(s => s != target).ToList() });
                changed = true;
            }
        }
        if (changed) ProjectInPlace();
        if (leaving.Count > 0) RemoveRows(leaving);
    }

    // ------------------------------------------------------------------ phrase du geste

    /// <summary>La phrase qui suit un deplacement (largeur de la liste, avec « Annuler »).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(HasMoveNotice))] private string _moveNotice = "";
    public bool HasMoveNotice => MoveNotice.Length > 0;
    private TimeSpan _moveNoticeRemaining;

    private void ShowMoveNotice(string text)
    {
        MoveNotice = text;
        _moveNoticeRemaining = MoveNoticeLifetime;
    }

    [RelayCommand]
    private void DismissMoveNotice() => MoveNotice = "";

    private void TickMoveNotice(TimeSpan delta)
    {
        if (MoveNotice.Length == 0) return;
        _moveNoticeRemaining -= delta;
        if (_moveNoticeRemaining <= TimeSpan.Zero) MoveNotice = "";
    }

    // ------------------------------------------------------------------ annuler

    private MediaMoveUndoDto? _lastMove;
    private List<long> _lastMoveRows = new();

    /// <summary>Le dernier geste qui se defait : un deplacement (une suppression est definitive, elle ne se defait pas).</summary>
    public string UndoLabel => _lastMove is not null ? "Annuler le dernier déplacement" : _lastMembership is { } m ? (m.WasAdd ? $"Annuler l'ajout à « {m.Name} »" : $"Annuler le retrait de « {m.Name} »") : "Annuler";

    private bool CanUndoLast() => CanMove && (_lastMove is not null || _lastMembership is not null);

    /// <summary>Ctrl+Z, ou « Annuler » : le dernier deplacement.</summary>
    [RelayCommand(CanExecute = nameof(CanUndoLast))]
    private async Task UndoLast()
    {
        if (_lastMove is null && _lastMembership is not null) { await UndoMembershipAsync(); return; }
        if (_lastMove is not { } undo) return;
        var rows = _lastMoveRows;
        _lastMove = null;
        _lastMoveRows = new List<long>();
        UndoLastCommand.NotifyCanExecuteChanged();
        OnPropertyChanged(nameof(UndoLabel));
        MoveNotice = "";
        MediaMoveResultDto undone;
        try { undone = await _store.UndoMoveAsync(undo); }
        catch (Exception ex) { SetStatus("Annulation impossible : " + ex.Message, true); return; }
        await SearchAsync();
        if (Items.FirstOrDefault(r => rows.Contains(r.Id)) is { } row) { SelectedItem = row; RevealRequested?.Invoke(row); }
        SetStatus((rows.Count == 1 ? "Déplacement annulé : l'élément est de retour" : $"Déplacement annulé : {rows.Count.ToString("N0", MediaBrowserFormat.Fr)} éléments de retour")
            + (undone.SecondaryRemoved switch { 0 => "", 1 => " · 1 catégorie secondaire retirée : la nature remise ne va plus avec elle", var n => $" · {n} catégories secondaires retirées : la nature remise ne va plus avec elles" }), false);
        await RefreshTreeAsync();
    }

    // ------------------------------------------------------------------ dossiers virtuels

    /// <summary>
    /// Cree un dossier a la racine, ou dans <paramref name="parent"/> ; rend sa cible, ou null (saisie refusee : le message est ecrit).
    /// </summary>
    public async Task<MediaMoveTarget?> CreateFolderAsync(string name, MediaMoveTarget? parent = null)
    {
        try
        {
            var folder = await _store.CreateFolderAsync(name, parent is { IsFolder: true } p ? p.Id : null);
            await RefreshTreeAsync();
            SetStatus(parent is { IsFolder: true } where ? $"Dossier « {folder.Name} » créé dans « {where.Name} » : glissez-y des lignes" : $"Dossier « {folder.Name} » créé : glissez-y des lignes", false);
            return new MediaMoveTarget(true, folder.Id, folder.Name);
        }
        catch (Exception ex) when (IsNoAnswer(ex))
        {
            // Sans reponse, le dossier est peut-etre cree : l'arbre relu le dit (jamais un echec que le serveur n'a pas dit).
            string clean = (name ?? "").Trim();
            if (!await RefreshTreeAsync())
            {
                SetStatus($"Le serveur n'a pas répondu : le dossier « {clean} » est peut-être créé. L'arbre n'a pas pu être relu ; vérifiez-le avant de recommencer.", false);
                return null;
            }
            int? parentId = parent is { IsFolder: true } p2 ? p2.Id : null;
            if (Nodes.FirstOrDefault(n => n.IsFolder && n.Parent?.Dto.FolderId == parentId && string.Equals(n.DisplayLabel, clean, StringComparison.OrdinalIgnoreCase)) is { } made)
            {
                SetStatus($"Dossier « {made.DisplayLabel} » créé (le serveur a répondu en retard, l'arbre relu le montre)", false);
                return new MediaMoveTarget(true, made.Dto.FolderId!.Value, made.DisplayLabel);
            }
            // Pas un echec : apres un delai, la demande peut encore attendre au serveur (verrou des dossiers) et aboutir apres cette relecture.
            SetStatus($"Le serveur n'a pas répondu et le dossier « {clean} » n'apparaît pas encore dans l'arbre relu : le serveur l'a peut-être encore en cours, relisez avant de recommencer.", false);
            return null;
        }
        catch (Exception ex) { SetStatus("Dossier non créé : " + ex.Message, true); return null; }
    }

    /// <summary>Pas de reponse du serveur (delai, coupure, mandataire) : l'ecriture a peut-etre abouti.</summary>
    private static bool IsNoAnswer(Exception ex) => ex is HttpRequestException or IOException or TimeoutException or OperationCanceledException
        || ex is Radio.Client.Core.Api.ApiException { Status: System.Net.HttpStatusCode.BadGateway or System.Net.HttpStatusCode.GatewayTimeout }
        || ex is Radio.Client.Core.Api.ApiException { Status: System.Net.HttpStatusCode.ServiceUnavailable, Error: null };

    private bool CanDeleteFolder() => CanMove && ShowsFolder;

    /// <summary>Clic droit sur un dossier : il disparait apres confirmation, ses elements restent en mediatheque.</summary>
    [RelayCommand(CanExecute = nameof(CanDeleteFolder))]
    private async Task DeleteFolder()
    {
        if (CurrentFolder is not { } folder || SelectedNode is not { } node) return;
        string members = node.Count switch { 0 => "Il est vide.", 1 => "L'élément qu'il contient reste dans la médiathèque.", var n => $"Les {n} éléments qu'il contient restent dans la médiathèque." };
        if (Dialogs is { } dlg && !await dlg.ConfirmAsync($"Supprimer le dossier « {folder.Name} » ?", $"{members} Les fichiers ne bougent pas.", "Supprimer le dossier", ConfirmSeverity.Destructive, "Garder le dossier")) return;
        try
        {
            await _store.DeleteFolderAsync(folder.Id);
            SelectedNode = Nodes.FirstOrDefault(n => n.Key == "all") ?? Nodes.FirstOrDefault();
            await RefreshTreeAsync();
            SetStatus($"Dossier « {folder.Name} » supprimé", false);
        }
        catch (Exception ex) { SetStatus("Dossier non supprimé : " + ex.Message, true); }
    }
}
