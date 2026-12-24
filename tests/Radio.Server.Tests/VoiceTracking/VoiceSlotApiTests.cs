using System.Net;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.VoiceTracking.VoiceSlotTestData;

namespace Radio.Server.Tests.VoiceTracking;

/// <summary>
/// Voix preparees a l'avance par l'API (contrat 1.13), Kestrel reel en mode « donnees seules » (sans FFmpeg) sur SQLite, par le client HTTP du
/// poste : lecture des voix a preparer, remplissage d'un emplacement en un appel ou avec un voice track deja depose, vidage, voix libre ; droits
/// de l'animateur (ses stations seulement, rien d'autre dans le log), de l'observateur et du programmateur ; refus lisibles ; audit.
/// </summary>
public sealed class VoiceSlotApiTests : IAsyncLifetime
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-vslot-api-" + Guid.NewGuid().ToString("N"));
    /// <summary>Heure planifiee dans deux jours (jamais commencee pendant le test).</summary>
    private readonly DateTime _hour = GridResolver.FloorHour(DateTime.UtcNow).AddDays(2);
    private Seeded _radio = null!;
    private Seeded _other = null!;
    private ApiServer? _api;

    public VoiceSlotApiTests()
    {
        _options = _database.Options;
    }

    private RadioDbContext Db() => new(_options);
    private static readonly TimeZoneInfo Paris = GridResolver.FindTimeZone("Europe/Paris");
    private DateOnly LocalDate => DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(_hour, Paris));

    public async Task InitializeAsync()
    {
        using (var db = Db()) await db.Database.EnsureCreatedAsync();
        _radio = await SeedAsync(Db);
        _other = await SeedAsync(Db, "AUTRE", "Autre radio");
        var sched = new SchedulingService(Db);
        await sched.GenerateAsync(_radio.StationId, _hour, _hour.AddHours(2), new GenerationOptions(Seed: 3));
        await sched.GenerateAsync(_other.StationId, _hour, _hour.AddHours(1), new GenerationOptions(Seed: 3));
        var users = new UserService(Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"),
            new ApiContext { Db = Db, VoiceTrackRoot = Path.Combine(_root, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        if (_api is not null) await _api.DisposeAsync();
        _database.Dispose();
        try { Directory.Delete(_root, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var c = new ApiClient(_api!.BaseAddress);
        await c.LoginAsync(user, password, "test");
        return c;
    }

    private async Task<LogHourDto> HourAsync(int stationId, DateTime hour) => (await new SchedulingService(Db).GetHourAsync(stationId, hour))!;

    /// <summary>Prise locale du poste : un WAV ecrit sur disque et le plan de la session (voix, marqueurs revises du precedent).</summary>
    private VoiceTrackPlanResult Plan(int ms, string title, CuePointsDto? previousCues = null)
    {
        Directory.CreateDirectory(_root);
        string path = Path.Combine(_root, Guid.NewGuid().ToString("N") + ".wav");
        using (var f = File.Create(path)) Wav(ms).CopyTo(f);
        var vt = new PlaylistEntry
        {
            Kind = ItemKind.Voicetrack,
            Title = title,
            Artist = VoiceTrackConventions.Artist,
            FilePath = path,
            DurationMs = ms,
            Cues = new CuePointsDto(150, ms - 250, null, null, ms - 1500, null, 0, 0),
            Duck = new VoiceDuckDto(-10, 400, 800),
        };
        return new VoiceTrackPlanResult(vt, previousCues, new VoiceTrackTimeline(null, null, ms), Array.Empty<string>());
    }

    private static async Task<HttpStatusCode> StatusOf(Func<Task> call)
    {
        try { await call(); return HttpStatusCode.OK; }
        catch (ApiException ex) { return ex.Status; }
    }

    [Fact]
    public async Task Host_lists_fills_records_again_clears_and_poses_free_voices_on_his_station()
    {
        var julie = await LoginAsync("julie", "motdepasse2");
        var log = new ApiLogStore(julie, "RADIO");
        var vts = new ApiVoiceTrackStore(julie, "RADIO", "Julie");

        var schedule = await log.GetVoiceTrackScheduleAsync(_radio.StationId, LocalDate, 1);
        schedule.StationCode.Should().Be("RADIO");
        schedule.Days.Should().ContainSingle();
        var items = schedule.Days.Single().Hours.SelectMany(h => h.Items).Where(i => i.HourStartUtc == _hour).ToList();
        items.Should().HaveCount(2).And.OnlyContain(i => i.State == VoiceTrackScheduleState.ToRecord && i.Kind == VoiceTrackScheduleKind.Slot && i.Editable);
        var opening = items.Single(i => i.Label == OpeningLabel);
        opening.Previous!.Title.Should().Be("Jingle station");
        opening.Next!.Kind.Should().Be(ItemKind.Music);

        // Remplir en un appel : depot du WAV + emplacement vise par son identifiant de ligne.
        var placed = await vts.CommitToSlotAsync(_radio.StationId, Plan(10_000, "VT : ouverture", new CuePointsDto(0, 8_000, null, null, 6_500, null, 2_000, 0)), opening.LogEntryId);
        placed.Track.RecordedBy.Should().Be("Julie");
        var line = placed.Hour!.Entries.Single(e => e.Id == opening.LogEntryId);
        line.MediaItemId.Should().Be(placed.Track.MediaItemId);
        line.VoiceSlotMs.Should().Be(OpeningMs);
        line.Duck.Should().Be(new VoiceDuckDto(-10, 400, 800));
        placed.Hour.Entries[0].Cues.SegueMs.Should().Be(6_500, "le jingle précédent est révisé");

        // Reenregistrer avec un voice track deja depose (prise deposee seule, puis posee) ; puis vider.
        var retake = await vts.CommitOverlayAsync(_radio.StationId, new VoiceOverlayDto(null, Plan(7_000, "VT : ouverture (2)").VoiceTrack.FilePath, "VT : ouverture (2)", 7_000, 0, 7_000, 0));
        var refilled = await log.FillVoiceSlotAsync(_radio.StationId, opening.LogEntryId, new VoiceSlotFillRequest(retake.MediaItemId!.Value));
        refilled.Entries.Single(e => e.Id == opening.LogEntryId).Title.Should().Be("VT : ouverture (2)");
        refilled.Entries[0].Cues.SegueMs.Should().BeNull("sans marqueurs révisés, le jingle retrouve les siens");
        var after = await log.GetVoiceTrackScheduleAsync(_radio.StationId, LocalDate, 1);
        after.Days[0].Hours.SelectMany(h => h.Items).Single(i => i.LogEntryId == opening.LogEntryId).State.Should().Be(VoiceTrackScheduleState.Recorded);
        var cleared = await log.ClearVoiceSlotAsync(_radio.StationId, opening.LogEntryId);
        cleared.Entries.Single(e => e.Id == opening.LogEntryId).IsEmptyVoiceSlot.Should().BeTrue();

        // Voix libre, comme avant : apres une ligne d'une heure planifiee.
        var hour = await HourAsync(_radio.StationId, _hour);
        var free = await vts.CommitToLogAsync(_radio.StationId, Plan(6_000, "VT libre"), hour.Entries[3].Id, null);
        free.Hour!.Entries[4].Kind.Should().Be(ItemKind.Voicetrack);
        free.Hour.Entries[4].VoiceSlotMs.Should().BeNull("une voix libre n'est pas un emplacement");

        using var db = Db();
        var audit = await db.Audit.AsNoTracking().Where(a => a.User == "julie").Select(a => a.Action).ToListAsync();
        audit.Should().Contain(new[] { "vt.register", "vt.slot.fill", "vt.slot.clear" });
    }

    [Fact]
    public async Task Host_can_touch_nothing_else_in_the_log_nor_another_station_and_observer_only_reads()
    {
        var julie = await LoginAsync("julie", "motdepasse2");
        var hour = await HourAsync(_radio.StationId, _hour);
        var music = hour.Entries.First(e => e.Kind == ItemKind.Music);
        var slot = hour.Entries.First(e => e.IsEmptyVoiceSlot);
        string S = "/api/stations/RADIO";

        // Programmation generale : programmateur seulement.
        (await StatusOf(() => julie.PostAsync<LogHourDto>($"{S}/log/entries/{music.Id}/replace", new { }))).Should().Be(HttpStatusCode.Forbidden);
        (await StatusOf(() => julie.DeleteAsync<LogHourDto>($"{S}/log/entries/{slot.Id}"))).Should().Be(HttpStatusCode.Forbidden, "retirer un emplacement change la structure de l'heure");
        (await StatusOf(() => julie.PostAsync<LogHourDto>($"{S}/log/entries/{music.Id}/move", new { position = 0 }))).Should().Be(HttpStatusCode.Forbidden);
        (await StatusOf(() => julie.PostAsync<LogHourDto>($"{S}/log/hours/{_hour:O}/entries", new { position = 0, mediaItemId = _radio.JingleId }))).Should().Be(HttpStatusCode.Forbidden);
        (await StatusOf(() => julie.PostAsync<GenerationReportDto>($"{S}/log/generate", new GenerationRequestDto(_hour, _hour.AddHours(1))))).Should().Be(HttpStatusCode.Forbidden);
        (await StatusOf(() => julie.PostAsync<GenerationReportDto>($"{S}/log/hours/{_hour:O}/regenerate", new { }))).Should().Be(HttpStatusCode.Forbidden);
        (await StatusOf(() => julie.PostRawAsync<LogHourDto>($"{S}/log/hours/{_hour:O}/import", "#EXTM3U", "audio/x-mpegurl"))).Should().Be(HttpStatusCode.Forbidden);
        var clock = (await julie.GetAsync<List<ClockDto>>($"{S}/clocks")).Single();
        (await StatusOf(() => julie.PutAsync<ClockDto>($"{S}/clocks", clock))).Should().Be(HttpStatusCode.Forbidden);

        // Une autre station : ni lecture, ni ecriture ; une ligne d'une autre station visee par la route de RADIO : introuvable.
        (await StatusOf(() => julie.GetAsync<VoiceTrackScheduleDto>($"/api/stations/AUTRE/log/voicetracks?date={LocalDate:yyyy-MM-dd}"))).Should().Be(HttpStatusCode.Forbidden);
        var otherSlot = (await HourAsync(_other.StationId, _hour)).Entries.First(e => e.IsEmptyVoiceSlot);
        (await StatusOf(() => julie.DeleteAsync<LogHourDto>($"/api/stations/AUTRE/log/entries/{otherSlot.Id}/voicetrack"))).Should().Be(HttpStatusCode.Forbidden);
        var crossed = await StatusOf(() => julie.DeleteAsync<LogHourDto>($"{S}/log/entries/{otherSlot.Id}/voicetrack"));
        crossed.Should().Be(HttpStatusCode.BadRequest);

        // Refus lisibles : pas un emplacement (400), periode trop longue (400), heure chargee (409).
        var notSlot = await Assert.ThrowsAsync<ApiException>(() => julie.DeleteAsync<LogHourDto>($"{S}/log/entries/{music.Id}/voicetrack"));
        notSlot.Status.Should().Be(HttpStatusCode.BadRequest);
        notSlot.Error!.Detail.Should().Contain("pas un emplacement");
        (await StatusOf(() => julie.GetAsync<VoiceTrackScheduleDto>($"{S}/log/voicetracks?date={LocalDate:yyyy-MM-dd}&days=15"))).Should().Be(HttpStatusCode.BadRequest);
        (await StatusOf(() => julie.GetAsync<VoiceTrackScheduleDto>($"{S}/log/voicetracks?from=2026-12-01&to=2026-12-20"))).Should().Be(HttpStatusCode.BadRequest);
        (await StatusOf(() => julie.GetAsync<VoiceTrackScheduleDto>($"{S}/log/voicetracks?date=01/12/2026"))).Should().Be(HttpStatusCode.BadRequest);
        using (var db = Db())
        {
            (await db.LogHours.SingleAsync(h => h.StationId == _radio.StationId && h.HourStartUtc == _hour)).State = 1;
            await db.SaveChangesAsync();
        }
        var locked = await Assert.ThrowsAsync<ApiException>(() => julie.DeleteAsync<LogHourDto>($"{S}/log/entries/{slot.Id}/voicetrack"));
        locked.Status.Should().Be(HttpStatusCode.Conflict);
        locked.Error!.Detail.Should().Contain("déjà chargée");
        var lockedPost = await Assert.ThrowsAsync<ApiException>(() => new ApiVoiceTrackStore(julie, "RADIO", "Julie").CommitToSlotAsync(_radio.StationId, Plan(5_000, "VT"), slot.Id));
        lockedPost.Status.Should().Be(HttpStatusCode.Conflict);
        var schedule = await julie.GetAsync<VoiceTrackScheduleDto>($"{S}/log/voicetracks?from={LocalDate:yyyy-MM-dd}&to={LocalDate:yyyy-MM-dd}");
        schedule.Days[0].Hours.Single(h => h.HourStartUtc == _hour).Editable.Should().BeFalse();

        // Observateur : lit, n'ecrit pas ; programmateur : remplit aussi.
        var visitor = await LoginAsync("visiteur", "motdepasse3");
        (await visitor.GetAsync<VoiceTrackScheduleDto>($"{S}/log/voicetracks?date={LocalDate:yyyy-MM-dd}&days=2")).Days.Should().HaveCount(2);
        var nextSlot = (await HourAsync(_radio.StationId, _hour.AddHours(1))).Entries.First(e => e.IsEmptyVoiceSlot);
        (await StatusOf(() => visitor.DeleteAsync<LogHourDto>($"{S}/log/entries/{nextSlot.Id}/voicetrack"))).Should().Be(HttpStatusCode.Forbidden);
        (await StatusOf(() => visitor.PutAsync<LogHourDto>($"{S}/log/entries/{nextSlot.Id}/voicetrack", new VoiceSlotFillRequest(1)))).Should().Be(HttpStatusCode.Forbidden);
        var prog = await LoginAsync("prog", "motdepasse6");
        var vt = await new ApiVoiceTrackStore(prog, "RADIO", "Programmateur").CommitToSlotAsync(_radio.StationId, Plan(5_000, "VT"), nextSlot.Id);
        vt.Hour!.Entries.Single(e => e.Id == nextSlot.Id).MediaItemId.Should().Be(vt.Track.MediaItemId);
    }
}
