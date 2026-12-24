using System.Globalization;
using System.Text;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Ordre et chemin des categories et des dossiers de la mediatheque. Le tri sert a retrouver un dossier vite, sur une station migree qui en a plus d'une
/// centaine (complement ADR-0035 du 2026-11-05) : d'abord ce que la station a numerote (« 1 Musique », « 1-1 Musique club », « 2 Habillage », « 10 Archives » :
/// le numero est son ordre a elle, il compte comme un nombre) ; puis les noms par ordre alphabetique (casse et accents ignores, nombres par valeur) ; enfin
/// ce qu'un signe en tete met a part (« _Archives », « &gt;Corbeille » : depots, scripts, poubelles), que le tri d'un explorateur remonterait devant les
/// dossiers de tous les jours. L'arbre se parcourt parents d'abord ; un chemin s'ecrit « Bruitages › Foule ». Sert a l'arbre de la mediatheque, a « Déplacer
/// vers… » et aux listes de choix de categorie (bande AJOUTS, fiche).
/// </summary>
public static class CategoryOrder
{
    /// <summary>Separateur des niveaux d'un chemin de categorie.</summary>
    public const string Separator = " › ";

    /// <summary>L'ordre des dossiers freres : voir la classe. « 1 x » &lt; « 1-1 x » &lt; « 2 x » &lt; « 9 x » &lt; « 10 x » &lt; « Émissions » &lt; « fun » &lt; « _depot ».</summary>
    public static IComparer<string> Natural { get; } = new NaturalComparer();

    /// <summary>
    /// Categories dans l'ordre de l'arbre : chaque parent suivi de ses enfants, freres tries par nom (<see cref="Natural"/>). Une categorie dont le
    /// parent est inconnu se range a la racine ; une boucle de parents ne fait rien perdre (les restes vont a la fin).
    /// </summary>
    public static List<CategoryDto> PreOrder(IEnumerable<CategoryDto> categories)
    {
        var list = categories.ToList();
        var ids = list.Select(c => c.Id).ToHashSet();
        const int Root = int.MinValue;
        var byParent = list.ToLookup(c => c.ParentId is { } p && p != c.Id && ids.Contains(p) ? p : Root);
        var result = new List<CategoryDto>(list.Count);
        var seen = new HashSet<int>();
        void Walk(int parent)
        {
            foreach (var c in byParent[parent].OrderBy(c => c.Name, Natural).ThenBy(c => c.Id))
            {
                if (!seen.Add(c.Id)) continue;
                result.Add(c);
                Walk(c.Id);
            }
        }
        Walk(Root);
        foreach (var c in list) if (seen.Add(c.Id)) result.Add(c);
        return result;
    }

    /// <summary>Chemin d'une categorie depuis la racine (« Bruitages › Foule ») ; le nom seul pour une categorie de premier niveau.</summary>
    public static string Path(CategoryDto category, IReadOnlyDictionary<int, CategoryDto> byId)
    {
        var parts = new List<string> { category.Name };
        var current = category;
        for (int guard = 0; current.ParentId is { } p && p != current.Id && byId.TryGetValue(p, out var parent) && guard < 32; guard++)
        {
            parts.Add(parent.Name);
            current = parent;
        }
        parts.Reverse();
        return string.Join(Separator, parts);
    }

    /// <summary>Chemin d'une categorie retrouvee dans une liste (liste de choix) ; le nom seul si la liste ne contient pas ses parents.</summary>
    public static string Path(CategoryDto category, IEnumerable<CategoryDto> all)
    {
        var byId = new Dictionary<int, CategoryDto>();
        foreach (var c in all) byId.TryAdd(c.Id, c);
        return Path(category, byId);
    }

    /// <summary>Le texte (un chemin replie, sans casse ni accents) contient-il tous les mots du filtre ? « bruit foule » trouve « Bruitages › Foule ».</summary>
    public static bool MatchesFilter(string foldedText, string filter)
    {
        foreach (string word in Fold(filter).Split(' ', StringSplitOptions.RemoveEmptyEntries))
            if (!foldedText.Contains(word, StringComparison.Ordinal)) return false;
        return true;
    }

    /// <summary>Sans casse ni accents, pour comparer et filtrer (« Émissions » -> « EMISSIONS »).</summary>
    public static string Fold(string text)
    {
        var sb = new StringBuilder(text.Length);
        foreach (char c in text) sb.Append(Fold(c));
        return sb.ToString();
    }

    /// <summary>Majuscule sans accent (« é » -> « E »).</summary>
    private static char Fold(char c)
    {
        if (c > 127)
        {
            string d = c.ToString().Normalize(NormalizationForm.FormD);
            if (d.Length > 0 && CharUnicodeInfo.GetUnicodeCategory(d[0]) != UnicodeCategory.NonSpacingMark) c = d[0];
        }
        return char.ToUpperInvariant(c);
    }

    /// <summary>Un nom qui commence par un signe (ni lettre ni chiffre) : la station l'a mis a part.</summary>
    private static bool IsSetAside(string name) => name.Length > 0 && !char.IsLetterOrDigit(name[0]);

    private static string WithoutMark(string name)
    {
        int i = 0;
        while (i < name.Length && !char.IsLetterOrDigit(name[i])) i++;
        return name[i..];
    }

    /// <summary>
    /// Comparaison naturelle : suites de chiffres comparees par valeur, le reste caractere par caractere apres repli (majuscules, sans accents), espaces puis
    /// ponctuation puis chiffres puis lettres ; un nom mis a part (<see cref="IsSetAside"/>) vient apres tous les autres, classe sans son signe. Deterministe
    /// (ne depend pas des reglages regionaux du poste) ; a egalite, l'ordre ordinal departage.
    /// </summary>
    private sealed class NaturalComparer : IComparer<string>
    {
        public int Compare(string? x, string? y)
        {
            if (ReferenceEquals(x, y)) return 0;
            if (x is null) return -1;
            if (y is null) return 1;
            string a = x.Trim(), b = y.Trim();
            bool asideA = IsSetAside(a), asideB = IsSetAside(b);
            if (asideA != asideB) return asideA ? 1 : -1;
            if (asideA) { a = WithoutMark(a); b = WithoutMark(b); }
            int c = CompareNames(a, b);
            return c != 0 ? c : string.CompareOrdinal(x, y);
        }

        private static int CompareNames(string x, string y)
        {
            int i = 0, j = 0;
            while (i < x.Length && j < y.Length)
            {
                char a = x[i], b = y[j];
                if (char.IsAsciiDigit(a) && char.IsAsciiDigit(b))
                {
                    int si = i, sj = j;
                    while (i < x.Length && char.IsAsciiDigit(x[i])) i++;
                    while (j < y.Length && char.IsAsciiDigit(y[j])) j++;
                    var na = x.AsSpan(si, i - si).TrimStart('0');
                    var nb = y.AsSpan(sj, j - sj).TrimStart('0');
                    if (na.Length != nb.Length) return na.Length.CompareTo(nb.Length);
                    int n = na.SequenceCompareTo(nb);
                    if (n != 0) return Math.Sign(n);
                    continue;
                }
                int ra = Rank(a), rb = Rank(b);
                if (ra != rb) return ra.CompareTo(rb);
                char fa = Fold(a), fb = Fold(b);
                if (fa != fb) return fa.CompareTo(fb);
                i++;
                j++;
            }
            return (x.Length - i).CompareTo(y.Length - j);
        }

        /// <summary>0 espace, 1 ponctuation et symboles, 2 chiffre, 3 lettre.</summary>
        private static int Rank(char c) => char.IsWhiteSpace(c) ? 0 : char.IsAsciiDigit(c) ? 2 : char.IsLetter(c) ? 3 : 1;
    }
}
