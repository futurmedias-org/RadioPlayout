using System.Globalization;
using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Scheduling;
using Radio.Server.Tests.Scheduling;
using Radio.Server.Tests.Secours;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Heure libre sur une heure deja chargee (contrat 1.31) sur un vrai Kestrel, avec la station a l'antenne dans le processus (StationRuntime comme
/// StationHost) : PUT S/log/hours/{hour}/free rend 200 et l'heure a jour, la playlist d'antenne suit ; 409 avec la raison quand l'heure a commence ; audit
/// log.hour.free « (chargée) », refus compris. Sans station dans le processus, le 409 d'avant (FreeHourApiTests).
/// </summary>
public sealed class FreeHourOnAirApiTests : IAsyncLifetime
{
    private const string S = "/api/stations/RADIO";
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-freehour-onair-" + Guid.NewGuid().ToString("N"));
    private readonly FreeHourStation _st = new();
    private static readonly DateTime Hour = new DateTime(DateTime.UtcNow.Year, DateTime.UtcNow.Month, DateTime.UtcNow.Day, DateTime.UtcNow.Hour, 0, 0, DateTimeKind.Utc).AddHours(2);
    private AudioEngine _audio = null!;
    private DurableWriter _writer = null!;
    private StationPlayoutService _service = null!;
    private LogLoader _loader = null!;
    private ApiServer _api = null!;

    public async Task InitializeAsync()
    {
        var users = new UserService(_st.Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, Hour, Hour.AddHours(2), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, Hour, _st.ShowHourXml(TimeSpan.FromMinutes(59), extraHardAtMs: 38_000));

        var fmt = new AudioFormat(48000, 2);
        _audio = new AudioEngine(fmt, new NullAudioBackend(), new ConstDecoderFactory(), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 20));
        _writer = new DurableWriter(_st.Db);
        _service = new StationPlayoutService(_st.StationId, "RADIO", _st.Db, _audio, bus, new AirLockService(_st.Db), _writer,
            options: new StationPlayoutOptions(Automation: new AutomationOptions(CheckFilesExist: false)));
        await _service.StartAsync();
        _service.Engine.Stop();
        _loader = new LogLoader(_st.Db, scheduling: svc);
        // Comme StationHost : un seul chargeur pour la station, le contexte d'edition du moteur pour juger ce qui part.
        var runtime = new StationRuntime
        {
            Service = _service,
            ActionHost = new ServerActionHost(_service, _st.Db),
            SetLoadedHourFree = (hourUtc, isFree, by, from, ct) => _loader.SetLoadedHourFreeAsync(_st.StationId, _service.Store, hourUtc, isFree, () => DateTime.UtcNow, _service.Engine.EditContext, by, from, ct),
        };
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, Runtime = runtime, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        await _service.DisposeAsync();
        await _writer.DisposeAsync();
        _audio.Dispose();
        _st.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<HttpClient> HttpAsync()
    {
        using var api = new ApiClient(_api.BaseAddress);
        await api.LoginAsync("prog", "motdepasse6", "test");
        var http = new HttpClient { BaseAddress = _api.BaseAddress };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", api.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        return http;
    }

    private static string At(DateTime h) => h.ToString("yyyy-MM-ddTHH:mm:ssZ", CultureInfo.InvariantCulture);

    [Fact]
    public async Task A_loaded_hour_not_started_is_marked_free_the_air_playlist_follows_and_a_started_hour_is_refused_with_its_reason()
    {
        // L'heure chargee en avance (horizon long), pas la suivante : le marquage demande qu'elle ne soit pas chargee.
        await _loader.LoadDueHoursAsync(_st.StationId, _service.Store, DateTime.UtcNow, Hour - DateTime.UtcNow + TimeSpan.FromMinutes(1));
        _st.HourState(Hour).Should().Be(1);
        _st.HourState(Hour.AddHours(1)).Should().Be(0);

        using var http = await HttpAsync();
        using var ok = await http.PutAsJsonAsync($"{S}/log/hours/{At(Hour)}/free", new FreeHourRequest(true), ApiClient.Json);
        ok.StatusCode.Should().Be(HttpStatusCode.OK, await ok.Content.ReadAsStringAsync());
        var dto = (await ok.Content.ReadFromJsonAsync<LogHourDto>(ApiClient.Json))!;
        dto.IsFree.Should().BeTrue();
        dto.EditedBy.Should().Be("prog");
        var mine = _service.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == Hour).ToList();
        mine[0].Timing.Should().Be(EntryTiming.Hard, "son top reste");
        mine.Skip(1).Should().OnlyContain(e => e.Timing == EntryTiming.Normal, "son heure fixe interne est retirée dans la playlist d'antenne");

        // L'heure a commence a l'antenne (sa premiere ligne est partie) : refus avec la raison, rien ne change.
        _service.Store.Playlist.Mutate(list => list.First(e => e.LogHourUtc == Hour).Status = EntryStatus.Played);
        using var refused = await http.PutAsJsonAsync($"{S}/log/hours/{At(Hour)}/free", new FreeHourRequest(false), ApiClient.Json);
        refused.StatusCode.Should().Be(HttpStatusCode.Conflict);
        (await refused.Content.ReadFromJsonAsync<ApiErrorDto>(ApiClient.Json))!.Detail.Should().EndWith("a déjà commencé à l'antenne : elle ne peut plus être démarquée heure libre.");
        _st.Db().LogHours.AsNoTracking().Single(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == Hour).IsFree.Should().BeTrue();

        using var check = _st.Db();
        var audit = await check.Audit.Where(a => a.Action == "log.hour.free").OrderBy(a => a.Id).ToListAsync();
        audit.Select(a => (a.User, a.Success)).Should().Equal(("prog", true), ("prog", false));
        audit[0].Details.Should().Be($"{Hour:u} (chargée) : heure libre, 1 heure(s) imposée(s) retirée(s) dans la playlist");
        audit[1].Details.Should().StartWith($"{Hour:u} (chargée) : heure ordinaire refusée : l'heure de ");
    }
}
