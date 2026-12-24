namespace Radio.Client.Core;

/// <summary>
/// Ordre des stations voulu sur un poste (<see cref="ClientConfig.StationOrder"/>), par code de station, sans regard a la casse. Regles :
/// <list type="bullet">
/// <item>les stations dont le code est dans l'ordre du poste viennent d'abord, dans cet ordre ;</item>
/// <item>une station inconnue (ajoutee au compte depuis, ou jamais rangee) vient ensuite, dans l'ordre du serveur ;</item>
/// <item>un code de l'ordre qui n'est plus dans la liste (station retiree du compte, autre compte sur ce poste) ne compte pas, mais reste garde : la station retrouve
/// sa place si elle revient.</item>
/// </list>
/// </summary>
public static class StationOrdering
{
    /// <summary>Codes gardes au plus : un poste partage par beaucoup de comptes ne fait pas grossir son fichier sans fin.</summary>
    public const int MaxCodes = 200;

    /// <summary>Les stations dans l'ordre du poste, puis les inconnues dans l'ordre du serveur.</summary>
    public static List<T> Sort<T>(IEnumerable<T> stations, Func<T, string> code, IReadOnlyList<string>? preferred)
    {
        var list = stations.ToList();
        if (preferred is null || preferred.Count == 0) return list;
        var rank = new Dictionary<string, int>(StringComparer.OrdinalIgnoreCase);
        for (int i = 0; i < preferred.Count; i++) rank.TryAdd(preferred[i], i);
        // Tri stable : a rang egal (inconnues), l'ordre du serveur.
        return list.Select((s, i) => (Station: s, Server: i, Rank: rank.TryGetValue(code(s), out int r) ? r : int.MaxValue))
            .OrderBy(x => x.Rank).ThenBy(x => x.Server).Select(x => x.Station).ToList();
    }

    /// <summary>
    /// Nouvel ordre du poste apres un rangement : les codes affiches, dans leur nouvel ordre, puis ceux de l'ancien ordre qui ne sont pas affiches (stations absentes de
    /// ce compte), dans l'ordre ou ils etaient.
    /// </summary>
    public static List<string> Merge(IEnumerable<string> shown, IReadOnlyList<string>? previous)
    {
        var result = Clean(shown);
        var seen = new HashSet<string>(result, StringComparer.OrdinalIgnoreCase);
        if (previous is not null)
            foreach (var code in previous)
                if (!string.IsNullOrWhiteSpace(code) && seen.Add(code.Trim())) result.Add(code.Trim());
        return result.Count > MaxCodes ? result.GetRange(0, MaxCodes) : result;
    }

    /// <summary>Codes lus d'un fichier : sans vide ni doublon (le premier compte), bornes a <see cref="MaxCodes"/>.</summary>
    public static List<string> Clean(IEnumerable<string>? codes)
    {
        var result = new List<string>();
        if (codes is null) return result;
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var raw in codes)
        {
            if (string.IsNullOrWhiteSpace(raw)) continue;
            string code = raw.Trim();
            if (seen.Add(code)) result.Add(code);
            if (result.Count == MaxCodes) break;
        }
        return result;
    }
}
