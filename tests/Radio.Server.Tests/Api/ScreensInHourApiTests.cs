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
/// Ecrans dans une heure du LOG (contrat 1.34) sur un vrai Kestrel : DELETE S/log/hours/{hour}/screens/{listId}/entries/{entryId} et
/// POST S/log/hours/{hour}/screens/{listId}/move avec le droit programmation.log (un observateur recoit 403), 404 avec corps sur une copie perimee,
/// 409 sur une version perimee ou une heure chargee, audit log.screen.line.remove et log.screen.move ecrits, refus compris.
/// </summary>
public sealed class ScreensInHourApiTests : IAsyncLifetime
{
    private const string S = "/api/stations/RADIO";
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-screens-api-" + Guid.NewGuid().ToString("N"));
    private readonly FreeHourStation _st = new();
    private ApiServer _api = null!;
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
            LogEntryRow Row(MediaItem m, int pos, DateTime h, int? screen) => new()
            {
                StationId = _st.StationId,
                Position = pos,
                MediaItemId = m.Id,
                Kind = ItemKind.Ad,
                Title = m.Title,
                Artist = m.Artist,
                FilePath = m.FilePath,
                DurationMs = m.DurationMs,
                CueOutMs = m.DurationMs,
                AirLengthMs = m.DurationMs,
                ScheduledAtUtc = h.AddMinutes(15).AddSeconds(30 * pos),
                ScreenListId = screen,
                ScreenName = screen is null ? null : list.Name,
            };
            foreach (var h in new[] { Hour, Hour.AddHours(1) })
            {
                // Ecran integre a l'heure principale (creneau Ecran) : ses lignes, et leurs copies a la quatrieme place de l'heure principale.
                var screen = new LogHourRow { StationId = _st.StationId, LogListId = list.Id, HourStartUtc = h, ClockName = "Pub", State = ScreenIntegration.IntegratedState };
                for (int i = 0; i < spots.Count; i++) screen.Entries.Add(Row(spots[i], i, h, null));
                db.LogHours.Add(screen);
                var main = await db.LogHours.Include(x => x.Entries).SingleAsync(x => x.StationId == _st.StationId && x.LogListId == 0 && x.HourStartUtc == h);
                foreach (var e in main.Entries.Where(e => e.Position >= 3)) e.Position += spots.Count;
                for (int i = 0; i < spots.Count; i++) { var c = Row(spots[i], 3 + i, h, list.Id); c.LogHourId = main.Id; main.Entries.Add(c); }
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

    private long CopyId(DateTime hour, int rank)
    {
        using var db = _st.Db();
        return db.LogEntries.Where(e => e.ScreenListId == _screenId && e.LogHour!.LogListId == 0 && e.LogHour.HourStartUtc == hour).OrderBy(e => e.Position).Select(e => e.Id).ToList()[rank];
    }

    [Fact]
    public async Task Removing_a_spot_needs_the_log_right_is_audited_and_a_stale_copy_answers_404_with_a_reason()
    {
        long copy = CopyId(Hour, 1);
        using var visiteur = await HttpAsync("visiteur", "motdepasse3");
        using (var refused = await visiteur.DeleteAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/entries/{copy}"))
            refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);

        using var prog = await HttpAsync("prog", "motdepasse6");
        using var ok = await prog.DeleteAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/entries/{copy}");
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        var hour = (await ok.Content.ReadFromJsonAsync<LogHourDto>(ApiClient.Json))!;
        hour.LogListId.Should().Be(LogListDto.MainId);
        hour.Entries.Where(e => e.ScreenListId == _screenId).Should().ContainSingle().Which.Title.Should().Be("Spot 0");

        using var stale = await prog.DeleteAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/entries/{copy}");
        stale.StatusCode.Should().Be(HttpStatusCode.NotFound);
        (await stale.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json))!.Detail.Should().Contain("relisez l'heure", "un 404 avec corps : pas un serveur trop ancien");

        using var check = _st.Db();
        var audit = await check.Audit.Where(a => a.Action == "log.screen.line.remove").OrderBy(a => a.Id).ToListAsync();
        audit.Select(a => a.Success).Should().Equal(true, false);
        audit[0].Details.Should().Be($"{Hour:u} : « Annonceur — Spot 1 » retiré de l'écran « Écran pub H15 » (liste {_screenId})");
    }

    [Fact]
    public async Task Moving_a_screen_needs_the_log_right_checks_the_version_and_is_refused_once_loaded()
    {
        int version;
        using (var db = _st.Db()) version = (await db.LogHours.SingleAsync(h => h.LogListId == 0 && h.HourStartUtc == Hour)).Version;
        using var visiteur = await HttpAsync("visiteur", "motdepasse3");
        using (var refused = await visiteur.PostAsJsonAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/move", new ScreenMoveRequest(0, version), ApiClient.Json))
            refused.StatusCode.Should().Be(HttpStatusCode.Forbidden);

        using var prog = await HttpAsync("prog", "motdepasse6");
        using (var preview = await prog.PostAsJsonAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/move/preview", new ScreenMoveRequest(1), ApiClient.Json))
        {
            preview.StatusCode.Should().Be(HttpStatusCode.OK);
            var p = (await preview.Content.ReadFromJsonAsync<ScreenMovePreviewDto>(ApiClient.Json))!;
            (p.Position, p.FixedTimeUtc, p.CutMs).Should().Be((1, (DateTime?)null, 0), "ecran sans heure fixe : aucune coupure");
        }
        using var ok = await prog.PostAsJsonAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/move", new ScreenMoveRequest(1, version), ApiClient.Json);
        ok.StatusCode.Should().Be(HttpStatusCode.OK);
        var hour = (await ok.Content.ReadFromJsonAsync<LogHourDto>(ApiClient.Json))!;
        hour.Entries.ToList().FindIndex(e => e.ScreenListId == _screenId).Should().Be(1);
        hour.Version.Should().Be(version + 1);

        using var stale = await prog.PostAsJsonAsync($"{S}/log/hours/{At(Hour)}/screens/{_screenId}/move", new ScreenMoveRequest(0, version), ApiClient.Json);
        stale.StatusCode.Should().Be(HttpStatusCode.Conflict);
        (await stale.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json))!.Detail.Should().Contain("modifiée entre-temps");

        using (var db = _st.Db()) await db.LogHours.Where(h => h.LogListId == 0 && h.HourStartUtc == Hour.AddHours(1)).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        using var loaded = await prog.PostAsJsonAsync($"{S}/log/hours/{At(Hour.AddHours(1))}/screens/{_screenId}/move", new ScreenMoveRequest(0), ApiClient.Json);
        loaded.StatusCode.Should().Be(HttpStatusCode.Conflict);

        using var check = _st.Db();
        var audit = await check.Audit.Where(a => a.Action == "log.screen.move").OrderBy(a => a.Id).ToListAsync();
        audit.Select(a => a.Success).Should().Equal(true, false, false);
        audit[0].Details.Should().Be($"{Hour:u} : écran « Écran pub H15 » (liste {_screenId}) déplacé en position 2");
    }
}
