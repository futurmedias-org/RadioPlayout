using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

/// <summary>Horloges tirées au hasard, comptées par <see cref="ClockPlanner"/> : la première ligne porte ce que le poste sait des éléments, des catégories, des séquences et des écrans.</summary>
internal static class ClockPlans
{
    private const int Count = 250;

    private sealed record Item(long Id, string? Title, int? DurationMs);
    private sealed record Category(int Id, string? Code, int? AverageMs, string? Color);
    private sealed record Sequence(int Id, string? Code, int[] Blocks);
    private sealed record Screen(int Id, string Name, int? TargetMs);
    private sealed record Known(Item[] Items, Category[] Categories, Sequence[] Sequences, Screen[] Screens);

    private static readonly Known Facts = new(
        new Item[] { new(1, "Indicatif", 12_340), new(2, "Artiste – Titre", 215_500), new(3, null, 0), new(4, "Sans durée", null) },
        new Category[] { new(1, "HIT", 201_499, "#4A90E2"), new(2, "OR", 0, null), new(3, null, null, "#E8A33D"), new(4, "NUIT", 3_700_000, "rouge") },
        new Sequence[] { new(1, "JOURNEE", new[] { 3, 5, 0 }), new(2, null, new[] { 1 }), new(3, "VIDE", Array.Empty<int>()) },
        new Screen[] { new(1, "Écran pub H15", 150_000), new(2, "Écran pub H45", null), new(3, "Écran nul", 0) });

    public static IEnumerable<object> Run()
    {
        yield return Facts;
        var random = new Random(20261225);
        for (int i = 0; i < Count; i++) yield return Case(random);
    }

    private static object Case(Random random)
    {
        var slots = Enumerable.Range(0, random.Next(0, 14)).Select(i => Slot(random, i)).ToList();
        int target = random.Next(6) switch { 0 => 0, 1 => 150_000, 2 => -1, _ => ClockPlanner.HourMs };
        bool known = random.Next(4) > 0;
        int? hour = random.Next(3) == 0 ? null : random.Next(7 * 24);
        DateTime? start = hour is { } h ? new DateTime(2024, 1, 7).AddHours(h) : null;
        var ctx = known ? Context(start) : new ClockPlanner.Context { ConditionHour = start };
        var plan = ClockPlanner.Compute(slots, target, ctx);
        var ordered = slots.OrderBy(s => s.Position).ToList();
        int list = random.Next(4);
        var clock = new ClockDto(1, 1, "TEST", "Test", null, null, slots, list);
        var named = random.Next(2) == 0 ? null : new LogListDto(list, 1, "L", "Liste", null, 0, random.Next(2) == 0 ? null : 1_800_000);
        int from = random.Next(0, 61) * 60_000, to = random.Next(0, 61) * 60_000;
        return new
        {
            slots,
            target,
            known,
            hour,
            list,
            named,
            from,
            to,
            segments = plan.Segments.Select(s => new object?[] { s.Type.ToString(), s.SlotIndex, (int)s.Kind, s.StartMs, s.EndMs, s.Label, s.ColorHex, s.BrushKey, s.IsEstimated, s.Timing, s.LengthMs, s.Tooltip }),
            plans = plan.Slots.Select(s => new object[] { s.StartMs, s.EndMs, s.IsEstimated, s.GapMs, s.LengthMs }),
            planned = plan.PlannedMs,
            texts = new[] { plan.BalanceText, plan.StateLabel, plan.StateText, ClockPlanner.Summary(clock, named, ctx), ClockPlanner.Detail(clock, named, ctx), ClockPlanner.Summary(clock), ClockPlanner.Detail(clock) },
            judged = ClockPlanner.Judge(ordered, target, start).Select(v => v is { } j ? new[] { j.OffsetMs, j.Branch } : null),
            shifts = ordered.Select(s => ClockPlanner.CaseShifts(s.Branches, from, to)),
        };
    }

    private static ClockPlanner.Context Context(DateTime? hour) => new()
    {
        ConditionHour = hour,
        ItemDuration = id => Facts.Items.FirstOrDefault(i => i.Id == id)?.DurationMs,
        ItemTitle = id => Facts.Items.FirstOrDefault(i => i.Id == id)?.Title,
        CategoryAverage = id => Facts.Categories.FirstOrDefault(c => c.Id == id)?.AverageMs,
        CategoryCode = id => Facts.Categories.FirstOrDefault(c => c.Id == id)?.Code,
        CategoryColor = id => Facts.Categories.FirstOrDefault(c => c.Id == id)?.Color,
        TemplateCode = id => Facts.Sequences.FirstOrDefault(s => s.Id == id)?.Code,
        TemplateBlockCount = (id, block) => Facts.Sequences.FirstOrDefault(s => s.Id == id) is { } s && block <= s.Blocks.Length ? s.Blocks[block - 1] : null,
        ScreenList = id => Facts.Screens.FirstOrDefault(s => s.Id == id) is { } s ? (s.Name, s.TargetMs) : null,
    };

    private static T? Maybe<T>(Random random, Func<T> value) where T : struct => random.Next(3) == 0 ? null : value();
    private static string? Label(Random random) => random.Next(8) switch { 0 => "", 1 => " ", 2 => "Le matin", _ => null };

    /// <summary>Position parfois en double, natures inconnues comprises : le compteur doit tenir devant toute donnée du serveur.</summary>
    private static ClockSlotDto Slot(Random random, int position)
    {
        var kind = (ClockSlotKind)random.Next(-1, 12);
        int timing = random.Next(4) == 0 ? random.Next(1, 3) : 0;
        int? category = Maybe(random, () => random.Next(1, 6));
        return new ClockSlotDto(position + 1, random.Next(5) == 0 ? random.Next(0, 14) : position, kind, Label(random), random.Next(10) == 0 ? -5_000 : random.Next(0, 73) * 50_000, timing,
            Maybe(random, () => (long)random.Next(1, 6)), Maybe(random, () => random.Next(1, 5)), Source(category), Maybe(random, () => random.Next(0, 61) * 60_000),
            Maybe(random, () => random.Next(-1, 13)), random.Next(-1, 5), Maybe(random, () => random.Next(1, 5)), Maybe(random, () => random.Next(-1, 700) * 1_000),
            kind == ClockSlotKind.Condition && random.Next(8) > 0 ? Enumerable.Range(0, random.Next(0, 5)).Select(_ => Branch(random)).ToList() : null);
    }

    private static ClockSlotBranchDto Branch(Random random)
    {
        ClockSlotKind? kind = random.Next(4) switch { 0 => null, 1 => ClockSlotKind.Item, 2 => ClockSlotKind.Pick, _ => (ClockSlotKind)random.Next(0, 10) };
        return new ClockSlotBranchDto(random.Next(0, 128), random.Next(0, 48) * 30, random.Next(0, 49) * 30, kind, Maybe(random, () => (long)random.Next(1, 6)),
            random.Next(3) == 0 ? null : Source(Maybe(random, () => random.Next(1, 6))), Label(random));
    }

    private static PickSourceDto Source(int? category) => new(category, null, null, null, null, null, null, null);
}
