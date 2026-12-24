using System.Net;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02), cote presentation et demonstration : liste des voix de la
/// demonstration (memes regles que le serveur : contexte, marqueurs d'avant la prise, refus des heures verrouillees), etats de l'onglet
/// VOICE TRACK (serveur trop ancien, rien de genere, aucune voix), suite qui passe les voix deja faites, compteur de temps des horloges
/// (l'emplacement compte dans l'heure, le remplissage le reserve), lignes du LOG.
/// </summary>
public sealed class VoiceSlotPresentationTests
{
    private static DateOnly Tomorrow => DateOnly.FromDateTime(DateTime.Now).AddDays(1);

    // ================================================================== demonstration : liste, remplissage, vidage

    [Fact]
    public async Task Demo_schedule_lists_tomorrows_slots_with_their_context_and_totals()
    {
        var store = new DemoLogStore();
        var s = await store.GetVoiceTrackScheduleAsync(1, Tomorrow, 1);
        s.Days.Should().ContainSingle().Which.GeneratedHours.Should().Be(24, "la demonstration genere le lendemain en entier");
        var slots = s.Days[0].Hours.SelectMany(h => h.Items).Where(i => i.Kind == VoiceTrackScheduleKind.Slot).ToList();
        slots.Should().HaveCount(24, "deux emplacements par heure, de 7 h a 18 h");
        slots.Count(i => i.State == VoiceTrackScheduleState.Recorded).Should().Be(4, "9 h, 12 h, 15 h et 18 h ont deja leur voix d'ouverture");
        s.ToRecord.Should().Be(20);
        s.ToRecordMs.Should().Be(340_000);
        slots.Should().OnlyContain(i => i.Editable && i.Previous != null && i.Next != null && i.NominalMs != null);
        var first = slots.First(i => i.State == VoiceTrackScheduleState.ToRecord);
        first.Label.Should().Be("VT après l'ouverture");
        first.DurationMs.Should().Be(20_000);
        first.Previous!.Kind.Should().Be(ItemKind.Music);
        first.Next!.Kind.Should().Be(ItemKind.Music);
        var done = slots.First(i => i.State == VoiceTrackScheduleState.Recorded);
        done.RecordedBy.Should().Be("julie");
        done.Title.Should().StartWith("VT : après ");
        await FluentActions.Invoking(() => store.GetVoiceTrackScheduleAsync(1, Tomorrow, 15)).Should().ThrowAsync<ArgumentException>("14 jours au plus, comme le serveur");
    }

    [Fact]
    public async Task Demo_fill_revises_the_previous_line_and_a_retake_starts_again_from_the_cues_before_the_take()
    {
        var store = new DemoLogStore { CurrentUser = "admin" };
        var slot = (await store.GetVoiceTrackScheduleAsync(1, Tomorrow, 1)).Days[0].Hours.SelectMany(h => h.Items)
            .First(i => i.Kind == VoiceTrackScheduleKind.Slot && i.State == VoiceTrackScheduleState.ToRecord);
        var before = slot.Previous!.Cues;
        int segue = (before.SegueMs ?? 0) - 2_000;

        var hour = await store.FillVoiceSlotAsync(1, slot.LogEntryId, new VoiceSlotFillRequest(77, before with { SegueMs = segue, FadeOutMs = 1_500 }));
        hour.Entries.Single(e => e.Id == slot.LogEntryId).Should().Match<LogEntryDto>(e => e.IsVoiceSlot && !e.IsEmptyVoiceSlot && e.MediaItemId == 77 && e.VoiceSlotMs == 20_000);
        hour.Entries.Single(e => e.Id == slot.Previous.LogEntryId).Cues.SegueMs.Should().Be(segue, "le precedent enchaine a l'instant ou la voix commence");
        hour.IsManuallyEdited.Should().BeFalse("la structure de l'heure reste celle de l'horloge");

        var listed = (await store.GetVoiceTrackScheduleAsync(1, Tomorrow, 1)).Days[0].Hours.SelectMany(h => h.Items).Single(i => i.LogEntryId == slot.LogEntryId);
        listed.State.Should().Be(VoiceTrackScheduleState.Recorded);
        listed.RecordedBy.Should().Be("admin");
        listed.Previous!.Cues.SegueMs.Should().Be(before.SegueMs, "le precedent d'un emplacement rempli montre ses marqueurs d'avant la prise");

        hour = await store.FillVoiceSlotAsync(1, slot.LogEntryId, new VoiceSlotFillRequest(78, before with { SegueMs = segue - 1_000 }));
        hour.Entries.Single(e => e.Id == slot.Previous.LogEntryId).Cues.SegueMs.Should().Be(segue - 1_000, "la reprise part des marqueurs d'avant, pas du segue deja avance");

        hour = await store.ClearVoiceSlotAsync(1, slot.LogEntryId);
        hour.Entries.Single(e => e.Id == slot.LogEntryId).Should().Match<LogEntryDto>(e => e.IsEmptyVoiceSlot && e.Title == "VT après l'ouverture" && e.AirLengthMs == 20_000 && e.FilePath == "");
        hour.Entries.Single(e => e.Id == slot.Previous.LogEntryId).Cues.SegueMs.Should().Be(before.SegueMs, "vider rend au precedent sa fin");
        (await store.ClearVoiceSlotAsync(1, slot.LogEntryId)).Should().BeSameAs(hour, "vider un emplacement vide ne fait rien");
    }

    [Fact]
    public async Task Demo_refuses_like_the_server_a_line_that_is_not_a_slot_and_a_loaded_hour()
    {
        var store = new DemoLogStore();
        var yesterday = DateOnly.FromDateTime(DateTime.Now).AddDays(-1);
        var past = (await store.GetVoiceTrackScheduleAsync(1, yesterday, 1)).Days[0].Hours.Where(h => !h.Editable).SelectMany(h => h.Items)
            .FirstOrDefault(i => i.Kind == VoiceTrackScheduleKind.Slot);
        if (past is not null)
        {
            await FluentActions.Invoking(() => store.FillVoiceSlotAsync(1, past.LogEntryId, new VoiceSlotFillRequest(1))).Should().ThrowAsync<InvalidOperationException>("heure chargee ou passee : 409");
            await FluentActions.Invoking(() => store.ClearVoiceSlotAsync(1, past.LogEntryId)).Should().ThrowAsync<InvalidOperationException>();
        }
        var hours = await store.GetHoursAsync(1, LocalMidnightUtc(Tomorrow), LocalMidnightUtc(Tomorrow.AddDays(1)));
        var music = hours.SelectMany(h => h.Entries).First(e => e.Kind == ItemKind.Music);
        await FluentActions.Invoking(() => store.FillVoiceSlotAsync(1, music.Id, new VoiceSlotFillRequest(1))).Should().ThrowAsync<ArgumentException>().WithMessage("*n'est pas un emplacement voice track*");
    }

    [Fact]
    public async Task Demo_regeneration_keeps_an_hour_whose_slot_holds_a_recorded_voice()
    {
        var store = new DemoLogStore();
        var slot = (await store.GetVoiceTrackScheduleAsync(1, Tomorrow, 1)).Days[0].Hours.SelectMany(h => h.Items)
            .First(i => i.Kind == VoiceTrackScheduleKind.Slot && i.State == VoiceTrackScheduleState.ToRecord);
        await store.FillVoiceSlotAsync(1, slot.LogEntryId, new VoiceSlotFillRequest(77));
        var report = await store.RegenerateHourAsync(1, slot.HourStartUtc);
        report.HoursGenerated.Should().Be(0);
        report.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.HourLocked && c.Message.Contains("voix enregistrée"));
        (await store.GetHoursAsync(1, slot.HourStartUtc, slot.HourStartUtc.AddHours(1))).Single().Entries.Should().Contain(e => e.Id == slot.LogEntryId && e.MediaItemId == 77);
    }

    private static DateTime LocalMidnightUtc(DateOnly d) => TimeZoneInfo.ConvertTimeToUtc(d.ToDateTime(TimeOnly.MinValue), TimeZoneInfo.Local);

    // ================================================================== onglet VOICE TRACK : etats

    /// <summary>Magasin de log reduit a la liste des voix (le reste n'est pas appele par l'onglet).</summary>
    private sealed class ScheduleStore : ILogStore
    {
        public Func<DateOnly, int, VoiceTrackScheduleDto> Schedule { get; set; } = (_, _) => throw new NotSupportedException();
        public Task<VoiceTrackScheduleDto> GetVoiceTrackScheduleAsync(int stationId, DateOnly from, int days = 1, CancellationToken ct = default)
        {
            try { return Task.FromResult(Schedule(from, days)); }
            catch (Exception ex) { return Task.FromException<VoiceTrackScheduleDto>(ex); }
        }
        public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<LogHourDto>>(Array.Empty<LogHourDto>());
        public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => throw new NotImplementedException();
        public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => throw new NotImplementedException();
    }

    private static VoiceTrackScheduleDto Empty(DateOnly from, int days, int generatedHours)
        => new(1, "DEMO", "Europe/Paris", from, from.AddDays(days - 1), DateTime.UtcNow, 0, 0, 0, 0,
            Enumerable.Range(0, days).Select(d => new VoiceTrackScheduleDayDto(from.AddDays(d), generatedHours, 0, 0, 0, 0, Array.Empty<VoiceTrackScheduleHourDto>())).ToList());

    [Fact]
    public async Task The_tab_says_why_it_is_empty_or_unavailable()
    {
        var store = new ScheduleStore();
        var page = new VoiceTrackPageViewModel(store, new StubDialogService(), 1, canRecord: true);
        await page.LoadAsync();
        page.ShowError.Should().BeTrue();
        page.ErrorText.Should().Contain("contrat 1.13", "un magasin sans les voix (poste relie a un serveur trop ancien) le dit");

        store.Schedule = (_, _) => throw new ApiException(HttpStatusCode.NotFound, null, "introuvable");
        await page.LoadAsync();
        page.ErrorText.Should().Contain("antérieur à 1.13");

        store.Schedule = (from, days) => Empty(from, days, 0);
        await page.LoadAsync();
        page.ShowError.Should().BeFalse();
        page.ShowEmpty.Should().BeTrue();
        page.EmptyMessage.Should().Contain("génération automatique");
        page.TotalsText.Should().Be("0 à enregistrer · 0 enregistrées · 0:00 de voix");

        store.Schedule = (from, days) => Empty(from, days, 24);
        await page.LoadAsync();
        page.EmptyMessage.Should().StartWith("Ajoutez un créneau Voice track", "le message suit le constat");
        page.RecordNextCommand.CanExecute(null).Should().BeFalse("rien a enchainer");
    }

    [Fact]
    public async Task An_observer_reads_the_list_but_neither_records_nor_clears()
    {
        var store = new DemoLogStore();
        var host = new VoiceTrackPageViewModel(store, new StubDialogService(), 1, canRecord: true) { OpenRecorder = _ => Task.FromResult(true) };
        await host.GoTomorrowCommand.ExecuteAsync(null);
        host.RecordCommand.CanExecute(null).Should().BeTrue();
        host.RecordNextCommand.CanExecute(null).Should().BeTrue();
        host.CanOpenLog.Should().BeFalse("le LOG n'est pas montre a l'animateur");

        var observer = new VoiceTrackPageViewModel(store, new StubDialogService(), 1, canRecord: false) { OpenRecorder = _ => Task.FromResult(true) };
        await observer.GoTomorrowCommand.ExecuteAsync(null);
        observer.Rows.OfType<VoiceTrackItemRow>().Should().NotBeEmpty();
        observer.RecordCommand.CanExecute(null).Should().BeFalse();
        observer.ClearCommand.CanExecute(observer.Rows.OfType<VoiceTrackItemRow>().First(i => i.IsRecorded && i.IsSlot)).Should().BeFalse();
        observer.ActionHint.Should().Be(observer.RoleHint).And.Contain("Enregistrer une voix");
    }

    [Fact]
    public async Task Recording_and_the_chain_go_through_the_recorder_with_the_chosen_voice_first()
    {
        var store = new DemoLogStore();
        VoiceSlotRecording? asked = null;
        var page = new VoiceTrackPageViewModel(store, new StubDialogService(), 1, canRecord: true) { OpenRecorder = r => { asked = r; return Task.FromResult(true); } };
        await page.GoTomorrowCommand.ExecuteAsync(null);
        var items = page.Rows.OfType<VoiceTrackItemRow>().ToList();
        var third = items.Where(i => i.IsToRecord).ElementAt(2);
        page.SelectedRow = third;
        await page.RecordCommand.ExecuteAsync(null);
        asked!.Item!.LogEntryId.Should().Be(third.LogEntryId);
        asked.Chain.Should().BeNull();

        await page.RecordNextCommand.ExecuteAsync(null);
        var chain = asked!.Chain!;
        chain.Count.Should().Be(20);
        (await chain.ResolveCurrentAsync())!.LogEntryId.Should().Be(third.LogEntryId, "la suite part de la voix choisie");
        chain.PositionText.Should().Be("1 / 20");
    }

    [Fact]
    public async Task The_chain_passes_by_itself_the_voices_that_are_no_longer_to_record()
    {
        var day = Tomorrow;
        VoiceTrackScheduleItemDto Item(long id, VoiceTrackScheduleState state, bool editable = true)
            => new(id, VoiceTrackScheduleKind.Slot, state, DateTime.UtcNow.AddDays(1), 3, 0, DateTime.UtcNow.AddDays(1), "VT", 20_000, 20_000, null, null, null, null, editable, null, null);
        var answers = new Dictionary<long, VoiceTrackScheduleItemDto?>
        {
            [1] = Item(1, VoiceTrackScheduleState.Recorded),
            [2] = Item(2, VoiceTrackScheduleState.ToRecord, editable: false),
            [3] = Item(3, VoiceTrackScheduleState.ToRecord),
            [4] = null,
            [5] = Item(5, VoiceTrackScheduleState.ToRecord),
        };
        var chain = new VoiceTrackChain(answers.Keys.Select(k => (k, day)).ToList(), (id, _) => Task.FromResult(answers[id]));
        (await chain.ResolveCurrentAsync())!.LogEntryId.Should().Be(3, "deja enregistree ou heure verrouillee : passee d'elle-meme");
        chain.PositionText.Should().Be("3 / 5");
        chain.Remaining.Should().Be(3);
        chain.MarkRecorded();
        (await chain.ResolveCurrentAsync())!.LogEntryId.Should().Be(5, "introuvable (heure regeneree) : passee");
        chain.Skip();
        chain.IsFinished.Should().BeTrue();
        (await chain.ResolveCurrentAsync()).Should().BeNull();
        chain.SummaryText.Should().Be("1 voix enregistrée, 1 passée");
        chain.RemainingText.Should().Be("suite terminée");
    }

    // ================================================================== horloges et LOG

    private static readonly PickSourceDto NoSource = new(null, null, null, null, null, null, null, null);

    [Fact]
    public void A_voice_slot_counts_its_planned_duration_and_an_unbounded_fill_reserves_it()
    {
        var slots = new[]
        {
            new ClockSlotDto(1, 0, ClockSlotKind.Marker, null, 0, 1, null, null, NoSource, null, null),
            new ClockSlotDto(2, 1, ClockSlotKind.Fill, null, 0, 0, null, null, NoSource, null, null),
            new ClockSlotDto(3, 2, ClockSlotKind.VoiceTrack, "VT avant 20 min", 0, 0, null, null, NoSource, null, null, 1, null, 15_000),
            new ClockSlotDto(4, 3, ClockSlotKind.Marker, null, 20 * 60_000, 2, null, null, NoSource, null, null),
            new ClockSlotDto(5, 4, ClockSlotKind.Fill, null, 0, 0, null, null, NoSource, null, null),
            new ClockSlotDto(6, 5, ClockSlotKind.VoiceTrack, null, 0, 0, null, null, NoSource, null, null),
        };
        var plan = ClockPlanner.Compute(slots, ClockPlanner.HourMs);
        plan.Slots[2].LengthMs.Should().Be(15_000);
        plan.Slots[2].GapMs.Should().Be(0);
        plan.Slots[3].GapMs.Should().Be(0, "le remplissage reserve la voix : le repere de 20:00 n'est ni en retard ni precede d'un trou");
        plan.Slots[5].LengthMs.Should().Be(VoiceSlotRules.DefaultNominalMs, "sans duree : 20 s");
        plan.IsOnTime.Should().BeTrue();
        plan.PlannedMs.Should().Be(ClockPlanner.HourMs);
        plan.Segments.Single(s => s.SlotIndex == 2 && s.Type == ClockPlanner.SegmentType.Slot).Label.Should().Be("VT avant 20 min");
        plan.Segments.Single(s => s.SlotIndex == 5 && s.Type == ClockPlanner.SegmentType.Slot).Label.Should().Be(VoiceSlotRules.PendingTitle);
        ClockPlanner.Info(ClockSlotKind.VoiceTrack).Help.Should().Contain("Liste principale seulement");
    }

    [Fact]
    public void A_voice_slot_keeps_its_duration_through_the_clock_editor()
    {
        var vm = new ClockSlotViewModel(new ClockSlotDto(9, 0, ClockSlotKind.VoiceTrack, "VT météo", 0, 0, null, null, NoSource, null, null, 1, null, 30_000), null, SequenceChoice.None);
        vm.ShowsDuration.Should().BeTrue();
        vm.DurationText.Should().Be("0:30");
        vm.Headline.Should().Be("VT météo");
        vm.Summary.Should().Contain("durée prévue 0:30");
        vm.ToDto(4).DurationMs.Should().Be(30_000);
        vm.Copy().ToDto(0).DurationMs.Should().Be(30_000, "Ctrl+D garde la duree prevue");
        vm.DurationText = "0:00";
        vm.DurationMs.Should().Be(30_000, "une duree nulle est ignoree");
        vm.DurationText = "45s";
        vm.DurationMs.Should().Be(45_000);
        vm.Kind = ClockSlotKind.Pick;
        vm.ToDto(0).DurationMs.Should().BeNull("la duree ne vaut que pour un emplacement voice track");
    }

    [Fact]
    public void Log_lines_write_an_empty_slot_as_a_voice_to_record_and_a_filled_one_as_a_voice()
    {
        var hour = new DateTime(2026, 11, 3, 7, 0, 0, DateTimeKind.Utc);
        var empty = new LogEntryDto(10, hour, 3, null, ItemKind.Voicetrack, "VT après l'ouverture", VoiceTrackConventions.Artist, "", 20_000, new CuePointsDto(0, 20_000, null, null, 20_000, null, 0, 0),
            0, null, hour.AddMinutes(7), 20_000, "VT après l'ouverture", VoiceSlotRules.PendingNote, 0, VoiceSlotMs: 20_000);
        var e = new LogEntryViewModel(empty, TimeZoneInfo.Utc, false);
        e.IsEmptyVoiceSlot.Should().BeTrue();
        e.ShowsTitle.Should().BeFalse();
        e.SlotLabel.Should().Be("VT après l'ouverture");
        e.SlotDetail.Should().Contain("0:20").And.Contain("retiré");
        e.CanHostVoice.Should().BeFalse();
        var filled = new LogEntryViewModel(empty with { MediaItemId = 5, Title = "VT : après Titre", FilePath = "/vt/5.wav", Note = "voice track enregistré le 02/11 à 18:00" }, TimeZoneInfo.Utc, false);
        filled.IsFilledVoiceSlot.Should().BeTrue();
        filled.ShowsTitle.Should().BeTrue();
        filled.TypeLabel.Should().Be("VT");
        filled.SlotDetail.Should().Contain("rempli").And.Contain("Réenregistrer");
        Wording.FindBanned(e.SlotDetail + filled.SlotDetail + LogEntryViewModel.EmptySlotChip).Should().BeEmpty();
    }

    [Fact]
    public async Task A_log_without_a_slot_opener_keeps_record_and_clear_greyed()
    {
        var store = new DemoLogStore();
        var vm = new LogEditorViewModel(store, new StubDialogService(), 1, "DEMO");
        vm.Date = Tomorrow;
        await vm.LoadAsync();
        vm.SelectedHour = vm.Hours.First(h => h.Lines.Any(l => l.IsEmptyVoiceSlot));
        vm.SelectedEntry = vm.Entries.First(l => l.IsEmptyVoiceSlot);
        vm.IsSlotSelected.Should().BeTrue();
        vm.RecordSlotCommand.CanExecute(null).Should().BeFalse("sans ouvreur (ancienne fenetre Windows) : grise");
        vm.VoiceTracks = new NoSlotOpener();
        vm.RecordSlotCommand.CanExecute(null).Should().BeFalse("l'ouvreur de l'ancien client Windows ne sait pas remplir un emplacement");
        vm.SelectedHour!.SummaryText.Should().EndWith("· 2 voix à enregistrer");
    }

    private sealed class NoSlotOpener : ILogVoiceTrackOpener
    {
        public void Open(LogVoiceTrackRequest request, Action<LogHourDto, string> applied, Action<string>? failed = null) { }
    }
}
