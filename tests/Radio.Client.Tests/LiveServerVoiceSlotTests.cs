using System.IO;
using System.Net;
using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Xunit;
using Xunit.Abstractions;

namespace Radio.Client.Tests;

/// <summary>
/// Essai contre un vrai serveur : ignore par defaut, lance seulement quand RADIO_LIVE_SERVER donne l'adresse d'un radio-server 1.13 d'essai
/// (jamais un serveur d'antenne : le test reecrit l'horloge STD, regenere des heures et charge l'heure suivante).
/// </summary>
public sealed class LiveServerFactAttribute : FactAttribute
{
    public LiveServerFactAttribute()
    {
        if (string.IsNullOrWhiteSpace(Environment.GetEnvironmentVariable("RADIO_LIVE_SERVER")))
            Skip = "Serveur d'essai : poser RADIO_LIVE_SERVER (http://127.0.0.1:18080), RADIO_LIVE_STATION, RADIO_LIVE_ADMIN / _PASSWORD, RADIO_LIVE_HOST / _PASSWORD";
    }
}

/// <summary>
/// Voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02) de bout en bout, par le vrai magasin de log et le vrai magasin
/// de voice tracks du poste (<see cref="ApiLogStore"/>, <see cref="ApiVoiceTrackStore"/>) contre un radio-server lance a part :
/// creneau Voice track dans une horloge (et son refus dans une horloge d'ecran), generation, liste des voix, remplissage en un appel avec un
/// WAV synthetique, reprise (reenregistrer), remplissage en deux temps (depot puis PUT), vidage, droits de l'animateur, et le 409 d'une heure
/// chargee. Mode d'emploi du serveur d'essai : docs/ux/poste-avalonia.md, « Vérification contre un vrai serveur ».
/// <code>
/// $env:RADIO_LIVE_SERVER = "http://127.0.0.1:18080"; $env:RADIO_LIVE_STATION = "DEV"
/// $env:RADIO_LIVE_ADMIN = "vtadmin"; $env:RADIO_LIVE_ADMIN_PASSWORD = "…"; $env:RADIO_LIVE_HOST = "vthost"; $env:RADIO_LIVE_HOST_PASSWORD = "…"
/// dotnet test tests/Radio.Client.Tests --filter FullyQualifiedName~LiveServerVoiceSlotTests
/// </code>
/// </summary>
public sealed class LiveServerVoiceSlotTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-live-vt", Guid.NewGuid().ToString("N"));

    public LiveServerVoiceSlotTests(ITestOutputHelper output)
    {
        _out = output;
        Directory.CreateDirectory(_dir);
    }

    public void Dispose()
    {
        try { Directory.Delete(_dir, recursive: true); } catch (Exception) { }
    }

    private static string Env(string name, string? fallback = null)
        => Environment.GetEnvironmentVariable(name) is { Length: > 0 } v ? v : fallback ?? throw new InvalidOperationException($"{name} manquant");

    private static async Task<(ApiClient Api, StationSummaryDto Station)> LoginAsync(string user, string password)
    {
        var api = new ApiClient(new Uri(Env("RADIO_LIVE_SERVER")), TimeSpan.FromSeconds(30));
        var login = await api.LoginAsync(user, password, "essai-poste-vt");
        string code = Env("RADIO_LIVE_STATION", "DEV");
        return (api, login.Stations.Single(s => s.Code == code));
    }

    [LiveServerFact]
    public async Task Voice_slots_are_planned_listed_filled_refilled_cleared_and_locked_on_a_real_server()
    {
        var (api, station) = await LoginAsync(Env("RADIO_LIVE_ADMIN"), Env("RADIO_LIVE_ADMIN_PASSWORD"));
        using var _ = api;
        var log = new ApiLogStore(api, station.Code);
        var vts = new ApiVoiceTrackStore(api, station.Code, Env("RADIO_LIVE_ADMIN"));
        var tz = TimeZoneInfo.FindSystemTimeZoneById(station.TimeZone);
        Version.Parse((await api.VersionAsync()).Contract).Should().BeGreaterThanOrEqualTo(new Version(1, 13), "voix preparees a l'avance : contrat 1.13 et plus");

        // 1. Prevoir : deux emplacements dans l'horloge STD (liste principale), 15 s et 20 s (duree absente) ; refuse dans une horloge d'ecran.
        var clock = (await log.GetClocksAsync(station.Id)).Single(c => c.Code == "STD");
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var slots = clock.Slots.Where(s => s.Kind != ClockSlotKind.VoiceTrack).OrderBy(s => s.Position).ToList();
        int firstMarker = slots.FindIndex(s => s.Kind == ClockSlotKind.Marker && s.OffsetMs > 0);
        slots.Insert(firstMarker, new ClockSlotDto(0, 0, ClockSlotKind.VoiceTrack, "VT avant 20 min", 0, 0, null, null, none, null, null, 1, null, 15_000));
        int secondMarker = slots.FindLastIndex(s => s.Kind == ClockSlotKind.Marker && s.OffsetMs > 0);
        slots.Insert(secondMarker, new ClockSlotDto(0, 0, ClockSlotKind.VoiceTrack, null, 0, 0, null, null, none, null, null, 1, null, null));
        var saved = await log.SaveClockAsync(clock with { Slots = slots.Select((s, i) => s with { Position = i }).ToList() });
        saved.Slots.Where(s => s.Kind == ClockSlotKind.VoiceTrack).Select(s => s.DurationMs).Should().Equal(15_000, null);

        var screen = (await log.GetListsAsync(station.Id)).FirstOrDefault(l => l.Code == "VTESSAI")
                     ?? await log.SaveListAsync(new LogListDto(0, station.Id, "VTESSAI", "Écran d'essai", 15, 5, 60_000));
        var refused = await Assert.ThrowsAsync<ApiException>(() => log.SaveClockAsync(new ClockDto(0, station.Id, "VTECRAN", "Écran avec voix", "#E74C3C", null,
            new[] { new ClockSlotDto(0, 0, ClockSlotKind.VoiceTrack, null, 0, 0, null, null, none, null, null, 1, null, 20_000) }, screen.Id)));
        refused.Status.Should().Be(HttpStatusCode.BadRequest, "un emplacement voice track ne se prevoit que dans la liste principale");
        _out.WriteLine("Horloge d'écran refusée : " + refused.Message);

        // 2. Generer l'heure suivante (H1, pour le 409) et les deux d'apres (H2, H3), emplacements vides.
        var now = DateTime.UtcNow;
        var h1 = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
        var report = await log.GenerateAsync(station.Id, new GenerationRequestDto(h1, h1.AddHours(3), true, false, null));
        report.HoursGenerated.Should().BeGreaterThan(0, string.Join(" · ", report.Conflicts.Select(c => c.Message)));
        _out.WriteLine($"Génération : {report.HoursGenerated} heures, {report.HoursSkipped} sautées");
        var hours = (await log.GetHoursAsync(station.Id, h1, h1.AddHours(3))).ToDictionary(h => h.HourStartUtc);
        var h2 = hours[h1.AddHours(1)];
        var emptySlots = h2.Entries.Where(e => e.IsVoiceSlot).OrderBy(e => e.Position).ToList();
        emptySlots.Should().HaveCount(2).And.OnlyContain(e => e.IsEmptyVoiceSlot && e.MediaItemId == null && e.FilePath == "" && e.Kind == ItemKind.Voicetrack);
        emptySlots[0].Title.Should().Be("VT avant 20 min");
        emptySlots[0].VoiceSlotMs.Should().Be(15_000);
        emptySlots[1].Title.Should().Be(VoiceSlotRules.PendingTitle);
        emptySlots[1].AirLengthMs.Should().Be(VoiceSlotRules.DefaultNominalMs);

        // 3. Lister : voix a enregistrer de la journee locale de H2, contexte precedent / suivant avec leurs fichiers.
        var day = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(h2.HourStartUtc, tz));
        var schedule = await log.GetVoiceTrackScheduleAsync(station.Id, day, 1);
        schedule.StationCode.Should().Be(station.Code);
        var hour2 = schedule.Days.SelectMany(d => d.Hours).Single(h => h.HourStartUtc == h2.HourStartUtc);
        hour2.Editable.Should().BeTrue();
        hour2.ToRecord.Should().Be(2);
        hour2.ToRecordMs.Should().Be(35_000);
        var item = hour2.Items.Single(i => i.LogEntryId == emptySlots[0].Id);
        item.Kind.Should().Be(VoiceTrackScheduleKind.Slot);
        item.State.Should().Be(VoiceTrackScheduleState.ToRecord);
        item.Label.Should().Be("VT avant 20 min");
        item.NominalMs.Should().Be(15_000);
        item.Previous.Should().NotBeNull();
        item.Next.Should().NotBeNull();
        item.Previous!.MediaItemId.Should().NotBeNull("le fichier de A se rapatrie par GET /api/media/{id}/file");
        var originalPrevious = item.Previous.Cues;
        _out.WriteLine($"Voix à enregistrer : {schedule.ToRecord} ({schedule.ToRecordMs / 1000} s) ; {item.ScheduledAtUtc:u} entre « {item.Previous.Title} » et « {item.Next!.Title} »");

        // 4. Remplir en un appel (POST S/voicetracks avec logEntryIdSlot) : la voix prend la place, le precedent est revise.
        int segue = (originalPrevious.SegueMs ?? originalPrevious.CueOutMs ?? item.Previous.DurationMs) - 2_000;
        var revised = originalPrevious with { SegueMs = segue, FadeOutMs = 1_500 };
        var placed = await vts.CommitToSlotAsync(station.Id, Plan("prise-1.wav", 3_000, revised), item.LogEntryId);
        placed.Hour.Should().NotBeNull();
        var filled = placed.Hour!.Entries.Single(e => e.Id == item.LogEntryId);
        filled.IsVoiceSlot.Should().BeTrue();
        filled.IsEmptyVoiceSlot.Should().BeFalse();
        filled.MediaItemId.Should().Be(placed.Track.MediaItemId);
        filled.VoiceSlotMs.Should().Be(15_000, "la duree prevue reste sur l'emplacement");
        placed.Hour.Entries.Single(e => e.Id == item.Previous.LogEntryId).Cues.SegueMs.Should().Be(segue);
        long firstTake = placed.Track.MediaItemId;

        var afterFill = (await log.GetVoiceTrackScheduleAsync(station.Id, day, 1)).Days.SelectMany(d => d.Hours).Single(h => h.HourStartUtc == h2.HourStartUtc);
        var recorded = afterFill.Items.Single(i => i.LogEntryId == item.LogEntryId);
        recorded.State.Should().Be(VoiceTrackScheduleState.Recorded);
        recorded.MediaItemId.Should().Be(firstTake);
        recorded.RecordedBy.Should().Be(Env("RADIO_LIVE_ADMIN"));
        recorded.Previous!.Cues.SegueMs.Should().Be(originalPrevious.SegueMs, "le precedent d'un emplacement rempli montre ses marqueurs d'avant la prise");
        afterFill.Recorded.Should().Be(1);

        // 5. Reenregistrer = remplir a nouveau, cale sur les marqueurs d'avant la prise ; l'ancienne prise n'est plus referencee.
        var retake = await vts.CommitToSlotAsync(station.Id, Plan("prise-2.wav", 4_000, originalPrevious with { SegueMs = segue - 1_000, FadeOutMs = 1_500 }), item.LogEntryId);
        retake.Track.MediaItemId.Should().NotBe(firstTake);
        retake.Hour!.Entries.Single(e => e.Id == item.LogEntryId).MediaItemId.Should().Be(retake.Track.MediaItemId);
        retake.Hour.Entries.Single(e => e.Id == item.Previous.LogEntryId).Cues.SegueMs.Should().Be(segue - 1_000, "la reprise part des marqueurs d'avant, pas du segue deja avance");

        // 6. Remplir en deux temps : depot seul, puis PUT S/log/entries/{id}/voicetrack (le second emplacement de l'heure).
        var deposited = await vts.CommitOverlayAsync(station.Id, new VoiceOverlayDto(null, Wav("depot.wav", 2_500), "VT déposé", 2_500, 0, 2_500, 0));
        deposited.MediaItemId.Should().NotBeNull();
        var two = await log.FillVoiceSlotAsync(station.Id, emptySlots[1].Id, new VoiceSlotFillRequest(deposited.MediaItemId!.Value, null, new VoiceDuckDto(-12, 400, 800)));
        two.Entries.Single(e => e.Id == emptySlots[1].Id).MediaItemId.Should().Be(deposited.MediaItemId);

        // 7. Vider : l'emplacement redevient « à enregistrer », le precedent retrouve ses marqueurs.
        var cleared = await log.ClearVoiceSlotAsync(station.Id, item.LogEntryId);
        var empty = cleared.Entries.Single(e => e.Id == item.LogEntryId);
        empty.IsEmptyVoiceSlot.Should().BeTrue();
        empty.AirLengthMs.Should().Be(15_000);
        empty.Title.Should().Be("VT avant 20 min");
        cleared.Entries.Single(e => e.Id == item.Previous.LogEntryId).Cues.SegueMs.Should().Be(originalPrevious.SegueMs);
        (await log.ClearVoiceSlotAsync(station.Id, emptySlots[1].Id)).Entries.Single(e => e.Id == emptySlots[1].Id).IsEmptyVoiceSlot.Should().BeTrue();

        // 8. Droits : l'animateur remplit et vide, mais ne touche pas aux horloges.
        var (hostApi, _) = await LoginAsync(Env("RADIO_LIVE_HOST"), Env("RADIO_LIVE_HOST_PASSWORD"));
        using (hostApi)
        {
            var hostLog = new ApiLogStore(hostApi, station.Code);
            var hostVts = new ApiVoiceTrackStore(hostApi, station.Code, Env("RADIO_LIVE_HOST"));
            var byHost = await hostVts.CommitToSlotAsync(station.Id, Plan("prise-hote.wav", 2_000, null), emptySlots[1].Id);
            byHost.Hour!.Entries.Single(e => e.Id == emptySlots[1].Id).MediaItemId.Should().Be(byHost.Track.MediaItemId);
            (await hostLog.ClearVoiceSlotAsync(station.Id, emptySlots[1].Id)).Entries.Single(e => e.Id == emptySlots[1].Id).IsEmptyVoiceSlot.Should().BeTrue();
            var forbidden = await Assert.ThrowsAsync<ApiException>(() => hostLog.SaveClockAsync(saved));
            forbidden.Status.Should().Be(HttpStatusCode.Forbidden);
            (await hostLog.GetVoiceTrackScheduleAsync(station.Id, day, 1)).ToRecord.Should().BeGreaterThan(0);
        }

        // 9. 409 : l'heure suivante chargee dans la playlist d'antenne (commande « Charger l'heure suivante ») ne se prepare plus ici,
        //    et aucune prise n'est ecrite pour un refus previsible.
        var load = await api.PostAsync<AirCommandResultDto>($"/api/stations/{station.Code}/air/commands", new AirCommandDto("LoadNextHour"));
        _out.WriteLine($"Charger l'heure suivante : {load.Accepted} · {load.Message}");
        var loadedHour = (await log.GetHoursAsync(station.Id, h1, h1.AddHours(1))).Single();
        loadedHour.State.Should().Be(1, "l'heure suivante est chargee dans la playlist");
        var lockedSlot = loadedHour.Entries.First(e => e.IsVoiceSlot);
        var lockedSchedule = await log.GetVoiceTrackScheduleAsync(station.Id, DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(h1, tz)), 1);
        var lockedHour = lockedSchedule.Days.SelectMany(d => d.Hours).Single(h => h.HourStartUtc == h1);
        lockedHour.Editable.Should().BeFalse();
        lockedHour.ReadOnlyReason.Should().NotBeNullOrEmpty();
        _out.WriteLine($"Heure {h1:u} : {lockedHour.ReadOnlyReason}");
        int tracksBefore = (await api.GetAsync<List<VoiceTrackDto>>($"/api/stations/{station.Code}/voicetracks?days=1")).Count;
        var conflict = await Assert.ThrowsAsync<ApiException>(() => vts.CommitToSlotAsync(station.Id, Plan("prise-refusee.wav", 2_000, null), lockedSlot.Id));
        conflict.Status.Should().Be(HttpStatusCode.Conflict);
        _out.WriteLine("Remplissage refusé : " + conflict.Message);
        (await Assert.ThrowsAsync<ApiException>(() => log.FillVoiceSlotAsync(station.Id, lockedSlot.Id, new VoiceSlotFillRequest(retake.Track.MediaItemId)))).Status.Should().Be(HttpStatusCode.Conflict);
        (await Assert.ThrowsAsync<ApiException>(() => log.ClearVoiceSlotAsync(station.Id, lockedSlot.Id))).Status.Should().Be(HttpStatusCode.Conflict);
        (await api.GetAsync<List<VoiceTrackDto>>($"/api/stations/{station.Code}/voicetracks?days=1")).Count.Should().Be(tracksBefore, "le serveur verifie l'emplacement avant d'ecrire le fichier");

        // 10. Une ligne ordinaire n'est pas un emplacement : 400.
        var music = h2.Entries.First(e => e.Kind == ItemKind.Music);
        (await Assert.ThrowsAsync<ApiException>(() => log.ClearVoiceSlotAsync(station.Id, music.Id))).Status.Should().Be(HttpStatusCode.BadRequest);
    }

    /// <summary>
    /// Le chemin du poste lui-meme contre le serveur : l'onglet VOICE TRACK (liste, horloges des heures, suite), puis la voix d'un emplacement
    /// ouverte par la fabrique de l'ecran Voice track (A et B du contexte), une prise de demonstration (WAV reel de silence), la validation qui
    /// depose et remplit en un appel, la liste relue ; l'emplacement est vide a la fin.
    /// </summary>
    [LiveServerFact]
    public async Task The_voice_track_tab_and_the_slot_recorder_work_against_a_real_server()
    {
        var (api, station) = await LoginAsync(Env("RADIO_LIVE_ADMIN"), Env("RADIO_LIVE_ADMIN_PASSWORD"));
        using var _ = api;
        var log = new ApiLogStore(api, station.Code);
        var vts = new ApiVoiceTrackStore(api, station.Code, Env("RADIO_LIVE_ADMIN"));
        var tz = TimeZoneInfo.FindSystemTimeZoneById(station.TimeZone);
        var now = DateTime.UtcNow;
        var h2 = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(2);
        var day = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(h2, tz));
        // Une heure a venir avec ses emplacements (l'horloge STD les porte depuis l'essai precedent, sinon on les y met).
        if (!(await log.GetHoursAsync(station.Id, h2, h2.AddHours(1))).SelectMany(h => h.Entries).Any(e => e.IsEmptyVoiceSlot))
        {
            var clock = (await log.GetClocksAsync(station.Id)).Single(c => c.Code == "STD");
            if (clock.Slots.All(s => s.Kind != ClockSlotKind.VoiceTrack))
            {
                var none = new PickSourceDto(null, null, null, null, null, null, null, null);
                var slots = clock.Slots.OrderBy(s => s.Position).ToList();
                slots.Insert(slots.FindIndex(s => s.Kind == ClockSlotKind.Marker && s.OffsetMs > 0), new ClockSlotDto(0, 0, ClockSlotKind.VoiceTrack, "VT avant 20 min", 0, 0, null, null, none, null, null, 1, null, 15_000));
                await log.SaveClockAsync(clock with { Slots = slots.Select((s, i) => s with { Position = i }).ToList() });
            }
            await log.GenerateAsync(station.Id, new GenerationRequestDto(h2, h2.AddHours(1), true, false, null));
        }

        var dialogs = new Radio.Client.Presentation.Services.StubDialogService();
        var page = new Radio.Client.Presentation.Programming.VoiceTrackPageViewModel(log, dialogs, station.Id, canRecord: true, tz);
        page.Date = day;
        await page.LoadAsync();
        page.ShowError.Should().BeFalse(page.ErrorText);
        page.TotalsText.Should().MatchRegex(@"^\d+ à enregistrer · \d+ enregistrées? · \d+:\d\d de voix$");
        var hourRow = page.Rows.OfType<Radio.Client.Presentation.Programming.VoiceTrackHourRow>().First(r => r.Dto.HourStartUtc == h2);
        hourRow.ClockName.Should().NotBeEmpty("le nom de l'horloge vient des heures lues avec la liste");
        var row = page.Rows.OfType<Radio.Client.Presentation.Programming.VoiceTrackItemRow>().First(r => r.Dto.HourStartUtc == h2 && r.IsSlot && r.IsToRecord);
        row.ContextText.Should().StartWith("fin de « ");
        _out.WriteLine($"Onglet : {page.TotalsText} ; {hourRow.Label} {hourRow.ClockName} « {hourRow.CountText} » ; {row.TimeText} {row.Label} — {row.ContextText}");

        var clockUi = new Radio.Client.Presentation.Services.ManualUiClock();
        var factory = new Radio.Client.Presentation.Programming.LogVoiceTrackFactory(station.Id, log, vts, clockUi, dialogs,
            (a, b) => new Radio.Client.Presentation.Services.DemoVoiceTrackSession(a, b), h => new Radio.Client.Presentation.Services.DemoVoiceOverSession(h),
            _ => throw new InvalidOperationException("pas de ligne de log ici"));
        (LogHourDto Hour, string Message)? applied = null;
        var vm = await factory.CreateSlotVoiceTrackAsync(row.Dto, hourRow.Label, (h, m) => applied = (h, m));
        vm.HasPrevious.Should().BeTrue();
        vm.HasNext.Should().BeTrue();
        vm.PreviousTitle.Should().Be(row.PreviousTitle);
        vm.StartRecordingCommand.Execute(null);
        await Task.Delay(1_200);
        vm.StopCommand.Execute(null);
        vm.IsDone.Should().BeTrue(vm.Status);
        await vm.CommitCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        applied.Should().NotBeNull();
        applied!.Value.Message.Should().StartWith("Voix enregistrée « VT");
        var filled = applied.Value.Hour.Entries.Single(e => e.Id == row.LogEntryId);
        filled.IsVoiceSlot.Should().BeTrue();
        filled.IsEmptyVoiceSlot.Should().BeFalse("la validation a depose la prise et rempli l'emplacement");
        _out.WriteLine("Validation : " + applied.Value.Message);

        await page.LoadAsync();
        page.Rows.OfType<Radio.Client.Presentation.Programming.VoiceTrackItemRow>().Single(r => r.LogEntryId == row.LogEntryId).IsRecorded.Should().BeTrue();
        (await log.ClearVoiceSlotAsync(station.Id, row.LogEntryId)).Entries.Single(e => e.Id == row.LogEntryId).IsEmptyVoiceSlot.Should().BeTrue();
    }

    /// <summary>Plan d'une prise : WAV synthetique (sinus 48 kHz mono 16 bits), rognage nul, marqueurs revises du precedent.</summary>
    private VoiceTrackPlanResult Plan(string name, int durationMs, CuePointsDto? previousCues)
    {
        string path = Wav(name, durationMs);
        var vt = new PlaylistEntry
        {
            Kind = ItemKind.Voicetrack,
            Title = "VT essai " + Path.GetFileNameWithoutExtension(name),
            Artist = VoiceTrackConventions.Artist,
            FilePath = path,
            DurationMs = durationMs,
            Cues = new CuePointsDto(0, durationMs, null, null, durationMs, null, null, 0),
        };
        return new VoiceTrackPlanResult(vt, previousCues, new VoiceTrackTimeline(null, null, durationMs), Array.Empty<string>());
    }

    private string Wav(string name, int durationMs)
    {
        const int rate = 48_000;
        int samples = rate * durationMs / 1000;
        string path = Path.Combine(_dir, name);
        using var w = new BinaryWriter(File.Create(path));
        w.Write("RIFF"u8); w.Write(36 + samples * 2); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)1); w.Write(rate); w.Write(rate * 2); w.Write((short)2); w.Write((short)16);
        w.Write("data"u8); w.Write(samples * 2);
        for (int i = 0; i < samples; i++) w.Write((short)(Math.Sin(2 * Math.PI * 220 * i / rate) * 8000));
        return path;
    }
}
