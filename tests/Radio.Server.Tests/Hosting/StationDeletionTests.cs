using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Suppression d'une station (ADR-0049) : toutes ses donnees quittent la base dans une transaction, celles des autres stations ne bougent pas ;
/// refusee tant que son antenne est tenue. Sur SQLite et sur MariaDB (cles etrangeres reelles, categories et dossiers auto-references).
/// </summary>
internal static class StationDeletionScenario
{
    /// <summary>Une station complete : mediatheque (categories parent / enfant, dossier virtuel), programmation, log, antenne, encodeur, reglages.</summary>
    public static async Task<int> SeedAsync(Func<RadioDbContext> db, string code)
    {
        int id;
        using (var ctx = db())
        {
            var st = new Station { Code = code, Name = "Station " + code };
            ctx.Stations.Add(st);
            await ctx.SaveChangesAsync();
            id = st.Id;
            var parent = new Category { StationId = id, Code = "MUS", Name = "Musique" };
            ctx.Categories.Add(parent);
            await ctx.SaveChangesAsync();
            var child = new Category { StationId = id, Code = "MUS80", Name = "Années 80", ParentId = parent.Id };
            ctx.Categories.Add(child);
            var folder = new VirtualFolder { StationId = id, Name = "Racine", Path = "/" };
            ctx.VirtualFolders.Add(folder);
            await ctx.SaveChangesAsync();
            ctx.VirtualFolders.Add(new VirtualFolder { StationId = id, Name = "Sous-dossier", Path = "/Sous", ParentId = folder.Id });
            var item = new MediaItem { StationId = id, CategoryId = child.Id, Title = "Titre", Artist = "Artiste", FilePath = $"/srv/audio/{code}/t.mp3", FilePathHash = code + "-h1", DurationMs = 1000, SearchText = "titre" };
            ctx.MediaItems.Add(item);
            ctx.ScanRoots.Add(new ScanRoot { StationId = id, Path = $"/srv/audio/{code}" });
            await ctx.SaveChangesAsync();
            ctx.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = folder.Id, MediaItemId = item.Id });
            ctx.Incidents.Add(new IncidentRow { StationId = id, AtUtc = DateTime.UtcNow, Kind = "silence", Message = "essai" });
            ctx.AsRun.Add(new AsRunEntry { StationId = id, StartedAtUtc = DateTime.UtcNow, ClientKey = code + "-k1", Title = "Titre" });
            ctx.ServerSettings.Add(new ServerSettingRow { Key = ServerSettingsStore.LoggerRetentionKey(code), Value = "30", UpdatedAtUtc = DateTime.UtcNow });
            await ctx.SaveChangesAsync();
        }
        await new SchedulingService(db).CreateDefaultProgrammingAsync(id);
        await new EncoderProfileService(db).SaveAsync(new EncoderProfileDto(0, id, "web", true, StreamServerKind.Icecast2, "icecast", 8000, "/" + code.ToLowerInvariant(), "source", "x",
            StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Delayed, 8, null, null, null, EncoderSignalSource.Processed));
        var from = DateTime.UtcNow.Date.AddDays(1);
        await new SchedulingService(db).GenerateAsync(id, from, from.AddHours(2), new GenerationOptions(true));
        return id;
    }

    public static async Task<Dictionary<string, int>> CountsAsync(Func<RadioDbContext> db, int id)
    {
        using var ctx = db();
        return new Dictionary<string, int>
        {
            ["stations"] = await ctx.Stations.CountAsync(s => s.Id == id),
            ["categories"] = await ctx.Categories.CountAsync(c => c.StationId == id),
            ["dossiers"] = await ctx.VirtualFolders.CountAsync(f => f.StationId == id),
            ["medias"] = await ctx.MediaItems.CountAsync(m => m.StationId == id),
            ["racines"] = await ctx.ScanRoots.CountAsync(r => r.StationId == id),
            ["horloges"] = await ctx.Clocks.CountAsync(c => c.StationId == id),
            ["grille"] = await ctx.GridAssignments.CountAsync(g => g.StationId == id),
            ["heures"] = await ctx.LogHours.CountAsync(h => h.StationId == id),
            ["lignes"] = await ctx.LogEntries.CountAsync(e => e.StationId == id),
            ["incidents"] = await ctx.Incidents.CountAsync(i => i.StationId == id),
            ["asrun"] = await ctx.AsRun.CountAsync(a => a.StationId == id),
            ["encodeurs"] = await ctx.EncoderProfiles.CountAsync(e => e.StationId == id),
            ["versions"] = await ctx.SyncVersions.CountAsync(v => v.StationId == id),
        };
    }

    public static async Task RunAsync(Func<RadioDbContext> db, string suffix)
    {
        int keep = await SeedAsync(db, "RADIO" + suffix);
        int gone = await SeedAsync(db, "AUTRE" + suffix);
        var before = await CountsAsync(db, keep);
        before["heures"].Should().BeGreaterThan(0);
        before["versions"].Should().BeGreaterThan(0);
        (await CountsAsync(db, gone)).Values.Should().OnlyContain(n => n > 0, "toutes les tables sont garnies avant la suppression");

        // Antenne tenue : refus.
        using (var ctx = db())
        {
            ctx.AirLocks.Add(new AirLock { StationId = gone, HolderKind = (int)LockHolderKind.Server, HolderId = "srv", HolderName = "Serveur test", LeaseUntilUtc = DateTime.UtcNow.AddMinutes(1) });
            await ctx.SaveChangesAsync();
        }
        var held = () => new StationAdminService(db).DeleteAsync("AUTRE" + suffix);
        (await held.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*tenue par « Serveur test »*");
        using (var ctx = db())
        {
            var l = await ctx.AirLocks.SingleAsync(x => x.StationId == gone);
            l.LeaseUntilUtc = DateTime.UtcNow.AddMinutes(-1);
            await ctx.SaveChangesAsync();
        }

        string? raised = null;
        void OnChanged(string c) => raised = c;
        StationChanges.Changed += OnChanged;
        try { (await new StationAdminService(db).DeleteAsync("autre" + suffix)).Code.Should().Be("AUTRE" + suffix); }
        finally { StationChanges.Changed -= OnChanged; }
        raised.Should().Be("AUTRE" + suffix, "le gestionnaire multi-stations est prevenu tout de suite");

        (await CountsAsync(db, gone)).Values.Should().OnlyContain(n => n == 0);
        (await CountsAsync(db, keep)).Should().Equal(before, "l'autre station ne perd rien");
        using (var ctx = db())
        {
            (await ctx.ServerSettings.AnyAsync(s => s.Key == ServerSettingsStore.LoggerRetentionKey("AUTRE" + suffix))).Should().BeFalse();
            (await ctx.ServerSettings.AnyAsync(s => s.Key == ServerSettingsStore.LoggerRetentionKey("RADIO" + suffix))).Should().BeTrue();
            (await ctx.AirLocks.AnyAsync(l => l.StationId == gone)).Should().BeFalse();
        }
        var unknown = () => new StationAdminService(db).DeleteAsync("AUTRE" + suffix);
        await unknown.Should().ThrowAsync<InvalidOperationException>();
    }
}

public sealed class StationDeletionTests : IDisposable
{
    private readonly TestDatabase _database = new();

    public void Dispose() => _database.Dispose();

    [Fact]
    public Task Deleting_a_station_removes_all_its_data_and_nothing_else_on_sqlite() => StationDeletionScenario.RunAsync(_database.Db, "");
}

[Collection("mariadb")]
public sealed class StationDeletionMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public StationDeletionMariaDbTests(MariaDbFixture fx) => _fx = fx;

    [SkippableFact]
    public async Task Deleting_a_station_removes_all_its_data_and_nothing_else_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));
        using (var db = Db()) await db.Database.MigrateAsync();
        await StationDeletionScenario.RunAsync(Db, Guid.NewGuid().ToString("N")[..6].ToUpperInvariant());
    }
}
