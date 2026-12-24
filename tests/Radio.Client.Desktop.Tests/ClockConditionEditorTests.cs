using System.Net;
using System.Text.Json;
using FluentAssertions;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Creneau d'horloge « Condition » cote poste, sans interface (contrat 1.30, complement ADR-0033 du 2026-11-12) : le compteur de temps
/// juge les conditions avec le code du contrat et retient le meme cas que le serveur (memes vecteurs que LogGeneratorConditionTests de radio-server) ;
/// un creneau se relit et se renvoie sans rien perdre ; face a un serveur 1.29 la nature est grisee et rien n'est envoye avec la nature 9 ; une horloge
/// rendue sans ses cas par le PUT est dite, et reste « non enregistrée » ; une nature plus recente que ce poste ne s'enregistre jamais.
/// </summary>
public sealed class ClockConditionEditorTests
{
    private const long JingleA = 9000, JingleB = 9001, Flash = 9100, TwoMinutes = 9200, FiveMinutes = 9201;
    private const int WeekDays = 0b0111110;
    private const string Station = "/api/stations/RADIO";
    private static readonly PickSourceDto NoSource = new(null, null, null, null, null, null, null, null);

    private static int Min(int minutes, int seconds = 0) => minutes * 60_000 + seconds * 1000;

    private static ClockSlotDto Marker(int pos, int offsetMs, int timing) => new(0, pos, ClockSlotKind.Marker, null, offsetMs, timing, null, null, NoSource, null, null);
    private static ClockSlotDto Item(int pos, long id) => new(0, pos, ClockSlotKind.Item, null, 0, 0, id, null, NoSource, null, null);
    private static ClockSlotDto Fill(int pos, int? untilMs = null) => new(0, pos, ClockSlotKind.Fill, null, 0, 0, null, null, new PickSourceDto(1, null, null, null, null, null, null, null), untilMs, null);
    private static ClockSlotDto Condition(int pos, IReadOnlyList<ClockSlotBranchDto> branches, int timing = 0, int offsetMs = 0, string? label = null)
        => new(0, pos, ClockSlotKind.Condition, label, offsetMs, timing, null, null, NoSource, null, null) { Branches = branches };
    private static ClockSlotBranchDto When(int days, int from, int to, long? item = null, int? category = null)
        => new(days, from, to, item is not null ? ClockSlotKind.Item : category is not null ? ClockSlotKind.Pick : null, item, category is { } c ? new PickSourceDto(c, null, null, null, null, null, null, null) : null);
    private static IReadOnlyList<ClockSlotBranchDto> Morning(long then = JingleA, long otherwise = JingleB)
        => new[] { When(WeekDays, 6 * 60 + 30, 9 * 60 + 15, item: then), ClockConditions.Otherwise(ClockSlotKind.Item, otherwise) };

    /// <summary>Debut local d'une heure de la semaine d'apercu (lundi 21 septembre 2026, comme les tests du serveur).</summary>
    private static DateTime Local(DayOfWeek day, int hour) => new DateTime(2026, 9, 20, 0, 0, 0, DateTimeKind.Unspecified).AddDays((int)day).AddHours(hour);

    private static int Branch(IReadOnlyList<ClockSlotDto> slots, int index, DayOfWeek day, int hour, int targetMs = ClockPlanner.HourMs)
        => ClockPlanner.Judge(slots, targetMs, Local(day, hour))[index]!.Value.Branch;

    /// <summary>Le serveur juge l'heure par ClockConditions.Resolve (instant UTC converti dans le fuseau) : le poste doit retenir le meme cas, a chaque heure de la semaine.</summary>
    private static void SameAsServerAllWeek(IReadOnlyList<ClockSlotDto> slots, int targetMs = ClockPlanner.HourMs)
    {
        var paris = TimeZoneInfo.FindSystemTimeZoneById(OperatingSystem.IsWindows() ? "Romance Standard Time" : "Europe/Paris");
        for (int day = 0; day < 7; day++)
            for (int hour = 0; hour < 24; hour++)
            {
                var local = Local((DayOfWeek)day, hour);
                var utc = TimeZoneInfo.ConvertTimeToUtc(local, paris);
                var server = ClockConditions.Resolve(slots, utc, paris, targetMs);
                var poste = ClockPlanner.Judge(slots, targetMs, local);
                for (int i = 0; i < slots.Count; i++)
                    poste[i]?.Branch.Should().Be(server[i]!.Value.Branch, $"{(DayOfWeek)day} {hour:00}:00, créneau {i + 1} : le poste retient le cas du serveur");
            }
    }

    // ------------------------------------------------------------------ compteur de temps : memes vecteurs que le serveur

    [Fact]
    public void The_planner_judges_a_slot_at_the_top_or_after_a_soft_marker_like_the_generator()
    {
        // LogGeneratorConditionTests.A_slot_is_judged_where_the_clock_places_it_at_the_top_or_after_a_soft_marker
        var clock = new[] { Marker(0, 0, 1), Condition(1, Morning()), Fill(2), Marker(3, Min(30), 2), Condition(4, Morning()), Fill(5) };
        Branch(clock, 1, DayOfWeek.Monday, 6).Should().Be(1, "06:00 est avant 06:30 : Sinon");
        Branch(clock, 4, DayOfWeek.Monday, 6).Should().Be(0, "06:30 ouvre la plage");
        Branch(clock, 1, DayOfWeek.Monday, 9).Should().Be(0, "09:00 est avant 09:15");
        Branch(clock, 4, DayOfWeek.Monday, 9).Should().Be(1, "09:30 est après 09:15");
        Branch(clock, 1, DayOfWeek.Saturday, 7).Should().Be(1, "le matin n'est coché qu'en semaine");
        ClockPlanner.Judge(clock, ClockPlanner.HourMs, null).Select(v => v?.OffsetMs).Should().Equal(null, 0, null, null, Min(30), null);
        SameAsServerAllWeek(clock);
    }

    [Fact]
    public void A_chained_slot_is_judged_at_the_time_that_opens_its_block_and_the_editor_says_when_its_start_would_change_the_case()
    {
        // LogGeneratorConditionTests.A_chained_slot_is_judged_at_the_time_that_opens_its_block_whatever_the_titles_before_it_last
        var cases = new[] { When(WeekDays, 12 * 60, 12 * 60 + 3, item: JingleA), ClockConditions.Otherwise(ClockSlotKind.Item, Flash) };
        foreach (long first in new[] { TwoMinutes, FiveMinutes })
        {
            var clock = new[] { Marker(0, 0, 1), Item(1, first), Condition(2, cases), Fill(3) };
            Branch(clock, 2, DayOfWeek.Monday, 12).Should().Be(0, "jugé au top, quel que soit le titre d'avant");
            SameAsServerAllWeek(clock);
        }
        // Depart estime 2:00 : meme cas a toutes les heures ; 5:00 : a 12:05 la plage est passee, l'editeur le dit.
        ClockPlanner.CaseShifts(cases, 0, Min(2)).Should().BeFalse();
        ClockPlanner.CaseShifts(cases, 0, Min(5)).Should().BeTrue();
        // Avec une heure souple a 5:00, il est juge a sa propre minute : Flash.
        var soft = new[] { Marker(0, 0, 1), Item(1, TwoMinutes), Fill(2, Min(5)), Condition(3, cases, timing: 2, offsetMs: Min(5)), Fill(4) };
        Branch(soft, 3, DayOfWeek.Monday, 12).Should().Be(1);
        SameAsServerAllWeek(soft);
    }

    [Fact]
    public void After_a_fill_the_slot_is_judged_at_its_bound_or_at_the_last_millisecond_of_the_hour()
    {
        // « jusqu'à 14:30 » : jugé à 12:14:30 (LogGeneratorConditionTests.After_a_fill_until_a_given_minute_the_slot_is_judged_at_that_minute)
        IReadOnlyList<ClockSlotDto> Until(int from, int to) => new[] { Marker(0, 0, 1), Fill(1, Min(14, 30)), Condition(2, new[] { When(WeekDays, from, to, item: JingleA), ClockConditions.Otherwise(ClockSlotKind.Item, JingleB) }), Fill(3) };
        Branch(Until(12 * 60 + 14, 12 * 60 + 15), 2, DayOfWeek.Monday, 12).Should().Be(0);
        Branch(Until(12 * 60 + 15, 12 * 60 + 16), 2, DayOfWeek.Monday, 12).Should().Be(1, "12:14:30 est avant 12:15");
        Branch(Until(12 * 60, 12 * 60 + 14), 2, DayOfWeek.Monday, 12).Should().Be(1, "la fin 12:14 est exclue");
        // Remplissage sans borne en fin d'heure : 07:59:59,999, l'heure qui finit.
        var end = new[] { Marker(0, 0, 1), Fill(1), Condition(2, new[] { When(WeekDays, 7 * 60, 8 * 60, item: Flash), ClockConditions.Otherwise() }) };
        ClockPlanner.Judge(end, ClockPlanner.HourMs, Local(DayOfWeek.Monday, 7))[2].Should().Be(new ClockPlanner.ConditionVerdict(ClockPlanner.HourMs - 1, 0));
        // Ecran sans duree cible : jugé sur l'heure, comme le generateur.
        ClockPlanner.Judge(end, 0, Local(DayOfWeek.Monday, 7))[2]!.Value.OffsetMs.Should().Be(ClockPlanner.HourMs - 1);
        SameAsServerAllWeek(Until(12 * 60 + 14, 12 * 60 + 15));
        SameAsServerAllWeek(end);
    }

    [Fact]
    public void A_range_over_midnight_belongs_to_the_day_it_starts()
    {
        var clock = new[] { Condition(0, new[] { When(1 << (int)DayOfWeek.Friday, 23 * 60, 2 * 60, item: JingleA), ClockConditions.Otherwise() }) };
        Branch(clock, 0, DayOfWeek.Friday, 23).Should().Be(0);
        Branch(clock, 0, DayOfWeek.Saturday, 1).Should().Be(0, "samedi 01:00 : la veille est cochée");
        Branch(clock, 0, DayOfWeek.Saturday, 2).Should().Be(1, "02:00 est exclu");
        Branch(clock, 0, DayOfWeek.Friday, 1).Should().Be(1, "vendredi 01:00 : le jeudi n'est pas coché");
        SameAsServerAllWeek(clock);
    }

    [Fact]
    public void The_planner_counts_what_the_previewed_case_plays_and_nothing_for_rien()
    {
        var clock = new[] { Marker(0, 0, 1), Condition(1, new[] { When(WeekDays, 7 * 60, 9 * 60, item: JingleA), When(WeekDays, 12 * 60, 13 * 60, category: 2), ClockConditions.Otherwise() }) };
        ClockPlanner.Context At(DayOfWeek day, int hour) => new()
        {
            ConditionHour = Local(day, hour),
            ItemDuration = id => id == JingleA ? 8_000 : null,
            ItemTitle = id => id == JingleA ? "Jingle A" : null,
            CategoryAverage = c => c == 2 ? 200_000 : null,
            CategoryCode = c => c == 2 ? "HIT" : null,
        };
        var seven = ClockPlanner.Compute(clock, ClockPlanner.HourMs, At(DayOfWeek.Monday, 7));
        (seven.Slots[1].LengthMs, seven.Segments.Single(s => s.SlotIndex == 1).Label, seven.Segments.Single(s => s.SlotIndex == 1).Kind).Should().Be((8_000, "Jingle A", ClockSlotKind.Item));
        var noon = ClockPlanner.Compute(clock, ClockPlanner.HourMs, At(DayOfWeek.Monday, 12));
        (noon.Slots[1].LengthMs, noon.Segments.Single(s => s.SlotIndex == 1).Label).Should().Be((200_000, "HIT"));
        var evening = ClockPlanner.Compute(clock, ClockPlanner.HourMs, At(DayOfWeek.Monday, 18));
        evening.Slots[1].LengthMs.Should().Be(0, "« Sinon : rien » ne place rien");
        // Sans heure d'apercu (resume de la grille, liste des horloges) : le cas « Sinon ».
        ClockPlanner.Compute(clock, ClockPlanner.HourMs).Slots[1].LengthMs.Should().Be(0);
        // Une horloge sans condition se compte exactement comme avant, avec ou sans heure d'apercu.
        var plain = new[] { Marker(0, 0, 1), Item(1, JingleA), Fill(2) };
        ClockPlanner.Compute(plain, ClockPlanner.HourMs, At(DayOfWeek.Monday, 7)).Slots.Should().Equal(ClockPlanner.Compute(plain, ClockPlanner.HourMs, new ClockPlanner.Context { ItemDuration = id => id == JingleA ? 8_000 : null }).Slots);
    }

    // ------------------------------------------------------------------ aller-retour du creneau

    [Fact]
    public void A_condition_slot_goes_back_to_the_server_exactly_as_it_came()
    {
        var filtered = new PickSourceDto(2, null, 1990, 1999, 3, 7, "Pop", null);
        var branches = new[]
        {
            new ClockSlotBranchDto(WeekDays, 6 * 60 + 30, 9 * 60 + 15, ClockSlotKind.Item, JingleA, null, "Jingle du matin"),
            new ClockSlotBranchDto(1 << (int)DayOfWeek.Sunday, 22 * 60, 2 * 60, ClockSlotKind.Pick, null, filtered),
            new ClockSlotBranchDto(127, 0, 1440, null, null, null),
        };
        var dto = new ClockSlotDto(7, 3, ClockSlotKind.Condition, "Selon l'heure", Min(30), 2, null, null, NoSource, null, null) { Branches = branches };
        var categories = new ClockSlotChoices();
        categories.Categories.Add(new CategoryDto(2, 1, "HIT", "Hits", ItemKind.Music, null, null));
        var vm = new ClockSlotViewModel(dto, null, SequenceChoice.None) { Choices = categories };
        vm.Branches.Select(b => b.Title).Should().Equal("Cas 1", "Cas 2", "Sinon");
        vm.Branches[1].Category!.Code.Should().Be("HIT", "la catégorie du cas est retrouvée dans la liste");
        var back = vm.ToDto(3);
        back.Should().BeEquivalentTo(dto, o => o.Excluding(s => s.Branches));
        back.Branches.Should().Equal(branches, "jours, plage, contenu, filtres de la source et libellé reviennent tels quels");
        vm.Copy().ToDto(4).Branches.Should().Equal(branches, "la copie d'un créneau garde ses cas");
        // Un autre creneau ne porte jamais de cas.
        new ClockSlotViewModel(Item(0, JingleA), null, SequenceChoice.None).ToDto(0).Branches.Should().BeNull();
    }

    [Fact]
    public void Times_are_typed_freely_and_an_unreadable_entry_is_ignored()
    {
        var b = new ClockBranchViewModel(new ClockSlotBranchDto(WeekDays, 6 * 60, 10 * 60, null, null, null), false, null);
        foreach (var (text, minutes) in new[] { ("6:30", 390), ("06h30", 390), ("0630", 390), ("630", 390), ("6", 360), ("6h", 360), ("23:59", 1439) })
        {
            b.FromText = text;
            b.FromMinute.Should().Be(minutes, text);
        }
        b.FromText = "25:00";
        b.FromMinute.Should().Be(1439, "illisible : rien ne change");
        b.FromText = "midi";
        b.FromText.Should().Be("23:59");
        b.ToText = "00:00";
        b.ToMinute.Should().Be(1440, "minuit en fin de journée");
        b.ToText = "24:00";
        b.ToMinute.Should().Be(1440);
        b.ToText.Should().Be("00:00");
        b.FromText = "22:00";
        b.ToText = "02:00";
        b.CrossesMidnight.Should().BeTrue("une fin avant le début passe minuit");
        b.IsAllDay = true;
        (b.FromMinute, b.ToMinute, b.CrossesMidnight).Should().Be((0, 1440, false));
        b.IsAllDay = false;
        (b.FromMinute, b.ToMinute).Should().Be((22 * 60, 2 * 60), "la plage d'avant revient");
        b.Days.Select(d => d.Short).Should().Equal("lun", "mar", "mer", "jeu", "ven", "sam", "dim");
        b.Days.Last().IsChecked = true;
        b.DaysMask.Should().Be(WeekDays | 1);
        b.Description.Should().Be("lun–ven, dim 22:00–02:00 : rien");
    }

    // ------------------------------------------------------------------ serveur 1.29 : nature grisee, jamais de PUT avec la nature 9

    private static ClockDto Weekend(IReadOnlyList<ClockSlotBranchDto>? branches)
        => new(4, 1, "WEEKEND", "Week-end", "#2ECC71", null, new[] { Item(0, JingleA) with { Id = 19 }, Condition(1, branches ?? Morning(), label: "Selon l'heure") with { Id = 28 }, Fill(2) with { Id = 20 } });

    private static FakeApiServer Server(string contract, Func<IReadOnlyList<ClockDto>> clocks, Func<HttpMethod, string, string?, HttpResponseMessage?>? more = null)
        => FakeApiServer.Modern((m, p, b) =>
        {
            if (more?.Invoke(m, p, b) is { } answer) return answer;
            if (m == HttpMethod.Get && p == Station + "/clocks") return FakeApiServer.Ok(clocks());
            if (m == HttpMethod.Get && p == Station + "/templates") return FakeApiServer.Ok(Array.Empty<MusicTemplateDto>());
            if (m == HttpMethod.Get && p == Station + "/categories") return FakeApiServer.Ok(new[] { new CategoryDto(1, 1, "GOLD", "Gold", ItemKind.Music, null, null) });
            if (m == HttpMethod.Get && p == Station + "/log/lists") return FakeApiServer.Ok(new[] { LogListDto.Main(1) });
            return null;
        }, contract);

    private static async Task<(ApiLogStore Store, ClockEditorViewModel Vm)> Connect(FakeApiServer server)
    {
        var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        var vm = new ClockEditorViewModel(store, new StubDialogService(), 1);
        await vm.LoadAsync();
        vm.HasError.Should().BeFalse(vm.Status);
        return (store, vm);
    }

    private static IEnumerable<FakeApiServer.Seen> Puts(FakeApiServer server) => server.Requests.Where(r => r.Method == HttpMethod.Put && r.PathAndQuery == Station + "/clocks");

    [Fact]
    public async Task Facing_a_1_29_server_condition_is_greyed_with_its_reason_and_never_sent()
    {
        var server = Server("1.29", () => new[] { Weekend(null) with { Slots = new[] { Item(0, JingleA) with { Id = 19 }, Fill(1) with { Id = 20 } } } },
            (m, p, b) => m == HttpMethod.Put ? FakeApiServer.Ok(JsonSerializer.Deserialize<ClockDto>(b!, FakeApiServer.Json)!) : null);
        var (store, vm) = await Connect(server);
        store.SupportsConditionSlots.Should().BeFalse();
        var entry = vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition);
        (entry.IsAvailable, entry.Unavailable, entry.Tip).Should().Be((false, ClockConditions.TooOldServer, ClockConditions.TooOldServer));
        vm.Choices.Kinds.Where(k => k.Kind != ClockSlotKind.Condition).Should().OnlyContain(k => k.IsAvailable, "les neuf autres natures restent proposées");

        // Le menu : rien n'est ajoute, la raison est dite.
        int before = vm.Slots.Count;
        vm.AddSlotCommand.Execute(entry);
        vm.Slots.Should().HaveCount(before);
        (vm.Status, vm.HasError).Should().Be((ClockConditions.TooOldServer, true));
        // La liste du volet : l'entree grisee ne change pas la nature.
        vm.SelectedSlot = vm.Slots[0];
        vm.SelectedSlot.KindChoice = entry;
        vm.SelectedSlot.Kind.Should().Be(ClockSlotKind.Item);
        vm.IsDirty.Should().BeFalse();

        // Meme si une condition arrivait dans l'horloge (le serveur ne la connait pas) : l'enregistrement est refuse sur le poste, rien ne part.
        vm.SelectedSlot.Kind = ClockSlotKind.Condition;
        vm.SelectedSlot.Branches[0].Content = null;
        await vm.SaveCommand.ExecuteAsync(null);
        (vm.Status, vm.HasError, vm.IsDirty).Should().Be((ClockConditions.TooOldServer, true, true));
        Puts(server).Should().BeEmpty("aucun PUT : un serveur 1.29 perdrait les cas sans le dire");
        // Le magasin lui-meme refuse, sans requete.
        (await Assert.ThrowsAsync<NotSupportedException>(() => store.SaveClockAsync(Weekend(null)))).Message.Should().Be(ClockConditions.TooOldServer);
        Puts(server).Should().BeEmpty();
        // Une horloge sans condition s'enregistre comme avant.
        vm.SelectedSlot.Kind = ClockSlotKind.Item;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        Puts(server).Should().ContainSingle().Which.Body.Should().NotContain("\"kind\":9").And.NotContain("\"branches\":[");
    }

    [Fact]
    public async Task A_1_30_server_saves_the_cases_and_the_clock_is_clean_again()
    {
        var stored = new List<ClockDto> { Weekend(null) };
        var server = Server("1.30", () => stored, (m, p, b) =>
        {
            if (m != HttpMethod.Put || p != Station + "/clocks") return null;
            var sent = JsonSerializer.Deserialize<ClockDto>(b!, FakeApiServer.Json)!;
            stored[0] = sent;
            return FakeApiServer.Ok(sent);
        });
        var (store, vm) = await Connect(server);
        store.SupportsConditionSlots.Should().BeTrue();
        vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition).IsAvailable.Should().BeTrue();
        var slot = vm.Slots[1];
        slot.Branches.Should().HaveCount(2);
        slot.Branches[0].FromText = "7:00";
        vm.IsDirty.Should().BeTrue("un cas modifié modifie l'horloge");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.IsDirty.Should().BeFalse();
        var put = Puts(server).Single();
        var body = JsonSerializer.Deserialize<ClockDto>(put.Body!, FakeApiServer.Json)!;
        body.Slots[1].Kind.Should().Be(ClockSlotKind.Condition);
        body.Slots[1].Branches.Should().Equal(new ClockSlotBranchDto(WeekDays, 7 * 60, 9 * 60 + 15, ClockSlotKind.Item, JingleA, null), ClockConditions.Otherwise(ClockSlotKind.Item, JingleB));
        vm.Slots[1].Branches[0].FromMinute.Should().Be(7 * 60, "l'horloge relue a ses cas");
    }

    [Fact]
    public async Task Cases_lost_by_the_server_are_said_and_the_clock_stays_unsaved()
    {
        // Un serveur qui annonce 1.30 sans le code (la copie de serveur de ce depot) : il enregistre la nature 9 et rend le creneau sans ses cas.
        var stored = new List<ClockDto> { Weekend(null) with { Slots = new[] { Item(0, JingleA) with { Id = 19 }, Fill(1) with { Id = 20 } } } };
        var server = Server("1.30", () => stored, (m, p, b) =>
        {
            if (m != HttpMethod.Put || p != Station + "/clocks") return null;
            var sent = JsonSerializer.Deserialize<ClockDto>(b!, FakeApiServer.Json)!;
            var kept = sent with { Id = sent.Id == 0 ? 9 : sent.Id, Slots = sent.Slots.Select((s, i) => s with { Id = 100 + i, Branches = null }).ToList() };
            stored.RemoveAll(c => c.Id == kept.Id);
            stored.Add(kept);
            return FakeApiServer.Ok(kept);
        });
        var (_, vm) = await Connect(server);
        vm.SelectedSlot = vm.Slots[0];
        vm.AddSlotCommand.Execute(vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition));
        var condition = vm.SelectedSlot!;
        condition.Kind.Should().Be(ClockSlotKind.Condition);
        condition.Branches[0].IsNothing = true;
        await vm.SaveCommand.ExecuteAsync(null);

        Puts(server).Should().ContainSingle();
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Be("Le serveur a enregistré l'horloge WEEKEND sans les cas du créneau 2 (condition) tels qu'ils ont été faits : à l'antenne, ce créneau ne ferait pas ce qui est prévu. "
            + "Mettez le serveur à jour, puis enregistrez de nouveau ; l'horloge reste non enregistrée sur ce poste.");
        vm.IsDirty.Should().BeTrue("l'horloge reste « non enregistrée »");
        vm.DirtyText.Should().Be("non enregistrée");
        vm.Slots.Should().HaveCount(3);
        vm.Slots[1].Should().BeSameAs(condition, "l'horloge reste telle que l'opérateur l'a faite");
        condition.Branches.Should().HaveCount(2);
        vm.SelectedSlot.Should().BeSameAs(condition);
        vm.Selected!.Id.Should().Be(4);
        vm.IsNew.Should().BeFalse();
        // Le geste suivant renvoie la meme horloge (meme identifiant), jamais une copie.
        await vm.SaveCommand.ExecuteAsync(null);
        Puts(server).Should().HaveCount(2);
        JsonSerializer.Deserialize<ClockDto>(Puts(server).Last().Body!, FakeApiServer.Json)!.Id.Should().Be(4);
        ClockEditorViewModel.LostConditionCases(Weekend(null), Weekend(null)).Should().BeNull();
        ClockEditorViewModel.LostConditionCases(Weekend(null), Weekend(null) with { Slots = Weekend(null).Slots.Take(1).ToList() }).Should().Be(1);
    }

    [Fact]
    public async Task In_the_clock_of_a_screen_condition_is_greyed_and_never_saved()
    {
        // Relecture du serveur : un ecran passe a sa minute d'insertion, une condition y serait jugee au debut de l'heure.
        var screen = new LogListDto(1, 1, "PUB15", "Écran pub H15", 15, 1, 90_000);
        var stored = new List<ClockDto> { Weekend(null), new(5, 1, "PUB15", "Écran pub 15", "#E74C3C", null, new[] { Item(0, JingleA) with { Id = 21 } }, 1) };
        var server = Server("1.30", () => stored, (m, p, b) =>
            m == HttpMethod.Get && p == Station + "/log/lists" ? FakeApiServer.Ok(new[] { LogListDto.Main(1), screen })
            : m == HttpMethod.Put ? FakeApiServer.Ok(JsonSerializer.Deserialize<ClockDto>(b!, FakeApiServer.Json)!) : null);
        var (_, vm) = await Connect(server);
        vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition).IsAvailable.Should().BeTrue("WEEKEND est une horloge de la liste principale");

        // L'horloge d'un ecran : l'entree est grisee avec la phrase du serveur, rien n'est ajoute.
        vm.SelectClock(5);
        await vm.PendingSelection;
        vm.ListId.Should().Be(1);
        var entry = vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition);
        (entry.IsAvailable, entry.Tip).Should().Be((false, ClockConditions.MainListOnly));
        vm.SelectedSlot = vm.Slots[0];
        vm.AddSlotCommand.Execute(entry);
        vm.Slots.Should().ContainSingle();
        (vm.Status, vm.HasError).Should().Be((ClockConditions.MainListOnly, true));
        vm.SelectedSlot!.KindChoice = entry;
        vm.SelectedSlot.Kind.Should().Be(ClockSlotKind.Item, "la liste du volet ne la propose pas non plus");

        // Une horloge qui a une condition et passe a la liste d'un ecran : l'enregistrement est refuse sur le poste, rien ne part.
        vm.SelectClock(4);
        await vm.PendingSelection;
        vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition).IsAvailable.Should().BeTrue();
        vm.SelectedList = vm.Lists.Single(l => l.Id == 1);
        vm.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition).Unavailable.Should().Be(ClockConditions.MainListOnly);
        vm.Slots[1].KindChoice.Kind.Should().Be(ClockSlotKind.Condition, "le créneau garde sa nature affichée");
        await vm.SaveCommand.ExecuteAsync(null);
        (vm.Status, vm.HasError, vm.IsDirty).Should().Be((ClockConditions.MainListOnly, true, true));
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[1], "le créneau fautif est choisi");
        Puts(server).Should().BeEmpty();
        // Revenue a la liste principale, elle s'enregistre.
        vm.SelectedList = vm.Lists.Single(l => l.IsMain);
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        Puts(server).Should().ContainSingle();
    }

    [Fact]
    public void The_read_back_compares_the_cases_not_only_their_number()
    {
        var sent = Weekend(null);
        ClockEditorViewModel.LostConditionCases(sent, sent).Should().BeNull();
        ClockDto With(params ClockSlotBranchDto[] cases) => sent with { Slots = sent.Slots.Select((s, i) => i == 1 ? s with { Branches = cases } : s).ToList() };
        var morning = Morning()[0];
        var otherwise = Morning()[1];
        // Meme nombre de cas, contenu different : jours, plage, nature, element, source, libelle.
        foreach (var changed in new[]
        {
            morning with { DaysMask = 127 }, morning with { FromMinute = 0 }, morning with { ToMinute = 1440 }, morning with { Kind = null, MediaItemId = null },
            morning with { MediaItemId = JingleB }, morning with { Kind = ClockSlotKind.Pick, MediaItemId = null, Source = new PickSourceDto(1, null, null, null, null, null, null, null) },
            morning with { Label = "autre" },
        })
            ClockEditorViewModel.LostConditionCases(sent, With(changed, otherwise)).Should().Be(1, $"{changed} rendu au lieu de {morning}");
        ClockEditorViewModel.LostConditionCases(sent, With(ClockConditions.Otherwise(), ClockConditions.Otherwise())).Should().Be(1, "des cas vidés par le serveur");
        // A la forme pres : une source sans critere rendue pour un cas sans source, un libelle vide.
        var pickSent = With(morning with { Kind = ClockSlotKind.Pick, MediaItemId = null, Source = new PickSourceDto(2, null, 1990, null, null, null, null, null) }, otherwise);
        ClockEditorViewModel.LostConditionCases(pickSent, pickSent).Should().BeNull();
        ClockEditorViewModel.LostConditionCases(sent, With(morning with { Source = new PickSourceDto(null, null, null, null, null, null, null, null), Label = " " }, otherwise)).Should().BeNull();
    }

    [Fact]
    public async Task A_slot_of_a_newer_kind_is_read_only_and_blocks_the_save()
    {
        var newer = new ClockSlotDto(30, 1, (ClockSlotKind)10, "Venu d'ailleurs", 0, 0, null, null, NoSource, null, null);
        var stored = new List<ClockDto> { Weekend(null) with { Slots = new[] { Item(0, JingleA) with { Id = 19 }, newer, Fill(2) with { Id = 20 } } } };
        var server = Server("1.31", () => stored, (m, p, b) => m == HttpMethod.Put ? FakeApiServer.Ok(JsonSerializer.Deserialize<ClockDto>(b!, FakeApiServer.Json)!) : null);
        var (_, vm) = await Connect(server);
        var slot = vm.Slots[1];
        (slot.IsNewerKind, slot.IsEditable, slot.KindLabel, slot.Headline).Should().Be((true, false, "Créneau d'un type plus récent", "Venu d'ailleurs"));
        slot.SourceText.Should().Be("lecture seule : mettez ce poste à jour pour le modifier");
        slot.KindHelp.Should().Be(ClockPlanner.NewerKindHelp);
        slot.KindChoice = vm.Choices.Kinds[0];
        slot.Kind.Should().Be((ClockSlotKind)10, "la nature ne se change pas depuis ce poste");
        vm.Slots[0].Label = "Jingle";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Be("Créneau 2 : créneau d'un type plus récent, que ce poste ne sait pas enregistrer : mettez ce poste à jour (rien n'a été envoyé)");
        vm.SelectedSlot.Should().BeSameAs(slot);
        Puts(server).Should().BeEmpty();
    }

    [Fact]
    public async Task The_save_names_the_slot_and_the_case_that_is_not_complete()
    {
        var stored = new List<ClockDto> { Weekend(null) };
        var server = Server("1.30", () => stored, (m, p, b) => m == HttpMethod.Put ? FakeApiServer.Ok(JsonSerializer.Deserialize<ClockDto>(b!, FakeApiServer.Json)!) : null);
        var (_, vm) = await Connect(server);
        var first = vm.Slots[1].Branches[0];
        vm.SelectedSlot = vm.Slots[0];

        first.MediaItemId = null;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Créneau 2 (condition), cas 1 : choisissez un élément");
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[1], "le créneau fautif est choisi");

        first.IsPick = true;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Créneau 2 (condition), cas 1 : choisissez une catégorie");

        first.IsNothing = true;
        foreach (var d in first.Days) d.IsChecked = false;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Créneau 2 (condition), cas 1 : cochez au moins un jour");

        first.Days[0].IsChecked = true;
        first.ToText = first.FromText;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Créneau 2 (condition), cas 1 : la fin doit différer du début");

        first.IsAllDay = true;
        foreach (var d in first.Days) d.IsChecked = true;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Créneau 2 (condition), cas 1 : un cas valable tous les jours, toute la journée, ne peut être que le dernier (« Sinon »)");
        vm.HasError.Should().BeTrue();
        Puts(server).Should().BeEmpty("rien n'est envoyé tant qu'un cas est incomplet");

        first.Days[6].IsChecked = false;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        Puts(server).Should().ContainSingle();
    }
}
