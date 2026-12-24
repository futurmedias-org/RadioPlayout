using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Mediatheque bouchonnee pour l'editeur d'horloges : recherche par texte / categorie, fiche avec duree d'antenne.</summary>
public sealed class FakeClockMediaStore : IMediaStore
{
    public readonly List<string> Calls = new();
    private static MediaItemDto Item(long id, ItemKind kind, int cat, string artist, string title, int sec, int cueIn = 0, int? cueOut = null)
        => new(id, 1, kind, cat, title, artist, null, null, sec * 1000, new CuePointsDto(cueIn, cueOut ?? sec * 1000, null, null, null, null, null, 0), null, $"/a/{id}.wav", false, DateTime.UtcNow, null, 0, null, null);
    public readonly List<MediaItemDto> Items = new()
    {
        Item(900, ItemKind.Jingle, 3, "", "Jingle top horaire", 8), Item(901, ItemKind.Jingle, 3, "", "Jingle court", 4),
        Item(1, ItemKind.Music, 1, "Artiste", "Hit A", 200, 1000, 181_000), Item(2, ItemKind.Music, 1, "Artiste", "Hit B", 220, 0, 200_000), Item(3, ItemKind.Music, 2, "Gold", "Gold A", 240),
    };
    public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => throw new NotSupportedException();
    public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default)
    {
        Calls.Add($"page:{q.Text}:{q.CategoryId}");
        var rows = Items.Where(i => (q.CategoryId is null || i.CategoryId == q.CategoryId) && (q.Kind is null || i.Kind == q.Kind)
            && (string.IsNullOrEmpty(q.Text) || i.Title.Contains(q.Text, StringComparison.OrdinalIgnoreCase) || i.Artist.Contains(q.Text, StringComparison.OrdinalIgnoreCase))).ToList();
        return Task.FromResult(new MediaPageDto(rows.Count, 0, rows));
    }
    public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default)
    {
        Calls.Add("detail:" + id);
        var i = Items.FirstOrDefault(x => x.Id == id);
        if (i is null) return Task.FromResult<MediaDetailDto?>(null);
        return Task.FromResult<MediaDetailDto?>(new MediaDetailDto(i.Id, 1, i.Kind, i.CategoryId, null, i.Title, i.Artist, null, null, null, null, null, null, null, null, null, null, null, null, null, null,
            true, false, null, null, 0, 0, null, i.FilePath, 1000, i.DurationMs, 44100, 2, 320, "mp3", null, null, null, null, null, i.Cues, DateTime.UtcNow, DateTime.UtcNow, null, 0, new List<string>()));
    }
    public Task<MediaHistoryDto?> HistoryAsync(long mediaItemId, int take = 50, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<MediaDetailDto> UpdateAsync(long mediaItemId, MediaUpdateRequest request, CancellationToken ct = default) => throw new NotSupportedException();
    public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Array.Empty<CategoryDto>());
}

/// <summary>Compteur de temps d'une horloge (ClockPlanner) : durees planifiees, reperes, trous, debordements, cible, formats.</summary>
public sealed class ClockPlannerTests
{
    private static ClockSlotDto S(int pos, ClockSlotKind kind, int offset = 0, int timing = 0, long? item = null, int? cat = null, int? until = null, int? max = null, int? template = null, int block = 1)
        => FakeProgrammingStore.Slot(pos + 1, pos, kind, null, offset, timing, item, template, cat, until, max, block);

    [Fact]
    public void Fixed_items_picks_and_fills_add_up_to_the_hour_and_markers_move_the_cursor()
    {
        var slots = new[]
        {
            S(0, ClockSlotKind.Marker, 0, 1), S(1, ClockSlotKind.Item, item: 900), S(2, ClockSlotKind.Pick, cat: 1),
            S(3, ClockSlotKind.Fill, until: 30 * 60_000), S(4, ClockSlotKind.Marker, 30 * 60_000, 1), S(5, ClockSlotKind.Fill),
        };
        var ctx = new ClockPlanner.Context { ItemDuration = id => id == 900 ? 8_000 : null, CategoryAverage = c => c == 1 ? 190_000 : null, CategoryCode = c => "HIT", CategoryColor = c => "#E8A33D" };
        var plan = ClockPlanner.Compute(slots, ClockPlanner.HourMs, ctx);
        plan.Slots[1].Should().Be(new ClockPlanner.SlotPlan(0, 8_000, false, 0));
        plan.Slots[2].Should().Be(new ClockPlanner.SlotPlan(8_000, 198_000, true, 0));
        plan.Slots[3].LengthMs.Should().Be(30 * 60_000 - 198_000, "le remplissage va jusqu'a sa borne");
        plan.Slots[4].Should().Be(new ClockPlanner.SlotPlan(30 * 60_000, 30 * 60_000, false, 0), "repere atteint pile");
        plan.Slots[5].EndMs.Should().Be(ClockPlanner.HourMs, "le dernier remplissage va jusqu'a la fin de l'heure");
        plan.PlannedMs.Should().Be(ClockPlanner.HourMs);
        plan.IsOnTime.Should().BeTrue();
        plan.StateLabel.Should().Be("À L'HEURE");
        plan.BalanceText.Should().Be("1:00:00 · écart +0:00");
        plan.StateText.Should().Be("À L'HEURE");
        plan.Segments.Where(s => s.Type == ClockPlanner.SegmentType.Slot).Should().HaveCount(4);
        plan.Segments.Single(s => s.SlotIndex == 2).ColorHex.Should().Be("#E8A33D", "un tirage prend la couleur de sa categorie");
        plan.Segments.Single(s => s.SlotIndex == 1).BrushKey.Should().Be("Brush.Type.Jingle");
        plan.Segments.Count(s => s.Type == ClockPlanner.SegmentType.Marker).Should().Be(2);
    }

    [Fact]
    public void Gap_before_a_hard_marker_overrun_and_soft_marker_are_written_and_the_total_compares_to_the_target()
    {
        // Deux titres (7:00) puis repere fixe a 10:00 : trou de 3:00. Puis 4 titres (14:00) et repere fixe a 20:00 : deborde de 4:00.
        var slots = new List<ClockSlotDto> { S(0, ClockSlotKind.Pick, cat: 1), S(1, ClockSlotKind.Pick, cat: 1), S(2, ClockSlotKind.Marker, 10 * 60_000, 1) };
        for (int i = 3; i < 7; i++) slots.Add(S(i, ClockSlotKind.Pick, cat: 1));
        slots.Add(S(7, ClockSlotKind.Marker, 20 * 60_000, 1));
        var plan = ClockPlanner.Compute(slots, ClockPlanner.HourMs);
        plan.Slots[2].GapMs.Should().Be(3 * 60_000);
        plan.Segments.Should().Contain(s => s.Type == ClockPlanner.SegmentType.Gap && s.StartMs == 7 * 60_000 && s.EndMs == 10 * 60_000 && s.Label == "TROU 3:00");
        plan.Slots[7].GapMs.Should().Be(-4 * 60_000);
        plan.Segments.Should().Contain(s => s.Type == ClockPlanner.SegmentType.Overrun && s.StartMs == 20 * 60_000 && s.EndMs == 24 * 60_000);
        plan.PlannedMs.Should().Be(20 * 60_000, "l'heure fixe coupe : le curseur revient a 20:00");
        plan.IsUnder.Should().BeTrue();
        plan.BalanceText.Should().Be("20:00 · écart −40:00");
        plan.StateText.Should().Be("MANQUE 40:00");

        // Repere souple en retard : rien n'est coupe, le curseur ne recule pas.
        var soft = new[] { S(0, ClockSlotKind.Pick, cat: 1), S(1, ClockSlotKind.Marker, 60_000, 2) };
        var p2 = ClockPlanner.Compute(soft, ClockPlanner.HourMs);
        p2.Slots[1].GapMs.Should().Be(-150_000);
        p2.Segments.Should().NotContain(s => s.Type == ClockPlanner.SegmentType.Overrun);
        p2.PlannedMs.Should().Be(210_000);

        // Depassement de la cible : 18 titres de 3:30 = 63:00.
        var over = Enumerable.Range(0, 18).Select(i => S(i, ClockSlotKind.Pick, cat: 1)).ToList();
        var p3 = ClockPlanner.Compute(over, ClockPlanner.HourMs);
        p3.IsOver.Should().BeTrue();
        p3.BalanceText.Should().Be("1:03:00 · écart +3:00");
        p3.StateText.Should().Be("DÉBORDE 3:00");
        p3.StateLabel.Should().Be("DÉBORDE");
    }

    [Fact]
    public void Fill_stops_at_the_next_timed_slot_and_respects_max_items_templates_ad_breaks_and_hooks_are_estimated()
    {
        var slots = new[]
        {
            S(0, ClockSlotKind.Fill, cat: 1, max: 2), S(1, ClockSlotKind.Pick, 15 * 60_000, 1, cat: 1), S(2, ClockSlotKind.Template, template: 11, block: 1),
            S(3, ClockSlotKind.Template, template: 99, block: 2), S(4, ClockSlotKind.AdBreak, max: 6), S(5, ClockSlotKind.AutoHook), S(6, ClockSlotKind.Fill, cat: 1),
        };
        var ctx = new ClockPlanner.Context { TemplateBlockCount = (t, b) => t == 11 ? (b == 1 ? 2 : 0) : null, TemplateCode = t => t == 11 ? "JOURNEE" : null };
        var plan = ClockPlanner.Compute(slots, ClockPlanner.HourMs, ctx);
        plan.Slots[0].LengthMs.Should().Be(2 * ClockPlanner.DefaultPickMs, "2 titres max, meme si la borne (15:00, heure fixe du titre suivant) est plus loin");
        plan.Slots[1].StartMs.Should().Be(15 * 60_000, "le titre a heure fixe part a son offset");
        plan.Slots[1].GapMs.Should().Be(15 * 60_000 - 2 * ClockPlanner.DefaultPickMs);
        plan.Slots[2].LengthMs.Should().Be(2 * ClockPlanner.DefaultPickMs, "bloc 1 de JOURNEE = 2 categories");
        plan.Slots[3].LengthMs.Should().Be(ClockPlanner.DefaultTemplateItems * ClockPlanner.DefaultPickMs, "sequence inconnue : 3 titres par defaut");
        plan.Slots[4].LengthMs.Should().Be(6 * ClockPlanner.SpotMs);
        plan.Slots[5].LengthMs.Should().Be(3 * ClockPlanner.HookMs);
        plan.Slots[6].EndMs.Should().Be(ClockPlanner.HourMs);
        plan.Segments.Single(s => s.SlotIndex == 2).Label.Should().Be("JOURNEE · bloc 1 (2 titres)");
        plan.HasEstimates.Should().BeTrue();

        // Ecran sans duree cible : total ecrit, pas d'ecart.
        var screen = ClockPlanner.Compute(new[] { S(0, ClockSlotKind.Item, item: 5), S(1, ClockSlotKind.AdBreak, max: 4), S(2, ClockSlotKind.Fill) }, 0);
        screen.HasTarget.Should().BeFalse();
        screen.PlannedMs.Should().Be(ClockPlanner.DefaultItemMs + 4 * ClockPlanner.SpotMs, "le remplissage sans borne ni cible ne compte rien");
        screen.BalanceText.Should().Be("2:30 planifié (écran sans durée cible)");
        ClockPlanner.TargetFor(LogListDto.Main(1)).Should().Be(ClockPlanner.HourMs);
        ClockPlanner.TargetFor(new LogListDto(7, 1, "PUB15", "Écran", 15, 1)).Should().Be(0);
        ClockPlanner.TargetFor(new LogListDto(7, 1, "PUB15", "Écran", 15, 1, 180_000)).Should().Be(180_000);
    }

    [Fact]
    public void Summary_formats_and_clock_parsing()
    {
        var store = new FakeProgrammingStore();
        ClockPlanner.Summary(store.Clocks[0]).Should().Be("6 créneaux · à l'heure", "un repère compte comme un créneau (« Créneau 1 sur 6 »)");
        ClockPlanner.Detail(store.Clocks[0]).Should().Be("≈ 1:00:00 planifié pour 1:00:00 (écart +0:00)");
        ClockPlanner.Summary(store.Clocks[1]).Should().Be("horloge vide : aucun créneau");
        ClockPlanner.Clock(0).Should().Be("00:00");
        ClockPlanner.Clock(75 * 60_000 + 5_000).Should().Be("75:05", "une horloge se lit en minutes");
        ClockPlanner.Clock(-90_000).Should().Be("01:30");
        ClockPlanner.Signed(-90_000).Should().Be("−01:30");
        ClockPlanner.Signed(1_500).Should().Be("+00:02");
        ClockPlanner.TryParseClock("12:30", out int ms).Should().BeTrue(); ms.Should().Be(750_000);
        ClockPlanner.TryParseClock("15", out ms).Should().BeTrue(); ms.Should().Be(15 * 60_000, "un nombre seul = des minutes");
        ClockPlanner.TryParseClock("1:02:30", out ms).Should().BeTrue(); ms.Should().Be(3_750_000);
        ClockPlanner.TryParseClock("45s", out ms).Should().BeTrue(); ms.Should().Be(45_000);
        ClockPlanner.TryParseClock("12'30", out ms).Should().BeTrue(); ms.Should().Be(750_000);
        ClockPlanner.TryParseClock("", out _).Should().BeFalse();
        ClockPlanner.TryParseClock("abc", out _).Should().BeFalse();
        ClockPlanner.TryParseClock("-5", out _).Should().BeFalse();
        ClockPlanner.Kinds.Should().HaveCount(9, "sept natures + le creneau Écran (liste séparée) + l'emplacement Voice track (contrat 1.13)").And.OnlyContain(k => k.Help.Length > 20 && k.BrushKey.StartsWith("Brush."));
    }

    [Fact]
    public void Natures_use_the_glossary_names_one_colour_each_and_no_code_word()
    {
        // Refonte 2026-10 (lot C) : noms du glossaire (Wording), une couleur par nature sans doublon (« + PUB » et « + ÉCRAN » etaient
        // de la meme couleur, « HOOKS » de la meme teinte que le remplissage), aucun mot du code a l'ecran.
        ClockPlanner.Kinds.Select(k => k.Label).Should().Equal("Titre tiré", "Élément fixe", "Bloc de séquence", "Repère horaire", "Remplissage", "Spots (bloc pub)", "Extraits à venir", "Écran (liste séparée)", "Voice track");
        ClockPlanner.Kinds.Select(k => k.Short).Should().Equal("Titre", "Fixe", "Séquence", "Repère", "Remplissage", "Spots", "Extraits", "Écran", "Voix");
        ClockPlanner.Kinds.Select(k => k.BrushKey).Should().OnlyHaveUniqueItems("une couleur par nature");
        ClockPlanner.Kinds.Select(k => k.BrushKey).Should().NotContain(new[] { "Brush.Ready", "Brush.OnAir", "Brush.Danger" }, "le vert est l'action primaire, le rouge l'antenne");
        ClockPlanner.Info(ClockSlotKind.ListInsert).BrushKey.Should().Be("Brush.Type.Ad", "l'écran garde la couleur pub de la bande « ÉCRAN PUB H15 » du LOG");
        foreach (var k in ClockPlanner.Kinds)
            Wording.FindBanned(k.Label + " " + k.Short + " " + k.Help).Should().BeEmpty($"{k.Label} : français, sans mot du code");
        ClockPlanner.Timings.Select(t => t.Label).Should().Equal("Enchaîné", "Heure fixe", "Heure souple");
        ClockPlanner.Time(15 * 60_000).Should().Be("15:00", "une heure dans l'heure tient sur 5 caractères");
        ClockPlanner.Time(0).Should().Be("0:00");
        ClockPlanner.Time(ClockPlanner.HourMs).Should().Be("1:00:00", "format unique TimeText : au-dela d'une heure, h:mm:ss");
    }
}

/// <summary>Onglet HORLOGES : liste, edition en ligne des creneaux, clavier, compteur de temps, recherche d'element fixe, enregistrement, creation, duplication, suppression.</summary>
public sealed class ClockEditorTests
{
    private static async Task<(ClockEditorViewModel Vm, FakeProgrammingStore Store, FakeClockMediaStore Media, StubDialogService Dialogs)> Build(bool withMedia = true)
    {
        var store = new FakeProgrammingStore();
        var media = new FakeClockMediaStore();
        var dialogs = new StubDialogService();
        var vm = new ClockEditorViewModel(store, dialogs, 1, withMedia ? media : null, searchDelayMs: 0);
        await vm.LoadAsync();
        await vm.LookupTask;
        return (vm, store, media, dialogs);
    }

    private static async Task<ClockEditorViewModel> Std(ClockEditorViewModel vm) { vm.SelectClock(1); await vm.LookupTask; return vm; }

    [Fact]
    public async Task Load_lists_clocks_by_code_with_summaries_and_shows_slots_with_real_durations_from_the_media_library()
    {
        var (vm, _, media, _) = await Build();
        vm.Clocks.Select(c => c.Code).Should().Equal("MATIN", "STD");
        vm.Clocks[1].Summary.Should().Be("6 créneaux · à l'heure");
        vm.Clocks[1].Tooltip.Should().Contain("1:00:00 planifié");
        vm.Clocks[1].HasList.Should().BeFalse();
        vm.Categories.Should().HaveCount(4);
        vm.Sequences.Select(s => s.Label).Should().Equal("Aucune séquence", "JOURNEE · Journée", "NUIT · Nuit");
        vm.Lists.Select(l => l.Code).Should().Equal("MAIN", "PUB15");
        vm.Selected!.Code.Should().Be("MATIN");
        vm.Slots.Should().BeEmpty();
        vm.SlotCountText.Should().Be("aucun créneau");
        vm.IsUnder.Should().BeTrue("une horloge vide manque 60:00");

        await Std(vm);
        vm.Title.Should().Be("Horloge STD · Standard");
        vm.Slots.Should().HaveCount(6);
        vm.Slots.Select(s => s.Number).Should().Equal(1, 2, 3, 4, 5, 6);
        vm.SlotCountText.Should().Be("6 créneaux dont 2 repères", "un seul vocabulaire avec le volet : « Créneau 1 sur 6 »");
        var jingle = vm.Slots[1];
        jingle.MediaTitle.Should().Be("Jingle top horaire");
        jingle.MediaDurationMs.Should().Be(8_000);
        jingle.PlannedText.Should().Be("0:08", "duree reelle, pas estimee");
        media.Calls.Should().Contain("detail:900");
        var hit = vm.Slots[2];
        hit.Category!.Code.Should().Be("HIT");
        hit.PlannedText.Should().Be("≈ 3:10", "moyenne d'antenne de la categorie HIT (180 s et 200 s)");
        hit.RangeText.Should().Be("0:08 → 3:18");
        (hit.StartText, hit.EndText).Should().Be(("0:08", "3:18"));
        hit.ColorHex.Should().Be("#E8A33D");
        vm.Slots[3].RangeText.Should().Be("3:18 → 30:00");
        vm.Slots[4].IsMarker.Should().BeTrue();
        vm.Slots[4].RangeText.Should().Be("30:00");
        vm.Slots[4].GapText.Should().Be("");
        vm.PlannedText.Should().Be("1:00:00");
        vm.IsOnTime.Should().BeTrue();
        vm.BalanceState.Should().Be("À L'HEURE");
        vm.TargetText.Should().Be("cible 1:00:00");
        vm.BalanceBadge.Should().Be("À L'HEURE");
        vm.Subtitle.Should().Be("Liste principale · 6 créneaux dont 2 repères · 1:00:00 planifié (écart +0:00) · cible 1:00:00");
        vm.Segments.Should().HaveCount(6);
        vm.IsDirty.Should().BeFalse("charger ne modifie rien");
        vm.Slots[2].Summary.Should().Contain("Titre tiré").And.Contain("HIT");
        vm.SelectedSlotHeader.Should().Be("Créneau 1 sur 6");
    }

    [Fact]
    public async Task A_slot_reads_as_one_line_headline_source_written_timing_and_gap()
    {
        // Lire avant d'editer (T8) : chaque creneau a un libelle jamais vide, une precision, une heure dite ecrite et un ecart nomme.
        var (vm, _, _, _) = await Build();
        await Std(vm);
        var marker = vm.Slots[0];
        marker.IsMarker.Should().BeTrue();
        (marker.KindShort, marker.TimingText, marker.SourceText).Should().Be(("Repère", "fixe 0:00", "coupe ce qui précède"));
        marker.PlannedText.Should().Be("", "un repere n'a pas de duree");
        marker.IsHard.Should().BeTrue();
        marker.ShowsChained.Should().BeFalse("« Enchaîné » n'a pas de sens pour un repère");
        var jingle = vm.Slots[1];
        jingle.Headline.Should().NotBeNullOrWhiteSpace();
        jingle.TimingText.Should().Be("", "un créneau enchaîné n'a pas d'heure dite");
        var hit = vm.Slots[2];
        (hit.KindShort, hit.SourceText).Should().Be(("Titre", "HIT · Hits"));
        hit.Label = "";
        hit.Headline.Should().Be("Hits", "sans libellé, la catégorie tirée");
        hit.Label = "Hit d'ouverture";
        hit.Headline.Should().Be("Hit d'ouverture");

        // Remplissage sans libelle : « Remplissage jusqu'à … » ; plafond ecrit dans la precision
        var fill = vm.Slots[3];
        fill.Label = "";
        fill.FillUntilText = "15";
        fill.Headline.Should().Be("Remplissage jusqu'à 15:00");
        fill.MaxItemsText = "3";
        fill.SourceText.Should().EndWith("3 titres au plus");

        // Heure dite et ecart : trou, debordement (coupe), retard (heure souple : attend)
        hit.IsHard = true;
        hit.OffsetText = "20";
        hit.TimingText.Should().Be("fixe 20:00");
        hit.HasGap.Should().BeTrue();
        hit.GapText.Should().StartWith("trou ");
        hit.IsOverrun.Should().BeFalse();
        hit.OffsetText = "0:05";
        hit.GapText.Should().StartWith("déborde ");
        hit.IsOverrun.Should().BeTrue("une heure fixe en retard coupe ce qui précède");
        hit.IsSoft = true;
        hit.TimingText.Should().Be("souple 0:05");
        hit.GapText.Should().StartWith("retard ");
        hit.IsOverrun.Should().BeFalse("une heure souple attend : rien n'est coupé");
        hit.IsChained = true;
        hit.Timing.Should().Be(0);
        hit.TimingText.Should().Be("");

        // Spots et extraits : precision ecrite ; ecran : nom de l'ecran
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.AdBreak));
        (vm.SelectedSlot!.Headline, vm.SelectedSlot.SourceText, vm.SelectedSlot.MaxItemsUnit).Should().Be(("Spots des campagnes", "sans plafond", "spots"));
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.AutoHook));
        (vm.SelectedSlot!.Headline, vm.SelectedSlot.SourceText).Should().Be(("Extraits à venir", "3 prochains titres"));
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.ListInsert));
        vm.SelectedSlot!.Headline.Should().Be("Écran pub H15");
        vm.SelectedSlot.SourceText.Should().StartWith("PUB15");
        foreach (var s in vm.Slots) Wording.FindBanned(s.Headline + " " + s.SourceText + " " + s.TimingText + " " + s.GapText + " " + s.KindShort).Should().BeEmpty();
    }

    [Fact]
    public async Task Insert_duplicate_remove_and_move_slots_renumber_recount_and_mark_dirty()
    {
        var (vm, _, _, _) = await Build();
        await Std(vm);
        vm.SelectedSlot = vm.Slots[2];
        int fillBefore = vm.Slots[3].PlannedMs;

        vm.InsertSlotCommand.Execute(null); // Ins : titre tire apres la selection, meme categorie
        vm.Slots.Should().HaveCount(7);
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[3]);
        vm.SelectedSlot!.Kind.Should().Be(ClockSlotKind.Pick);
        vm.SelectedSlot.Category!.Code.Should().Be("HIT");
        vm.IsDirty.Should().BeTrue();
        vm.Slots[4].PlannedMs.Should().Be(fillBefore - vm.Slots[3].PlannedMs, "le remplissage absorbe le titre ajoute");
        vm.PlannedMs.Should().Be(ClockPlanner.HourMs, "les remplissages tiennent l'heure");

        vm.DuplicateSlotCommand.Execute(null); // Ctrl+D
        vm.Slots.Should().HaveCount(8);
        vm.Slots[4].Kind.Should().Be(ClockSlotKind.Pick);
        vm.Slots[4].Id.Should().Be(0);
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[4]);

        vm.RemoveSlotCommand.Execute(null); // Suppr : la selection passe au suivant
        vm.Slots.Should().HaveCount(7);
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[4]);
        vm.SelectedSlot!.Kind.Should().Be(ClockSlotKind.Fill);

        vm.MoveSlotUpCommand.Execute(null); // Ctrl+↑
        vm.Slots[3].Kind.Should().Be(ClockSlotKind.Fill);
        vm.Slots.Select(s => s.Number).Should().Equal(1, 2, 3, 4, 5, 6, 7);
        vm.MoveSlotDownCommand.Execute(null);
        vm.Slots[4].Kind.Should().Be(ClockSlotKind.Fill);

        vm.MoveSlot(6, 0); // glisser-deposer : le dernier remplissage en tete
        vm.Slots[0].Kind.Should().Be(ClockSlotKind.Fill);
        vm.Slots[0].Label.Should().Be("Bloc 2");
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[0]);
        vm.Slots[0].PlannedMs.Should().Be(0, "un remplissage devant le repere 00:00 n'a pas de place");
        vm.MoveSlotUpCommand.CanExecute(null).Should().BeFalse();

        vm.SelectedSlot = null;
        vm.RemoveSlotCommand.CanExecute(null).Should().BeFalse();
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.AutoHook));
        vm.Slots.Last().Kind.Should().Be(ClockSlotKind.AutoHook);
        vm.Slots.Last().MaxItems.Should().Be(3);
        vm.Status.Should().Contain("Extraits à venir ajouté en position 8");
    }

    [Fact]
    public async Task Editing_fields_recounts_the_hour_and_writes_gaps_and_overruns()
    {
        var (vm, _, _, _) = await Build();
        vm.NewCommand.Execute(null);
        vm.IsNew.Should().BeTrue();
        vm.Title.Should().Be("Nouvelle horloge");
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Item));
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Pick));
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Marker));
        var marker = vm.Slots[2];
        marker.Timing.Should().Be(1, "un repere est fixe par defaut");
        marker.OffsetMs.Should().Be(vm.Slots[1].EndMs, "propose a la fin du creneau precedent");
        marker.OffsetText = "10";
        marker.OffsetMs.Should().Be(10 * 60_000);
        marker.GapText.Should().StartWith("trou ");
        vm.Segments.Should().Contain(s => s.Type == ClockPlanner.SegmentType.Gap);
        marker.OffsetText = "2:00";
        marker.GapText.Should().StartWith("déborde ");
        vm.Segments.Should().Contain(s => s.Type == ClockPlanner.SegmentType.Overrun);
        marker.Timing = 2;
        marker.GapText.Should().StartWith("retard ");
        marker.OffsetText = "n'importe quoi";
        marker.OffsetMs.Should().Be(2 * 60_000, "une saisie invalide est ignoree");

        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Fill));
        var fill = vm.Slots[3];
        fill.FillUntilText = "15";
        fill.FillUntilMs.Should().Be(15 * 60_000);
        fill.ShowsBlock.Should().BeTrue();
        fill.BlockText = "2";
        fill.Block.Should().Be(2);
        fill.MaxItemsText = "3";
        fill.MaxItems.Should().Be(3);
        fill.MaxItemsText = "";
        fill.MaxItems.Should().BeNull();
        vm.BalanceState.Should().Be("MANQUE");
        vm.BalanceText.Should().Be("15:00 · écart −45:00");
        vm.BalanceBadge.Should().Be("MANQUE 45:00");
        fill.FillUntilText = "";
        fill.FillUntilMs.Should().BeNull();
        vm.BalanceState.Should().Be("À L'HEURE", "sans borne le remplissage va jusqu'a la fin de l'heure");

        vm.Slots[1].Kind = ClockSlotKind.AutoHook;
        vm.Slots[1].MaxItems.Should().Be(3);
        vm.Slots[1].ShowsSource.Should().BeFalse();
        vm.Slots[1].ShowsMaxItems.Should().BeTrue();

        vm.SelectedList = vm.Lists[1];
        vm.HasTarget.Should().BeFalse();
        vm.TargetText.Should().Be("écran sans durée cible");
        vm.BalanceState.Should().Be("SANS CIBLE");
        vm.PickColorCommand.Execute("#e74c3c");
        vm.Color.Should().Be("#E74C3C");
        vm.IsDirty.Should().BeTrue();
    }

    [Fact]
    public async Task Fixed_item_is_chosen_by_an_inline_search_and_its_real_duration_counts()
    {
        var (vm, _, media, _) = await Build();
        vm.NewCommand.Execute(null);
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Item));
        var slot = vm.Slots[0];
        slot.ItemText.Should().Be("Choisir un élément…");
        slot.PlannedText.Should().Be("≈ 0:30", "duree par defaut d'un element inconnu, marquee estimee");

        slot.OpenItemPickerCommand.Execute(null);
        slot.IsPickingItem.Should().BeTrue();
        await slot.SearchTask!;
        slot.ItemResults.Should().HaveCount(5);
        slot.ItemSearchStatus.Should().Contain("5 éléments");
        slot.ItemSearch = "gold";
        await slot.SearchTask!;
        slot.ItemResults.Should().ContainSingle().Which.Id.Should().Be(3);

        slot.PickItemCommand.Execute(slot.ItemResults[0]);
        slot.IsPickingItem.Should().BeFalse();
        slot.MediaItemId.Should().Be(3);
        slot.ItemText.Should().Be("Gold — Gold A");
        slot.PlannedText.Should().Be("4:00");
        vm.IsDirty.Should().BeTrue();
        vm.PlannedMs.Should().Be(240_000);

        // L'air length vient des cues (cue-out - cue-in) quand ils existent
        slot.OpenItemPickerCommand.Execute(null);
        slot.ItemSearch = "Hit A";
        await slot.SearchTask!;
        slot.PickItemCommand.Execute(slot.ItemResults[0]);
        slot.PlannedText.Should().Be("3:00");
        media.Calls.Should().Contain("page:gold:");

        // Sans mediatheque : la recherche n'est pas proposee, l'edition reste possible
        var (noMedia, _, _, _) = await Build(withMedia: false);
        await Std(noMedia);
        noMedia.Slots[1].MediaTitle.Should().Be("");
        noMedia.Slots[1].ItemText.Should().Be("élément #900");
        noMedia.Slots[1].PlannedText.Should().Be("≈ 0:30");
        noMedia.Slots[2].PlannedText.Should().Be("≈ 3:30", "sans moyenne, 3:30 par defaut");
        noMedia.Slots[1].OpenItemPickerCommand.Execute(null);
        noMedia.Slots[1].ItemSearchStatus.Should().Contain("Médiathèque indisponible");
    }

    [Fact]
    public async Task Save_validates_then_persists_and_keeps_the_clock_selected()
    {
        var (vm, store, _, dialogs) = await Build();
        ClockDto? saved = null;
        vm.Saved += c => saved = c;
        vm.NewCommand.Execute(null);
        vm.Name = "x";
        vm.SaveCommand.CanExecute(null).Should().BeTrue();
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue(); vm.Status.Should().Contain("code");
        vm.Code = "std";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("déjà pris").And.Contain("Standard");
        vm.Code = "test";
        vm.Name = "";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("nom");
        vm.Name = "Test";
        vm.Color = "rouge";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("#RRGGBB");
        vm.Color = "#112233";
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Pick));
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Item));
        vm.SelectedSlot = null;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("Créneau 1").And.Contain("catégorie");
        vm.SelectedSlot.Should().BeSameAs(vm.Slots[0], "le creneau fautif est selectionne");
        vm.Slots[0].Category = vm.Categories.Single(c => c.Code == "GOLD");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("Créneau 2").And.Contain("élément");
        vm.SelectedSlot = vm.Slots[1];
        vm.RemoveSlotCommand.Execute(null);
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.Marker));
        vm.Slots[1].OffsetText = "61:00";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("dépasse la cible");
        vm.Slots[1].OffsetText = "30:00";
        store.Calls.Should().NotContain(c => c.StartsWith("saveclock"), "rien n'est parti tant que la validation echoue");

        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse();
        store.Calls.Should().Contain("saveclock:0:TEST:2");
        saved.Should().NotBeNull();
        saved!.Code.Should().Be("TEST");
        saved.Color.Should().Be("#112233");
        saved.Slots[0].Source.CategoryId.Should().Be(2);
        saved.Slots[1].Kind.Should().Be(ClockSlotKind.Marker);
        saved.Slots[1].OffsetMs.Should().Be(30 * 60_000);
        vm.IsNew.Should().BeFalse();
        vm.IsDirty.Should().BeFalse();
        vm.Selected!.Code.Should().Be("TEST");
        vm.Clocks.Select(c => c.Code).Should().Equal("MATIN", "STD", "TEST");
        vm.Title.Should().Be("Horloge TEST · Test");
        vm.Slots.Should().OnlyContain(s => s.Id > 0, "les identifiants serveur sont repris");
        vm.Status.Should().Contain("enregistrée");
        dialogs.Asked.Should().BeEmpty("aucune confirmation pour un enregistrement valide");

        // Modification puis erreur serveur : rien n'est perdu
        vm.Name = "Test 2";
        store.FailOnSave = new InvalidOperationException("base injoignable");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("injoignable");
        vm.IsDirty.Should().BeTrue();
        vm.Name.Should().Be("Test 2");
        store.FailOnSave = null;
        await vm.SaveCommand.ExecuteAsync(null);
        store.Clocks.Single(c => c.Code == "TEST").Name.Should().Be("Test 2");
        vm.Clocks.Single(c => c.Code == "TEST").Name.Should().Be("Test 2");
    }

    [Fact]
    public async Task New_duplicate_rename_delete_revert_and_the_unsaved_guard()
    {
        var (vm, store, _, dialogs) = await Build();
        await Std(vm);
        int deleted = -1;
        vm.Deleted += id => deleted = id;
        bool rename = false;
        vm.RenameRequested += () => rename = true;

        vm.DuplicateCommand.Execute(null);
        vm.IsNew.Should().BeTrue();
        vm.Code.Should().Be("");
        vm.Name.Should().Be("Standard (copie)");
        vm.Slots.Should().HaveCount(6).And.OnlyContain(s => s.Id == 0);
        vm.Slots[1].MediaTitle.Should().Be("Jingle top horaire", "les infos deja connues sont reprises");
        vm.DuplicateCommand.CanExecute(null).Should().BeFalse("pas de copie de copie non enregistree");
        vm.Code = "STD2";
        vm.IsDirty.Should().BeTrue();

        dialogs.Answer = false;
        vm.Selected = vm.Clocks[0];
        vm.Selected.Should().BeNull("refus : on reste sur la nouvelle horloge");
        vm.Code.Should().Be("STD2");
        dialogs.Asked.Should().Contain("Abandonner la nouvelle horloge ?");
        dialogs.Confirmations.Last().Should().Be(new ConfirmRequest("Abandonner la nouvelle horloge ?", "Les changements faits depuis le dernier enregistrement seront perdus.", "Abandonner les modifications", ConfirmSeverity.Destructive, "Continuer l'édition"));
        vm.NewCommand.Execute(null);
        vm.Code.Should().Be("STD2", "Nouvelle demande aussi confirmation");
        dialogs.Answer = true;
        vm.Selected = vm.Clocks[0];
        vm.Code.Should().Be("MATIN");
        vm.IsDirty.Should().BeFalse();

        vm.RenameCommand.Execute(null);
        rename.Should().BeTrue();
        vm.Name = "Matinale week-end";
        vm.RevertCommand.Execute(null);
        vm.Name.Should().Be("Matinale");
        vm.IsDirty.Should().BeFalse();

        await Std(vm);
        dialogs.Answer = false;
        await vm.DeleteCommand.ExecuteAsync(null);
        store.Clocks.Should().HaveCount(2);
        dialogs.Answer = true;
        await vm.DeleteCommand.ExecuteAsync(null);
        dialogs.Confirmations.Last().Should().Match<ConfirmRequest>(c => c.Question == "Supprimer l'horloge STD ?" && c.Verb == "Supprimer l'horloge" && c.Severity == ConfirmSeverity.Destructive && c.Detail.Contains("grille"));
        store.Calls.Should().Contain("rmclock:1");
        deleted.Should().Be(1);
        vm.Clocks.Select(c => c.Code).Should().Equal("MATIN");
        vm.Selected!.Code.Should().Be("MATIN");
        vm.Status.Should().Contain("supprimée");

        // Ouverture depuis la grille sur un editeur pas encore charge
        var fresh = new ClockEditorViewModel(store, dialogs, 1, null, 0);
        await fresh.OpenAsync(2);
        fresh.Loaded.Should().BeTrue();
        fresh.Selected!.Code.Should().Be("MATIN");
        bool grid = false;
        fresh.GridRequested += () => grid = true;
        fresh.GoToGridCommand.Execute(null);
        grid.Should().BeTrue();
    }
}

/// <summary>Grille : selection souris / clavier, pinceau, copier-coller de journee, menu contextuel, legende, infobulles, rechargement des horloges.</summary>
public sealed class GridInteractionTests
{
    private static async Task<(GridEditorViewModel Vm, FakeProgrammingStore Store)> Grid()
    {
        var store = new FakeProgrammingStore();
        var vm = new GridEditorViewModel(store, new StubDialogService(), 1);
        await vm.LoadAsync();
        return (vm, store);
    }

    [Fact]
    public async Task Click_shift_click_ctrl_click_and_drag_select_cells_and_arrows_move_or_extend_the_cursor()
    {
        var (vm, _) = await Grid();
        var mon8 = vm.Cell(1, 8);
        vm.SelectOnlyCommand.Execute(mon8);
        vm.SelectedCount.Should().Be(1);
        vm.CursorCell.Should().BeSameAs(mon8);
        mon8.IsCursor.Should().BeTrue();

        vm.SelectRange(vm.Cell(3, 10), add: false); // Maj+clic ou glisser : rectangle lundi..mercredi × 8h..10h
        vm.SelectedCount.Should().Be(9);
        vm.Cell(2, 9).IsSelected.Should().BeTrue();
        vm.Cell(4, 9).IsSelected.Should().BeFalse();
        vm.CursorCell.Should().BeSameAs(vm.Cell(3, 10));
        mon8.IsCursor.Should().BeFalse();

        vm.ToggleCellCommand.Execute(vm.Cell(5, 0)); // Ctrl+clic : ajoute et deplace l'ancre
        vm.SelectedCount.Should().Be(10);
        vm.SelectRange(vm.Cell(6, 1), add: true); // Ctrl+Maj+clic : rectangle ajoute (ven..sam × 0h..1h)
        vm.SelectedCount.Should().Be(13);
        vm.SelectRange(vm.Cell(6, 1), add: false);
        vm.SelectedCount.Should().Be(4);

        vm.SelectOnlyCommand.Execute(mon8);
        vm.MoveCursorCommand.Execute("down");
        vm.SelectedCount.Should().Be(1);
        vm.Cell(1, 9).IsSelected.Should().BeTrue();
        vm.ExtendCursorCommand.Execute("right");
        vm.ExtendCursorCommand.Execute("right");
        vm.SelectedCount.Should().Be(3);
        vm.Cell(3, 9).IsCursor.Should().BeTrue();
        vm.MoveCursorCommand.Execute("left");
        vm.SelectedCount.Should().Be(1);
        vm.Cell(2, 9).IsSelected.Should().BeTrue();
        vm.SelectOnlyCommand.Execute(vm.Cell(1, 0));
        vm.MoveCursorCommand.Execute("up");
        vm.Cell(1, 0).IsCursor.Should().BeTrue("bord de grille : le curseur ne bouge pas");
        vm.MoveCursorCommand.Execute("left");
        vm.Cell(1, 0).IsCursor.Should().BeTrue();
        vm.SelectedCount.Should().Be(1);

        vm.ClearSelectionCommand.Execute(null);
        vm.CursorCell = null;
        vm.MoveCursorCommand.Execute("down");
        vm.Cell(1, 1).IsSelected.Should().BeTrue("sans curseur on part du lundi 0h");
    }

    [Fact]
    public async Task Paint_mode_assigns_the_brush_cell_by_cell_without_touching_the_selection_and_enter_assigns_the_selection()
    {
        var (vm, store) = await Grid();
        vm.SelectedClock = vm.Clocks.Single(c => c.Code == "MATIN");
        vm.SelectedSequence = vm.Sequences.Single(s => s.Code == "NUIT");
        vm.BrushText.Should().Be("MATIN + NUIT");
        vm.PaintText.Should().Be("");
        vm.TogglePaintModeCommand.Execute(null);
        vm.IsPaintMode.Should().BeTrue();
        vm.PaintText.Should().Contain("PINCEAU : MATIN + NUIT");

        vm.PaintCommand.Execute(vm.Cell(1, 8));
        vm.PaintCommand.Execute(vm.Cell(1, 9));
        vm.PaintCommand.Execute(vm.Cell(1, 9));
        vm.DirtyCount.Should().Be(2);
        vm.SelectedCount.Should().Be(0, "peindre ne selectionne pas");
        vm.Cell(1, 9).ClockName.Should().Be("Matinale");
        vm.Cell(1, 9).SequenceCode.Should().Be("NUIT");
        vm.Cell(1, 9).IsDirty.Should().BeTrue();
        vm.CursorCell.Should().BeSameAs(vm.Cell(1, 9));
        vm.Status.Should().Contain("peinte");

        vm.SelectOnlyCommand.Execute(vm.Cell(2, 8));
        vm.AssignCommand.Execute(null); // Entrée
        vm.Cell(2, 8).ClockName.Should().Be("Matinale");
        vm.DirtyCount.Should().Be(3);
        await vm.SaveCommand.ExecuteAsync(null);
        store.Grid[(0, 1, 9, "default")].Should().Be(2);
        store.GridSeq[(0, 1, 9, "default")].Should().Be(12);
    }

    [Fact]
    public async Task Copy_and_paste_a_day_through_the_clipboard_the_context_menu_and_the_keyboard()
    {
        var (vm, store) = await Grid();
        vm.HasClipboard.Should().BeFalse();
        vm.PasteCursorDayCommand.CanExecute(null).Should().BeFalse();
        vm.PasteDayTo(3);
        vm.HasError.Should().BeTrue();

        vm.OpenContext(vm.Cell(1, 7)); // clic droit lundi 7h
        vm.ContextCell.Should().BeSameAs(vm.Cell(1, 7));
        vm.SelectedCount.Should().Be(1, "une case non selectionnee devient la seule selectionnee");
        vm.ContextCopyText.Should().Be("Copier la journée · Lundi");
        vm.ContextPasteText.Should().Contain("rien de copié");
        vm.ContextEditClockText.Should().Be("Modifier l'horloge STD…");
        vm.ContextAssignText.Should().Be("Affecter : STD");
        vm.ContextSequenceText.Should().Be("Retirer la séquence (horloge gardée)");
        vm.CopyContextDayCommand.Execute(null);
        vm.HasClipboard.Should().BeTrue();
        vm.ClipboardText.Should().Be("lundi");
        vm.Status.Should().Contain("Lundi copié (25 cases");

        vm.OpenContext(vm.Cell(3, 12)); // clic droit mercredi
        vm.ContextPasteText.Should().Be("Coller lundi sur Mercredi");
        vm.PasteContextDayCommand.CanExecute(null).Should().BeTrue();
        vm.PasteContextDayCommand.Execute(null);
        vm.DirtyCount.Should().Be(1, "seule la case w1of2 du lundi 7 h differe du mercredi");
        vm.SelectedRotation = vm.Rotations.Single(r => r.Key == "w1of2");
        vm.Cell(3, 7).ClockName.Should().Be("Matinale");
        vm.Cell(3, 7).IsInherited.Should().BeFalse();
        vm.SelectedRotation = vm.Rotations[0];

        // Clavier : Ctrl+C sur la case courante, Ctrl+V sur une autre
        vm.SelectOnlyCommand.Execute(vm.Cell(6, 3));
        vm.CopyCursorDayCommand.Execute(null);
        vm.ClipboardText.Should().Be("samedi");
        vm.SelectOnlyCommand.Execute(vm.Cell(0, 3));
        vm.PasteCursorDayCommand.Execute(null);
        vm.Status.Should().Contain("samedi collé sur dimanche");
        vm.DirtyCount.Should().Be(1, "samedi et dimanche etaient identiques");
        await vm.SaveCommand.ExecuteAsync(null);
        store.Grid[(0, 3, 7, "w1of2")].Should().Be(2);

        int requested = 0;
        vm.EditClockRequested += id => requested = id;
        vm.EditContextClockCommand.Execute(null);
        requested.Should().Be(1);
        vm.SelectedClock = vm.Clocks.Single(c => c.Code == "MATIN");
        vm.EditSelectedClockCommand.Execute(null);
        requested.Should().Be(2);
    }

    [Fact]
    public async Task Legend_counts_cells_per_clock_tooltips_carry_the_clock_summary_and_clocks_can_be_refreshed()
    {
        var (vm, store) = await Grid();
        // Ordre stable par code (pas par nombre de cases : la legende ne doit pas bouger pendant qu'on peint)
        vm.ClockLegend.Select(l => (l.Code, l.CellCount)).Should().Equal(("MATIN", 0), ("STD", 168));
        vm.ClockLegend[1].CountText.Should().Be("168 cases");
        vm.ClockLegend[0].CountText.Should().Be("aucune case");
        vm.ClockLegend[1].Summary.Should().Be("6 créneaux · à l'heure");
        vm.Cell(1, 8).Tooltip.Should().Be("Lundi 08:00 : STD · Standard · sans séquence\n6 créneaux · à l'heure");
        vm.SelectedRotation = vm.Rotations.Single(r => r.Key == "w1of2");
        vm.ClockLegend.Select(l => (l.Code, l.CellCount)).Should().Equal(("MATIN", 1), ("STD", 167));
        vm.SelectedRotation = vm.Rotations[0];

        vm.SelectOnlyCommand.Execute(vm.Cell(1, 8));
        vm.PickBrushCommand.Execute(vm.ClockLegend[0]);
        vm.SelectedClock!.Code.Should().Be("MATIN", "la legende choisit le pinceau");
        vm.Cell(1, 8).ClockName.Should().Be("Matinale", "et affecte la selection");
        vm.RevertCommand.Execute(null);

        store.Clocks[1] = store.Clocks[1] with { Name = "Matinale (nouvelle)", Color = "#123456", Slots = new[] { FakeProgrammingStore.Slot(9, 0, ClockSlotKind.Fill, "Tout", block: 1) } };
        await vm.RefreshClocksAsync();
        vm.SelectedClock!.Name.Should().Be("Matinale (nouvelle)", "le pinceau est garde par identifiant");
        vm.ClockLegend.Single(l => l.Code == "MATIN").Summary.Should().Be("1 créneau · à l'heure");
        vm.SelectedRotation = vm.Rotations.Single(r => r.Key == "w1of2");
        vm.Cell(1, 7).ClockName.Should().Be("Matinale (nouvelle)");
        vm.Cell(1, 7).ClockColor.Should().Be("#123456");
    }

    [Fact]
    public async Task Cells_write_the_clock_code_and_the_sequence_only_when_it_differs_from_the_usual_one()
    {
        // Refonte 2026-10 (lot C) : case = code d'horloge sur sa couleur (comme mAirList), sequence en petit seulement si elle differe.
        var (vm, store) = await Grid();
        vm.Rows.Select(r => r.Label).Should().StartWith(new[] { "00:00", "01:00" }).And.EndWith("23:00");
        vm.Cell(1, 8).ClockCode.Should().Be("STD");
        vm.Cell(1, 8).SequenceBadge.Should().Be("", "toutes les cases STD sont sans séquence : rien à signaler");
        vm.Cell(1, 8).HourText.Should().Be("08:00");
        vm.CoverageText.Should().Be("168 cases sur 168 affectées · 0 avec séquence");
        vm.IsGridEmpty.Should().BeFalse();

        // Une case STD avec une sequence differente de l'habitude de STD : la sequence s'ecrit dans cette case seulement
        vm.SelectedClock = vm.Clocks.Single(c => c.Code == "STD");
        vm.SelectedSequence = vm.Sequences.Single(s => s.Code == "NUIT");
        vm.PaintCommand.Execute(vm.Cell(2, 3));
        vm.Cell(2, 3).SequenceBadge.Should().Be("NUIT");
        vm.Cell(2, 4).SequenceBadge.Should().Be("");
        vm.ClockLegend.Single(l => l.Code == "STD").UsualSequence.Should().Be("", "la séquence habituelle de STD reste « aucune »");

        // Texte clair ou sombre selon la couleur de l'horloge (contraste)
        GridEditorViewModel.IsLightOn("#6C5CE7").Should().BeTrue("violet foncé : texte clair");
        GridEditorViewModel.IsLightOn("#E8A33D").Should().BeFalse("orange : texte sombre");
        GridEditorViewModel.IsLightOn(null).Should().BeFalse();

        // Grille vide : etat ecrit
        vm.SelectAllCommand.Execute(null);
        vm.ClearCellsCommand.Execute(null);
        vm.IsGridEmpty.Should().BeTrue();
        vm.Status.Should().Be("168 cases effacées");
    }

    [Fact]
    public async Task The_brush_takes_the_usual_sequence_of_its_clock()
    {
        // Peindre STD avec « Aucune séquence » retirerait la séquence de chaque case touchée : le pinceau prend la séquence habituelle.
        var store = new FakeProgrammingStore();
        foreach (var key in store.Grid.Keys.Where(k => k.Rotation == "default").ToList()) store.GridSeq[key] = 11;
        var vm = new GridEditorViewModel(store, new StubDialogService(), 1);
        await vm.LoadAsync();
        vm.SelectedClock!.Code.Should().Be("STD");
        vm.SelectedSequence.Code.Should().Be("JOURNEE", "à l'ouverture, le pinceau prend la séquence habituelle de son horloge");
        vm.ClockLegend.Single(l => l.Code == "STD").DetailText.Should().Contain("séquence JOURNEE");
        vm.SelectedSequence = vm.Sequences.Single(s => s.Code == "NUIT");
        vm.PickBrushCommand.Execute(vm.ClockLegend.Single(l => l.Code == "STD"));
        vm.SelectedSequence.Code.Should().Be("JOURNEE", "choisir l'horloge dans la palette reprend sa séquence habituelle");
        vm.PickBrushCommand.Execute(vm.ClockLegend.Single(l => l.Code == "MATIN"));
        vm.SelectedSequence.Code.Should().Be("JOURNEE", "MATIN n'est posée nulle part : la séquence choisie ne change pas");
    }

    [Fact]
    public async Task The_palette_shows_the_clocks_of_the_displayed_list_and_marks_the_brush()
    {
        var store = new FakeProgrammingStore();
        store.Clocks.Add(new ClockDto(3, 1, "PUB15", "Écran pub 15", "#D95F8B", null, Array.Empty<ClockSlotDto>(), 7));
        var vm = new GridEditorViewModel(store, new StubDialogService(), 1);
        await vm.LoadAsync();
        vm.ShowsListChoice.Should().BeTrue("deux listes : le choix est proposé");
        vm.ClockLegend.Select(l => l.Code).Should().Equal(new[] { "MATIN", "STD" }, "une horloge d'écran ne se pose pas sur la liste principale");
        vm.ClockLegend.Should().ContainSingle(l => l.IsBrush).Which.Code.Should().Be(vm.SelectedClock!.Code);
        vm.PickBrushCommand.Execute(vm.ClockLegend.Single(l => l.Code == "MATIN"));
        vm.ClockLegend.Single(l => l.IsBrush).Code.Should().Be("MATIN", "le pinceau suit le clic dans la palette");
        vm.ClockLegend.Single(l => l.Code == "MATIN").DetailText.Should().StartWith("aucune case");
    }

    [Fact]
    public async Task Escape_leaves_the_paint_mode_first_and_exceptions_are_named_by_date_and_hour()
    {
        var (vm, store) = await Grid();
        vm.SelectOnlyCommand.Execute(vm.Cell(1, 8));
        vm.TogglePaintModeCommand.Execute(null);
        vm.ClearSelectionCommand.Execute(null); // Échap
        vm.IsPaintMode.Should().BeFalse("Échap arrête d'abord le pinceau");
        vm.SelectedCount.Should().Be(1, "la sélection est gardée");
        vm.ClearSelectionCommand.Execute(null);
        vm.SelectedCount.Should().Be(0);

        var day = new GridExceptionRowViewModel(new GridExceptionDto(1, new DateOnly(DateTime.Today.Year, 12, 25), null, 1, "Noël", 0), "Standard", "Nuit");
        day.DateText.Should().Be(TimeText.Day(new DateTime(DateTime.Today.Year, 12, 25)));
        day.HourText.Should().Be("toute la journée");
        day.WhatText.Should().Be("Standard · Nuit");
        var hour = new GridExceptionRowViewModel(new GridExceptionDto(2, new DateOnly(DateTime.Today.Year + 1, 1, 1), 9, 1, null, 0), "Standard");
        hour.HourText.Should().Be("09:00");
        hour.DateText.Should().EndWith((DateTime.Today.Year + 1).ToString(), "l'année est écrite quand ce n'est pas celle en cours");

        var dialogs = new StubDialogService { Answer = false };
        var vm2 = new GridEditorViewModel(store, dialogs, 1);
        await vm2.LoadAsync();
        vm2.Exceptions.Add(day);
        await vm2.RemoveExceptionCommand.ExecuteAsync(day);
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Question.StartsWith("Supprimer l'exception du ") && c.Verb == "Supprimer l'exception" && c.Severity == ConfirmSeverity.Destructive);
        vm2.Exceptions.Should().Contain(day, "refus : rien n'est supprimé");

        vm2.SelectedClock = vm2.Clocks.Single(c => c.Code == "MATIN");
        vm2.PaintCommand.Execute(vm2.Cell(1, 8));
        await vm2.LoadAsync();
        dialogs.Confirmations.Last().Should().Match<ConfirmRequest>(c => c.Question == "Abandonner les cases modifiées ?" && c.SafeChoice == "Continuer l'édition");
        vm2.DirtyCount.Should().Be(1, "refus : les cases modifiées restent");
    }
}

/// <summary>Fenetre Programmation : onglet HORLOGES charge a la demande, aller-retour grille ↔ horloges, confirmation a la fermeture.</summary>
public sealed class LogEditorClocksTests
{
    private static async Task<(LogEditorViewModel Vm, FakeProgrammingStore Store, StubDialogService Dialogs)> Build()
    {
        var store = new FakeProgrammingStore();
        var dialogs = new StubDialogService();
        var vm = new LogEditorViewModel(store, dialogs, 1, "RADIO1", TimeZoneInfo.Utc, () => FakeProgrammingStore.Day.AddHours(10));
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    [Fact]
    public async Task Clocks_tab_loads_once_and_the_grid_opens_a_clock_in_it()
    {
        var (vm, store, _) = await Build();
        vm.ClockEditor.Loaded.Should().BeFalse();
        vm.SelectedTabIndex = LogEditorViewModel.ClocksTab;
        await Task.Delay(80);
        vm.ClockEditor.Loaded.Should().BeTrue();
        vm.ClockEditor.Clocks.Should().HaveCount(2);

        vm.SelectedTabIndex = LogEditorViewModel.GridTab;
        await Task.Delay(80);
        vm.GridEditor.SelectedClock = vm.GridEditor.Clocks.Single(c => c.Code == "MATIN");
        vm.GridEditor.EditSelectedClockCommand.Execute(null);
        await Task.Delay(80);
        vm.SelectedTabIndex.Should().Be(LogEditorViewModel.ClocksTab);
        vm.ClockEditor.Selected!.Code.Should().Be("MATIN");

        vm.ClockEditor.GoToGridCommand.Execute(null);
        vm.SelectedTabIndex.Should().Be(LogEditorViewModel.GridTab);

        // Un enregistrement d'horloge rafraichit la grille (noms, couleurs, legende)
        vm.ClockEditor.SelectClock(2);
        vm.ClockEditor.Name = "Matinale bis";
        await vm.ClockEditor.SaveCommand.ExecuteAsync(null);
        await Task.Delay(80);
        store.Calls.Should().Contain(c => c.StartsWith("saveclock:2:MATIN"));
        vm.GridEditor.Clocks.Single(c => c.Id == 2).Name.Should().Be("Matinale bis");
    }

    [Fact]
    public async Task Closing_asks_only_when_something_is_unsaved()
    {
        var (vm, _, dialogs) = await Build();
        vm.HasUnsavedChanges.Should().BeFalse();
        vm.ConfirmClose().Should().BeTrue();
        dialogs.Asked.Should().BeEmpty();

        vm.SelectedTabIndex = LogEditorViewModel.GridTab;
        await Task.Delay(80);
        vm.GridEditor.SelectedClock = vm.GridEditor.Clocks[1];
        vm.GridEditor.PaintCommand.Execute(vm.GridEditor.Cell(1, 8));
        vm.HasUnsavedChanges.Should().BeTrue();
        dialogs.Answer = false;
        vm.ConfirmClose().Should().BeFalse();
        dialogs.Asked.Should().Contain("Fermer la programmation sans enregistrer ?");
        dialogs.Answer = true;
        vm.ConfirmClose().Should().BeTrue();
        vm.GridEditor.RevertCommand.Execute(null);
        vm.HasUnsavedChanges.Should().BeFalse();

        // Une campagne en cours de saisie compte aussi (meme etat NON ENREGISTRE que les autres onglets)
        vm.CampaignEditor.Name = "Soldes";
        vm.CampaignEditor.IsDirty.Should().BeTrue();
        vm.HasUnsavedChanges.Should().BeTrue();
        dialogs.Asked.Clear();
        dialogs.Answer = false;
        vm.ConfirmClose().Should().BeFalse();
        dialogs.Asked.Should().Contain("Fermer la programmation sans enregistrer ?");
    }

    [Fact]
    public void Item_duration_counted_by_the_clock_editor_is_the_air_time_of_the_generator()
    {
        // Complement ADR-0011 du 2026-09-29 : jusqu'au segue (le suivant part la), pas jusqu'au cue-out.
        var song = new MediaItemDto(1, 1, ItemKind.Music, 1, "Titre", "Artiste", null, null, 200_000, new CuePointsDto(500, 198_000, null, null, 190_000, null, null, 0),
            null, "/m/1.flac", false, DateTime.UtcNow, null, 0, null, null);
        ClockSlotViewModel.AirLength(song).Should().Be(189_500);
        ClockSlotViewModel.AirLength(song with { Cues = song.Cues with { SegueMs = null } }).Should().Be(197_500, "sans segue, jusqu'au cue-out");
        ClockSlotViewModel.AirLength(song with { Kind = ItemKind.Command, FilePath = "command:PlayNext" }).Should().Be(0, "une commande ne prend pas l'antenne");
    }
}
