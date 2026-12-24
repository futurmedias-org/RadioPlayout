using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Comptes du serveur vus du poste (Parametres > Comptes, role administrateur) : liste, creation / modification (upsert : le serveur
/// cree ou met a jour selon l'identifiant), suppression. Implemente par l'API et en memoire pour la demonstration. Toute erreur sort en
/// <see cref="UserAdminException"/> avec un message francais pret a afficher ; le mot de passe n'est jamais conserve ni journalise.
/// </summary>
public interface IUserAdminStore
{
    Task<IReadOnlyList<UserDto>> ListAsync(CancellationToken ct = default);

    /// <summary>Cree le compte s'il n'existe pas (mot de passe obligatoire), le met a jour sinon (mot de passe vide = inchange).</summary>
    Task<UserDto> UpsertAsync(UserUpsertRequest request, CancellationToken ct = default);

    /// <summary>Vrai si le compte existait ; leve (409 cote serveur) pour son propre compte ou le dernier administrateur actif.</summary>
    Task<bool> DeleteAsync(string username, CancellationToken ct = default);
}

/// <summary>Erreur de gestion des comptes : message francais complet, code HTTP quand il vient du serveur.</summary>
public sealed class UserAdminException : Exception
{
    public UserAdminException(string message, Exception? inner = null, int? status = null) : base(message, inner) => Status = status;
    public int? Status { get; }
}

/// <summary>
/// Regles de gestion des comptes partagees par le formulaire du poste, le magasin de demonstration et les tests : elles reprennent celles
/// du serveur (mot de passe de 8 caracteres minimum, dernier administrateur actif intouchable, jamais son propre compte) et ajoutent la
/// forme de l'identifiant exigee a la creation depuis le poste.
/// </summary>
public static partial class UserAdminRules
{
    public const int UsernameMinLength = 3;
    public const int UsernameMaxLength = 32;
    public const int PasswordMinLength = 8;
    public const int GeneratedPasswordLength = 12;

    [GeneratedRegex("^[A-Za-z0-9._-]+$")]
    private static partial Regex UsernameShape();

    /// <summary>Erreur de forme de l'identifiant (null si valide) : 3 a 32 caracteres, lettres, chiffres, point, tiret, soulignement.</summary>
    public static string? UsernameError(string? username)
    {
        string u = (username ?? "").Trim();
        if (u.Length == 0) return "Identifiant obligatoire.";
        if (u.Length < UsernameMinLength || u.Length > UsernameMaxLength) return $"Identifiant de {UsernameMinLength} à {UsernameMaxLength} caractères.";
        if (!UsernameShape().IsMatch(u)) return "Identifiant : lettres, chiffres, point, tiret ou soulignement uniquement (pas d'espace ni d'accent).";
        return null;
    }

    /// <summary>Erreur de mot de passe (null si valide) ; required = creation ou reinitialisation.</summary>
    public static string? PasswordError(string? password, bool required)
    {
        if (string.IsNullOrEmpty(password)) return required ? "Mot de passe obligatoire (8 caractères minimum) : saisissez-le ou cliquez sur Générer." : null;
        if (password.Length < PasswordMinLength) return $"Mot de passe de {PasswordMinLength} caractères minimum.";
        return null;
    }

    public static bool SameUser(string? a, string? b) => string.Equals(a?.Trim(), b?.Trim(), StringComparison.OrdinalIgnoreCase);

    public static bool UsernameTaken(IEnumerable<UserDto> users, string username) => users.Any(u => SameUser(u.Username, username));

    /// <summary>Vrai si le compte est le seul administrateur actif : le desactiver, le retrograder ou le supprimer bloquerait toute administration.</summary>
    public static bool IsLastEnabledAdmin(IEnumerable<UserDto> users, UserDto user)
        => user.IsEnabled && user.Role == UserRole.Admin && users.Count(u => u.IsEnabled && u.Role == UserRole.Admin) <= 1;

    /// <summary>
    /// Mot de passe lisible a l'ecran et au telephone : lettres et chiffres sans les caracteres ambigus (0/O, 1/l/I), 12 caracteres
    /// (environ 69 bits), tire du generateur cryptographique.
    /// </summary>
    public static string GeneratePassword(int length = GeneratedPasswordLength)
    {
        const string alphabet = "abcdefghjkmnpqrstuvwxyzABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        var sb = new StringBuilder(length);
        for (int i = 0; i < length; i++) sb.Append(alphabet[RandomNumberGenerator.GetInt32(alphabet.Length)]);
        return sb.ToString();
    }

    /// <summary>Codes de stations normalises comme le serveur (majuscules, sans vide) ; vide = toutes les stations.</summary>
    public static IReadOnlyList<string> NormalizeStations(IEnumerable<string>? codes)
        => codes is null ? Array.Empty<string>() : codes.Select(c => c.Trim().ToUpperInvariant()).Where(c => c.Length > 0).Distinct().ToList();
}
