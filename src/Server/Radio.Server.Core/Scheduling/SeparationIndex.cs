namespace Radio.Server.Core.Scheduling;

/// <summary>
/// Historique des passages (diffuses ou planifies) par cle : element, titre, artiste, album.
/// Repond a « y a-t-il un passage de cette cle a moins de X de cet instant ? » dans les deux sens (avant et apres),
/// ce qui permet de regenerer une heure au milieu d'un log deja planifie.
/// </summary>
public sealed class SeparationIndex
{
    private readonly Dictionary<string, List<DateTime>> _byKey = new(StringComparer.Ordinal);

    public int Count => _byKey.Values.Sum(l => l.Count);

    public void Add(string key, DateTime atUtc)
    {
        if (string.IsNullOrEmpty(key)) return;
        if (!_byKey.TryGetValue(key, out var list)) _byKey[key] = list = new List<DateTime>();
        int i = list.BinarySearch(atUtc);
        list.Insert(i < 0 ? ~i : i, atUtc);
    }

    public bool Remove(string key, DateTime atUtc)
    {
        if (string.IsNullOrEmpty(key) || !_byKey.TryGetValue(key, out var list)) return false;
        int i = list.BinarySearch(atUtc);
        if (i < 0) return false;
        list.RemoveAt(i);
        return true;
    }

    /// <summary>Distance au passage le plus proche (avant ou apres), null si aucun.</summary>
    public TimeSpan? NearestDistance(string key, DateTime atUtc)
    {
        if (string.IsNullOrEmpty(key) || !_byKey.TryGetValue(key, out var list) || list.Count == 0) return null;
        int i = list.BinarySearch(atUtc);
        if (i >= 0) return TimeSpan.Zero;
        i = ~i;
        TimeSpan? best = null;
        if (i < list.Count) best = list[i] - atUtc;
        if (i > 0)
        {
            var before = atUtc - list[i - 1];
            if (best is null || before < best) best = before;
        }
        return best;
    }

    /// <summary>
    /// Ecart signe au passage le plus proche : negatif = passe avant l'instant (« il y a »), positif = deja programme apres
    /// (« plus tard »), zero = au meme instant ; null si aucun. Meme choix que <see cref="NearestDistance"/>, avec le sens.
    /// </summary>
    public TimeSpan? NearestOffset(string key, DateTime atUtc)
    {
        if (string.IsNullOrEmpty(key) || !_byKey.TryGetValue(key, out var list) || list.Count == 0) return null;
        int i = list.BinarySearch(atUtc);
        if (i >= 0) return TimeSpan.Zero;
        i = ~i;
        TimeSpan? best = null;
        if (i < list.Count) best = list[i] - atUtc;
        if (i > 0)
        {
            var before = atUtc - list[i - 1];
            if (best is null || before < best.Value) best = -before;
        }
        return best;
    }

    public bool HasWithin(string key, DateTime atUtc, TimeSpan window)
        => window > TimeSpan.Zero && NearestDistance(key, atUtc) is { } d && d < window;

    // --- Cles ---
    public static string ItemKey(long id) => "i:" + id;
    public static string TitleKey(string titleKey) => "t:" + titleKey;
    public static string ArtistKey(string artistKey) => string.IsNullOrEmpty(artistKey) ? "" : "a:" + artistKey;
    public static string AlbumKey(string albumKey) => string.IsNullOrEmpty(albumKey) ? "" : "l:" + albumKey;

    /// <summary>Enregistre un passage d'un candidat sous toutes ses cles.</summary>
    public void Record(Candidate c, DateTime atUtc)
    {
        Add(ItemKey(c.Id), atUtc);
        Add(TitleKey(c.TitleKey), atUtc);
        Add(ArtistKey(c.ArtistKey), atUtc);
        Add(AlbumKey(c.AlbumKey), atUtc);
    }

    public void Forget(Candidate c, DateTime atUtc)
    {
        Remove(ItemKey(c.Id), atUtc);
        Remove(TitleKey(c.TitleKey), atUtc);
        Remove(ArtistKey(c.ArtistKey), atUtc);
        Remove(AlbumKey(c.AlbumKey), atUtc);
    }
}
