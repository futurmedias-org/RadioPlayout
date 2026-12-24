using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Core;
using Radio.Server.Data;
using Radio.Server.Tests.Alerts;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// File d'ecriture de l'antenne : une base qui ne repond pas fait attendre (rien n'est perdu, l'etat le dit) ; une ecriture que la base refuse (contrainte) ne doit pas bloquer tout ce
/// qui la suit jusqu'au redemarrage, ni se faire passer pour une panne de la base.
/// </summary>
public sealed class DurableWriterTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly CapturedLog _log = new();

    public DurableWriterTests()
    {
        using var db = _database.Db();
        db.Database.EnsureCreated();
        db.Stations.Add(new Station { Code = "PL", Name = "Playlist" });
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();

    private static PlaylistEntryRow Row(long id) => new() { Id = id, StationId = 1, Title = "Titre", Artist = "A", FilePath = "/m/a.flac", DurationMs = 1000, UpdatedAtUtc = DateTime.UtcNow };

    private static async Task InsertAsync(RadioDbContext db, long id, CancellationToken ct)
    {
        db.PlaylistEntries.Add(Row(id));
        await db.SaveChangesAsync(ct);
        db.ChangeTracker.Clear();
    }

    [Fact]
    public async Task A_write_the_database_refuses_does_not_block_the_queue_forever()
    {
        await using var writer = new DurableWriter(_database.Db, _log.Factory().CreateLogger("essai"), interval: TimeSpan.FromMilliseconds(10));
        writer.Enqueue("premiere", (db, ct) => InsertAsync(db, 1, ct));
        (await writer.FlushAsync(TimeSpan.FromSeconds(5))).Should().BeTrue();

        writer.Enqueue("refusee", (db, ct) => InsertAsync(db, 1, ct)); // doublon : la meme ligne une seconde fois
        writer.Enqueue("suivante", (db, ct) => InsertAsync(db, 2, ct));

        (await writer.FlushAsync(TimeSpan.FromSeconds(10))).Should().BeTrue("la ligne refusee est ecartee, la suite de la file passe");
        writer.Dropped.Should().Be(1);
        writer.IsDegraded.Should().BeFalse("la base repond : ce n'est pas une panne");
        using (var db = _database.Db()) (await db.PlaylistEntries.CountAsync(r => r.Id == 2)).Should().Be(1);
        _log.Lines.Should().Contain(l => l.StartsWith("Error") && l.Contains("refusee"), "la perte se lit au journal, avec la nature de l'ecriture");
    }

    [Fact]
    public async Task A_database_that_does_not_answer_loses_nothing_and_says_it_is_degraded()
    {
        await using var writer = new DurableWriter(_database.Db, interval: TimeSpan.FromMilliseconds(10));
        int tries = 0;
        bool down = true;
        writer.Enqueue("en-attente", async (db, ct) =>
        {
            Interlocked.Increment(ref tries);
            if (Volatile.Read(ref down)) throw new SqliteException("database is locked", 5);
            await InsertAsync(db, 3, ct);
        });
        writer.Enqueue("suivante", (db, ct) => InsertAsync(db, 4, ct));

        await Hosting.HostingTestBed.EventuallyAsync(() => writer.IsDegraded, "base coupee : etat degrade");
        await Hosting.HostingTestBed.EventuallyAsync(() => Volatile.Read(ref tries) >= 4, "elle reessaie");
        writer.PendingCount.Should().Be(2, "rien n'est perdu pendant une panne");
        writer.Dropped.Should().Be(0);

        Volatile.Write(ref down, false);
        (await writer.FlushAsync(TimeSpan.FromSeconds(15))).Should().BeTrue("au retour de la base, tout passe");
        await Hosting.HostingTestBed.EventuallyAsync(() => !writer.IsDegraded, "fin de l'etat degrade");
        writer.Dropped.Should().Be(0);
    }

    [Theory]
    [InlineData(19, true)]  // SQLITE_CONSTRAINT : doublon, cle etrangere, colonne obligatoire
    [InlineData(5, false)]  // SQLITE_BUSY : la base est occupee, l'ecriture passera
    [InlineData(6, false)]  // SQLITE_LOCKED
    [InlineData(13, false)] // SQLITE_FULL : disque plein, l'ecriture passera quand il y aura de la place
    public void Only_a_constraint_counts_as_a_refusal(int sqliteCode, bool refused)
    {
        DbErrors.IsRefusedWrite(new SqliteException("essai", sqliteCode)).Should().Be(refused);
        DbErrors.IsRefusedWrite(new DbUpdateException("enveloppe", new SqliteException("essai", sqliteCode))).Should().Be(refused);
    }

    [Fact]
    public void A_network_failure_is_never_a_refusal()
    {
        DbErrors.IsRefusedWrite(new InvalidOperationException("connexion perdue")).Should().BeFalse();
        DbErrors.IsRefusedWrite(new TimeoutException()).Should().BeFalse();
        DbErrors.IsRefusedWrite(new DbUpdateConcurrencyException("ligne disparue")).Should().BeTrue("relancer n'y changera rien : la ligne n'existe plus");
    }
}
