using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.VoiceTracking.VoiceSlotTestData;

namespace Radio.Server.Tests.VoiceTracking;

/// <summary>
/// Voix preparees a l'avance (complement ADR-0014 du 2026-11-02), sur SQLite (TestDatabase) : generation des emplacements, remplissage a la meme
/// place avec revision du precedent, reenregistrement (precedent restaure, ancienne prise purgeable), vidage, refus, retrait d'un emplacement
/// vide au chargement de l'heure (incident, heure fixe reportee, sans trou), conservation a la regeneration, lecture des voix a preparer.
/// </summary>
public sealed class VoiceSlotServiceTests : IDisposable
{
    /// <summary>Mardi 1er decembre 2026, 11 h a Paris ; « maintenant » est la veille.</summary>
    private static readonly DateTime T0 = new(2026, 12, 1, 10, 0, 0, DateTimeKind.Utc);
    private static readonly DateTime Now = T0.AddDays(-1);
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-vslot-" + Guid.NewGuid().ToString("N"));
    private readonly Seeded _seed;

    public VoiceSlotServiceTests()
    {
        _options = _database.Options;
        using (var db = Db()) db.Database.EnsureCreated();
        _seed = SeedAsync(Db).GetAwaiter().GetResult();
    }

    public void Dispose()
    {
        _database.Dispose();
        try { if (Directory.Exists(_dir)) Directory.Delete(_dir, recursive: true); } catch (IOException) { }
    }

    private RadioDbContext Db() => new(_options);
    private int StationId => _seed.StationId;
    private VoiceTrackService Service(DateTime? now = null) => new(Db, _dir, utcNow: () => now ?? Now);

    private async Task<LogHourDto> GenerateAsync(DateTime from, int hours = 1)
    {
        var sched = new SchedulingService(Db);
        (await sched.GenerateAsync(StationId, from, from.AddHours(hours), new GenerationOptions(Seed: 7))).HoursGenerated.Should().Be(hours);
        return (await sched.GetHourAsync(StationId, from))!;
    }

    private static LogEntryDto Opening(LogHourDto h) => h.Entries.Single(e => e.VoiceSlotMs == OpeningMs);
    private static LogEntryDto HalfPast(LogHourDto h) => h.Entries.Single(e => e.VoiceSlotMs == VoiceSlotRules.DefaultNominalMs);

    // ------------------------------------------------------------------ generation

    [Fact]
    public async Task Generation_places_empty_slots_with_their_label_nominal_duration_and_timing_counted_in_the_hour()
    {
        var hour = await GenerateAsync(T0);

        hour.Entries[0].Title.Should().Be("Jingle station");
        hour.Entries[0].Timing.Should().Be((int)EntryTiming.Hard);
        var opening = Opening(hour);
        opening.Position.Should().Be(1, "juste après le jingle, comme dans l'horloge");
        opening.Kind.Should().Be(ItemKind.Voicetrack);
        opening.MediaItemId.Should().BeNull();
        opening.FilePath.Should().BeEmpty();
        opening.IsEmptyVoiceSlot.Should().BeTrue();
        opening.Title.Should().Be(OpeningLabel);
        opening.SourceLabel.Should().Be(OpeningLabel);
        opening.Note.Should().Be(VoiceSlotRules.PendingNote);
        opening.DurationMs.Should().Be(OpeningMs);
        opening.AirLengthMs.Should().Be(OpeningMs, "sa durée nominale compte dans le minutage");
        opening.ScheduledAtUtc.Should().Be(T0.AddMilliseconds(hour.Entries[0].AirLengthMs));
        hour.Entries[2].ScheduledAtUtc.Should().Be(opening.ScheduledAtUtc.AddMilliseconds(OpeningMs), "le titre suivant part après la voix prévue");

        var half = HalfPast(hour);
        half.Title.Should().Be(VoiceSlotRules.PendingTitle, "sans libellé");
        half.SourceLabel.Should().BeNull();
        half.Timing.Should().Be((int)EntryTiming.Soft, "l'emplacement prend le repère souple de :30 comme un élément");
        half.FixedTimeUtc.Should().Be(T0.AddMinutes(30));

        hour.Entries.Sum(e => e.AirLengthMs).Should().BeCloseTo(hour.PlannedMs, 120_000);
        hour.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.HourUnderrun && c.Severity == ConflictSeverity.Error, "les remplissages tiennent compte des voix");
        hour.IsManuallyEdited.Should().BeFalse();

        // Le creneau garde sa duree et son libelle ; une duree hors bornes est refusee, un emplacement dans une horloge d'ecran aussi.
        var sched = new SchedulingService(Db);
        var clock = (await sched.GetClocksAsync(StationId)).Single(c => c.Code == "VT");
        clock.Slots.Single(s => s.Label == OpeningLabel).DurationMs.Should().Be(OpeningMs);
        var tooLong = () => sched.SaveClockAsync(clock with { Slots = clock.Slots.Select(s => s.Kind == ClockSlotKind.VoiceTrack ? s with { DurationMs = 3_600_000 } : s).ToList() });
        await tooLong.Should().ThrowAsync<ArgumentException>().WithMessage("*voice track*");
        var list = await sched.SaveListAsync(new LogListDto(0, StationId, "ECRAN15", "Écran H15", 15, 1));
        var inScreen = () => sched.SaveClockAsync(new ClockDto(0, StationId, "ECR", "Écran", null, null,
            new[] { new ClockSlotDto(0, 0, ClockSlotKind.VoiceTrack, null, 0, 0, null, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null) }, list.Id));
        await inScreen.Should().ThrowAsync<ArgumentException>().WithMessage("*liste principale*");
    }

    [Fact]
    public void Generator_alone_counts_the_slot_before_the_end_of_the_hour_and_ignores_it_in_a_screen_list()
    {
        var lib = Scheduling.SchedulingTestData.Library(300);
        var ctx = Scheduling.SchedulingTestData.Context(lib);
        var clock = Scheduling.SchedulingTestData.Clock("VT",
            Scheduling.SchedulingTestData.Marker(0, 0, 1),
            Scheduling.SchedulingTestData.Fill(1, Scheduling.SchedulingTestData.Src()),
            new ClockSlot { Id = 102, Position = 2, Kind = ClockSlotKind.VoiceTrack, Label = "Fin d'heure", DurationMs = 30_000 });
        var plan = new LogGenerator(ctx).GenerateHour(Scheduling.SchedulingTestData.T0, clock);
        var last = plan.Entries[^1];
        last.VoiceSlotMs.Should().Be(30_000);
        last.Kind.Should().Be(ItemKind.Voicetrack);
        last.Title.Should().Be("Fin d'heure");
        plan.DeltaMs.Should().BeInRange(-30_000, 30_000, "le remplissage réserve la voix de fin d'heure : l'heure, voix comprise, tient dans sa tolérance");

        var screen = new LogGenerator(Scheduling.SchedulingTestData.Context(lib)).GenerateHour(Scheduling.SchedulingTestData.T0, clock, logListId: 3, targetMs: 120_000);
        screen.Entries.Should().NotContain(e => e.VoiceSlotMs != null);
        screen.Conflicts.Should().Contain(c => c.Message.Contains("liste principale"));
    }

    // ------------------------------------------------------------------ remplissage, reenregistrement, vidage

    [Fact]
    public async Task Filling_a_slot_puts_the_voice_at_the_same_place_revises_the_previous_and_notes_who_recorded()
    {
        var hour = await GenerateAsync(T0);
        var slot = Opening(hour);
        var jingle = hour.Entries[0];
        jingle.Cues.SegueMs.Should().BeNull();
        var svc = Service();

        // Prise de 12 s, en un appel (depot + remplissage) ; la voix commence 6 s dans le jingle, qui fond en 2 s.
        var placed = await svc.RegisterAndInsertAsync(Take(StationId, 12_000, Now.AddHours(-2), slot: slot.Id, previousCues: new CuePointsDto(0, 8_000, null, null, 6_000, null, 2_000, 0)),
            Wav(12_000), editedBy: "julie", editedFrom: "10.0.0.5");

        var after = placed.Hour!;
        after.Entries.Should().HaveCount(hour.Entries.Count, "la voix prend la place de l'emplacement, rien n'est inséré");
        var filled = after.Entries.Single(e => e.Id == slot.Id);
        filled.Position.Should().Be(slot.Position);
        filled.VoiceSlotMs.Should().Be(OpeningMs, "c'est toujours l'emplacement prévu");
        filled.IsEmptyVoiceSlot.Should().BeFalse();
        filled.MediaItemId.Should().Be(placed.Track.MediaItemId);
        filled.FilePath.Should().Be(placed.Track.FilePath);
        filled.SourceLabel.Should().Be(OpeningLabel);
        filled.Cues.SegueMs.Should().Be(10_500);
        filled.AirLengthMs.Should().Be(10_350, "du cue-in au départ du suivant");
        filled.Note.Should().StartWith("voice track enregistré le ").And.NotContain("Julie", "le nom reste sur le voice track (la note part aussi chez l'agent)");
        var revised = after.Entries.Single(e => e.Id == jingle.Id);
        revised.Cues.SegueMs.Should().Be(6_000);
        revised.Cues.FadeOutMs.Should().Be(2_000);
        revised.AirLengthMs.Should().Be(6_000);
        after.Entries[2].ScheduledAtUtc.Should().Be(T0.AddMilliseconds(6_000 + 10_350), "l'heure est recalculée");
        after.IsManuallyEdited.Should().BeFalse("la structure de l'heure reste celle de l'horloge");
        after.Version.Should().Be(hour.Version + 1);
        after.EditedBy.Should().Be("julie");
        after.EditedFrom.Should().Be("10.0.0.5");
    }

    [Fact]
    public async Task Recording_again_restores_the_previous_before_revising_it_and_leaves_the_old_take_to_the_purge_then_clearing_returns_to_record()
    {
        var hour = await GenerateAsync(T0);
        var slot = Opening(hour);
        var jingleId = hour.Entries[0].Id;
        var svc = Service();
        var first = await svc.RegisterAsync(Take(StationId, 12_000, DateTime.UtcNow.AddDays(-40), title: "Première prise"), Wav(12_000));
        await svc.FillSlotAsync(StationId, slot.Id, first.MediaItemId, new CuePointsDto(0, 8_000, null, null, 6_000, null, 2_000, 0));

        // Nouvelle prise : le jingle repart de ses marqueurs d'origine, puis prend la revision de la nouvelle prise.
        var second = await svc.RegisterAsync(Take(StationId, 9_000, DateTime.UtcNow, by: "Marc", title: "Seconde prise"), Wav(9_000));
        var retaken = await svc.FillSlotAsync(StationId, slot.Id, second.MediaItemId, new CuePointsDto(0, 8_000, null, null, 7_000, null, 1_000, 0), new VoiceDuckDto(-9, 300, 600), "marc");
        var line = retaken.Entries.Single(e => e.Id == slot.Id);
        line.MediaItemId.Should().Be(second.MediaItemId);
        line.Title.Should().Be("Seconde prise");
        line.Duck.Should().Be(new VoiceDuckDto(-9, 300, 600));
        line.Note.Should().StartWith("voice track enregistré le ");
        retaken.Entries.Single(e => e.Id == jingleId).Cues.SegueMs.Should().Be(7_000);
        using (var db = Db())
        {
            var row = await db.LogEntries.AsNoTracking().SingleAsync(e => e.Id == slot.Id);
            row.VoiceSlotPrevEntryId.Should().Be(jingleId);
            row.VoiceSlotPrevSegueMs.Should().BeNull("le segue d'origine du jingle, pas celui de la première prise");
            row.VoiceSlotPrevFadeOutMs.Should().Be(3_000);
        }

        // L'ancienne prise n'est plus référencée : la purge la retire (fichier compris), la nouvelle reste.
        (await svc.PurgeAsync(StationId, TimeSpan.FromDays(30))).Should().Be(1);
        File.Exists(first.FilePath).Should().BeFalse();
        File.Exists(second.FilePath).Should().BeTrue();

        // Vider : l'emplacement redevient « à enregistrer », le jingle retrouve ses marqueurs d'origine.
        var cleared = await svc.ClearSlotAsync(StationId, slot.Id, "marc", "10.0.0.6");
        var empty = cleared.Entries.Single(e => e.Id == slot.Id);
        empty.IsEmptyVoiceSlot.Should().BeTrue();
        empty.MediaItemId.Should().BeNull();
        empty.FilePath.Should().BeEmpty();
        empty.Title.Should().Be(OpeningLabel);
        empty.DurationMs.Should().Be(OpeningMs);
        empty.AirLengthMs.Should().Be(OpeningMs);
        empty.Duck.Should().BeNull();
        empty.Note.Should().Be(VoiceSlotRules.PendingNote);
        var restored = cleared.Entries.Single(e => e.Id == jingleId);
        restored.Cues.SegueMs.Should().BeNull();
        restored.Cues.FadeOutMs.Should().Be(3_000);
        restored.AirLengthMs.Should().Be(8_000);
        cleared.Entries.Select(e => (e.Id, e.Position)).Should().Equal(hour.Entries.Select(e => (e.Id, e.Position)));
        cleared.Entries.Select(e => e.ScheduledAtUtc).Should().Equal(hour.Entries.Select(e => e.ScheduledAtUtc), "l'heure revient à son minutage généré");
        // Vider deux fois ne fait rien de plus ; la seconde prise, détachée, redevient purgeable.
        (await svc.ClearSlotAsync(StationId, slot.Id)).Version.Should().Be(cleared.Version);
        using (var db = Db()) (await db.LogEntries.AnyAsync(e => e.MediaItemId == second.MediaItemId)).Should().BeFalse();
    }

    [Fact]
    public async Task Filling_is_refused_outside_an_editable_slot_and_never_leaves_an_orphan_take()
    {
        var hour = await GenerateAsync(T0);
        var slot = Opening(hour);
        var music = hour.Entries.First(e => e.Kind == ItemKind.Music);
        var svc = Service();
        var vt = await svc.RegisterAsync(Take(StationId, 5_000, Now), Wav(5_000));

        var notSlot = () => svc.FillSlotAsync(StationId, music.Id, vt.MediaItemId);
        await notSlot.Should().ThrowAsync<ArgumentException>().WithMessage("*pas un emplacement*");
        var notVoice = () => svc.FillSlotAsync(StationId, slot.Id, _seed.JingleId);
        await notVoice.Should().ThrowAsync<ArgumentException>().WithMessage("*pas un voice track*");
        var unknown = () => svc.FillSlotAsync(StationId + 99, slot.Id, vt.MediaItemId);
        await unknown.Should().ThrowAsync<ArgumentException>().WithMessage("*inconnue*");
        var both = () => svc.RegisterAndInsertAsync(Take(StationId, 5_000, Now, slot: slot.Id) with { LogEntryIdBefore = music.Id }, Wav(5_000));
        await both.Should().ThrowAsync<ArgumentException>();

        // Heure commencee : refusee, et la prise visant l'emplacement n'est pas ecrite.
        var started = Service(T0.AddMinutes(1));
        int files = Directory.GetFiles(_dir, "*.wav", SearchOption.AllDirectories).Length;
        var late = () => started.RegisterAndInsertAsync(Take(StationId, 5_000, Now, slot: slot.Id), Wav(5_000));
        await late.Should().ThrowAsync<InvalidOperationException>().WithMessage("*commencée*");
        Directory.GetFiles(_dir, "*.wav", SearchOption.AllDirectories).Should().HaveCount(files, "aucun fichier orphelin");

        using (var db = Db())
        {
            (await db.LogHours.SingleAsync(h => h.HourStartUtc == T0)).State = 1;
            await db.SaveChangesAsync();
        }
        var loaded = () => svc.ClearSlotAsync(StationId, slot.Id);
        await loaded.Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà chargée*");
        // Une voix libre ne se cale pas sur un emplacement vide.
        using (var db = Db())
        {
            (await db.LogHours.SingleAsync(h => h.HourStartUtc == T0)).State = 0;
            await db.SaveChangesAsync();
        }
        var anchored = () => svc.InsertIntoLogAsync(StationId, slot.Id, vt.MediaItemId, null);
        await anchored.Should().ThrowAsync<ArgumentException>().WithMessage("*emplacement*");
    }

    [Fact]
    public async Task Removing_or_replacing_a_filled_slot_gives_the_previous_its_cues_back()
    {
        var hour = await GenerateAsync(T0, hours: 2);
        var second = (await new SchedulingService(Db).GetHourAsync(StationId, T0.AddHours(1)))!;
        var svc = Service();
        var cues = new CuePointsDto(0, 8_000, null, null, 6_000, null, 2_000, 0);
        await svc.RegisterAndInsertAsync(Take(StationId, 9_000, Now, slot: Opening(hour).Id, previousCues: cues), Wav(9_000));
        await svc.RegisterAndInsertAsync(Take(StationId, 9_000, Now, slot: Opening(second).Id, previousCues: cues), Wav(9_000));

        var sched = new SchedulingService(Db);
        var removed = await sched.RemoveEntryAsync(StationId, Opening(hour).Id, editedBy: "prog");
        removed.Entries.Should().NotContain(e => e.Id == Opening(hour).Id);
        removed.Entries[0].Cues.SegueMs.Should().BeNull("le jingle n'est plus suivi de la voix : il retrouve sa fin");
        removed.Entries[0].Cues.FadeOutMs.Should().Be(3_000);

        var replaced = await sched.ReplaceEntryAsync(StationId, Opening(second).Id, _seed.JingleId, editedBy: "prog");
        replaced.Entries[1].VoiceSlotMs.Should().BeNull("remplacé par un élément : ce n'est plus un emplacement");
        replaced.Entries[0].Cues.SegueMs.Should().BeNull();
    }

    // ------------------------------------------------------------------ chargement

    [Fact]
    public async Task Loading_drops_empty_slots_from_the_playlist_without_a_gap_and_raises_a_readable_incident()
    {
        var hour = await GenerateAsync(T0);
        var svc = Service();
        var placed = await svc.RegisterAndInsertAsync(Take(StationId, 12_000, Now, slot: Opening(hour).Id), Wav(12_000));
        var half = HalfPast(placed.Hour!);
        var previous = placed.Hour!.Entries[half.Position - 1];
        var following = placed.Hour.Entries[half.Position + 1];

        var incidents = new List<IncidentDto>();
        await using var writer = new DurableWriter(Db);
        var store = new PlaylistStore(StationId, Db, writer);
        await store.LoadAsync();
        // Un incident qui echoue ne fait pas echouer le chargement.
        int added = await new LogLoader(Db, raiseIncident: i => { incidents.Add(i); throw new InvalidOperationException("poste injoignable"); })
            .LoadDueHoursAsync(StationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(15));

        added.Should().Be(placed.Hour.Entries.Count - 1, "l'emplacement vide n'entre pas dans la playlist");
        var list = store.Playlist.Snapshot();
        list.Should().NotContain(e => e.Kind == ItemKind.Voicetrack && e.FilePath.Length == 0);
        list.Should().ContainSingle(e => e.Kind == ItemKind.Voicetrack).Which.MediaItemId.Should().Be(placed.Track.MediaItemId, "la voix enregistrée part à l'antenne");
        var next = list.Single(e => e.Title == following.Title && e.Artist == following.Artist);
        next.Timing.Should().Be(EntryTiming.Soft, "le titre suivant reprend le repère de :30 de l'emplacement retiré");
        next.FixedTimeUtc.Should().Be(T0.AddMinutes(30));
        next.ScheduledAtUtc.Should().Be(following.ScheduledAtUtc.AddMilliseconds(-VoiceSlotRules.DefaultNominalMs), "il avance de la durée prévue de la voix : pas de trou");

        incidents.Should().ContainSingle();
        incidents[0].Kind.Should().Be("voicetrack");
        incidents[0].Message.Should().Be($"voice track non enregistrée : {TimeZoneInfo.ConvertTimeFromUtc(half.ScheduledAtUtc, Paris):HH:mm}, après « {previous.Title} »");
        using var db = Db();
        var row = await db.LogEntries.AsNoTracking().SingleAsync(e => e.Id == half.Id);
        row.State.Should().Be(3);
        row.PlaylistEntryId.Should().BeNull();
        row.Note.Should().Contain("non enregistrée");
        (await db.LogHours.SingleAsync(h => h.HourStartUtc == T0)).State.Should().Be(1);
    }

    [Fact]
    public void An_empty_slot_opening_the_hour_hands_the_top_of_the_hour_to_the_next_line()
    {
        var hourStart = T0;
        LogEntryRow Row(int pos, long id, ItemKind kind, string title, int ms, bool slot = false) => new()
        {
            Id = id,
            Position = pos,
            Kind = kind,
            Title = title,
            FilePath = slot ? "" : $"/m/{id}.flac",
            DurationMs = ms,
            CueOutMs = ms,
            SegueMs = ms,
            AirLengthMs = ms,
            ScheduledAtUtc = hourStart.AddMilliseconds(pos == 0 ? 0 : 20_000 + (pos - 1) * 200_000),
            VoiceSlotMs = slot ? ms : null,
            SourceLabel = slot ? "Bonjour" : null,
        };
        var rows = new List<LogEntryRow> { Row(0, 1, ItemKind.Voicetrack, "Bonjour", 20_000, slot: true), Row(1, 2, ItemKind.Music, "Titre A", 200_000), Row(2, 3, ItemKind.Music, "Titre B", 200_000) };
        var entries = rows.Select(r => SchedulingMapping.ToPlaylistEntry(r, hourStart)).ToList();
        var incidents = new List<IncidentDto>();

        var (kept, playlist) = LogLoader.DropEmptyVoiceSlots(rows, rows, entries, Paris, hourStart.AddMinutes(-15), incidents);

        kept.Select(r => r.Id).Should().Equal(2, 3);
        playlist[0].Timing.Should().Be(EntryTiming.Hard, "une heure commence toujours à son top");
        playlist[0].FixedTimeUtc.Should().Be(hourStart);
        playlist[0].ScheduledAtUtc.Should().Be(hourStart);
        playlist[1].ScheduledAtUtc.Should().Be(hourStart.AddMilliseconds(200_000));
        incidents.Single().Message.Should().Be("voice track non enregistrée : 11:00, avant « Titre A » (Bonjour)");
        rows[0].State.Should().Be(3);
    }

    // ------------------------------------------------------------------ regeneration

    [Fact]
    public async Task Regeneration_keeps_hours_with_a_recorded_voice_and_says_why_but_regenerates_hours_with_only_empty_slots()
    {
        var first = await GenerateAsync(T0, hours: 3);
        var h1 = (await new SchedulingService(Db).GetHourAsync(StationId, T0.AddHours(1)))!;
        var h2 = (await new SchedulingService(Db).GetHourAsync(StationId, T0.AddHours(2)))!;
        var svc = Service();
        await svc.RegisterAndInsertAsync(Take(StationId, 8_000, Now, slot: Opening(first).Id), Wav(8_000));
        // Voix libre posee apres une ligne (comportement d'avant : l'heure n'etait gardee qu'avec l'option « conserver les heures modifiées »).
        await svc.RegisterAndInsertAsync(Take(StationId, 6_000, Now) with { LogEntryIdBefore = h1.Entries[3].Id }, Wav(6_000));

        var sched = new SchedulingService(Db);
        var report = await sched.GenerateAsync(StationId, T0, T0.AddHours(3), new GenerationOptions(Overwrite: true, Seed: 99, KeepManual: false));

        report.HoursGenerated.Should().Be(1, "seule l'heure aux emplacements vides est regénérée");
        report.HoursSkipped.Should().Be(2);
        var kept = report.Conflicts.Where(c => c.Kind == ScheduleConflictKind.HourLocked).ToList();
        kept.Should().HaveCount(2);
        kept.Should().OnlyContain(c => c.Severity == ConflictSeverity.Info && c.Message.Contains("voix enregistrée") && c.Message.Contains("conservée"));
        kept.Single(c => c.HourStartUtc == T0).Message.Should().Contain("1 emplacement rempli");
        kept.Single(c => c.HourStartUtc == T0.AddHours(1)).Message.Should().Contain("1 voix libre");
        (await sched.GetHourAsync(StationId, T0))!.Entries.Select(e => e.Id).Should().Equal(first.Entries.Select(e => e.Id), "lignes inchangées");
        var regenerated = (await sched.GetHourAsync(StationId, T0.AddHours(2)))!;
        regenerated.Version.Should().Be(h2.Version + 1);
        regenerated.Entries.Count(e => e.IsEmptyVoiceSlot).Should().Be(2, "ses emplacements sont reposés, vides");

        // Regenerer une heure precise : meme protection, meme explication.
        var one = await sched.RegenerateHourAsync(StationId, T0);
        one.HoursGenerated.Should().Be(0);
        one.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.HourLocked).Which.Advice.Should().Contain("videz");

        // Une fois l'emplacement vide, l'heure se regenere normalement.
        await svc.ClearSlotAsync(StationId, Opening(first).Id);
        (await sched.RegenerateHourAsync(StationId, T0)).HoursGenerated.Should().Be(1);
    }

    // ------------------------------------------------------------------ lecture des voix a preparer

    [Fact]
    public async Task Schedule_lists_empty_and_filled_slots_free_voices_and_overlays_hour_by_hour_with_context_and_totals()
    {
        var first = await GenerateAsync(T0, hours: 2);
        var svc = Service();
        var opening = Opening(first);
        var jingle = first.Entries[0];
        var placed = await svc.RegisterAndInsertAsync(Take(StationId, 12_000, Now.AddHours(-3), by: "Julie", slot: opening.Id, previousCues: new CuePointsDto(0, 8_000, null, null, 6_000, null, 2_000, 0)), Wav(12_000));
        var second = (await new SchedulingService(Db).GetHourAsync(StationId, T0.AddHours(1)))!;
        var free = await svc.RegisterAndInsertAsync(Take(StationId, 6_000, Now, by: "Marc", title: "VT libre") with { LogEntryIdBefore = second.Entries[4].Id }, Wav(6_000));
        var hostLine = free.Hour!.Entries[8];
        var over = await svc.RegisterAsync(Take(StationId, 5_000, Now, title: "Voix posée"), Wav(5_000));
        await svc.SetOverlayAsync(StationId, hostLine.Id, new VoiceOverlayDto(over.MediaItemId, "", "", 0, 0, 0, 30_000));

        var schedule = await new VoiceTrackScheduleService(Db).GetAsync(StationId, new DateOnly(2026, 12, 1), new DateOnly(2026, 12, 2), Now);

        schedule.StationCode.Should().Be("RADIO");
        schedule.TimeZone.Should().Be(Paris.Id);
        schedule.Days.Select(d => d.Date).Should().Equal(new DateOnly(2026, 12, 1), new DateOnly(2026, 12, 2));
        schedule.Days[1].Hours.Should().BeEmpty();
        schedule.Days[1].GeneratedHours.Should().Be(0);
        var day = schedule.Days[0];
        day.GeneratedHours.Should().Be(2);
        day.Hours.Select(h => h.Hour).Should().Equal(11, 12);
        day.ToRecord.Should().Be(3, "l'emplacement de :30 de la première heure et les deux de la seconde");
        day.Recorded.Should().Be(3);
        day.ToRecordMs.Should().Be(VoiceSlotRules.DefaultNominalMs + OpeningMs + VoiceSlotRules.DefaultNominalMs);
        schedule.ToRecord.Should().Be(3);

        var h11 = day.Hours[0];
        h11.Editable.Should().BeTrue();
        h11.ReadOnlyReason.Should().BeNull();
        h11.ToRecord.Should().Be(1);
        h11.Recorded.Should().Be(1);
        h11.RecordedMs.Should().Be(12_000 - 400);
        var filled = h11.Items[0];
        filled.Kind.Should().Be(VoiceTrackScheduleKind.Slot);
        filled.State.Should().Be(VoiceTrackScheduleState.Recorded);
        filled.LogEntryId.Should().Be(opening.Id);
        filled.Position.Should().Be(1);
        filled.Label.Should().Be(OpeningLabel);
        filled.NominalMs.Should().Be(OpeningMs);
        filled.MediaItemId.Should().Be(placed.Track.MediaItemId);
        filled.RecordedBy.Should().Be("Julie");
        filled.RecordedAtUtc.Should().Be(Now.AddHours(-3));
        filled.OffsetMs.Should().Be(6_000);
        filled.ScheduledAtUtc.Should().Be(T0.AddMilliseconds(6_000));
        filled.Previous!.LogEntryId.Should().Be(jingle.Id);
        filled.Previous.Cues.SegueMs.Should().BeNull("marqueurs d'avant la prise : la nouvelle prise se cale sur eux");
        filled.Previous.Cues.FadeOutMs.Should().Be(3_000);
        filled.Previous.AirLengthMs.Should().Be(8_000);
        filled.Next!.Kind.Should().Be(ItemKind.Music);
        filled.Next.MediaItemId.Should().NotBeNull();
        filled.Next.IntroMs.Should().Be(12_000);
        filled.Next.OutroMs.Should().Be(9_000);
        var empty = h11.Items[1];
        empty.State.Should().Be(VoiceTrackScheduleState.ToRecord);
        empty.Label.Should().BeNull();
        empty.DurationMs.Should().Be(VoiceSlotRules.DefaultNominalMs);
        empty.MediaItemId.Should().BeNull();
        empty.RecordedBy.Should().BeNull();
        empty.Previous!.Kind.Should().Be(ItemKind.Music);
        empty.Next!.Kind.Should().Be(ItemKind.Music);
        empty.Next.LogEntryId.Should().NotBe(empty.Previous.LogEntryId);

        var h12 = day.Hours[1];
        h12.Items.Select(i => i.Kind).Should().Equal(VoiceTrackScheduleKind.Slot, VoiceTrackScheduleKind.Free, VoiceTrackScheduleKind.Overlay, VoiceTrackScheduleKind.Slot);
        var freeItem = h12.Items[1];
        freeItem.Title.Should().Be("VT libre");
        freeItem.RecordedBy.Should().Be("Marc");
        freeItem.Label.Should().BeNull();
        var overlay = h12.Items[2];
        overlay.Host!.LogEntryId.Should().Be(hostLine.Id);
        overlay.OverlayOffsetMs.Should().Be(30_000);
        overlay.ScheduledAtUtc.Should().Be(hostLine.ScheduledAtUtc.AddMilliseconds(30_000));
        overlay.Previous!.LogEntryId.Should().Be(free.Hour.Entries[7].Id);
        // Emplacement en tete d'une heure (apres le jingle) : son precedent est le jingle de l'heure ; le premier jingle de l'heure suit la fin de l'heure d'avant.
        h12.Items[0].Previous!.HourStartUtc.Should().Be(T0.AddHours(1));

        // Heure chargee ou commencee : non modifiable, dit pourquoi ; plus de 14 jours : refuse.
        using (var db = Db())
        {
            (await db.LogHours.SingleAsync(h => h.HourStartUtc == T0)).State = 1;
            await db.SaveChangesAsync();
        }
        var later = await new VoiceTrackScheduleService(Db).GetAsync(StationId, new DateOnly(2026, 12, 1), new DateOnly(2026, 12, 1), T0.AddMinutes(70));
        later.Days[0].Hours[0].Editable.Should().BeFalse();
        later.Days[0].Hours[0].ReadOnlyReason.Should().Contain("chargée");
        later.Days[0].Hours[0].Items.Should().OnlyContain(i => !i.Editable);
        later.Days[0].Hours[1].ReadOnlyReason.Should().Be("heure commencée");
        var tooLong = () => new VoiceTrackScheduleService(Db).GetAsync(StationId, new DateOnly(2026, 12, 1), new DateOnly(2026, 12, 15));
        await tooLong.Should().ThrowAsync<ArgumentException>().WithMessage("*14*");
    }

    private static readonly TimeZoneInfo Paris = GridResolver.FindTimeZone("Europe/Paris");
}
