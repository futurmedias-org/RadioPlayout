using System.Net;
using System.Net.Http.Headers;
using System.Text.Json;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Data;
using Radio.Server.Tests.Scheduling;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Creneau d'horloge « Condition » par l'API (contrat 1.30) sur un vrai Kestrel : PUT S/clocks enregistre les cas et GET S/clocks les
/// rend ; un creneau Condition sans cas ou invalide est refuse (400) ; un poste qui annonce moins de 1.30 lit ces horloges mais ne peut pas les
/// ecraser (409, rien n'est ecrit) et continue de faire tout le reste.
/// </summary>
public sealed class ClockConditionApiTests : IAsyncLifetime
{
    private const string S = "/api/stations/RADIO";
    private const int WeekDays = 0b0111110;
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-condition-api-" + Guid.NewGuid().ToString("N"));
    private GenerationStation _st = null!;
    private ApiServer _api = null!;
    private int _music;
    private long _jingle;

    public async Task InitializeAsync()
    {
        _st = await GenerationStation.CreateAsync();
        using (var db = _st.Db())
        {
            _music = await db.Categories.Where(c => c.StationId == _st.StationId && c.Kind == ItemKind.Music).Select(c => c.Id).FirstAsync();
            _jingle = await db.MediaItems.Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Jingle).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        }
        await new UserService(_st.Db).UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _st.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync()
    {
        var client = new ApiClient(_api.BaseAddress);
        await client.LoginAsync("prog", "motdepasse6", "test");
        return client;
    }

    /// <summary>Un poste d'un contrat anterieur : memes droits, autre en-tete, JSON ecrit a la main comme il l'enverrait.</summary>
    private HttpClient OldPost(ApiClient session, string contract = "1.29")
    {
        var http = new HttpClient { BaseAddress = _api.BaseAddress };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", session.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", contract);
        return http;
    }

    private static StringContent Json(object body) => new(JsonSerializer.Serialize(body), System.Text.Encoding.UTF8, "application/json");

    private PickSourceDto Music => new(_music, null, null, null, null, null, null, null);
    private ClockSlotBranchDto Morning => new(WeekDays, 6 * 60 + 30, 9 * 60 + 15, ClockSlotKind.Item, _jingle, null, "Matin");

    private ClockDto Clock(string code, params ClockSlotBranchDto[] branches) => new(0, 0, code, "Horloge " + code, null, null, new[]
    {
        new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null),
        new ClockSlotDto(0, 1, ClockSlotKind.Condition, "Selon l'heure", 30 * 60_000, 2, null, null, None, null, null, 1, null, null, branches),
        new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, Music, null, null),
    });

    private async Task<int> BranchRowsAsync()
    {
        using var db = _st.Db();
        return await db.ClockSlotBranches.CountAsync();
    }

    [Fact]
    public async Task A_condition_slot_is_saved_and_read_back_through_the_api()
    {
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(ClockConditions.FirstContractMinor);
        using var prog = await LoginAsync();
        var saved = await prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR", Morning, new ClockSlotBranchDto(1 << (int)DayOfWeek.Friday, 23 * 60, 2 * 60, ClockSlotKind.Pick, null, Music)));
        saved.Slots[1].Branches.Should().HaveCount(3, "« Sinon » est ajouté par le serveur");
        saved.Slots[1].Branches![2].Should().Be(ClockConditions.Otherwise());

        var read = (await prog.GetAsync<List<ClockDto>>($"{S}/clocks")).Single(c => c.Code == "JOUR");
        read.Slots[1].Kind.Should().Be(ClockSlotKind.Condition);
        read.Slots[1].Branches.Should().Equal(saved.Slots[1].Branches);
        read.Slots[0].Branches.Should().BeNull();

        // Sur le fil : la nature voyage en nombre, les cas dans « branches », jours et minutes en entiers.
        using var raw = OldPost(prog, ContractVersion.Full);
        using var doc = JsonDocument.Parse(await raw.GetStringAsync($"{S}/clocks"));
        var slot = doc.RootElement.EnumerateArray().Single(c => c.GetProperty("code").GetString() == "JOUR").GetProperty("slots")[1];
        slot.GetProperty("kind").GetInt32().Should().Be(9);
        var first = slot.GetProperty("branches")[0];
        (first.GetProperty("daysMask").GetInt32(), first.GetProperty("fromMinute").GetInt32(), first.GetProperty("toMinute").GetInt32(), first.GetProperty("kind").GetInt32(), first.GetProperty("mediaItemId").GetInt64(), first.GetProperty("label").GetString())
            .Should().Be((WeekDays, 390, 555, 1, _jingle, "Matin"));
        slot.GetProperty("branches")[2].GetProperty("kind").ValueKind.Should().Be(JsonValueKind.Null, "« rien »");
    }

    [Fact]
    public async Task A_condition_without_cases_or_with_an_invalid_case_is_refused_with_400()
    {
        using var prog = await LoginAsync();
        var none = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR")));
        none.Status.Should().Be(HttpStatusCode.BadRequest);
        none.Error!.Error.Should().Be("requête invalide");
        none.Error.Detail.Should().StartWith("Créneau 2 (condition), aucun cas");

        var empty = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR", Morning with { FromMinute = 300, ToMinute = 300 })));
        empty.Status.Should().Be(HttpStatusCode.BadRequest);
        empty.Error!.Detail.Should().Be("Créneau 2 (condition), cas 1 : la fin doit différer du début.");

        var noDay = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR", Morning with { DaysMask = 0 })));
        noDay.Error!.Detail.Should().Be("Créneau 2 (condition), cas 1 : cochez au moins un jour.");

        (await prog.GetAsync<List<ClockDto>>($"{S}/clocks")).Should().NotContain(c => c.Code == "JOUR", "un refus n'enregistre rien");
        (await BranchRowsAsync()).Should().Be(0);
    }

    [Fact]
    public async Task A_condition_in_the_clock_of_a_screen_is_refused_with_400()
    {
        // Relecture : l'heure d'un ecran passe a la minute d'insertion de sa liste, la condition y serait jugee au debut de l'heure.
        int screen;
        using (var db = _st.Db())
        {
            var list = new LogList { StationId = _st.StationId, Code = "ECR45", Name = "Écran de 45", InsertOffsetMin = 45, TargetMs = 180_000 };
            db.LogLists.Add(list);
            await db.SaveChangesAsync();
            screen = list.Id;
        }
        using var prog = await LoginAsync();
        var screenClock = Clock("ECRAN45", Morning) with { LogListId = screen };
        var refused = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<ClockDto>($"{S}/clocks", screenClock));
        refused.Status.Should().Be(HttpStatusCode.BadRequest);
        refused.Error!.Detail.Should().Be($"{ClockConditions.MainListOnly} (créneau 2)");
        ClockConditions.ListProblem(screen, screenClock.Slots).Should().Be(ClockConditions.MainListOnly, "le poste dit la même chose avant d'envoyer");
        ClockConditions.ListProblem(LogListDto.MainId, screenClock.Slots).Should().BeNull();

        // Une horloge d'ecran deja enregistree ne recoit pas de condition non plus.
        var plain = await prog.PutAsync<ClockDto>($"{S}/clocks", screenClock with { Slots = new[] { screenClock.Slots[0], screenClock.Slots[2] } });
        var added = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<ClockDto>($"{S}/clocks", screenClock with { Id = plain.Id }));
        added.Status.Should().Be(HttpStatusCode.BadRequest);
        (await BranchRowsAsync()).Should().Be(0, "un refus n'enregistre rien");
        // La meme horloge dans la liste principale passe.
        (await prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR", Morning))).Slots[1].Branches.Should().HaveCount(2);
    }

    [Fact]
    public async Task A_post_below_1_30_reads_the_clock_but_cannot_overwrite_it_and_nothing_is_written()
    {
        using var prog = await LoginAsync();
        var saved = await prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR", Morning));
        using var old = OldPost(prog);

        // Il lit l'horloge : le creneau est la, de nature 9 ; il ignore « branches ».
        using var list = JsonDocument.Parse(await old.GetStringAsync($"{S}/clocks"));
        var mine = list.RootElement.EnumerateArray().Single(c => c.GetProperty("code").GetString() == "JOUR");
        mine.GetProperty("slots")[1].GetProperty("kind").GetInt32().Should().Be(9);

        // Il la renvoie comme il la connait : le creneau sans ses cas (ou change en une nature qu'il connait, ou retire).
        object Slot(int position, int kind, int offsetMs = 0, int timing = 0, int? category = null) => new { id = 0, position, kind, label = (string?)null, offsetMs, timing, mediaItemId = (long?)null, musicTemplateId = (int?)null, source = new { categoryId = category }, fillUntilMs = (int?)null, maxItems = (int?)null, block = 1 };
        object Body(int id, string code, params object[] slots) => new { id, stationId = 0, code, name = "Retouchée par un ancien poste", color = (string?)null, notes = (string?)null, slots, logListId = 0 };
        var attempts = new (string What, object Body)[]
        {
            ("sans ses cas", Body(saved.Id, "JOUR", Slot(0, 3, 0, 1), Slot(1, 9, 30 * 60_000, 2), Slot(2, 4, category: _music))),
            ("changé en titre tiré", Body(saved.Id, "JOUR", Slot(0, 3, 0, 1), Slot(1, 0, category: _music), Slot(2, 4, category: _music))),
            ("créneau retiré", Body(saved.Id, "JOUR", Slot(0, 3, 0, 1), Slot(1, 4, category: _music))),
            ("dupliquée", Body(0, "COPIE", Slot(0, 3, 0, 1), Slot(1, 9, 30 * 60_000, 2), Slot(2, 4, category: _music))),
        };
        foreach (var (what, body) in attempts)
        {
            using var put = await old.PutAsync($"{S}/clocks", Json(body));
            put.StatusCode.Should().Be(HttpStatusCode.Conflict, what);
            var error = JsonSerializer.Deserialize<ApiErrorDto>(await put.Content.ReadAsStringAsync(), new JsonSerializerOptions(JsonSerializerDefaults.Web))!;
            (error.Error, error.Detail).Should().Be(("opération refusée", ClockConditions.TooOldPoste), what);
        }
        var after = await prog.GetAsync<List<ClockDto>>($"{S}/clocks");
        after.Should().NotContain(c => c.Code == "COPIE");
        var kept = after.Single(c => c.Code == "JOUR");
        (kept.Id, kept.Name).Should().Be((saved.Id, saved.Name));
        kept.Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Marker, ClockSlotKind.Condition, ClockSlotKind.Fill);
        kept.Slots[1].Branches.Should().Equal(saved.Slots[1].Branches, "la base n'a pas bougé");
        (await BranchRowsAsync()).Should().Be(2);
    }

    [Fact]
    public async Task A_post_below_1_30_still_does_everything_else()
    {
        using var prog = await LoginAsync();
        var conditional = await prog.PutAsync<ClockDto>($"{S}/clocks", Clock("JOUR", Morning));
        using var old = OldPost(prog);

        // Une horloge sans condition : il la cree et la modifie comme avant.
        object Slot(int position, int kind, int timing = 0) => new { id = 0, position, kind, label = (string?)null, offsetMs = 0, timing, mediaItemId = (long?)null, musicTemplateId = (int?)null, source = new { categoryId = kind == 4 ? _music : (int?)null }, fillUntilMs = (int?)null, maxItems = (int?)null, block = 1 };
        using var created = await old.PutAsync($"{S}/clocks", Json(new { id = 0, stationId = 0, code = "NUIT", name = "Nuit", slots = new[] { Slot(0, 3, 1), Slot(1, 4) }, logListId = 0 }));
        created.StatusCode.Should().Be(HttpStatusCode.OK, await created.Content.ReadAsStringAsync());
        int nightId = JsonDocument.Parse(await created.Content.ReadAsStringAsync()).RootElement.GetProperty("id").GetInt32();
        using var renamed = await old.PutAsync($"{S}/clocks", Json(new { id = nightId, stationId = 0, code = "NUIT", name = "Nuit douce", slots = new[] { Slot(0, 3, 1), Slot(1, 4) }, logListId = 0 }));
        renamed.StatusCode.Should().Be(HttpStatusCode.OK);
        (await prog.GetAsync<List<ClockDto>>($"{S}/clocks")).Single(c => c.Code == "NUIT").Name.Should().Be("Nuit douce");

        // La grille, la generation et le log : l'horloge a condition s'affecte et se genere, ses lignes sont des lignes ordinaires.
        var monday = new DateTime(2026, 11, 9, 6, 0, 0, DateTimeKind.Utc); // lundi 07:00 a Paris
        using var grid = await old.PutAsync($"{S}/grid", Json(new[] { new { dayOfWeek = 1, hour = 7, clockId = conditional.Id, rotation = "default", logListId = 0 } }));
        grid.StatusCode.Should().Be(HttpStatusCode.OK, await grid.Content.ReadAsStringAsync());
        using var generated = await old.PostAsync($"{S}/log/generate", Json(new { fromUtc = monday, toUtc = monday.AddHours(1), overwrite = true, seed = 3, logListId = 0, allLists = false }));
        generated.StatusCode.Should().Be(HttpStatusCode.OK, await generated.Content.ReadAsStringAsync());
        using var hours = JsonDocument.Parse(await old.GetStringAsync($"{S}/log/hours?from={Uri.EscapeDataString(monday.ToString("O"))}&to={Uri.EscapeDataString(monday.AddHours(1).ToString("O"))}&entries=true&list=0"));
        hours.RootElement.GetArrayLength().Should().Be(1);
        hours.RootElement[0].GetProperty("entries").GetArrayLength().Should().BeGreaterThan(5);

        // Il peut supprimer l'horloge a condition : un geste explicite, pas un ecrasement.
        using var deleted = await old.DeleteAsync($"{S}/clocks/{conditional.Id}");
        deleted.StatusCode.Should().Be(HttpStatusCode.OK);
        (await BranchRowsAsync()).Should().Be(0);
    }
}
