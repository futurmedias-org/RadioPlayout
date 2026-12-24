using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Prise d'une heure pour une edition sur MariaDB (complement ADR-0026 du 2026-11-17) : la mise a jour conditionnelle
/// <c>UPDATE LogHours SET Version = Version + 1 WHERE Id = @id AND State IN (0, 2)</c> rend bien une ligne prise (lignes trouvees) et zero apres un
/// chargement, et une heure chargee entre la lecture et l'ecriture refuse l'edition sans rien ecrire. MariaDB jetable (MariaDbFixture) ; ignores sans elle.
/// </summary>
[Collection("mariadb")]
public sealed class HourClaimMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public HourClaimMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private RadioDbContext Db()
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.MariaDb, _fx.ConnectionString!);
        return new RadioDbContext(b.Options);
    }

    [SkippableFact]
    public async Task An_hour_loaded_between_the_read_and_the_write_refuses_the_edit_and_the_claim_counts_found_rows()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        var hour = new DateTime(2099, 1, 5, 10, 0, 0, DateTimeKind.Utc);
        long hourId, entryId;
        int stationId;
        using (var db = Db())
        {
            await db.Database.MigrateAsync();
            var st = new Station { Code = "Q" + Guid.NewGuid().ToString("N")[..8].ToUpperInvariant(), Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            var row = new LogHourRow { StationId = st.Id, HourStartUtc = hour, ClockName = "STD", State = 0 };
            for (int i = 0; i < 2; i++)
                row.Entries.Add(new LogEntryRow { StationId = st.Id, Position = i, Kind = ItemKind.Music, Title = $"Titre {i}", Artist = "Artiste", FilePath = $"/m/{i}.wav", DurationMs = 180_000, CueOutMs = 180_000, AirLengthMs = 180_000, ScheduledAtUtc = hour.AddMinutes(3 * i) });
            db.LogHours.Add(row);
            await db.SaveChangesAsync();
            (hourId, entryId) = (row.Id, row.Entries[0].Id);
        }

        using (var db = Db())
        {
            // Transaction explicite : sous la strategie de reprise, comme en production.
            await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
            {
                await using var tx = await db.Database.BeginTransactionAsync();
                (await SchedulingService.ClaimHourAsync(db, hourId, 1, default)).Should().BeTrue("une ligne trouvee, version attendue");
                (await SchedulingService.ClaimHourAsync(db, hourId, 1, default)).Should().BeFalse("la version a change");
                await tx.RollbackAsync();
            });
        }

        var svc = new SchedulingService(Db);
        svc.BeforeWriteForTests = async () =>
        {
            using var loader = Db();
            await loader.LogHours.Where(h => h.Id == hourId).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        };
        var edit = () => svc.RemoveEntryAsync(stationId, entryId, editedBy: "test");
        (await edit.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*vient d'être chargée*");
        using var check = Db();
        (await check.LogEntries.CountAsync(e => e.LogHourId == hourId)).Should().Be(2, "rien n'est ecrit");
        (await check.LogHours.SingleAsync(h => h.Id == hourId)).Version.Should().Be(1);
    }
}
