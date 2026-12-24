using System.Net;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Tests.Scheduling;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Retrait groupe de lignes du log par l'API (contrat 1.32) sur un vrai Kestrel : POST S/log/entries/remove rend les lignes retirees,
/// les gardees avec leur raison et les heures a jour ; une seule ligne d'audit log.entries.remove nomme tout ; droit programmation.log (un animateur
/// recoit 403, rien ne part) ; demande vide : 400 audite.
/// </summary>
public sealed class BulkRemovalApiTests : IAsyncLifetime
{
    private const string S = "/api/stations/RADIO";
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-bulkremove-api-" + Guid.NewGuid().ToString("N"));
    private GenerationStation _st = null!;
    private ApiServer _api = null!;
    private DateTime _hour;

    public async Task InitializeAsync()
    {
        _st = await GenerationStation.CreateAsync();
        var users = new UserService(_st.Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        // Demain : heures a venir, quelle que soit l'heure a laquelle le test tourne.
        _hour = GridResolver.FloorHour(DateTime.UtcNow).AddDays(1);
        await new SchedulingService(_st.Db).GenerateAsync(_st.StationId, _hour, _hour.AddHours(2), new GenerationOptions(Seed: 3));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _st.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var client = new ApiClient(_api.BaseAddress);
        await client.LoginAsync(user, password, "test");
        return client;
    }

    private async Task<List<(string Detail, bool Success)>> AuditAsync()
    {
        using var db = _st.Db();
        return (await db.Audit.AsNoTracking().Where(a => a.Action == "log.entries.remove").OrderBy(a => a.Id).Select(a => new { a.Details, a.Success }).ToListAsync())
            .Select(a => (a.Details ?? "", a.Success)).ToList();
    }

    private async Task<LogHourDto> HourAsync(DateTime h) => (await new SchedulingService(_st.Db).GetHourAsync(_st.StationId, h))!;

    [Fact]
    public async Task Lines_of_two_hours_leave_in_one_call_and_one_audit_line_names_them()
    {
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(LogBulkRemoval.FirstContractMinor);
        var a = await HourAsync(_hour);
        var b = await HourAsync(_hour.AddHours(1));
        using (var db = _st.Db())
        {
            var row = await db.LogEntries.SingleAsync(e => e.Id == a.Entries[2].Id);
            row.Kind = ItemKind.Voicetrack; row.Title = "Voix de l'animateur";
            await db.SaveChangesAsync();
        }
        using var prog = await LoginAsync("prog", "motdepasse6");
        var ids = new[] { a.Entries[1].Id, a.Entries[2].Id, a.Entries[3].Id, b.Entries[4].Id };

        var done = await prog.PostAsync<LogEntriesRemovalDto>($"{S}/log/entries/remove", new LogEntriesRemovalRequest(ids));

        done.Removed.Select(r => r.EntryId).Should().Equal(a.Entries[1].Id, a.Entries[3].Id, b.Entries[4].Id);
        done.Kept.Should().ContainSingle().Which.Should().Be(new LogEntryRemovalLineDto(a.Entries[2].Id, _hour, a.Entries[2].Artist, "Voix de l'animateur", LogBulkRemoval.KeptVoice));
        done.Hours.Select(h => h.HourStartUtc).Should().Equal(_hour, _hour.AddHours(1));
        done.Hours[0].Entries.Should().HaveCount(a.Entries.Count - 2);
        done.Hours[0].EditedBy.Should().Be("prog");
        (await HourAsync(_hour)).Version.Should().Be(a.Version + 1);

        var audit = await AuditAsync();
        audit.Should().ContainSingle("une seule ligne d'audit pour toute la demande");
        audit[0].Success.Should().BeTrue();
        audit[0].Detail.Should().StartWith("3 retirée(s), 1 gardée(s) · retirées : ").And.Contain($"« {MediaDeleteRules.Label(a.Entries[1].Artist, a.Entries[1].Title)} »")
            .And.Contain($"« {MediaDeleteRules.Label(b.Entries[4].Artist, b.Entries[4].Title)} »")
            .And.EndWith($" · gardées : « {MediaDeleteRules.Label(a.Entries[2].Artist, "Voix de l'animateur")} » ({LogBulkRemoval.KeptVoice})");
    }


    [Fact]
    public async Task A_database_failure_on_the_second_hour_answers_what_left_and_what_stayed_and_writes_the_audit()
    {
        var a = await HourAsync(_hour);
        var b = await HourAsync(_hour.AddHours(1));
        long secondId;
        using (var db = _st.Db())
        {
            secondId = await db.LogHours.Where(h => h.HourStartUtc == _hour.AddHours(1) && h.LogListId == 0).Select(h => h.Id).SingleAsync();
            // Panne reelle de la base sur la seconde heure : toute ecriture de sa ligne d'heure est refusee.
            string trigger = "CREATE TRIGGER panne_heure BEFORE UPDATE ON LogHours WHEN OLD.Id = " + secondId.ToString(System.Globalization.CultureInfo.InvariantCulture) + " BEGIN SELECT RAISE(ABORT, 'panne simulée'); END;";
            await db.Database.ExecuteSqlRawAsync(trigger);
        }
        using var prog = await LoginAsync("prog", "motdepasse6");
        var ids = new[] { a.Entries[1].Id, b.Entries[2].Id };

        var done = await prog.PostAsync<LogEntriesRemovalDto>($"{S}/log/entries/remove", new LogEntriesRemovalRequest(ids));

        done.Removed.Select(r => r.EntryId).Should().Equal(a.Entries[1].Id);
        done.Kept.Should().ContainSingle().Which.Reason.Should().Be(LogBulkRemoval.KeptServerError);
        done.Kept[0].EntryId.Should().Be(b.Entries[2].Id);
        done.Hours.Select(h => h.HourStartUtc).Should().Equal(_hour);
        (await HourAsync(_hour.AddHours(1))).Entries.Should().HaveCount(b.Entries.Count);
        var audit = await AuditAsync();
        audit.Should().ContainSingle();
        audit[0].Success.Should().BeTrue("une ligne est partie");
        audit[0].Detail.Should().StartWith("1 retirée(s), 1 gardée(s) · retirées : ").And.EndWith($"({LogBulkRemoval.KeptServerError})");
    }
    [Fact]
    public async Task A_host_without_the_log_right_is_refused_and_an_empty_request_is_a_400()
    {
        var a = await HourAsync(_hour);
        using var julie = await LoginAsync("julie", "motdepasse2");
        var forbidden = await Assert.ThrowsAsync<ApiException>(() => julie.PostAsync<LogEntriesRemovalDto>($"{S}/log/entries/remove", new LogEntriesRemovalRequest(new[] { a.Entries[1].Id })));
        forbidden.Status.Should().Be(HttpStatusCode.Forbidden);
        (await HourAsync(_hour)).Entries.Should().HaveCount(a.Entries.Count);

        using var prog = await LoginAsync("prog", "motdepasse6");
        var empty = await Assert.ThrowsAsync<ApiException>(() => prog.PostAsync<LogEntriesRemovalDto>($"{S}/log/entries/remove", new LogEntriesRemovalRequest(Array.Empty<long>())));
        empty.Status.Should().Be(HttpStatusCode.BadRequest);
        empty.Error!.Detail.Should().Be("Aucune ligne à retirer.");
        (await AuditAsync()).Should().ContainSingle().Which.Success.Should().BeFalse();
    }
}
