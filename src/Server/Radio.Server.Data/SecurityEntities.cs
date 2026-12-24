using System.ComponentModel.DataAnnotations;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>
/// Compte utilisateur de l'API (poste et administration web). Mot de passe hache PBKDF2. Ses droits sont ses regles (<see cref="UserPermissionRow"/>) et <see cref="IsSuperAdmin"/> (ADR-0059). <see cref="Role"/> et
/// <see cref="AllowedStations"/> ne decident plus de rien : ils sont tenus a jour pour un retour arriere de l'image et pour le flux de secours, qui les relisent.
/// </summary>
public sealed class UserRow
{
    public int Id { get; set; }
    [MaxLength(64)] public string Username { get; set; } = "";
    [MaxLength(128)] public string DisplayName { get; set; } = "";
    [MaxLength(256)] public string PasswordHash { get; set; } = "";
    /// <summary>Ancien role deduit des regles : le plus haut entierement couvert (voir LegacyRoles).</summary>
    public UserRole Role { get; set; } = UserRole.Observer;
    public bool IsEnabled { get; set; } = true;
    /// <summary>Stations de cet ancien role, codes separes par des virgules ; vide = toutes ; « - » = aucune (LegacyRoles.NoStation).</summary>
    [MaxLength(512)] public string AllowedStations { get; set; } = "";
    public DateTime CreatedAtUtc { get; set; } = DateTime.UtcNow;
    public DateTime? LastLoginUtc { get; set; }
    /// <summary>Contourne toutes les regles ; seul un super administrateur peut l'accorder. Il en reste toujours au moins un actif (UserService).</summary>
    public bool IsSuperAdmin { get; set; }
    /// <summary>
    /// Empreinte des colonnes <see cref="Role"/> et <see cref="AllowedStations"/> au moment ou les regles ont ete ecrites. Null ou differente : une image plus ancienne a cree ou change ce compte, ses regles sont refaites
    /// depuis ces colonnes (IamAccounts).
    /// </summary>
    [MaxLength(32)] public string? IamStamp { get; set; }
}

/// <summary>
/// Regle d'un compte (ADR-0059) : motif (code exact, « categorie.* » ou « * »), station (vide : toutes), refus ou autorisation. Table a part : une image plus ancienne sur la meme base l'ignore.
/// </summary>
public sealed class UserPermissionRow
{
    public long Id { get; set; }
    public int UserId { get; set; }
    [MaxLength(96)] public string Pattern { get; set; } = "";
    /// <summary>Code de la station ; vide (jamais null, pour que l'unicite s'applique) : toutes les stations.</summary>
    [MaxLength(32)] public string Station { get; set; } = "";
    public bool Deny { get; set; }
}

/// <summary>
/// Double authentification d'un compte (ADR-0056). Table a part : <see cref="UserRow"/> reste lu partout sans jamais transporter le secret, et un processus d'une version
/// precedente sur la meme base (mise a jour glissante) l'ignore. Pas de ligne, ou une ligne sans <see cref="ConfirmedAtUtc"/> : le compte n'a pas d'appli reliee.
/// </summary>
public sealed class UserTotpRow
{
    public int UserId { get; set; }
    /// <summary>Secret chiffre par ServerSecretBox (ADR-0057 : AES-256-GCM, « v1.nonce.tag.chiffre », cle hors de la base) ; jamais en clair en base.</summary>
    [MaxLength(256)] public string SecretProtected { get; set; } = "";
    /// <summary>Enrolement effectif a partir de cette date, apres un premier code valide ; null tant qu'il est en attente.</summary>
    public DateTime? ConfirmedAtUtc { get; set; }
    /// <summary>Dernier pas de temps accepte (anti-rejeu) : un code de ce pas ou d'un pas anterieur est refuse.</summary>
    public long LastStep { get; set; }
    /// <summary>Nonce du jeton de deuxieme etape qui a tire ce secret en attente : seul ce jeton le relit ou le confirme ; null une fois confirme.</summary>
    [MaxLength(32)] public string? EnrollNonce { get; set; }
    public DateTime CreatedAtUtc { get; set; } = DateTime.UtcNow;
}

/// <summary>
/// Session d'un poste (contrat 1.23, complement ADR-0056 du 2026-11-07) : ouverte a chaque connexion, nommee dans les jetons porteurs (« sid »). Elle porte l'instant du dernier code du
/// telephone (redemande a intervalle regulier), le jeton de renouvellement d'une session « Rester connecté » (son empreinte seulement) et sa fin (deconnexion). Table a part, supprimee avec le compte ;
/// un processus d'une version precedente sur la meme base l'ignore.
/// </summary>
public sealed class ApiSessionRow
{
    /// <summary>Identifiant tire au sort (128 bits, base64url), lu dans le jeton porteur.</summary>
    [MaxLength(32)] public string Id { get; set; } = "";
    public int UserId { get; set; }
    /// <summary>Nom du poste annonce a la connexion (audit, page du compte).</summary>
    [MaxLength(128)] public string? ClientName { get; set; }
    public DateTime CreatedAtUtc { get; set; }
    /// <summary>Dernier renouvellement ou derniere reprise.</summary>
    public DateTime LastSeenUtc { get; set; }
    /// <summary>Dernier code du telephone accepte pour cette session ; null : session ouverte sans code (double authentification eteinte a ce moment).</summary>
    public DateTime? SecondFactorAtUtc { get; set; }
    /// <summary>SHA-256 du secret du jeton de renouvellement, en hexadecimal ; null : session sans « Rester connecté ». Le jeton lui-meme n'est jamais garde.</summary>
    [MaxLength(64)] public string? RenewalHash { get; set; }
    /// <summary>Fin du jeton de renouvellement, repoussee a chaque reprise.</summary>
    public DateTime? RenewalExpiresUtc { get; set; }
    /// <summary>Empreinte du mot de passe a l'ouverture : un mot de passe change termine la reprise sans mot de passe.</summary>
    [MaxLength(32)] public string PasswordStamp { get; set; } = "";
    /// <summary>Fin de la session (deconnexion) ; null tant qu'elle vit.</summary>
    public DateTime? EndedAtUtc { get; set; }
}

/// <summary>Code de secours d'un compte (ADR-0056) : seule son empreinte est gardee, jamais le code ; usage unique.</summary>
public sealed class UserRecoveryCodeRow
{
    public int Id { get; set; }
    public int UserId { get; set; }
    /// <summary>SHA-256 de « compte|code normalise », en hexadecimal.</summary>
    [MaxLength(64)] public string CodeHash { get; set; } = "";
    public DateTime? UsedAtUtc { get; set; }
}

/// <summary>Journal d'audit des actions sensibles (connexion, prise forcee, changements de configuration).</summary>
public sealed class AuditRow
{
    public long Id { get; set; }
    public DateTime AtUtc { get; set; } = DateTime.UtcNow;
    [MaxLength(64)] public string User { get; set; } = "";
    [MaxLength(64)] public string Action { get; set; } = "";
    public int? StationId { get; set; }
    [MaxLength(2048)] public string? Details { get; set; }
    [MaxLength(64)] public string? RemoteAddress { get; set; }
    public bool Success { get; set; } = true;
}

/// <summary>Reglage serveur cle / valeur (secret JWT genere au premier demarrage, etc.).</summary>
public sealed class ServerSettingRow
{
    [MaxLength(64)] public string Key { get; set; } = "";
    [MaxLength(2048)] public string Value { get; set; } = "";
    public DateTime UpdatedAtUtc { get; set; } = DateTime.UtcNow;
}
