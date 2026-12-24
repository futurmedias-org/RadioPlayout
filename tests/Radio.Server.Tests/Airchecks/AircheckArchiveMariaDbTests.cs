using System.Security.Cryptography;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Server.Tests.Airchecks;

/// <summary>Le stockage S3 des piges sur le fournisseur de production (ignore sans MariaDB) : reglages, verification, relecture apres redemarrage, inventaire et purge.</summary>
[Collection("mariadb")]
public sealed class AircheckArchiveMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public AircheckArchiveMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db() => new(RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!));

    [SkippableFact]
    public async Task A_full_round_works_on_mariadb_and_survives_a_restart()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        await using var s3 = await FakeS3.StartAsync();
        string code = "S3" + Guid.NewGuid().ToString("N")[..6].ToUpperInvariant();
        string root = Path.Combine(Path.GetTempPath(), "radio-s3-maria-" + Guid.NewGuid().ToString("N"));
        var box = ServerSecretBox.FromKey(RandomNumberGenerator.GetBytes(32));
        var now = new DateTime(2026, 9, 24, 8, 30, 0, DateTimeKind.Utc);
        var options = new AircheckArchiveOptions { UtcNow = () => now };
        var catalog = new AircheckCatalog(root, code, TimeZoneInfo.Utc);
        var day = new DateOnly(2026, 9, 23);
        try
        {
            string path = catalog.PathFor(day, 5);
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            await File.WriteAllBytesAsync(path, new byte[200_000]);
            File.SetLastWriteTimeUtc(path, now.AddHours(-3));
            string key = $"piges/{code}/2026-09-23/05.mp3";
            s3.Put($"piges/{code}/2026-09-22/07.mp3", new byte[1500]);
            s3.Put($"piges/{code}/2026-08-01/07.mp3", new byte[1500]);

            var store = new AircheckS3SettingsStore(Db, box);
            await store.SaveAsync(new AircheckS3Input(true, s3.Endpoint, "", FakeS3.Bucket, "piges", FakeS3.AccessKey, FakeS3.SecretKey, true, 1, 10_000));
            (await store.LoadAsync()).Settings!.SecretKey.Should().Be(FakeS3.SecretKey);

            await using (var service = new AircheckArchiveService(Db, box, options))
            {
                service.Attach(new ArchiveStation(code, catalog, () => 30, null));
                catalog.RemoteHours = () => service.VisibleHours(code);
                await service.CycleAsync(true, true, default);
                s3.Objects.Should().ContainKey(key);
                s3.Objects.Should().NotContainKey($"piges/{code}/2026-08-01/07.mp3", "plus vieux que la rétention");
                catalog.Find(new DateOnly(2026, 9, 22), 7)!.SizeBytes.Should().Be(1500, "trouvée par l'inventaire");
            }

            using (var db = Db())
            {
                var row = await db.AircheckArchive.AsNoTracking().SingleAsync(r => r.StationCode == code && r.LocalDate == day && r.Hour == 5);
                row.VerifiedAtUtc.Should().NotBeNull();
                row.SourceLastWriteUtc.Should().BeCloseTo(now.AddHours(-3), TimeSpan.FromSeconds(1), "la date du fichier se relit assez juste pour le reconnaître");
            }

            // Redemarrage, conservation passee : pas de renvoi, le fichier part, l'heure reste listee.
            now = now.AddHours(2);
            int puts = s3.Requests.Count(r => r.Method == "PUT");
            await using (var service = new AircheckArchiveService(Db, box, options))
            {
                service.Attach(new ArchiveStation(code, catalog, () => 30, null));
                catalog.RemoteHours = () => service.VisibleHours(code);
                await service.CycleAsync(true, false, default);
                s3.Requests.Count(r => r.Method == "PUT").Should().Be(puts);
                File.Exists(path).Should().BeFalse();
                catalog.Find(day, 5)!.SizeBytes.Should().Be(200_000);
            }
        }
        finally
        {
            using (var db = Db())
            {
                await db.AircheckArchive.Where(r => r.StationCode == code).ExecuteDeleteAsync();
                await db.ServerSettings.Where(s => s.Key == AircheckS3SettingsStore.SettingKey).ExecuteDeleteAsync();
            }
            try { Directory.Delete(root, true); } catch (Exception) { }
        }
    }
}
