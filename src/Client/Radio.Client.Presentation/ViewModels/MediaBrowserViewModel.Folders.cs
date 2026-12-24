using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Deplacer un dossier virtuel (contrat 1.36, complement ADR-0035 du 2026-12-01) : glisser un dossier de l'arbre sur un autre dossier, ou
/// sur « Dossiers » pour le mettre a la racine, ou « Déplacer le dossier vers… » (clic droit). Le dossier emporte ses sous-dossiers et ses elements. Memes
/// refus que le serveur, dits avant le geste ; face a un serveur plus ancien, le geste est grise et la raison ecrite.
/// </summary>
public sealed partial class MediaBrowserViewModel
{
    /// <summary>Cle du groupe « Dossiers » de l'arbre : y deposer un dossier le met a la racine.</summary>
    public const string FoldersRootKey = "folders";
    public const string FolderMoveTooOld = "Ce serveur est trop ancien pour déplacer un dossier (contrat 1.36 requis) : mettez-le à jour.";

    /// <summary>Droit de classer et serveur 1.36.</summary>
    public bool CanMoveFolders => CanMove && _store.CanMoveFolders;
    /// <summary>« Déplacer le dossier vers… » se montre sur un dossier quand le compte peut classer ; grise face a un serveur plus ancien.</summary>
    public bool ShowsFolderMove => CanMove && ShowsFolder;
    public bool HasFolderMoveReason => ShowsFolderMove && !_store.CanMoveFolders;
    public string FolderMoveReason => HasFolderMoveReason ? FolderMoveTooOld : "";
    public string MoveFolderLabel => CurrentFolder is { } f ? $"Déplacer le dossier « {f.Name} » vers…" : "";

    /// <summary>Le noeud du dossier choisi dans l'arbre, ou null.</summary>
    public MediaNodeViewModel? CurrentFolderNode => SelectedNode is { IsFolder: true } node ? node : null;

    /// <summary>Dossier parent d'un noeud de dossier (null a la racine).</summary>
    public static int? ParentFolderId(MediaNodeViewModel folder) => folder.Parent?.Dto.FolderId;

    /// <summary>Destination d'un depot de dossier : un dossier (son identifiant) ou « Dossiers » (racine, null) ; faux sinon.</summary>
    public static bool IsFolderDestination(MediaNodeViewModel? node, out int? parentId)
    {
        parentId = node?.Dto.FolderId;
        return node is not null && (node.IsFolder || node.Key == FoldersRootKey);
    }

    private static string PlaceOf(MediaNodeViewModel destination) => destination.IsFolder ? $"« {destination.DisplayLabel} »" : "la racine des dossiers";

    /// <summary>Pourquoi <paramref name="folder"/> ne peut pas aller dans <paramref name="destination"/> ; null : le geste est possible.</summary>
    public string? FolderMoveRefusal(MediaNodeViewModel folder, MediaNodeViewModel? destination)
    {
        if (!CanMove) return MoveDisabledReason;
        if (!_store.CanMoveFolders) return FolderMoveTooOld;
        if (folder.Dto.FolderId is not { } id) return "Seul un dossier se déplace ainsi.";
        if (!IsFolderDestination(destination, out var parentId))
            return "Déposez le dossier sur un autre dossier, ou sur « Dossiers » pour le mettre à la racine.";
        var byFolder = Nodes.Where(n => n.IsFolder).ToDictionary(n => n.Dto.FolderId!.Value);
        if (VirtualFolderMoveRules.IsInsideItself(id, parentId, f => byFolder.TryGetValue(f, out var n) ? ParentFolderId(n) : null))
            return VirtualFolderMoveRules.IntoItself(folder.DisplayLabel);
        if (ParentFolderId(folder) == parentId) return $"Le dossier « {folder.DisplayLabel} » est déjà dans {PlaceOf(destination!)}.";
        if (byFolder.Values.Any(n => n != folder && ParentFolderId(n) == parentId && string.Equals(n.DisplayLabel, folder.DisplayLabel, StringComparison.OrdinalIgnoreCase)))
            return $"Le dossier « {folder.DisplayLabel} » existe déjà dans {PlaceOf(destination!)}.";
        return null;
    }

    /// <summary>Ce que le geste fera, avant qu'il parte.</summary>
    public string FolderMovePreview(MediaNodeViewModel folder, MediaNodeViewModel destination)
        => $"Déplacer le dossier « {folder.DisplayLabel} » dans {PlaceOf(destination)}, avec ses sous-dossiers et ses éléments. Les fichiers ne bougent pas.";

    /// <summary>
    /// Deplace le dossier ; vrai s'il est deplace. Quand le serveur demande confirmation (une horloge ou une sequence tire dans un ancien ou un nouveau
    /// dossier ancetre), la question est posee avant d'ecrire. Un refus est ecrit tel que le serveur le dit. Sans reponse, l'arbre est relu et le
    /// poste dit ce qu'il y voit (deplace, ou pas encore : la demande peut attendre au serveur et aboutir apres la relecture) : jamais un echec que le
    /// serveur n'a pas dit.
    /// </summary>
    public async Task<bool> MoveFolderAsync(MediaNodeViewModel folder, MediaNodeViewModel destination)
    {
        if (FolderMoveRefusal(folder, destination) is { } refusal) { SetStatus(refusal, true); return false; }
        IsFolderDestination(destination, out var parentId);
        string name = folder.DisplayLabel, key = folder.Key, place = PlaceOf(destination);
        int id = folder.Dto.FolderId!.Value;
        try
        {
            var result = await _store.MoveFolderAsync(id, parentId);
            if (!result.Applied)
            {
                if (Dialogs is not { } dlg || !await dlg.ConfirmAsync(result.ConfirmQuestion ?? $"Déplacer le dossier « {name} » ?", result.ConfirmDetail ?? "", "Déplacer le dossier", ConfirmSeverity.Normal, "Annuler"))
                {
                    SetStatus($"Dossier « {name} » laissé à sa place", false);
                    return false;
                }
                result = await _store.MoveFolderAsync(id, parentId, confirmed: true);
                if (!result.Applied)
                {
                    // Le serveur n'a toujours rien ecrit malgre la confirmation : on ne dit jamais « deplace » a sa place.
                    await RefreshTreeAsync();
                    SetStatus($"Dossier « {name} » non déplacé : le serveur ne l'a pas appliqué malgré la confirmation. {result.ConfirmQuestion}".TrimEnd(), true);
                    return false;
                }
            }
        }
        catch (Exception ex) when (IsNoAnswer(ex))
        {
            if (!await RefreshTreeAsync())
            {
                SetStatus($"Le serveur n'a pas répondu : le dossier « {name} » est peut-être déplacé. L'arbre n'a pas pu être relu ; vérifiez-le avant de recommencer.", false);
                return false;
            }
            bool moved = Nodes.FirstOrDefault(n => n.Key == key) is { } now && ParentFolderId(now) == parentId;
            SetStatus(moved ? $"Dossier « {name} » déplacé dans {place} (le serveur a répondu en retard, l'arbre relu le montre)"
                : $"Le serveur n'a pas répondu et le dossier « {name} » n'apparaît pas encore dans {place} dans l'arbre relu : le serveur l'a peut-être encore en cours, relisez avant de recommencer.", false);
            return moved;
        }
        catch (Exception ex) { SetStatus("Dossier non déplacé : " + ex.Message, true); return false; }
        await RefreshTreeAsync(); // l'arbre se rebatit, le noeud choisi est retrouve par sa cle
        SetStatus($"Dossier « {name} » déplacé dans {place}", false);
        return true;
    }

    private void NotifyFolderMove()
    {
        OnPropertyChanged(nameof(ShowsFolderMove));
        OnPropertyChanged(nameof(HasFolderMoveReason));
        OnPropertyChanged(nameof(FolderMoveReason));
        OnPropertyChanged(nameof(MoveFolderLabel));
        OnPropertyChanged(nameof(CurrentFolderNode));
    }
}
