using System.Text.RegularExpressions;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Gerer les categories depuis le poste (complement ADR-0035 du 2026-11-08) : ce que le serveur exige d'une categorie nouvelle, et les phrases
/// qui disent pourquoi une categorie ne peut pas partir (memes mots que <c>MediaAdminService</c> du serveur et son administration web). Le serveur reste juge, il
/// reverifie tout ; le poste s'en sert pour griser « Supprimer la catégorie… » quand l'arbre, plus recent que la liste lue, montre deja des elements dedans, et
/// la demonstration pour repondre comme lui.
/// </summary>
public static class CategoryRules
{
    public const int MaxCodeLength = 32;
    public const int MaxNameLength = 128;
    private static readonly Regex ColorPattern = new("^#[0-9A-Fa-f]{6}$", RegexOptions.CultureInvariant);

    /// <summary>Natures proposees a la creation : toutes, dans l'ordre de la fiche.</summary>
    public static IReadOnlyList<ItemKind> Kinds { get; } = Enum.GetValues<ItemKind>();

    /// <summary>Couleurs proposees d'un clic (une couleur libre « #RRGGBB » reste possible) : une palette neutre, aucune station en particulier.</summary>
    public static IReadOnlyList<string> Swatches { get; } = new[] { "#3B82F6", "#0EA5E9", "#10B981", "#84CC16", "#F59E0B", "#EF4444", "#EC4899", "#8B5CF6", "#64748B" };

    /// <summary>Vrai pour une couleur « #RRGGBB » (espaces autour ignores).</summary>
    public static bool IsColor(string? color) => color is not null && ColorPattern.IsMatch(color.Trim());

    /// <summary>Elements encore ranges dans la categorie (fichiers manquants et fiches hors diffusion compris).</summary>
    public static string HasItems(string code, int count) => $"La catégorie {code} porte encore {count} élément(s) : déplacez-les ou supprimez-les d'abord.";

    /// <summary>Contrat 1.33 : des titres y sont en categorie secondaire ; meme phrase que le serveur.</summary>
    public static string HasSecondaryItems(string code, int count) => $"La catégorie {code} porte encore {count} élément(s) en catégorie secondaire : retirez-les d'abord de cette catégorie.";

    public static string HasChildren(string code) => $"La catégorie {code} a des sous-catégories : supprimez-les d'abord.";

    /// <summary>
    /// Code, nom et couleur nettoyes comme le fait le serveur, ou ArgumentException avec ses phrases (demonstration). Le doublon de code (casse ignoree) est verifie
    /// par l'appelant, qui connait les categories de la station : InvalidOperationException « La catégorie X existe déjà pour cette station. ».
    /// </summary>
    public static (string Code, string Name, string? Color) Clean(CategoryCreateRequest request)
    {
        string code = (request.Code ?? "").Trim();
        if (code.Length == 0) throw new ArgumentException("Code de catégorie obligatoire.");
        if (code.Length > MaxCodeLength) throw new ArgumentException($"Code de catégorie : {MaxCodeLength} caractères au plus.");
        string name = string.IsNullOrWhiteSpace(request.Name) ? code : request.Name.Trim();
        if (name.Length > MaxNameLength) throw new ArgumentException($"Nom de catégorie : {MaxNameLength} caractères au plus.");
        string? color = null;
        if (!string.IsNullOrWhiteSpace(request.Color))
        {
            if (!IsColor(request.Color)) throw new ArgumentException("Couleur : format #RRGGBB attendu (ex. #6C9CFF).");
            color = request.Color.Trim().ToUpperInvariant();
        }
        if (!Enum.IsDefined(request.Kind)) throw new ArgumentException("Nature inconnue.");
        return (code, name, color);
    }

    public static string Duplicate(string code) => $"La catégorie {code} existe déjà pour cette station.";
}
