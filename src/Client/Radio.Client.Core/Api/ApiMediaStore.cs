using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>Mediatheque par l'API : arbre, pages, fiche, historique, mise a jour (403 si le role ne suffit pas).</summary>
public sealed class ApiMediaStore : IMediaStore
{
    private readonly ApiClient _api;
    private readonly string _code;
    private string Base => $"/api/stations/{_code}";

    public ApiMediaStore(ApiClient api, string stationCode) { _api = api; _code = stationCode; }

    public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => _api.GetAsync<MediaTreeDto>(Base + "/media/tree", ct);

    public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default)
    {
        var p = new List<string>();
        if (!string.IsNullOrWhiteSpace(q.Text)) p.Add("q=" + Uri.EscapeDataString(q.Text));
        if (q.Kind is { } k) p.Add("kind=" + k);
        if (q.CategoryId is { } c) p.Add("category=" + c);
        if (q.FolderId is { } f) p.Add("folder=" + f);
        if (!string.IsNullOrEmpty(q.Filter)) p.Add("filter=" + Uri.EscapeDataString(q.Filter));
        if (!string.IsNullOrEmpty(q.OrderBy)) p.Add("orderBy=" + Uri.EscapeDataString(q.OrderBy));
        if (q.Descending) p.Add("desc=true");
        if (q.IncludeSecondary) p.Add("secondary=true"); // contrat 1.33 : un serveur plus ancien ignore le parametre
        p.Add("skip=" + q.Skip);
        p.Add("take=" + q.Take);
        return _api.GetAsync<MediaPageDto>(Base + "/media/page?" + string.Join('&', p), ct);
    }

    public async Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default)
    {
        try { return await _api.GetAsync<MediaDetailDto>($"/api/media/{id}/detail", ct); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound) { return null; }
    }

    public async Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default)
    {
        try { return await _api.GetAsync<MediaHistoryDto>($"/api/media/{id}/history?take={take}", ct); }
        catch (ApiException ex) when (ex.Status == System.Net.HttpStatusCode.NotFound) { return null; }
    }

    public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest request, CancellationToken ct = default) => _api.PutAsync<MediaDetailDto>($"/api/media/{id}", request, ct);

    public async Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => await _api.GetAsync<List<CategoryDto>>(Base + "/categories", ct);

    // ---- ADR-0035 : ajout depuis le poste, suppression definitive (contrat 1.24) ----

    /// <summary>Le compte connecte peut ajouter des sons sur cette station (le serveur le verifie de toute facon : 403).</summary>
    public bool CanUpload => _api.User?.Access().Can(Perm.MediathequeAjouter, _code) == true;

    /// <summary>Le compte connecte peut supprimer, et remettre en diffusion une fiche hors diffusion.</summary>
    public bool CanDeleteMedia => _api.User?.Access().Can(Perm.MediathequeSupprimer, _code) == true;

    /// <summary>Le serveur connait POST S/media/delete (contrat 1.24) ; plus ancien, il n'a que l'ancienne corbeille (DELETE S/media/{id}, reversible).</summary>
    public bool DeletesForGood => _api.ServerContractMinor >= MediaDeleteRules.FirstContractMinor;

    /// <summary>Envoie le fichier local en flux (corps brut) ; le nom et la taille manquants sont pris sur le fichier. progress = part envoyee (0..1).</summary>
    public async Task<MediaUploadResultDto> UploadAsync(string localPath, MediaUploadRequest request, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        var fi = new FileInfo(localPath);
        if (!fi.Exists) throw new FileNotFoundException("Fichier introuvable sur le poste", localPath);
        string fileName = string.IsNullOrWhiteSpace(request.FileName) ? fi.Name : request.FileName;
        long length = request.Length > 0 ? request.Length : fi.Length;
        var p = new List<string>
        {
            "categoryId=" + request.CategoryId,
            "fileName=" + Uri.EscapeDataString(fileName),
            "length=" + length,
            "keepFileTags=" + (request.KeepFileTags ? "true" : "false"),
        };
        if (!string.IsNullOrWhiteSpace(request.Title)) p.Add("title=" + Uri.EscapeDataString(request.Title));
        if (request.Artist is not null) p.Add("artist=" + Uri.EscapeDataString(request.Artist));
        await using var stream = new FileStream(localPath, FileMode.Open, FileAccess.Read, FileShare.Read, 1 << 16, FileOptions.Asynchronous | FileOptions.SequentialScan);
        return await _api.PostStreamAsync<MediaUploadResultDto>(Base + "/media/upload?" + string.Join('&', p), stream, length, progress, ct: ct);
    }

    /// <summary>Apercu (non confirme) ou suppression definitive (confirmee), en un seul appel quel que soit le nombre d'elements.</summary>
    public Task<MediaDeleteResultDto> DeleteAsync(MediaDeleteRequest request, CancellationToken ct = default)
    {
        if (!DeletesForGood) throw new NotSupportedException("ce serveur est trop ancien pour supprimer (contrat 1.24 requis) : mettez-le à jour.");
        return _api.PostAsync<MediaDeleteResultDto>(Base + "/media/delete", request, ct);
    }

    /// <summary>Ancienne corbeille d'un serveur de moins de 1.24 : la fiche passe hors diffusion, le fichier reste. Jamais appelee face a un serveur 1.24.</summary>
    public Task<bool> DisableAsync(long mediaItemId, CancellationToken ct = default) => _api.DeleteAsync<bool>($"{Base}/media/{mediaItemId}", ct);

    public Task<bool> RestoreAsync(long mediaItemId, CancellationToken ct = default) => _api.PostAsync<bool>($"{Base}/media/{mediaItemId}/restore", new EmptyBody(), ct);

    // ---- Contrat 1.19 : ranger sans bouger les fichiers ----

    /// <summary>Message d'un serveur anterieur au contrat 1.19 : il ne connait pas ces routes (404 sans corps).</summary>
    public const string ServerTooOld = "ce serveur est trop ancien pour ranger la médiathèque (contrat 1.19 requis) : mettez-le à jour.";

    public bool CanMoveMedia => _api.User?.Access().Can(Perm.MediathequeClasser, _code) == true;

    public Task<MediaMoveResultDto> MoveAsync(MediaMoveRequest request, CancellationToken ct = default) => OrTooOld(() => _api.PostAsync<MediaMoveResultDto>(Base + "/media/move", request, ct));

    public Task<MediaMoveResultDto> UndoMoveAsync(MediaMoveUndoDto undo, CancellationToken ct = default) => OrTooOld(() => _api.PostAsync<MediaMoveResultDto>(Base + "/media/move/undo", undo, ct));

    /// <summary>Le parent fait partie du contrat 1.19, comme la route : un serveur qui sait creer un dossier sait le creer dans un autre.</summary>
    public Task<VirtualFolderDto> CreateFolderAsync(string name, int? parentId = null, CancellationToken ct = default)
        => OrTooOld(() => _api.PostAsync<VirtualFolderDto>(Base + "/media/folders", new VirtualFolderCreateRequest(name, parentId), ct));

    /// <summary>Message d'un serveur anterieur au contrat 1.36 : il ne deplace pas les dossiers.</summary>
    public const string FolderMoveTooOld = "ce serveur est trop ancien pour déplacer un dossier (contrat 1.36 requis) : mettez-le à jour.";

    /// <summary>Droit de classer et serveur 1.36.</summary>
    public bool CanMoveFolders => CanMoveMedia && _api.ServerContractMinor >= VirtualFolderMoveRules.FirstContractMinor;

    public Task<VirtualFolderMoveResultDto> MoveFolderAsync(int folderId, int? parentId, bool confirmed = false, CancellationToken ct = default)
    {
        if (_api.ServerContractMinor < VirtualFolderMoveRules.FirstContractMinor) throw new NotSupportedException(FolderMoveTooOld);
        return OrTooOld(() => _api.PostAsync<VirtualFolderMoveResultDto>($"{Base}/media/folders/{folderId}/move", new VirtualFolderMoveRequest(parentId, confirmed), ct), FolderMoveTooOld);
    }

    public Task<bool> DeleteFolderAsync(int folderId, CancellationToken ct = default) => OrTooOld(() => _api.DeleteAsync<bool>($"{Base}/media/folders/{folderId}", ct));

    private static async Task<T> OrTooOld<T>(Func<Task<T>> call, string tooOld = ServerTooOld)
    {
        // Une route inconnue repond sans corps ; une erreur du serveur porte son message (station ou categorie inconnue, nom refuse).
        try { return await call(); }
        catch (ApiException ex) when (ex.Status is System.Net.HttpStatusCode.NotFound or System.Net.HttpStatusCode.MethodNotAllowed && ex.Error is null) { throw new NotSupportedException(tooOld, ex); }
    }

    // ---- gerer les categories (creation : contrat 1.14 ; suppression : contrat 1.25) ----

    /// <summary>Premier contrat ou le serveur supprime une categorie (DELETE S/categories/{id}) et remplit <see cref="CategoryDto.DeleteBlockers"/>.</summary>
    public const int CategoryDeleteContractMinor = 25;
    public const string CategoryCreateTooOld = "ce serveur est trop ancien pour créer une catégorie (contrat 1.14 requis) : mettez-le à jour.";
    public const string CategoryDeleteTooOld = "ce serveur est trop ancien pour supprimer une catégorie (contrat 1.25 requis) : mettez-le à jour.";

    /// <summary>Le compte connecte peut creer et supprimer des categories sur cette station (le serveur le verifie de toute facon : 403).</summary>
    public bool CanManageCategories => _api.User?.Access().Can(Perm.MediathequeClasser, _code) == true;

    public Task<CategoryDto> CreateCategoryAsync(CategoryCreateRequest request, CancellationToken ct = default)
        => OrTooOld(() => _api.PostAsync<CategoryDto>(Base + "/categories", request, ct), CategoryCreateTooOld);

    /// <summary>Jamais appelee face a un serveur de moins de 1.25 : il ne connait pas la route, et un 404 sans corps ne dirait pas pourquoi.</summary>
    public Task<CategoryDto> DeleteCategoryAsync(int categoryId, CancellationToken ct = default)
    {
        if (_api.ServerContractMinor < CategoryDeleteContractMinor) throw new NotSupportedException(CategoryDeleteTooOld);
        return _api.DeleteAsync<CategoryDto>($"{Base}/categories/{categoryId}", ct);
    }

    // ---- categories secondaires (contrat 1.33) ----

    public const string SecondaryTooOld = "ce serveur est trop ancien pour ranger un titre dans plusieurs catégories (contrat 1.33 requis) : mettez-le à jour.";

    public bool HasSecondaryCategories => _api.ServerContractMinor >= MediaCategoryRules.FirstContractMinor;

    /// <summary>Jamais appelee face a un serveur plus ancien (les gestes sont masques) ; si elle l'etait, le 404 sans corps devient « trop ancien ».</summary>
    public Task<MediaCategoryMembershipResultDto> SetSecondaryCategoryAsync(MediaCategoryMembershipRequest request, CancellationToken ct = default)
    {
        if (!HasSecondaryCategories) throw new NotSupportedException(SecondaryTooOld);
        return OrTooOld(() => _api.PostAsync<MediaCategoryMembershipResultDto>(Base + "/media/categories", request, ct), SecondaryTooOld);
    }
}
