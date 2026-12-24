using Microsoft.EntityFrameworkCore;
using Pomelo.EntityFrameworkCore.MySql.Query.ExpressionTranslators.Internal;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>
/// Recherche instantanee multi-criteres. Sur MariaDB : index FULLTEXT en mode booleen (prefixes `mot*`) ;
/// sur SQLite (tests) : LIKE sur le texte normalise. Toujours paginee.
/// </summary>
public static class MediaSearch
{
    /// <summary>Les criteres seuls, sans tri ni pagination.</summary>
    private static IQueryable<MediaItem> Filtered(RadioDbContext db, MediaSearchRequest r)
    {
        IQueryable<MediaItem> q = db.MediaItems.AsNoTracking().Where(m => m.StationId == r.StationId);
        var nowUtc = DateTime.UtcNow;
        switch (r.Filter?.ToLowerInvariant())
        {
            case "missing": q = q.Where(m => m.IsMissing); break;
            case "disabled": q = q.Where(m => !m.IsEnabled && !m.IsMissing); break;
            case "trash": q = q.Where(m => !m.IsEnabled); break; // toutes les fiches hors diffusion, fichier present ou non (l'ancienne corbeille, ADR-0035)
            case "expired": q = q.Where(m => m.EndDate != null && m.EndDate < nowUtc); break;
            case "recent": { var since = nowUtc.AddDays(-7); q = q.Where(m => m.AddedAt >= since && !m.IsMissing); break; }
            case "all": break;
            default:
                if (!r.IncludeMissing) q = q.Where(m => !m.IsMissing && m.IsEnabled);
                if (!r.IncludeExpired) q = q.Where(m => (m.StartDate == null || m.StartDate <= nowUtc) && (m.EndDate == null || m.EndDate >= nowUtc));
                break;
        }
        if (r.Kind is { } kind) q = q.Where(m => m.Kind == kind);
        // IncludeSecondary (contrat 1.33) : les titres qui sont aussi dans la categorie ; sans lui, la categorie principale seule (comme avant).
        if (r.CategoryIds is { Count: > 0 } cats)
            q = r.IncludeSecondary
                ? q.Where(m => (m.CategoryId != null && cats.Contains(m.CategoryId.Value)) || m.SecondaryCategories.Any(s => cats.Contains(s.CategoryId)))
                : q.Where(m => m.CategoryId != null && cats.Contains(m.CategoryId.Value));
        else if (r.CategoryId is { } cat)
            q = r.IncludeSecondary ? q.Where(m => m.CategoryId == cat || m.SecondaryCategories.Any(s => s.CategoryId == cat)) : q.Where(m => m.CategoryId == cat);
        if (r.VirtualFolderId is { } vf) q = q.Where(m => m.Folders.Any(f => f.VirtualFolderId == vf));
        if (r.YearFrom is { } yf) q = q.Where(m => m.Year >= yf);
        if (r.YearTo is { } yt) q = q.Where(m => m.Year <= yt);
        if (r.BpmFrom is { } bf) q = q.Where(m => m.Bpm >= bf);
        if (r.BpmTo is { } bt) q = q.Where(m => m.Bpm <= bt);
        if (!string.IsNullOrWhiteSpace(r.Language)) q = q.Where(m => m.Language == r.Language);
        if (!string.IsNullOrWhiteSpace(r.Mood)) q = q.Where(m => m.Mood == r.Mood);

        var tokens = RadioDbContext.NormalizeSearchText(r.Text).Split(' ', StringSplitOptions.RemoveEmptyEntries);
        if (tokens.Length > 0)
        {
            if (db.IsMySql && tokens.All(t => t.Length >= 2))
            {
                // Mode booleen : tous les mots requis, correspondance par prefixe.
                string expr = string.Join(' ', tokens.Select(t => "+" + t + "*"));
                q = q.Where(m => EF.Functions.Match(m.SearchText, expr, MySqlMatchSearchMode.Boolean) > 0);
            }
            else
            {
                foreach (var t in tokens)
                {
                    string pattern = "%" + t + "%";
                    q = q.Where(m => EF.Functions.Like(m.SearchText, pattern));
                }
            }
        }

        return q;
    }

    /// <summary>Criteres, tri et pagination (1 000 lignes au plus).</summary>
    public static IQueryable<MediaItem> Build(RadioDbContext db, MediaSearchRequest r)
    {
        var q = Filtered(db, r);
        var ordered = (r.OrderBy?.ToLowerInvariant(), r.Descending) switch
        {
            ("artist", false) => q.OrderBy(m => m.Artist).ThenBy(m => m.Title),
            ("artist", true) => q.OrderByDescending(m => m.Artist).ThenBy(m => m.Title),
            ("title", false) => q.OrderBy(m => m.Title),
            ("title", true) => q.OrderByDescending(m => m.Title),
            ("year", false) => q.OrderBy(m => m.Year),
            ("year", true) => q.OrderByDescending(m => m.Year),
            ("added", false) => q.OrderBy(m => m.AddedAt),
            ("added", true) => q.OrderByDescending(m => m.AddedAt),
            ("lastplayed", false) => q.OrderBy(m => m.LastPlayedAt),
            ("lastplayed", true) => q.OrderByDescending(m => m.LastPlayedAt),
            ("duration", false) => q.OrderBy(m => m.DurationMs),
            ("duration", true) => q.OrderByDescending(m => m.DurationMs),
            ("album", false) => q.OrderBy(m => m.Album).ThenBy(m => m.Artist).ThenBy(m => m.Title),
            ("album", true) => q.OrderByDescending(m => m.Album).ThenBy(m => m.Artist).ThenBy(m => m.Title),
            ("kind", false) => q.OrderBy(m => m.Kind).ThenBy(m => m.Artist).ThenBy(m => m.Title),
            ("kind", true) => q.OrderByDescending(m => m.Kind).ThenBy(m => m.Artist).ThenBy(m => m.Title),
            _ => q.OrderBy(m => m.Artist).ThenBy(m => m.Title),
        };
        // L'identifiant departage les ex aequo (meme annee, meme artiste et titre) : d'une page a l'autre, aucune ligne ne saute ni ne revient.
        return ordered.ThenBy(m => m.Id).Skip(Math.Max(0, r.Skip)).Take(Math.Clamp(r.Take, 1, 1000));
    }

    public static Task<List<MediaItem>> RunAsync(RadioDbContext db, MediaSearchRequest r, CancellationToken ct = default)
        => Build(db, r).ToListAsync(ct);

    /// <summary>Nombre d'elements qui repondent aux criteres : jamais borne par la taille d'une page.</summary>
    public static Task<int> CountAsync(RadioDbContext db, MediaSearchRequest r, CancellationToken ct = default)
        => Filtered(db, r).CountAsync(ct);

    /// <summary>
    /// Lignes d'une page de liste. Seuls les champs de <see cref="ToDto"/> sortent de la base, jamais la forme d'onde : 11 Ko en moyenne par element, soit
    /// des dizaines de Mo pour rien quand le poste charge une mediatheque de plusieurs milliers de titres sur la base de l'antenne.
    /// </summary>
    public static async Task<List<MediaItemDto>> PageItemsAsync(RadioDbContext db, MediaSearchRequest r, CancellationToken ct = default)
    {
        var rows = await Build(db, r).Select(m => new MediaItem
        {
            Id = m.Id,
            StationId = m.StationId,
            Kind = m.Kind,
            CategoryId = m.CategoryId,
            Title = m.Title,
            Artist = m.Artist,
            Album = m.Album,
            Year = m.Year,
            DurationMs = m.DurationMs,
            LoudnessLufs = m.LoudnessLufs,
            FilePath = m.FilePath,
            IsMissing = m.IsMissing,
            AddedAt = m.AddedAt,
            LastPlayedAt = m.LastPlayedAt,
            PlayCount = m.PlayCount,
            StartDate = m.StartDate,
            EndDate = m.EndDate,
            CueInMs = m.CueInMs,
            AutoCueInMs = m.AutoCueInMs,
            CueOutMs = m.CueOutMs,
            AutoCueOutMs = m.AutoCueOutMs,
            IntroEndMs = m.IntroEndMs,
            Intro2Ms = m.Intro2Ms,
            Intro3Ms = m.Intro3Ms,
            OutroStartMs = m.OutroStartMs,
            AutoOutroStartMs = m.AutoOutroStartMs,
            SegueMs = m.SegueMs,
            AutoSegueMs = m.AutoSegueMs,
            FadeInMs = m.FadeInMs,
            AutoFadeInMs = m.AutoFadeInMs,
            FadeOutMs = m.FadeOutMs,
            GainOverrideDb = m.GainOverrideDb,
            ReplayGainDb = m.ReplayGainDb,
            HookInMs = m.HookInMs,
            AutoHookInMs = m.AutoHookInMs,
            HookFadeMs = m.HookFadeMs,
            HookOutMs = m.HookOutMs,
            AutoHookOutMs = m.AutoHookOutMs,
            LoopInMs = m.LoopInMs,
            LoopOutMs = m.LoopOutMs,
            AnchorMs = m.AnchorMs,
            NoIntro = m.NoIntro,
            NoOutro = m.NoOutro,
            NoSegue = m.NoSegue,
        }).ToListAsync(ct);
        return await WithSecondaryAsync(db, rows.Select(ToDto).ToList(), ct);
    }

    /// <summary>
    /// Les memes lignes avec leurs categories secondaires (contrat 1.33), dans l'ordre de leur ajout : une requete pour toute la liste
    /// (1 000 lignes au plus). Un poste plus ancien ignore le champ.
    /// </summary>
    public static async Task<List<MediaItemDto>> WithSecondaryAsync(RadioDbContext db, IReadOnlyList<MediaItemDto> items, CancellationToken ct = default)
    {
        var ids = items.Select(m => m.Id).ToList();
        var secondary = ids.Count == 0 ? new Dictionary<long, int[]>() : (await db.MediaItemCategories.AsNoTracking().Where(s => ids.Contains(s.MediaItemId))
                .OrderBy(s => s.AddedAt).ThenBy(s => s.CategoryId).Select(s => new { s.MediaItemId, s.CategoryId }).ToListAsync(ct))
            .GroupBy(x => x.MediaItemId).ToDictionary(g => g.Key, g => g.Select(x => x.CategoryId).ToArray());
        return items.Select(m => m with { SecondaryCategoryIds = secondary.GetValueOrDefault(m.Id) ?? Array.Empty<int>() }).ToList();
    }

    public static MediaItemDto ToDto(MediaItem m) => new(
        m.Id, m.StationId, m.Kind, m.CategoryId, m.Title, m.Artist, m.Album, m.Year, m.DurationMs, m.EffectiveCues(),
        m.LoudnessLufs, m.FilePath, m.IsMissing, m.AddedAt, m.LastPlayedAt, m.PlayCount, m.StartDate, m.EndDate);
}
