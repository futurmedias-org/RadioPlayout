using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>Mediatheque vue du poste : arbre, pages, fiche, historique, mise a jour. Implementee par l'API, et en memoire pour la demonstration.</summary>
public interface IMediaStore
{
    Task<MediaTreeDto> TreeAsync(CancellationToken ct = default);
    Task<MediaPageDto> PageAsync(MediaQueryDto query, CancellationToken ct = default);
    Task<MediaDetailDto?> DetailAsync(long mediaItemId, CancellationToken ct = default);
    Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default);
    /// <summary>Role Programmer cote serveur ; leve ApiException 403 sinon.</summary>
    Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default);
    /// <summary>Categories de la station (pour la fiche).</summary>
    Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default);

    // ---- Medatheque « vraie base » (ADR-0035) : ajout, suppression definitive (contrat 1.24, plus de corbeille). Implementations par defaut pour les magasins qui ne
    // le font pas (demo, doubles de test).

    /// <summary>Le magasin sait recevoir des fichiers du poste (serveur relie avec le role Programmer).</summary>
    bool CanUpload => false;
    /// <summary>Supprimer, et remettre en diffusion une fiche hors diffusion : un droit a part d'ajouter ; par defaut, le meme.</summary>
    bool CanDeleteMedia => CanUpload;
    /// <summary>
    /// Le magasin supprime pour de bon (<see cref="DeleteAsync"/> : serveur 1.24 ou plus, demonstration). Faux face a un serveur plus ancien : le poste met alors hors
    /// diffusion par <see cref="DisableAsync"/> (l'ancienne corbeille, reversible) et le dit.
    /// </summary>
    bool DeletesForGood => false;

    /// <summary>Envoie un fichier du poste dans le stockage du serveur, dans la categorie demandee : copie, analyse, fiche. progress = part envoyee (0..1).</summary>
    Task<MediaUploadResultDto> UploadAsync(string localPath, MediaUploadRequest request, IProgress<double>? progress = null, CancellationToken ct = default)
        => throw new NotSupportedException("Ce magasin ne recoit pas de fichiers.");

    /// <summary>
    /// Suppression definitive (contrat 1.24) : sans <see cref="MediaDeleteRequest.Confirmed"/>, l'apercu du serveur (question, refus, heures a venir), rien n'est ecrit ;
    /// confirmee, la fiche et son fichier partent. ArgumentException / ApiException : demande refusee, le message le dit.
    /// </summary>
    Task<MediaDeleteResultDto> DeleteAsync(MediaDeleteRequest request, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne supprime pas.");

    /// <summary>
    /// Met hors diffusion (fiche desactivee, fichier garde) : seulement face a un serveur de moins de 1.24, qui n'a que l'ancienne corbeille. False si introuvable ou
    /// deja hors diffusion.
    /// </summary>
    Task<bool> DisableAsync(long mediaItemId, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne met pas hors diffusion.");

    /// <summary>Remet en diffusion une fiche hors diffusion (ancienne corbeille, migration). False si introuvable ou deja diffusable.</summary>
    Task<bool> RestoreAsync(long mediaItemId, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne remet pas en diffusion.");

    // ---- Ranger sans bouger les fichiers (contrat 1.19) : categorie, dossiers virtuels. Implementations par defaut pour les magasins qui ne le font pas.

    /// <summary>Le magasin sait ranger (serveur relie avec le role Programmer, ou demonstration).</summary>
    bool CanMoveMedia => false;

    /// <summary>Un seul appel, une transaction ; Applied faux : le serveur demande confirmation et n'a rien ecrit.</summary>
    Task<MediaMoveResultDto> MoveAsync(MediaMoveRequest request, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne range pas.");

    /// <summary>Remet l'etat rendu par <see cref="MoveAsync"/>.</summary>
    Task<MediaMoveResultDto> UndoMoveAsync(MediaMoveUndoDto undo, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne range pas.");

    /// <summary>
    /// Cree un dossier virtuel a la racine, ou sous <paramref name="parentId"/> (contrat 1.19). Le nom est unique dans son dossier
    /// parent. ApiException 400 / 409 : nom ou parent refuse, le message le dit.
    /// </summary>
    Task<VirtualFolderDto> CreateFolderAsync(string name, int? parentId = null, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne range pas.");

    /// <summary>Le magasin deplace un dossier virtuel (serveur 1.36) ; faux : le geste est grise, la raison ecrite.</summary>
    bool CanMoveFolders => false;

    /// <summary>
    /// Deplace un dossier virtuel sous <paramref name="parentId"/> (null : a la racine), avec ses sous-dossiers et ses elements (contrat 1.36). Sans
    /// <paramref name="confirmed"/>, Applied faux quand le deplacement change ce que tire une horloge ou une sequence : rien n'est ecrit, la question est a
    /// poser. ApiException 409 : dans lui-meme ou un de ses sous-dossiers, nom deja pris, ecriture refusee ; 400 : parent inconnu ; 404 ecrit : dossier inconnu.
    /// </summary>
    Task<VirtualFolderMoveResultDto> MoveFolderAsync(int folderId, int? parentId, bool confirmed = false, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne déplace pas les dossiers.");

    /// <summary>Supprime un dossier virtuel (l'appartenance, jamais les elements). Faux s'il est inconnu.</summary>
    Task<bool> DeleteFolderAsync(int folderId, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne range pas.");

    // ---- Gerer les categories : creer (contrat 1.14), supprimer (contrat 1.25). Implementations par defaut pour les magasins qui ne le font pas.

    /// <summary>Le magasin cree et supprime des categories (serveur relie avec le droit mediatheque.classer, ou demonstration).</summary>
    bool CanManageCategories => false;

    /// <summary>Cree une categorie a la racine, memes regles que l'administration web. ApiException 400 / 409 (ArgumentException / InvalidOperationException en demonstration) : saisie refusee, le message le dit.</summary>
    Task<CategoryDto> CreateCategoryAsync(CategoryCreateRequest request, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne crée pas de catégorie.");

    /// <summary>
    /// Supprime une categorie vide et inutilisee (contrat 1.25) ; rend la categorie supprimee. Le poste ne la propose que si <see cref="CategoryDto.DeleteBlockers"/> est vide ;
    /// le serveur reverifie : ApiException 409 avec la raison en detail (InvalidOperationException en demonstration), 404 si elle n'existe plus ; NotSupportedException face a un
    /// serveur de moins de 1.25.
    /// </summary>
    Task<CategoryDto> DeleteCategoryAsync(int categoryId, CancellationToken ct = default) => throw new NotSupportedException("Ce magasin ne supprime pas de catégorie.");

    // ---- Categories secondaires (contrat 1.33) : un titre dans plusieurs categories, sans le deplacer. Implementations par defaut pour les magasins qui ne le font pas.

    /// <summary>Le serveur connait les categories secondaires (pages, fiche, POST S/media/categories) ; faux face a un serveur plus ancien : aucun geste, la categorie principale seule.</summary>
    bool HasSecondaryCategories => false;

    /// <summary>Ajoute des elements a une categorie secondaire, ou les en retire ; refus nommes dans la reponse. NotSupportedException face a un serveur trop ancien.</summary>
    Task<MediaCategoryMembershipResultDto> SetSecondaryCategoryAsync(MediaCategoryMembershipRequest request, CancellationToken ct = default)
        => throw new NotSupportedException("Ce magasin ne range pas un titre dans plusieurs catégories.");
}
