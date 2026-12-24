using System.ComponentModel.DataAnnotations;
using System.Data.Common;
using System.Globalization;
using System.Runtime.CompilerServices;
using System.Text;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.ChangeTracking;
using Microsoft.EntityFrameworkCore.Diagnostics;
using Microsoft.EntityFrameworkCore.Storage;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;

namespace Radio.Server.Data;

/// <summary>
/// Version de synchronisation d'un domaine pour une station (contrat 1.14, ADR-0048) : un compteur incremente a chaque enregistrement qui touche
/// le domaine, quel que soit le processus. Jamais ecrite par le suivi des modifications d'EF : seulement par une requete d'increment atomique
/// (<see cref="SyncVersionStore"/>), donc l'intercepteur ne la voit jamais changer (pas de boucle).
/// </summary>
public sealed class SyncVersionRow
{
    public int StationId { get; set; }
    [MaxLength(32)] public string Domain { get; set; } = "";
    public long Version { get; set; }
    public DateTime UpdatedAtUtc { get; set; }
}

/// <summary>
/// Signal en memoire du processus : des versions viennent d'etre incrementees pour une station (apres validation de la transaction). Le WebSocket
/// du serveur d'antenne s'y abonne pour diffuser sans attendre sa lecture periodique de la table ; un autre processus (ligne de commande) n'a pas
/// ce signal, la lecture periodique le couvre.
/// </summary>
public static class SyncSignal
{
    public static event Action<int>? Changed;

    internal static void Raise(IEnumerable<int> stationIds)
    {
        foreach (int id in stationIds.Distinct())
        {
            try { Changed?.Invoke(id); }
            catch (Exception ex) { SyncVersionStore.Log.LogDebug("Synchronisation : abonne en echec : {Error}", ex.Message); }
        }
    }
}

/// <summary>
/// Lecture et increment des versions de synchronisation (ADR-0048). L'increment est une seule requete « upsert » par lot de domaines (MariaDB :
/// ON DUPLICATE KEY UPDATE ; SQLite : ON CONFLICT DO UPDATE), triee par station puis domaine (pas d'interblocage entre deux transactions).
/// Un echec d'increment est journalise et n'empeche jamais l'enregistrement metier (au pire un poste recharge a la lecture suivante).
/// </summary>
public static class SyncVersionStore
{
    /// <summary>Journal des echecs (pose par l'hote) ; rien par defaut.</summary>
    public static ILogger Log { get; set; } = NullLogger.Instance;

    /// <summary>Creation de la table sur une base SQLite anterieure au contrat 1.14 (EnsureCreated ne complete pas un schema existant).</summary>
    internal const string SqliteCreateTable =
        "CREATE TABLE IF NOT EXISTS \"SyncVersions\" (\"StationId\" INTEGER NOT NULL, \"Domain\" TEXT NOT NULL, \"Version\" INTEGER NOT NULL, \"UpdatedAtUtc\" TEXT NOT NULL, " +
        "CONSTRAINT \"PK_SyncVersions\" PRIMARY KEY (\"StationId\", \"Domain\"))";

    /// <summary>Versions courantes d'une station, tous les domaines (0 = jamais modifie).</summary>
    public static async Task<Dictionary<string, long>> ReadAsync(RadioDbContext db, int stationId, CancellationToken ct = default)
    {
        var rows = await db.SyncVersions.AsNoTracking().Where(v => v.StationId == stationId).Select(v => new { v.Domain, v.Version }).ToListAsync(ct);
        var result = SyncDomains.All.ToDictionary(d => d, _ => 0L, StringComparer.Ordinal);
        foreach (var r in rows) if (result.ContainsKey(r.Domain)) result[r.Domain] = r.Version;
        return result;
    }

    /// <summary>
    /// Signale un changement que le suivi d'EF ne voit pas (ExecuteDelete / ExecuteUpdate) : rattache a la transaction ou au lot en cours, sinon
    /// incremente tout de suite.
    /// </summary>
    public static Task MarkChangedAsync(RadioDbContext db, int stationId, IEnumerable<string> domains, CancellationToken ct = default)
        => SyncTracking.CommitAsync(db, domains.Select(d => new SyncChange(stationId, d)).ToHashSet(), async: true, ct);

    /// <summary>Incremente les domaines donnes (une requete) puis leve <see cref="SyncSignal"/> ; ouvre et referme la connexion du contexte si besoin.</summary>
    internal static async Task BumpNowAsync(RadioDbContext db, IReadOnlyCollection<SyncChange> changes, bool async, CancellationToken ct)
    {
        if (changes.Count == 0) return;
        try
        {
            if (async) await db.Database.OpenConnectionAsync(ct); else db.Database.OpenConnection();
            try
            {
                using var cmd = Upsert(db.Database.GetDbConnection(), null, changes, DateTime.UtcNow);
                if (async) await cmd.ExecuteNonQueryAsync(ct); else cmd.ExecuteNonQuery();
            }
            finally
            {
                if (async) await db.Database.CloseConnectionAsync(); else db.Database.CloseConnection();
            }
        }
        catch (Exception ex) when (ex is DbException or InvalidOperationException)
        {
            Log.LogWarning("Synchronisation : versions non incrementees ({Domains}) : {Error}", Describe(changes), ex.Message);
            return;
        }
        SyncSignal.Raise(changes.Select(c => c.StationId));
    }

    /// <summary>Increment dans une transaction ouverte (juste avant sa validation).</summary>
    internal static async Task BumpInTransactionAsync(DbTransaction transaction, IReadOnlyCollection<SyncChange> changes, bool async, CancellationToken ct)
    {
        if (changes.Count == 0 || transaction.Connection is not { } connection) return;
        try
        {
            using var cmd = Upsert(connection, transaction, changes, DateTime.UtcNow);
            if (async) await cmd.ExecuteNonQueryAsync(ct); else cmd.ExecuteNonQuery();
        }
        catch (Exception ex) when (ex is DbException or InvalidOperationException)
        {
            Log.LogWarning("Synchronisation : versions non incrementees ({Domains}) : {Error}", Describe(changes), ex.Message);
        }
    }

    private static string Describe(IEnumerable<SyncChange> changes) => string.Join(", ", changes.Select(c => $"{c.Domain}@{c.StationId}"));

    /// <summary>Requete d'increment : une ligne par (station, domaine), creee a 1 ou incrementee.</summary>
    internal static DbCommand Upsert(DbConnection connection, DbTransaction? transaction, IReadOnlyCollection<SyncChange> changes, DateTime nowUtc)
    {
        bool sqlite = connection is SqliteConnection;
        var cmd = connection.CreateCommand();
        cmd.Transaction = transaction;
        var sql = new StringBuilder();
        string q(string name) => sqlite ? $"\"{name}\"" : $"`{name}`";
        sql.Append("INSERT INTO ").Append(q("SyncVersions")).Append(" (").Append(q("StationId")).Append(", ").Append(q("Domain")).Append(", ")
            .Append(q("Version")).Append(", ").Append(q("UpdatedAtUtc")).Append(") VALUES ");
        int i = 0;
        foreach (var c in changes.OrderBy(c => c.StationId).ThenBy(c => c.Domain, StringComparer.Ordinal))
        {
            if (i > 0) sql.Append(", ");
            sql.Append(CultureInfo.InvariantCulture, $"(@s{i}, @d{i}, 1, @now)");
            Add(cmd, "@s" + i, c.StationId);
            Add(cmd, "@d" + i, c.Domain);
            i++;
        }
        Add(cmd, "@now", nowUtc);
        if (sqlite)
            sql.Append(" ON CONFLICT(\"StationId\", \"Domain\") DO UPDATE SET \"Version\" = \"Version\" + 1, \"UpdatedAtUtc\" = excluded.\"UpdatedAtUtc\"");
        else
            sql.Append(" ON DUPLICATE KEY UPDATE `Version` = `Version` + 1, `UpdatedAtUtc` = VALUES(`UpdatedAtUtc`)");
        cmd.CommandText = sql.ToString();
        return cmd;
    }

    private static void Add(DbCommand cmd, string name, object value)
    {
        var p = cmd.CreateParameter();
        p.ParameterName = name;
        p.Value = value;
        cmd.Parameters.Add(p);
    }
}

/// <summary>Un domaine a incrementer pour une station.</summary>
public readonly record struct SyncChange(int StationId, string Domain);

/// <summary>
/// Lot d'enregistrements (regeneration d'une periode, scan de la mediatheque, import) : tant qu'il est ouvert, les enregistrements de ce flux
/// d'execution (async) s'y accumulent au lieu d'incrementer ; sa fermeture incremente une seule fois chaque domaine touche. Les lots s'emboitent
/// (seul le plus exterieur incremente).
/// </summary>
public sealed class SyncBatch : IAsyncDisposable
{
    private static readonly AsyncLocal<SyncBatch?> Scope = new();
    private readonly Func<RadioDbContext> _db;
    private readonly SyncBatch? _outer;
    private readonly HashSet<SyncChange> _changes = new();
    private readonly object _gate = new();
    private bool _closed;

    private SyncBatch(Func<RadioDbContext> db, SyncBatch? outer) { _db = db; _outer = outer; }

    internal static SyncBatch? Current => Scope.Value;

    public static SyncBatch Begin(Func<RadioDbContext> db)
    {
        var batch = new SyncBatch(db, Scope.Value);
        Scope.Value = batch;
        return batch;
    }

    /// <summary>Faux si le lot est deja ferme (tache lancee pendant le lot et qui ecrit apres) : l'appelant incremente alors lui-meme.</summary>
    internal bool TryAdd(IEnumerable<SyncChange> changes)
    {
        lock (_gate)
        {
            if (_closed) return false;
            foreach (var c in changes) _changes.Add(c);
            return true;
        }
    }

    public async ValueTask DisposeAsync()
    {
        List<SyncChange> changes;
        lock (_gate)
        {
            if (_closed) return;
            _closed = true;
            changes = _changes.ToList();
        }
        if (ReferenceEquals(Scope.Value, this)) Scope.Value = _outer;
        if (changes.Count == 0) return;
        if (_outer is not null && _outer.TryAdd(changes)) return;
        try
        {
            using var db = _db();
            await SyncVersionStore.BumpNowAsync(db, changes, async: true, CancellationToken.None);
        }
        catch (Exception ex) { SyncVersionStore.Log.LogWarning("Synchronisation : lot non incremente : {Error}", ex.Message); }
    }
}

/// <summary>
/// Suivi des enregistrements (ADR-0048) : avant l'enregistrement, ce qui change est releve (entites, etat, champs) ; apres, les stations sont
/// resolues (identifiants definitifs) et l'increment part tout de suite, ou a la validation de la transaction ouverte, ou a la fermeture du lot.
/// </summary>
internal static class SyncTracking
{
    private sealed class PendingSave { public required List<Noted> Items; public required Principals Principals; }
    private sealed class PendingTransaction { public readonly HashSet<SyncChange> Changes = new(); public bool Bumped; }

    private static readonly ConditionalWeakTable<DbContext, PendingSave> BySave = new();
    private static readonly ConditionalWeakTable<DbTransaction, PendingTransaction> ByTransaction = new();
    private static readonly object TransactionGate = new();

    /// <summary>Ce qu'un element change : son domaine et de quoi trouver sa station.</summary>
    private enum Kind { Direct, ClockSlot, TemplateSlot, CampaignSlot, CategoryRule, FolderItem, Setting }

    private readonly record struct Noted(object Entity, string Domain, Kind Kind, string? Code = null);

    /// <summary>Entites suivies qui portent la station d'un enfant (une horloge ajoutee avec ses creneaux, une categorie supprimee avec sa regle).</summary>
    private sealed class Principals
    {
        public readonly List<Clock> Clocks = new();
        public readonly List<MusicTemplate> Templates = new();
        public readonly List<AdCampaign> Campaigns = new();
        public readonly List<Category> Categories = new();
        public readonly List<VirtualFolder> Folders = new();
        public readonly List<Station> Stations = new();
    }

    /// <summary>Champs d'exploitation d'un element de mediatheque : leur seule modification (passage a l'antenne, forme d'onde calculee) ne change pas ce que les postes affichent.</summary>
    private static readonly HashSet<string> MediaStatistics = new(StringComparer.Ordinal)
    {
        nameof(MediaItem.LastPlayedAt), nameof(MediaItem.PlayCount), nameof(MediaItem.UpdatedAt), nameof(MediaItem.WaveformPeaks), nameof(MediaItem.WaveformMsPerColumn),
    };

    /// <summary>Reglages serveur rattaches a une station (« prefixe:CODE ») qui sont des reglages de la station ; les verrous et mesures n'en sont pas.</summary>
    private static readonly string[] SettingPrefixes = { "logger.", "filler.", "emergencyCategory", "scheduling.autoGenerate.", "stereotool." };
    private static readonly HashSet<string> SettingExclusions = new(StringComparer.Ordinal) { "stereotool.latency" };

    internal static string? SettingStationCode(string key)
    {
        int colon = key.LastIndexOf(':');
        if (colon <= 0 || colon == key.Length - 1) return null;
        string prefix = key[..colon];
        if (SettingExclusions.Contains(prefix) || !SettingPrefixes.Any(p => prefix.StartsWith(p, StringComparison.Ordinal))) return null;
        return key[(colon + 1)..];
    }

    // ------------------------------------------------------------------ avant l'enregistrement

    public static void Note(DbContext context)
    {
        var items = new List<Noted>();
        var principals = new Principals();
        foreach (var e in context.ChangeTracker.Entries())
        {
            switch (e.Entity)
            {
                case Clock c: principals.Clocks.Add(c); break;
                case MusicTemplate t: principals.Templates.Add(t); break;
                case AdCampaign a: principals.Campaigns.Add(a); break;
                case Category c: principals.Categories.Add(c); break;
                case VirtualFolder f: principals.Folders.Add(f); break;
                case Station s: principals.Stations.Add(s); break;
            }
            if (e.State is not (EntityState.Added or EntityState.Modified or EntityState.Deleted)) continue;
            switch (e.Entity)
            {
                case SyncVersionRow: break;
                case Category: items.Add(new(e.Entity, SyncDomains.Categories, Kind.Direct)); break;
                case MediaItem when e.State == EntityState.Modified && e.Properties.Where(p => p.IsModified).All(p => MediaStatistics.Contains(p.Metadata.Name)): break;
                case MediaItem or VirtualFolder: items.Add(new(e.Entity, SyncDomains.Media, Kind.Direct)); break;
                case VirtualFolderItem: items.Add(new(e.Entity, SyncDomains.Media, Kind.FolderItem)); break;
                case MusicTemplate: items.Add(new(e.Entity, SyncDomains.Sequences, Kind.Direct)); break;
                case MusicTemplateSlot: items.Add(new(e.Entity, SyncDomains.Sequences, Kind.TemplateSlot)); break;
                case Clock: items.Add(new(e.Entity, SyncDomains.Clocks, Kind.Direct)); break;
                case ClockSlot: items.Add(new(e.Entity, SyncDomains.Clocks, Kind.ClockSlot)); break;
                case GridAssignment or GridException: items.Add(new(e.Entity, SyncDomains.Grid, Kind.Direct)); break;
                case LogList: items.Add(new(e.Entity, SyncDomains.Lists, Kind.Direct)); break;
                case AdCampaign: items.Add(new(e.Entity, SyncDomains.Campaigns, Kind.Direct)); break;
                case AdCampaignSlot: items.Add(new(e.Entity, SyncDomains.Campaigns, Kind.CampaignSlot)); break;
                case RotationRules: items.Add(new(e.Entity, SyncDomains.Rules, Kind.Direct)); break;
                case CategoryRule: items.Add(new(e.Entity, SyncDomains.Rules, Kind.CategoryRule)); break;
                case LogHourRow:
                    items.Add(new(e.Entity, SyncDomains.Log, Kind.Direct));
                    // Une heure qui apparait, disparait ou change d'etat (chargee) change la liste des voix a preparer.
                    if (e.State != EntityState.Modified || e.Property(nameof(LogHourRow.State)).IsModified) items.Add(new(e.Entity, SyncDomains.Voice, Kind.Direct));
                    break;
                case LogEntryRow row:
                    items.Add(new(e.Entity, SyncDomains.Log, Kind.Direct));
                    if (IsVoice(row) || (e.State == EntityState.Modified && WasVoice(e))) items.Add(new(e.Entity, SyncDomains.Voice, Kind.Direct));
                    break;
                case Station when e.State == EntityState.Modified: items.Add(new(e.Entity, SyncDomains.Settings, Kind.Direct)); break;
                case NowPlayingSettingsRow or EncoderProfileRow: items.Add(new(e.Entity, SyncDomains.Settings, Kind.Direct)); break;
                case ServerSettingRow s when SettingStationCode(s.Key) is { } code: items.Add(new(e.Entity, SyncDomains.Settings, Kind.Setting, code)); break;
            }
        }
        if (items.Count == 0) { BySave.Remove(context); return; }
        BySave.AddOrUpdate(context, new PendingSave { Items = items, Principals = principals });
    }

    private static bool IsVoice(LogEntryRow r) => r.VoiceSlotMs is not null || r.Kind == ItemKind.Voicetrack || !string.IsNullOrEmpty(r.OverlayFilePath);

    private static bool WasVoice(EntityEntry e)
        => e.OriginalValues[nameof(LogEntryRow.VoiceSlotMs)] is not null || e.OriginalValues[nameof(LogEntryRow.Kind)] is ItemKind.Voicetrack
           || e.OriginalValues[nameof(LogEntryRow.OverlayFilePath)] is string { Length: > 0 };

    public static void Forget(DbContext context) => BySave.Remove(context);

    // ------------------------------------------------------------------ apres l'enregistrement

    public static async Task SavedAsync(DbContext context, bool async, CancellationToken ct)
    {
        if (context is not RadioDbContext db || !BySave.TryGetValue(context, out var pending)) return;
        BySave.Remove(context);
        HashSet<SyncChange> changes;
        try { changes = await ResolveAsync(db, pending, async, ct); }
        catch (Exception ex) when (ex is DbException or InvalidOperationException)
        {
            SyncVersionStore.Log.LogWarning("Synchronisation : stations non resolues : {Error}", ex.Message);
            return;
        }
        await CommitAsync(db, changes, async, ct);
    }

    /// <summary>Lot ouvert, transaction ouverte, ou increment immediat.</summary>
    public static async Task CommitAsync(RadioDbContext db, HashSet<SyncChange> changes, bool async, CancellationToken ct)
    {
        changes.RemoveWhere(c => c.StationId <= 0 || !SyncDomains.IsKnown(c.Domain));
        if (changes.Count == 0) return;
        if (SyncBatch.Current is { } batch && batch.TryAdd(changes)) return;
        if (db.Database.CurrentTransaction is { } tx)
        {
            var pending = ByTransaction.GetValue(tx.GetDbTransaction(), _ => new PendingTransaction());
            lock (TransactionGate) foreach (var c in changes) pending.Changes.Add(c);
            return;
        }
        await SyncVersionStore.BumpNowAsync(db, changes, async, ct);
    }

    private static async Task<HashSet<SyncChange>> ResolveAsync(RadioDbContext db, PendingSave pending, bool async, CancellationToken ct)
    {
        var result = new HashSet<SyncChange>();
        var p = pending.Principals;
        var clockIds = new Dictionary<int, string>(); var templateIds = new Dictionary<int, string>(); var campaignIds = new Dictionary<int, string>();
        var categoryIds = new Dictionary<int, string>(); var folderIds = new Dictionary<int, string>(); var codes = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
        var lookups = new List<(Kind Kind, int Id, string Domain)>();
        foreach (var n in pending.Items)
        {
            switch (n.Kind)
            {
                case Kind.Direct: result.Add(new(StationOf(n.Entity), n.Domain)); break;
                case Kind.ClockSlot: lookups.Add((n.Kind, ((ClockSlot)n.Entity).ClockId, n.Domain)); break;
                case Kind.TemplateSlot: lookups.Add((n.Kind, ((MusicTemplateSlot)n.Entity).MusicTemplateId, n.Domain)); break;
                case Kind.CampaignSlot: lookups.Add((n.Kind, ((AdCampaignSlot)n.Entity).AdCampaignId, n.Domain)); break;
                case Kind.CategoryRule: lookups.Add((n.Kind, ((CategoryRule)n.Entity).CategoryId, n.Domain)); break;
                case Kind.FolderItem: lookups.Add((n.Kind, ((VirtualFolderItem)n.Entity).VirtualFolderId, n.Domain)); break;
                case Kind.Setting: codes[n.Code!] = n.Domain; break;
            }
        }
        if (lookups.Count == 0 && codes.Count == 0) return result;

        // D'abord les entites suivies (identifiants definitifs apres l'enregistrement, valeurs gardees pour une ligne supprimee), sinon la base.
        var unresolved = new List<(Kind Kind, int Id, string Domain)>();
        foreach (var l in lookups)
        {
            int? station = l.Kind switch
            {
                Kind.ClockSlot => p.Clocks.FirstOrDefault(c => c.Id == l.Id)?.StationId,
                Kind.TemplateSlot => p.Templates.FirstOrDefault(t => t.Id == l.Id)?.StationId,
                Kind.CampaignSlot => p.Campaigns.FirstOrDefault(c => c.Id == l.Id)?.StationId,
                Kind.CategoryRule => p.Categories.FirstOrDefault(c => c.Id == l.Id)?.StationId,
                Kind.FolderItem => p.Folders.FirstOrDefault(f => f.Id == l.Id)?.StationId,
                _ => null,
            };
            if (station is { } s) result.Add(new(s, l.Domain)); else unresolved.Add(l);
        }
        foreach (var group in unresolved.GroupBy(l => l.Kind))
        {
            var ids = group.Select(l => l.Id).Distinct().ToList();
            IQueryable<(int Id, int StationId)> query = group.Key switch
            {
                Kind.ClockSlot => db.Clocks.AsNoTracking().Where(c => ids.Contains(c.Id)).Select(c => new ValueTuple<int, int>(c.Id, c.StationId)),
                Kind.TemplateSlot => db.MusicTemplates.AsNoTracking().Where(c => ids.Contains(c.Id)).Select(c => new ValueTuple<int, int>(c.Id, c.StationId)),
                Kind.CampaignSlot => db.AdCampaigns.AsNoTracking().Where(c => ids.Contains(c.Id)).Select(c => new ValueTuple<int, int>(c.Id, c.StationId)),
                Kind.CategoryRule => db.Categories.AsNoTracking().Where(c => ids.Contains(c.Id)).Select(c => new ValueTuple<int, int>(c.Id, c.StationId)),
                _ => db.VirtualFolders.AsNoTracking().Where(c => ids.Contains(c.Id)).Select(c => new ValueTuple<int, int>(c.Id, c.StationId)),
            };
            var found = async ? await query.ToListAsync(ct) : query.ToList();
            foreach (var l in group)
                foreach (var f in found.Where(f => f.Id == l.Id)) result.Add(new(f.StationId, l.Domain));
        }
        if (codes.Count > 0)
        {
            var known = p.Stations.Where(s => codes.ContainsKey(s.Code)).Select(s => (s.Code, s.Id)).ToList();
            var missing = codes.Keys.Where(k => known.All(s => !s.Code.Equals(k, StringComparison.OrdinalIgnoreCase))).ToList();
            if (missing.Count > 0)
            {
                var q = db.Stations.AsNoTracking().Where(s => missing.Contains(s.Code)).Select(s => new ValueTuple<string, int>(s.Code, s.Id));
                known.AddRange(async ? await q.ToListAsync(ct) : q.ToList());
            }
            foreach (var (code, id) in known) result.Add(new(id, codes[code]));
        }
        return result;
    }

    private static int StationOf(object entity) => entity switch
    {
        Station s => s.Id,
        Category c => c.StationId,
        MediaItem m => m.StationId,
        VirtualFolder f => f.StationId,
        MusicTemplate t => t.StationId,
        Clock c => c.StationId,
        GridAssignment g => g.StationId,
        GridException g => g.StationId,
        LogList l => l.StationId,
        AdCampaign a => a.StationId,
        RotationRules r => r.StationId,
        LogHourRow h => h.StationId,
        LogEntryRow r => r.StationId,
        NowPlayingSettingsRow n => n.StationId,
        EncoderProfileRow e => e.StationId,
        _ => 0,
    };

    // ------------------------------------------------------------------ transactions

    public static async Task CommittingAsync(DbTransaction transaction, bool async, CancellationToken ct)
    {
        if (!ByTransaction.TryGetValue(transaction, out var pending)) return;
        List<SyncChange> changes;
        lock (TransactionGate) { changes = pending.Changes.ToList(); pending.Bumped = true; }
        await SyncVersionStore.BumpInTransactionAsync(transaction, changes, async, ct);
    }

    public static void Committed(DbTransaction transaction)
    {
        if (!ByTransaction.TryGetValue(transaction, out var pending)) return;
        ByTransaction.Remove(transaction);
        List<int> stations;
        lock (TransactionGate)
        {
            if (!pending.Bumped) return;
            stations = pending.Changes.Select(c => c.StationId).ToList();
        }
        SyncSignal.Raise(stations);
    }

    public static void Abandoned(DbTransaction transaction) => ByTransaction.Remove(transaction);
}

/// <summary>Intercepteur des enregistrements, commun a tous les contextes (<see cref="RadioDbContext.OnConfiguring"/>).</summary>
public sealed class SyncSaveChangesInterceptor : SaveChangesInterceptor
{
    public static readonly SyncSaveChangesInterceptor Instance = new();
    private SyncSaveChangesInterceptor() { }

    public override InterceptionResult<int> SavingChanges(DbContextEventData eventData, InterceptionResult<int> result)
    {
        if (eventData.Context is { } c) Note(c);
        return result;
    }

    public override ValueTask<InterceptionResult<int>> SavingChangesAsync(DbContextEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
    {
        if (eventData.Context is { } c) Note(c);
        return ValueTask.FromResult(result);
    }

    private static void Note(DbContext c)
    {
        try { SyncTracking.Note(c); }
        catch (Exception ex) { SyncTracking.Forget(c); SyncVersionStore.Log.LogWarning("Synchronisation : modifications non relevees : {Error}", ex.Message); }
    }

    public override int SavedChanges(SaveChangesCompletedEventData eventData, int result)
    {
        if (eventData.Context is { } c) SyncTracking.SavedAsync(c, async: false, CancellationToken.None).GetAwaiter().GetResult();
        return result;
    }

    public override async ValueTask<int> SavedChangesAsync(SaveChangesCompletedEventData eventData, int result, CancellationToken cancellationToken = default)
    {
        if (eventData.Context is { } c) await SyncTracking.SavedAsync(c, async: true, cancellationToken);
        return result;
    }

    public override void SaveChangesFailed(DbContextErrorEventData eventData) { if (eventData.Context is { } c) SyncTracking.Forget(c); }

    public override Task SaveChangesFailedAsync(DbContextErrorEventData eventData, CancellationToken cancellationToken = default)
    {
        if (eventData.Context is { } c) SyncTracking.Forget(c);
        return Task.CompletedTask;
    }
}

/// <summary>Intercepteur des transactions : l'increment part juste avant la validation (dans la transaction), le signal juste apres.</summary>
public sealed class SyncTransactionInterceptor : DbTransactionInterceptor
{
    public static readonly SyncTransactionInterceptor Instance = new();
    private SyncTransactionInterceptor() { }

    public override InterceptionResult TransactionCommitting(DbTransaction transaction, TransactionEventData eventData, InterceptionResult result)
    {
        SyncTracking.CommittingAsync(transaction, async: false, CancellationToken.None).GetAwaiter().GetResult();
        return result;
    }

    public override async ValueTask<InterceptionResult> TransactionCommittingAsync(DbTransaction transaction, TransactionEventData eventData, InterceptionResult result, CancellationToken cancellationToken = default)
    {
        await SyncTracking.CommittingAsync(transaction, async: true, cancellationToken);
        return result;
    }

    public override void TransactionCommitted(DbTransaction transaction, TransactionEndEventData eventData) => SyncTracking.Committed(transaction);

    public override Task TransactionCommittedAsync(DbTransaction transaction, TransactionEndEventData eventData, CancellationToken cancellationToken = default)
    {
        SyncTracking.Committed(transaction);
        return Task.CompletedTask;
    }

    public override void TransactionRolledBack(DbTransaction transaction, TransactionEndEventData eventData) => SyncTracking.Abandoned(transaction);

    public override Task TransactionRolledBackAsync(DbTransaction transaction, TransactionEndEventData eventData, CancellationToken cancellationToken = default)
    {
        SyncTracking.Abandoned(transaction);
        return Task.CompletedTask;
    }

    public override void TransactionFailed(DbTransaction transaction, TransactionErrorEventData eventData) => SyncTracking.Abandoned(transaction);

    public override Task TransactionFailedAsync(DbTransaction transaction, TransactionErrorEventData eventData, CancellationToken cancellationToken = default)
    {
        SyncTracking.Abandoned(transaction);
        return Task.CompletedTask;
    }
}
