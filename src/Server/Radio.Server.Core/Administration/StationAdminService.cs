using System.Text.RegularExpressions;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Data;

namespace Radio.Server.Core.Administration;

/// <summary>
/// Signal en memoire du processus : une station vient d'etre creee, modifiee (nom, fuseau, activation) ou supprimee par ce processus
/// (administration web, API, ligne de commande lancee ici). Le gestionnaire multi-stations (ADR-0049) s'y abonne pour reagir tout de suite ; ce
/// qui vient d'un autre processus est vu par sa relecture periodique de la table des stations.
/// </summary>
public static class StationChanges
{
    public static event Action<string>? Changed;

    public static void Raise(string stationCode)
    {
        try { Changed?.Invoke(stationCode); }
        catch (Exception) { }
    }
}

/// <summary>Une station vue de l'administration : identite, fuseau d'antenne, etat, taille de la mediatheque.</summary>
public sealed record StationInfo(int Id, string Code, string Name, string TimeZone, bool IsEnabled, DateTime CreatedAtUtc, int MediaCount);

/// <summary>
/// Stations du serveur : creation, nom, fuseau, activation. Partage par la ligne de commande (<c>station add</c>) et l'administration web
/// (ADR-0044), pour que les deux appliquent les memes regles. Le code d'une station ne change jamais une fois cree : il nomme les reglages en
/// base (« logger.retentionDays:CODE »), les dossiers (presets Stereo Tool, piges) et les stations autorisees des comptes.
/// Erreurs : ArgumentException (saisie invalide), InvalidOperationException (station deja presente, inconnue).
/// </summary>
public sealed class StationAdminService
{
    public const int MaxCodeLength = 32;
    public const int MaxNameLength = 128;
    private static readonly Regex CodePattern = new("^[A-Za-z0-9][A-Za-z0-9_-]{0,31}$", RegexOptions.CultureInvariant);

    /// <summary>Fuseaux proposes par l'administration web (saisie libre acceptee : tout identifiant IANA connu du systeme).</summary>
    public static readonly IReadOnlyList<string> SuggestedTimeZones = new[]
    {
        "Europe/Paris", "Europe/Brussels", "Europe/Luxembourg", "Europe/Zurich", "Europe/Monaco", "Europe/London", "Europe/Madrid", "Europe/Rome",
        "Europe/Berlin", "America/Montreal", "America/Toronto", "America/Martinique", "America/Guadeloupe", "America/Cayenne", "Indian/Reunion",
        "Indian/Mayotte", "Pacific/Noumea", "Pacific/Tahiti", "Africa/Abidjan", "Africa/Dakar", "Africa/Casablanca", "Africa/Tunis", "UTC",
    };

    private readonly Func<RadioDbContext> _db;

    public StationAdminService(Func<RadioDbContext> db) => _db = db;

    public async Task<List<StationInfo>> ListAsync(CancellationToken ct = default)
    {
        using var db = _db();
        var stations = await db.Stations.AsNoTracking().OrderBy(s => s.Code).ToListAsync(ct);
        var counts = await db.MediaItems.AsNoTracking().Where(m => !m.IsMissing).GroupBy(m => m.StationId).Select(g => new { g.Key, Count = g.Count() }).ToListAsync(ct);
        return stations.Select(s => ToInfo(s, counts.FirstOrDefault(c => c.Key == s.Id)?.Count ?? 0)).ToList();
    }

    /// <summary>Station par code (casse ignoree) ; null si inconnue.</summary>
    public async Task<StationInfo?> GetAsync(string code, CancellationToken ct = default)
        => (await ListAsync(ct)).FirstOrDefault(s => s.Code.Equals(code?.Trim(), StringComparison.OrdinalIgnoreCase));

    /// <summary>
    /// Cree une station. <paramref name="timeZone"/> null ou vide : <see cref="DefaultTimeZone"/>. <paramref name="ifMissing"/> (initialisation
    /// d'un conteneur) : une station deja presente n'est pas une erreur, elle est rendue telle quelle sans rien modifier (Created = faux).
    /// </summary>
    public async Task<(StationInfo Station, bool Created)> CreateAsync(string code, string? name, string? timeZone, bool ifMissing = false, CancellationToken ct = default)
    {
        code = (code ?? "").Trim();
        var existing = await GetAsync(code, ct);
        if (existing is not null)
        {
            if (ifMissing) return (existing, false);
            throw new InvalidOperationException($"La station {existing.Code} existe déjà.");
        }
        if (CodeError(code) is { } codeError) throw new ArgumentException(codeError);
        string cleanName = CleanName(name, code);
        string tz = string.IsNullOrWhiteSpace(timeZone) ? DefaultTimeZone() : timeZone.Trim();
        if (TimeZoneError(tz) is { } tzError) throw new ArgumentException(tzError);
        using var db = _db();
        var st = new Station { Code = code, Name = cleanName, TimeZone = tz };
        db.Stations.Add(st);
        await db.SaveChangesAsync(ct);
        StationChanges.Raise(st.Code);
        return (ToInfo(st, 0), true);
    }

    /// <summary>Nom, fuseau et activation d'une station existante (le code ne change pas).</summary>
    public async Task<StationInfo> UpdateAsync(string code, string? name, string timeZone, bool isEnabled, CancellationToken ct = default)
    {
        string tz = (timeZone ?? "").Trim();
        if (TimeZoneError(tz) is { } tzError) throw new ArgumentException(tzError);
        using var db = _db();
        var list = await db.Stations.ToListAsync(ct);
        var st = list.FirstOrDefault(s => s.Code.Equals(code?.Trim(), StringComparison.OrdinalIgnoreCase))
            ?? throw new InvalidOperationException($"Station inconnue : {code}");
        st.Name = CleanName(name, st.Code);
        st.TimeZone = tz;
        st.IsEnabled = isEnabled;
        await db.SaveChangesAsync(ct);
        StationChanges.Raise(st.Code);
        int count = await db.MediaItems.CountAsync(m => m.StationId == st.Id && !m.IsMissing, ct);
        return ToInfo(st, count);
    }

    /// <summary>Modification partielle (API, contrat 1.15) : un champ null reste tel quel.</summary>
    public async Task<StationInfo> PatchAsync(string code, string? name, string? timeZone, bool? isEnabled, CancellationToken ct = default)
    {
        var current = await GetAsync(code, ct) ?? throw new InvalidOperationException($"Station inconnue : {code}");
        return await UpdateAsync(current.Code, name ?? current.Name, timeZone ?? current.TimeZone, isEnabled ?? current.IsEnabled, ct);
    }

    /// <summary>
    /// Supprime une station et toutes ses donnees en base (mediatheque indexee, programmation, log, playlist, as-run, incidents, evenements,
    /// encodeurs, reglages « …:CODE », versions de synchronisation), dans une transaction. Les fichiers sur le disque (audio, piges,
    /// voice tracks, presets Stereo Tool) ne sont jamais effaces : seule la base les oublie. L'audit garde ses lignes (historique).
    /// Refusee tant que le verrou d'antenne de la station est tenu (serveur ou studio) : l'antenne doit etre arretee d'abord
    /// (le gestionnaire multi-stations l'arrete lui-meme avant d'appeler cette methode, ADR-0049).
    /// </summary>
    public async Task<StationInfo> DeleteAsync(string code, CancellationToken ct = default)
    {
        var info = await GetAsync(code, ct) ?? throw new InvalidOperationException($"Station inconnue : {code}");
        int id = info.Id;
        string stationCode = info.Code;
        using var db = _db();
        var airLock = await db.AirLocks.AsNoTracking().FirstOrDefaultAsync(l => l.StationId == id, ct);
        if (airLock is { LeaseUntilUtc: { } until } && airLock.HolderKind != (int)Radio.Contracts.LockHolderKind.None && DateTime.SpecifyKind(until, DateTimeKind.Utc) > DateTime.UtcNow)
            throw new InvalidOperationException($"L'antenne de {stationCode} est tenue par « {airLock.HolderName} » : arrêtez-la (désactivez la station, ou arrêtez le serveur ou le studio qui la tient) avant de la supprimer.");
        string suffix = ":" + stationCode;
        string lockKey = "scheduling.generationLock:" + id.ToString(System.Globalization.CultureInfo.InvariantCulture);
        var strategy = db.Database.CreateExecutionStrategy();
        await strategy.ExecuteAsync(async () =>
        {
            db.ChangeTracker.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            // MariaDB : sequences puis horloges de la station, d'abord, dans l'ordre d'un enregistrement d'horloge (SaveClockAsync : sequences citees,
            // ligne de l'horloge, puis creneaux) ; la suppression efface ensuite creneaux et horloges sans croiser un enregistrement en cours
            //.
            await Scheduling.SchedulingService.LockStationTemplatesAsync(db, id, ct);
            await Scheduling.SchedulingService.LockStationClocksAsync(db, id, ct);
            // Regles des comptes sur cette station (ADR-0059) : une station recreee plus tard sous le meme code ne rendrait rien a personne.
            await db.UserPermissions.Where(r => r.Station == stationCode).ExecuteDeleteAsync(ct);
            // Enfants d'abord : la suppression ne compte sur aucune cascade de la base (cles auto-referencees en Restrict, SQLite sans cles etrangeres).
            await db.LogEntries.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.LogHours.Where(h => h.StationId == id).ExecuteDeleteAsync(ct);
            await db.PlaylistEntries.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.AsRun.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.Incidents.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.CartwallLayouts.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.AirLocks.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.ScanRuns.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.GridAssignments.Where(g => g.StationId == id).ExecuteDeleteAsync(ct);
            await db.GridExceptions.Where(g => g.StationId == id).ExecuteDeleteAsync(ct);
            var clocks = db.Clocks.Where(c => c.StationId == id).Select(c => c.Id);
            // Cas des creneaux Condition (contrat 1.30) avant leurs creneaux.
            var clockSlots = db.ClockSlots.Where(s => clocks.Contains(s.ClockId)).Select(s => s.Id);
            await db.ClockSlotBranches.Where(b => clockSlots.Contains(b.ClockSlotId)).ExecuteDeleteAsync(ct);
            await db.ClockSlots.Where(s => clocks.Contains(s.ClockId)).ExecuteDeleteAsync(ct);
            await db.Clocks.Where(c => c.StationId == id).ExecuteDeleteAsync(ct);
            var templates = db.MusicTemplates.Where(t => t.StationId == id).Select(t => t.Id);
            await db.MusicTemplateSlots.Where(s => templates.Contains(s.MusicTemplateId)).ExecuteDeleteAsync(ct);
            await db.MusicTemplates.Where(t => t.StationId == id).ExecuteDeleteAsync(ct);
            var campaigns = db.AdCampaigns.Where(c => c.StationId == id).Select(c => c.Id);
            await db.AdCampaignSlots.Where(s => campaigns.Contains(s.AdCampaignId)).ExecuteDeleteAsync(ct);
            await db.AdCampaigns.Where(c => c.StationId == id).ExecuteDeleteAsync(ct);
            await db.LogLists.Where(l => l.StationId == id).ExecuteDeleteAsync(ct);
            await db.RotationRules.Where(r => r.StationId == id).ExecuteDeleteAsync(ct);
            var categories = db.Categories.Where(c => c.StationId == id).Select(c => c.Id);
            await db.CategoryRules.Where(r => categories.Contains(r.CategoryId)).ExecuteDeleteAsync(ct);
            await db.Events.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.TriggerBindings.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.ActionLists.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.EncoderProfiles.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            await db.NowPlayingSettings.Where(e => e.StationId == id).ExecuteDeleteAsync(ct);
            var folders = db.VirtualFolders.Where(f => f.StationId == id).Select(f => f.Id);
            var media = db.MediaItems.Where(m => m.StationId == id).Select(m => m.Id);
            await db.VirtualFolderItems.Where(x => folders.Contains(x.VirtualFolderId) || media.Contains(x.MediaItemId)).ExecuteDeleteAsync(ct);
            await db.MediaItemCategories.Where(x => categories.Contains(x.CategoryId) || media.Contains(x.MediaItemId)).ExecuteDeleteAsync(ct); // categories secondaires
            await db.VirtualFolders.Where(f => f.StationId == id).ExecuteUpdateAsync(s => s.SetProperty(f => f.ParentId, (int?)null), ct);
            await db.VirtualFolders.Where(f => f.StationId == id).ExecuteDeleteAsync(ct);
            await db.MediaItems.Where(m => m.StationId == id).ExecuteDeleteAsync(ct);
            await db.Categories.Where(c => c.StationId == id).ExecuteUpdateAsync(s => s.SetProperty(c => c.ParentId, (int?)null), ct);
            await db.Categories.Where(c => c.StationId == id).ExecuteDeleteAsync(ct);
            await db.ScanRoots.Where(r => r.StationId == id).ExecuteDeleteAsync(ct);
            await db.SyncVersions.Where(v => v.StationId == id).ExecuteDeleteAsync(ct);
            await db.ServerSettings.Where(s => s.Key.EndsWith(suffix) || s.Key == lockKey).ExecuteDeleteAsync(ct);
            await db.Stations.Where(s => s.Id == id).ExecuteDeleteAsync(ct);
            await tx.CommitAsync(ct);
        });
        StationChanges.Raise(stationCode);
        return info;
    }

    /// <summary>Message d'erreur pour un code de station invalide, null s'il convient (lettres, chiffres, « - » et « _ », 32 caracteres au plus).</summary>
    public static string? CodeError(string? code)
    {
        if (string.IsNullOrWhiteSpace(code)) return "Code de station obligatoire.";
        if (code.Length > MaxCodeLength) return $"Code de station : {MaxCodeLength} caractères au plus.";
        return CodePattern.IsMatch(code) ? null : "Code de station : lettres, chiffres, « - » et « _ » seulement, sans espace (ex. DEMO).";
    }

    /// <summary>Message d'erreur pour un fuseau inconnu, null s'il est reconnu (identifiant IANA, ex. Europe/Paris).</summary>
    public static string? TimeZoneError(string? timeZone)
        => !string.IsNullOrWhiteSpace(timeZone) && TimeZoneInfo.TryFindSystemTimeZoneById(timeZone.Trim(), out _)
            ? null
            : $"Fuseau horaire inconnu : {timeZone} (identifiant IANA attendu, ex. Europe/Paris)";

    /// <summary>Fuseau d'une nouvelle station sans fuseau donne : TZ s'il designe un fuseau connu (conteneur), sinon Europe/Paris.</summary>
    public static string DefaultTimeZone()
    {
        string? tz = Environment.GetEnvironmentVariable("TZ")?.Trim().TrimStart(':');
        return !string.IsNullOrEmpty(tz) && TimeZoneInfo.TryFindSystemTimeZoneById(tz, out _) ? tz : "Europe/Paris";
    }

    private static string CleanName(string? name, string code)
    {
        string n = string.IsNullOrWhiteSpace(name) ? code : name.Trim();
        if (n.Length > MaxNameLength) throw new ArgumentException($"Nom de station : {MaxNameLength} caractères au plus.");
        return n;
    }

    private static StationInfo ToInfo(Station s, int mediaCount) => new(s.Id, s.Code, s.Name, s.TimeZone, s.IsEnabled, s.CreatedAt, mediaCount);
}
