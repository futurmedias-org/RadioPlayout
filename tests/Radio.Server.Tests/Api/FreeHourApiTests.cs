using System.Globalization;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Tests.Scheduling;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Heure libre et retrait d'un ecran (contrat 1.29) sur un vrai Kestrel : PUT S/log/hours/{hour}/free et
/// DELETE S/log/hours/{hour}/screens/{id} avec le droit programmation.log (un observateur recoit 403), 409 sur une heure chargee, audit
/// log.hour.free et log.screen.remove ecrits, refus compris, avec les spots retires.
/// </summary>
public sealed class FreeHourApiTests : IAsyncLifetime
{
    private const string S = "/api/stations/RADIO";
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-freehour-api-" + Guid.NewGuid().ToString("N"));
    private readonly FreeHourStation _st = new();
    private ApiServer _api = null!;
    // Heures a venir (l'API juge « passée » d'apres l'horloge reelle).
    private static readonly DateTime Hour = new DateTime(DateTime.UtcNow.Year, DateTime.UtcNow.Month, DateTime.UtcNow.Day, DateTime.UtcNow.Hour, 0, 0, DateTimeKind.Utc).AddHours(3);
    private int _screenId;

    public async Task InitializeAsync()
    {
        var users = new UserService(_st.Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, Hour, Hour.AddHours(2), new GenerationOptions(Seed: 3));
        using (var db = _st.Db())
        {
            var list = new LogList { StationId = _st.StationId, Code = "PUB15", Name = "Écran pub H15", InsertOffsetMin = 15 };
            db.LogLists.Add(list);
            await db.SaveChangesAsync();
            _screenId = list.Id;
            var spots = await db.MediaItems.Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Ad).OrderBy(m => m.Id).Take(2).ToListAsync();
            foreach (var h in new[] { Hour, Hour.AddHours(1) })
            {
                var screen = new LogHourRow { StationId = _st.StationId, LogListId = list.Id, HourStartUtc = h, ClockName = "Pub", State = 0 };
                for (int i = 0; i < spots.Count; i++)
                    screen.Entries.Add(new LogEntryRow
                    {
                        StationId = _st.StationId,
                        Position = i,
                        MediaItemId = spots[i].Id,
                        Kind = ItemKind.Ad,
                        Title = spots[i].Title,
                        Artist = spots[i].Artist,
                        FilePath = spots[i].FilePath,
                        DurationMs = spots[i].DurationMs,
                        CueOutMs = spots[i].DurationMs,
                        AirLengthMs = spots[i].DurationMs,
                        ScheduledAtUtc = h.AddMinutes(15).AddSeconds(30 * i)
                    });
                db.LogHours.Add(screen);
            }
            await db.SaveChangesAsync();
        }
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _st.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<HttpClient> HttpAsync(string user, string password)
    {
        using var api = new ApiClient(_api.BaseAddress);
        await api.LoginAsync(user, password, "test");
        var http = new HttpClient { BaseAddress = _api.BaseAddress };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", api.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        return http;
    }

    private static string At(DateTime h) => h.ToString("yyyy-MM-ddTHH:mm:ssZ", CultureInfo.InvariantCulture);

    [Fact]
    public async Task Marking_a_free_hour_needs_the_log_right_is_refused_on_a_loaded_hour_and_is_audited()
    {
        using var prog = await HttpAsync("prog", "motdepasse6");
        using var ok = await prog.PutAsJsonAsync($"{S}/log/hours/{At(Hour)}/free", new FreeHourRequest(true), ApiClient.Json);
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        var hour = (await ok.Content.ReadFromJsonAsync<LogHourDto>(ApiClient.Json))!;
        hour.IsFree.Should().BeTrue();
        hour.EditedBy.Should().Be("prog");

        using var visiteur = await HttpAsync("visiteur", "motdepasse3");
        using (var refused = await visiteur.PutAsJsonAsync($"{S}/log/hours/{At(Hour)}/free", new FreeHourRequest(false), ApiClient.Json))
            refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);

        using (var db = _st.Db()) await db.LogHours.Where(h => h.LogListId == 0 && h.HourStartUtc == Hour.AddHours(1)).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        using var loaded = await prog.PutAsJsonAsync($"{S}/log/hours/{At(Hour.AddHours(1))}/free", new FreeHourRequest(true), ApiClient.Json);
        loaded.StatusCode.Should().Be(HttpStatusCode.Conflict);
        (await loaded.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json))!.Detail.Should().Contain("déjà chargée dans la playlist d'antenne");

        using var check = _st.Db();
        var audit = await check.Audit.Where(a => a.Action == "log.hour.free").OrderBy(a => a.Id).ToListAsync();
        audit.Select(a => (a.User, a.Success)).Should().Equal(("prog", true), ("prog", false));
        audit[0].Details.Should().Be($"{Hour:u} : heure libre");
        audit[1].Details.Should().StartWith($"{Hour.AddHours(1):u} : heure libre refusée : L'heure de ");
    }

    [Fact]
    public async Task Removing_a_screen_from_an_hour_returns_the_main_hour_names_the_spots_in_the_audit_and_is_refused_once_loaded()
    {
        using var prog = await HttpAsync("prog", "motdepasse6");
        using var ok = await prog.DeleteAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}");
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        (await ok.Content.ReadFromJsonAsync<LogHourDto>(ApiClient.Json))!.LogListId.Should().Be(LogListDto.MainId, "l'heure principale a jour");
        using (var db = _st.Db()) (await db.LogEntries.CountAsync(e => e.LogHour!.LogListId == _screenId && e.LogHour.HourStartUtc == Hour)).Should().Be(0);

        using (var db = _st.Db()) await db.LogHours.Where(h => h.LogListId == 0 && h.HourStartUtc == Hour.AddHours(1)).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        using var loaded = await prog.DeleteAsync($"{S}/log/hours/{At(Hour.AddHours(1))}/screens/{_screenId}");
        loaded.StatusCode.Should().Be(HttpStatusCode.Conflict);

        using var check = _st.Db();
        var audit = await check.Audit.Where(a => a.Action == "log.screen.remove").OrderBy(a => a.Id).ToListAsync();
        audit.Select(a => a.Success).Should().Equal(true, false);
        audit[0].Details.Should().Be($"{Hour:u} : écran « Écran pub H15 » (liste {_screenId}), 2 ligne(s) retirée(s) : « Annonceur — Spot 0 », « Annonceur — Spot 1 »");
        (await check.LogEntries.CountAsync(e => e.LogHour!.LogListId == _screenId && e.LogHour.HourStartUtc == Hour.AddHours(1))).Should().Be(2, "rien n'a bouge");
    }
}
