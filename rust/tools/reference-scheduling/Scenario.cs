using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;

/// <summary>Opérations tirées au sort sur la programmation d'une ou plusieurs stations : référentiel, générations, éditions, chargement et vie à l'antenne.</summary>
internal sealed class Scenario(Script script, Rng r, List<StationWorld> stations, DateTime start)
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private SchedulingService Svc => script.Svc;
    private DateTime _now = start;

    // ----- Référentiel -----

    private PickSourceDto Source(StationWorld w) => r.Below(10) switch
    {
        0 => new(null, r.Of(w.Folders), null, null, null, null, null, null),
        1 => new(w.Mus, null, r.Range(1970, 2000), r.Maybe(2, 2000, 2030), null, null, null, null),
        2 => new(w.Mus, null, null, null, r.Range(1, 5), r.Range(5, 10), null, null),
        3 => new(null, null, null, null, null, null, r.Of(World.Genres), null),
        4 => new(null, null, null, null, null, null, null, r.Of(World.Moods)),
        5 => new(w.Gold, null, null, null, null, null, null, null),
        6 => new(w.Slow, null, null, null, null, r.Maybe(2, 3, 9), null, null),
        _ => new(w.Mus, null, null, null, null, null, null, null),
    };

    private ClockSlotDto S(ClockSlotKind kind, string? label = null, int offset = 0, int timing = 0, long? item = null, int? template = null, PickSourceDto? src = null, int? until = null, int? max = null,
        int block = 1, int? list = null, int? duration = null, IReadOnlyList<ClockSlotBranchDto>? branches = null)
        => new(0, 0, kind, label, offset, timing, item, template, src ?? None, until, max, block, list, duration, branches);

    private static List<ClockSlotDto> Numbered(IEnumerable<ClockSlotDto> slots) => slots.Select((s, i) => s with { Position = i }).ToList();

    private List<ClockSlotBranchDto> Branches(StationWorld w)
    {
        var list = new List<ClockSlotBranchDto>();
        for (int i = r.Range(1, 3); i > 0; i--)
        {
            int from = r.Range(0, 20) * 60 + r.Pick(0, 0, 15, 30);
            var (kind, item, src) = Content(w);
            list.Add(new ClockSlotBranchDto(r.Pick(127, 127, 62, 65, r.Range(1, 127)), from, Math.Min(1440, from + r.Range(1, 12) * 60), kind, item, src, r.One(2) ? "Cas " + i.ToString(CultureInfo.InvariantCulture) : null));
        }
        var (k, it, so) = Content(w);
        list.Add(ClockConditions.Otherwise(k, it, so));
        return list;
    }

    private (ClockSlotKind?, long?, PickSourceDto?) Content(StationWorld w) => r.Below(5) switch
    {
        0 => (null, null, null),
        1 => (ClockSlotKind.Item, r.Of(r.One(2) ? w.Jingles : w.News), null),
        _ => (ClockSlotKind.Pick, null, Source(w)),
    };

    private List<ClockSlotDto> MainSlots(StationWorld w)
    {
        var slots = new List<ClockSlotDto>();
        if (!r.One(4)) slots.Add(S(ClockSlotKind.Item, "TOP", timing: r.Pick(0, 1), item: r.Of(w.Jingles)));
        if (r.One(4)) slots.Add(S(ClockSlotKind.Item, "Infos", item: r.Of(w.News)));
        int block = 1;
        foreach (int minute in r.Pick(new[] { 15, 45, 60 }, new[] { 20, 40, 60 }, new[] { 30, 60 }, new[] { 60 }, new[] { 15, 30, 45, 60 }))
        {
            int at = minute * 60_000;
            for (int i = r.Below(4); i > 0; i--)
                slots.Add(r.Below(11) switch
                {
                    0 => S(ClockSlotKind.VoiceTrack, r.One(2) ? "Micro" : null, duration: r.Maybe(2, 5000, 40_000)),
                    1 => S(ClockSlotKind.Condition, "Selon l'heure", branches: Branches(w)),
                    2 => S(ClockSlotKind.AutoHook, null, max: r.Maybe(2, 1, 5)),
                    3 => S(ClockSlotKind.Item, null, item: r.Of(w.Others)),
                    4 => S(ClockSlotKind.AdBreak, "Pub", max: r.Maybe(2, 1, 4)),
                    5 => S(ClockSlotKind.Item, "Jingle", item: r.Of(w.Jingles)),
                    6 when w.Templates.Count > 0 => S(ClockSlotKind.Template, "Bloc", template: r.One(2) ? r.Of(w.Templates) : null, block: r.Pick(1, block, 2, 3)),
                    _ => S(ClockSlotKind.Pick, r.One(3) ? "Titre" : null, src: Source(w)),
                });
            if (w.Templates.Count > 0 && r.One(3)) slots.Add(S(ClockSlotKind.Fill, "Remplissage modèle", template: r.One(2) ? r.Of(w.Templates) : null, block: block, until: at - r.Pick(0, 0, 30_000), max: r.Maybe(6, 1, 5)));
            else slots.Add(S(ClockSlotKind.Fill, "Remplissage", src: Source(w), until: minute == 60 && r.One(2) ? null : at - r.Pick(0, 0, 0, 20_000), max: r.Maybe(6, 2, 6)));
            block++;
            if (minute == 60)
            {
                if (r.One(2)) slots.Add(S(ClockSlotKind.Marker, "Fin", 3_600_000, 1));
                break;
            }
            int timing = r.Pick(0, 1, 1, 2);
            int offset = timing == 0 ? 0 : at;
            var screen = w.Screens.Count > 0 && r.One(2) ? r.Of(w.Screens) : default;
            slots.Add(screen.Id != 0 && slots.All(s => s.LogListId != screen.Id) ? S(ClockSlotKind.ListInsert, "Écran " + screen.Code, offset, timing, list: screen.Id)
                : r.Below(4) switch
                {
                    0 => S(ClockSlotKind.Marker, "Repère", at, r.Pick(1, 2)),
                    1 => S(ClockSlotKind.AdBreak, "Pub", offset, timing, max: r.Maybe(2, 1, 5)),
                    2 => S(ClockSlotKind.Item, "Infos", offset, timing, item: r.Of(w.News)),
                    _ => S(ClockSlotKind.Item, "Jingle", offset, timing, item: r.Of(w.Jingles)),
                });
        }
        return Numbered(slots);
    }

    private async Task Template(StationWorld w)
    {
        var slots = new List<MusicTemplateSlotDto>();
        int blocks = r.Range(1, 3);
        for (int b = 1; b <= blocks; b++)
            for (int i = r.Range(1, 5); i > 0; i--) slots.Add(new MusicTemplateSlotDto(0, slots.Count, r.One(3) ? "Titre" : null, Source(w), b));
        var dto = new MusicTemplateDto(0, w.Id, "seq" + w.Templates.Count.ToString(CultureInfo.InvariantCulture), "Séquence " + r.Below(99).ToString(CultureInfo.InvariantCulture), r.One(3) ? "notes" : null, slots);
        var saved = await script.Do("save_template", dto, () => Svc.SaveTemplateAsync(dto));
        if (saved is not null) w.Templates.Add(saved.Id);
    }

    private async Task Clock(StationWorld w)
    {
        var dto = new ClockDto(0, w.Id, "h" + r.Below(1000).ToString(CultureInfo.InvariantCulture), "Horloge " + r.Below(99).ToString(CultureInfo.InvariantCulture), "#4A90E2", null, MainSlots(w));
        var saved = await script.Do("save_clock", new { dto, contract = "1.31" }, () => Svc.SaveClockAsync(dto, default, "1.31"));
        if (saved is not null) w.Clocks.Add(saved.Id);
    }

    private async Task Screen(StationWorld w, string code, int minute)
    {
        var dto = new LogListDto(0, w.Id, code, "Écran pub H" + minute.ToString("D2", CultureInfo.InvariantCulture), r.One(3) ? null : minute, minute, r.One(2) ? r.Range(60, 200) * 1000 : null);
        var list = await script.Do("save_list", dto, () => Svc.SaveListAsync(dto));
        if (list is null) return;
        var slots = new List<ClockSlotDto> { S(ClockSlotKind.Item, "DÉCRO", item: r.Of(w.Jingles)) };
        if (r.One(2)) slots.Add(S(ClockSlotKind.AdBreak, "Campagnes", max: r.Maybe(3, 2, 6)));
        else slots.Add(S(ClockSlotKind.Fill, "Spots", src: new PickSourceDto(w.Pub, null, null, null, null, null, null, null), max: dto.TargetMs is null ? r.Range(2, 5) : r.Maybe(3, 2, 5)));
        slots.Add(S(ClockSlotKind.Item, "RACCRO", item: r.Of(w.Jingles)));
        var clock = new ClockDto(0, w.Id, "E" + code, "Horloge " + code, null, null, Numbered(slots), list.Id);
        var saved = await script.Do("save_clock", new { dto = clock, contract = (string?)null }, () => Svc.SaveClockAsync(clock));
        if (saved is null) return;
        w.Screens.Add((list.Id, code, saved.Id));
        var cells = Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Where(h => h % 7 != 3).Select(h => new GridAssignmentDto(d, h, saved.Id, GridRotation.Default, list.Id))).ToList();
        await script.Do("set_grid", new { station = w.Id, cells }, async () => { await Svc.SetGridAsync(w.Id, cells); return true; });
        if (!r.One(4)) await script.Sql(World.InsertEvent(w.Id, code, minute.ToString(CultureInfo.InvariantCulture), r.Pick(0, 0, 30), r.Pick(0, 0, 62), r.Pick(0, 0, 0, 20), !r.One(6)));
    }

    private async Task Grid(StationWorld w)
    {
        var cells = new List<GridAssignmentDto>();
        for (int d = 0; d < 7; d++)
            for (int h = 0; h < 24; h++)
            {
                if (r.One(25)) continue;
                cells.Add(new GridAssignmentDto(d, h, r.Of(w.Clocks), GridRotation.Default, 0, w.Templates.Count > 0 && r.One(2) ? r.Of(w.Templates) : null));
                if (r.One(12)) cells.Add(new GridAssignmentDto(d, h, r.Of(w.Clocks), r.Of(GridRotation.All), 0));
            }
        await script.Do("set_grid", new { station = w.Id, cells }, async () => { await Svc.SetGridAsync(w.Id, cells); return true; });
    }

    private async Task Rules(StationWorld w)
    {
        var dto = new RotationRulesDto(r.Pick(0, 30, 60, 90, 180), r.Pick(0, 120, 180, 1440), r.Pick(0, 30, 60), r.One(2), r.Range(1, 5), r.Pick(0, 5, 15, 40, 100), r.Pick(5, 30, 60), r.Pick(0, 180, 720), r.Pick(0, 0, 60, 120),
            r.Pick(100, 40), r.Pick(80, 30), r.Pick(50, 20), r.Pick(20, 5), r.Pick(10, 0));
        await script.Do("save_rules", new { station = w.Id, dto }, async () => { await Svc.SaveRulesAsync(w.Id, dto); return true; });
        foreach (int cat in new[] { w.Gold, w.Slow, w.Pub })
            if (r.One(2))
            {
                var rule = new CategoryRuleDto(cat, r.Maybe(2, 0, 600), r.Maybe(2, 0, 200), r.Maybe(2, 1, 6), r.Maybe(3, 0, 400), r.Maybe(3, 0, 100), r.Maybe(3, 0, 100));
                await script.Do("save_category_rule", rule, async () => { await Svc.SaveCategoryRuleAsync(rule); return true; });
            }
    }

    private async Task Campaign(StationWorld w)
    {
        int list() => w.Screens.Count > 0 && !r.One(3) ? r.Of(w.Screens).Id : 0;
        var slots = new List<AdCampaignSlotDto>();
        for (int i = r.Range(6, 40); i > 0; i--) slots.Add(new AdCampaignSlotDto(r.Below(7), r.Below(24), list(), r.Pick(1, 1, 1, 2, 3)));
        slots = slots.DistinctBy(s => (s.DayOfWeek, s.Hour, s.LogListId)).ToList();
        var from = DateOnly.FromDateTime(start).AddDays(r.Range(-3, 1));
        var dto = new AdCampaignDto(0, w.Id, "Campagne " + r.Below(99).ToString(CultureInfo.InvariantCulture), r.One(2) ? "Annonceur" : null, r.Of(w.Spots), from, from.AddDays(r.Range(0, 20)), r.Below(5), !r.One(8), null, slots);
        await script.Do("save_campaign", dto, () => Svc.SaveCampaignAsync(dto));
    }

    private async Task Exception(StationWorld w)
    {
        var dto = new GridExceptionDto(0, DateOnly.FromDateTime(start).AddDays(r.Range(0, 2)), r.One(3) ? null : r.Below(24), r.Of(w.Clocks), r.One(2) ? "Jour férié" : null, 0, w.Templates.Count > 0 && r.One(3) ? r.Of(w.Templates) : null);
        await script.Do("add_exception", new { station = w.Id, dto }, () => Svc.AddExceptionAsync(w.Id, dto));
    }

    public async Task Programming()
    {
        foreach (var w in stations)
        {
            if (r.One(5))
            {
                var made = await script.Do("default_programming", new { station = w.Id, code = "STD" }, () => Svc.CreateDefaultProgrammingAsync(w.Id));
                if (made is not null) w.Clocks.Add(made.Id);
            }
            for (int i = r.Range(1, 3); i > 0; i--) await Template(w);
            await Screen(w, "PUB15", 15);
            if (r.One(2)) await Screen(w, "PUB45", 45);
            for (int i = 0; i < 6 && w.Clocks.Count < 3; i++) await Clock(w);
            await Grid(w);
            await Rules(w);
            for (int i = r.Range(0, 4); i > 0; i--) await Campaign(w);
            for (int i = r.Range(0, 2); i > 0; i--) await Exception(w);
        }
        var s = stations[0];
        await script.Do("clocks", new { station = s.Id }, () => Svc.GetClocksAsync(s.Id));
        await script.Do("templates", new { station = s.Id }, () => Svc.GetTemplatesAsync(s.Id));
        await script.Do("grid", new { station = s.Id }, () => Svc.GetGridAsync(s.Id));
        await script.Do("copy_day", new { station = s.Id, from = 1, to = 2 }, async () => { await Svc.CopyDayAsync(s.Id, 1, 2); return true; });
        await script.Do("campaigns", new { station = s.Id }, () => Svc.GetCampaignsAsync(s.Id, true));
        await script.Do("exceptions", new { station = s.Id }, () => Svc.GetExceptionsAsync(s.Id));
        await script.Do("rules", new { station = s.Id }, () => Svc.GetRulesAsync(s.Id));
        await script.Do("category_rules", new { station = s.Id }, () => Svc.GetCategoryRulesAsync(s.Id));
        await script.Do("lists", new { station = s.Id }, () => Svc.GetListsAsync(s.Id));
    }

    // ----- Génération et lecture -----

    public async Task Generate(StationWorld w, DateTime from, DateTime to, bool all, bool overwrite = true, bool keep = false, int list = 0, (int, int)? hours = null)
    {
        int seed = r.Range(1, 1_000_000);
        string? by = r.One(3) ? null : "Alex";
        await script.Do("generate", new { station = w.Id, from, to, seed, by, all, overwrite, keep, list, hours = hours is { } h ? new[] { h.Item1, h.Item2 } : null }, async () =>
            await Svc.GenerateAsync(w.Id, from, to, new GenerationOptions(overwrite, seed, list, keep, by, "Studio", all, LocalHours: hours)));
    }

    private DateTime Hour(int from, int to) => start.AddHours(r.Range(from, to));

    public async Task Read(StationWorld w)
    {
        var h = Hour(0, 20);
        switch (r.Below(7))
        {
            case 0: await script.Do("preview", new { station = w.Id, from = h, to = h.AddHours(5), list = 0 }, () => Svc.PreviewAsync(w.Id, h, h.AddHours(5))); break;
            case 1: int seed = r.Below(9999); await script.Do("simulate", new { station = w.Id, from = h, to = h.AddHours(3), seed }, () => Svc.SimulateAsync(w.Id, h, h.AddHours(3), seed)); break;
            case 2: await script.Do("grid_for_hour", new { station = w.Id, hour = h }, async () => { var (c, s, stamp) = await Svc.GridForHourAsync(w.Id, h); return new[] { c, s, stamp }; }); break;
            case 3: string format = r.Pick("xml", "m3u", "json", "xml"); await script.Do("export", new { station = w.Id, hour = h, format, list = 0 }, () => Svc.ExportHourAsync(w.Id, h, format)); break;
            case 4: await script.Do("screens_to_come", new { station = w.Id, hour = h, now = h.AddMinutes(-5) }, () => Svc.ScreensToComeAsync(w.Id, h, h.AddMinutes(-5))); break;
            case 5: await script.Do("hours", new { station = w.Id, from = h, to = h.AddHours(2), entries = true, list = 0 }, () => Svc.GetHoursAsync(w.Id, h, h.AddHours(2), true)); break;
            default:
                var day = DateOnly.FromDateTime(h);
                await script.Do("voice_schedule", new { station = w.Id, from = day, to = day.AddDays(1), now = h }, () => new VoiceTrackScheduleService(script.Db).GetAsync(w.Id, day, day.AddDays(1), h));
                break;
        }
    }

    // ----- Éditions -----

    private (LogHourRow? Hour, List<LogEntryRow> Rows) Pick(StationWorld w, bool loaded, int? list = 0)
    {
        using var db = script.Db();
        var hours = db.LogHours.AsNoTracking().Include(h => h.Entries).Where(h => h.StationId == w.Id && (h.State != 0) == loaded).OrderBy(h => h.Id).ToList().Where(h => (list is null || h.LogListId == list) && h.Entries.Count > 1 && h.HourStartUtc >= _now.AddHours(-1)).ToList();
        if (hours.Count == 0) return (null, []);
        var hour = r.Of(hours);
        hour.HourStartUtc = DateTime.SpecifyKind(hour.HourStartUtc, DateTimeKind.Utc);
        return (hour, hour.Entries.OrderBy(e => e.Position).ToList());
    }

    public async Task Edit(StationWorld w, bool loaded)
    {
        var (hour, rows) = Pick(w, loaded, r.One(8) ? null : 0);
        if (hour is null) return;
        var at = hour.HourStartUtc;
        var row = r.Of(rows);
        var (now, by) = (_now, r.One(4) ? null : "Sam");
        SchedulingService.LoadedHourEdit? live = loaded && !r.One(8) ? new(script.Store(w.Id).Playlist.Snapshot(), now) : null;
        bool withLive = live is not null;
        switch (r.Below(5))
        {
            case 0:
            {
                int position = r.Range(-1, rows.Count + 1);
                long item = r.Of(r.One(4) ? w.Others : w.Music);
                await script.Do("insert", new { station = w.Id, hour = at, position, item, list = hour.LogListId, by, live = withLive, now }, () => Svc.InsertEntryAsync(w.Id, at, position, item, hour.LogListId, default, by, "Poste 1", live));
                break;
            }
            case 1:
                await script.Do("remove", new { station = w.Id, entry = row.Id, by, live = withLive, now }, () => Svc.RemoveEntryAsync(w.Id, row.Id, default, by, "Poste 1", live));
                break;
            case 2:
            {
                int to = r.Range(-1, rows.Count);
                await script.Do("move", new { station = w.Id, entry = row.Id, to, by, live = withLive, now }, () => Svc.MoveEntryAsync(w.Id, row.Id, to, default, by, "Poste 1", live));
                break;
            }
            default:
            {
                long? item = r.One(3) ? r.Of(w.Music) : null;
                int seed = r.Below(100_000);
                await script.Do("replace", new { station = w.Id, entry = row.Id, item, seed, by, live = withLive, now }, () => Svc.ReplaceEntryAsync(w.Id, row.Id, item, seed, default, by, "Poste 1", live));
                break;
            }
        }
    }

    public async Task Bulk(StationWorld w)
    {
        var ids = new List<long>();
        for (int i = r.Range(1, 3); i > 0; i--)
        {
            var (_, rows) = Pick(w, r.One(4), null);
            foreach (var e in rows) if (r.One(4)) ids.Add(e.Id);
        }
        if (r.One(5)) ids.Add(999_999);
        await script.Do("bulk_remove", new { station = w.Id, ids, now = _now }, () => Svc.RemoveEntriesAsync(w.Id, ids, _now, "Sam", "Poste 1"));
    }

    public async Task Free(StationWorld w)
    {
        var (hour, _) = Pick(w, false);
        if (hour is null) return;
        bool free = !hour.IsFree || r.One(5);
        await script.Do("set_free", new { station = w.Id, hour = hour.HourStartUtc, free, now = _now }, () => Svc.SetHourFreeAsync(w.Id, hour.HourStartUtc, free, _now, "Sam", "Poste 1"));
    }

    public async Task ScreenEdit(StationWorld w)
    {
        using var db = script.Db();
        var copies = db.LogEntries.AsNoTracking().Include(e => e.LogHour).Where(e => e.StationId == w.Id && e.ScreenListId != null).OrderBy(e => e.Id).ToList();
        var h = copies.Count > 0 && !r.One(5) ? r.Of(copies) : null;
        var at = h is null ? Hour(0, 20) : DateTime.SpecifyKind(h.LogHour!.HourStartUtc, DateTimeKind.Utc);
        int list = h?.ScreenListId ?? (w.Screens.Count > 0 ? r.Of(w.Screens).Id : 5);
        int position = r.Below(20);
        switch (r.Below(5))
        {
            case 0: await script.Do("screen_remove", new { station = w.Id, hour = at, list, now = _now }, () => Svc.RemoveScreenFromHourAsync(w.Id, at, list, _now, "Sam", "Poste 1")); break;
            case 1:
                long entry = h?.Id ?? 1;
                await script.Do("screen_remove_line", new { station = w.Id, hour = at, list, entry, now = _now }, () => Svc.RemoveScreenLineFromHourAsync(w.Id, at, list, entry, _now, "Sam", "Poste 1"));
                break;
            case 2: await script.Do("screen_preview_move", new { station = w.Id, hour = at, list, position, now = _now }, () => Svc.PreviewScreenMoveAsync(w.Id, at, list, position, _now)); break;
            default:
                var timing = r.Pick(ScreenMoveTiming.Ask, ScreenMoveTiming.Ask, ScreenMoveTiming.KeepFixed, ScreenMoveTiming.MakeSoft);
                int? version = r.One(6) ? 1 : null;
                await script.Do("screen_move", new { station = w.Id, hour = at, list, position, version, now = _now, timing = (int)timing }, () => Svc.MoveScreenInHourAsync(w.Id, at, list, position, version, _now, "Sam", "Poste 1", timing: timing));
                break;
        }
    }

    public async Task Transfer(StationWorld w)
    {
        var (hour, _) = Pick(w, false);
        if (hour is null) return;
        string format = r.Pick("xml", "m3u");
        string? text = await script.Do("export", new { station = w.Id, hour = hour.HourStartUtc, format, list = 0 }, () => Svc.ExportHourAsync(w.Id, hour.HourStartUtc, format));
        var to = Hour(0, 26);
        if (text is not null) await script.Do("import", new { station = w.Id, hour = to, content = text, list = 0 }, () => Svc.ImportHourAsync(w.Id, to, text, 0, default, "Sam", "Poste 1"));
    }

    public async Task Voice(StationWorld w)
    {
        var (hour, rows) = Pick(w, r.One(6));
        if (hour is null) return;
        using var db = script.Db();
        var slots = db.LogEntries.AsNoTracking().Where(e => e.StationId == w.Id && e.VoiceSlotMs != null).OrderBy(e => e.Id).ToList();
        long voice = r.Pick(w.Others[2], w.Others[3], w.Others[2], r.One(3) ? r.Of(w.Music) : w.Others[3]);
        var row = r.Of(rows);
        CuePointsDto? cues = r.One(2) ? new CuePointsDto(0, null, null, null, r.Range(20_000, 120_000), null, r.Pick(0, 2000), 0) : null;
        var duck = r.One(2) ? new VoiceDuckDto(-r.Range(2, 20), 300, 900) : null;
        var svc = script.Voices;
        switch (r.Below(7))
        {
            case 0: await script.Do("voice_after", new { station = w.Id, entry = row.Id, voice, cues, duck }, () => svc.InsertIntoLogAsync(w.Id, row.Id, voice, cues, default, duck, "Sam", "Poste 1")); break;
            case 1: await script.Do("voice_before", new { station = w.Id, entry = row.Id, voice, duck }, () => svc.InsertBeforeInLogAsync(w.Id, row.Id, voice, default, duck, "Sam", "Poste 1")); break;
            case 2:
                var overlay = r.One(4) ? null : new VoiceOverlayDto(voice, "", "", 0, 0, r.Pick(0, 5000), r.Range(-1000, 200_000), -r.Range(1, 18));
                await script.Do("voice_overlay", new { station = w.Id, entry = row.Id, overlay }, () => svc.SetOverlayAsync(w.Id, row.Id, overlay, "Sam", "Poste 1"));
                break;
            case 3 when slots.Count > 0:
                long slot = r.Of(slots).Id;
                await script.Do("voice_clear", new { station = w.Id, entry = slot }, () => svc.ClearSlotAsync(w.Id, slot, "Sam", "Poste 1"));
                break;
            case 4 when slots.Count > 0:
            {
                var s = r.Of(slots);
                int ms = r.Range(2000, 15_000);
                var req = new RegisterVoiceTrackRequest(w.Id, "voix.wav", ms, new CuePointsDto(r.Below(300), ms - r.Below(500), null, null, ms - 700, null, null, 0), null, cues, r.One(2) ? s.Id : null, null, "Léa", _now, "Prise " + ms.ToString(CultureInfo.InvariantCulture),
                    LogEntryIdSlot: r.One(2) ? s.Id : null);
                await script.Do("voice_register", req, () => svc.RegisterAndInsertAsync(req, new MemoryStream(Script.Wav(ms)), false, default, "Sam", "Poste 1"));
                break;
            }
            default:
                if (slots.Count == 0) return;
                long target = r.Of(slots).Id;
                await script.Do("voice_fill", new { station = w.Id, entry = target, voice, cues, duck }, () => svc.FillSlotAsync(w.Id, target, voice, cues, duck, "Sam", "Poste 1"));
                break;
        }
    }

    public async Task Refused(StationWorld w)
    {
        switch (r.Below(8))
        {
            case 0: int template = w.Templates.Count > 0 ? r.Of(w.Templates) : 99; await script.Do("delete_template", new { station = w.Id, template }, () => Svc.DeleteTemplateAsync(w.Id, template)); break;
            case 1: int clock = r.Of(w.Clocks); await script.Do("delete_clock", new { station = w.Id, clock }, () => Svc.DeleteClockAsync(w.Id, clock)); if (!w.Clocks.SequenceEqual(w.Clocks.Where(c => c != clock)) && !Exists(clock)) w.Clocks.Remove(clock); if (w.Clocks.Count == 0) await Clock(w); break;
            case 2:
                var other = stations[^1];
                var dto = new ClockDto(0, w.Id, "bad", "Mauvaise", null, null, Numbered([S(ClockSlotKind.Item, item: other.Jingles[0]), S(ClockSlotKind.Template, template: r.Pick(0, 999)), S(ClockSlotKind.ListInsert, list: r.Pick(0, 77))]));
                await script.Do("save_clock", new { dto, contract = "1.31" }, () => Svc.SaveClockAsync(dto, default, "1.31"));
                break;
            case 3:
                var edited = new ClockDto(r.Of(w.Clocks), w.Id, "maj" + r.Below(99).ToString(CultureInfo.InvariantCulture), "Mise à jour", null, "n", MainSlots(w));
                await script.Do("save_clock", new { dto = edited, contract = (string?)"1.20" }, () => Svc.SaveClockAsync(edited, default, "1.20"));
                break;
            case 4:
                var branches = new List<ClockSlotBranchDto> { new(0, 60, 30, ClockSlotKind.Fill, null, null), ClockConditions.Otherwise() };
                var bad = new ClockDto(0, w.Id, "cond", "Condition", null, null, Numbered([S(ClockSlotKind.Condition, branches: r.One(2) ? branches : [])]));
                await script.Do("save_clock", new { dto = bad, contract = "1.31" }, () => Svc.SaveClockAsync(bad, default, "1.31"));
                break;
            case 5: await script.Do("template_blockers", new { station = w.Id }, async () => (await Svc.TemplateDeleteBlockersAsync(w.Id)).OrderBy(p => p.Key).Select(p => new { p.Key, p.Value }).ToList()); break;
            case 6 when w.Screens.Count > 1:
                int list = w.Screens[^1].Id;
                w.Screens.RemoveAt(w.Screens.Count - 1);
                await script.Do("delete_list", new { station = w.Id, list }, () => Svc.DeleteListAsync(w.Id, list));
                break;
            default:
                var day = DateOnly.FromDateTime(start);
                using (var db = script.Db())
                {
                    int id = db.AdCampaigns.Where(c => c.StationId == w.Id).OrderBy(c => c.Id).Select(c => c.Id).FirstOrDefault();
                    await script.Do("campaign_report", new { station = w.Id, campaign = id, from = start.AddDays(-2), to = start.AddDays(3) }, () => Svc.CampaignReportAsync(w.Id, id, start.AddDays(-2), start.AddDays(3)));
                }
                break;
        }
    }

    private bool Exists(int clock)
    {
        using var db = script.Db();
        return db.Clocks.Any(c => c.Id == clock);
    }

    // ----- À l'antenne -----

    /// <summary>L'antenne jusqu'à maintenant : ce qui est fini est passé, une ligne joue, parfois la suivante est préchargée.</summary>
    private async Task Air(StationWorld w)
    {
        var playlist = script.Store(w.Id).Playlist;
        var list = playlist.Snapshot();
        var states = new List<object[]>();
        DateTime end = list.LastOrDefault(e => e.EndedAtUtc is not null)?.EndedAtUtc ?? _now.AddMinutes(-r.Range(0, 10));
        bool playing = false;
        var ahead = list.Where(e => (int)e.Status < 3).ToList();
        for (int i = 0; i < ahead.Count; i++)
        {
            var e = ahead[i];
            if (playing)
            {
                if (r.One(2)) states.Add([e.Id, (int)EntryStatus.Loaded, null!, null!]);
                break;
            }
            var from = e.StartedAtUtc ?? end;
            if (from > _now) break;
            end = from + AirTime.Effective(e, from, i + 1 < ahead.Count ? ahead[i + 1] : null);
            if (end <= _now) states.Add([e.Id, (int)(r.One(15) ? EntryStatus.Skipped : EntryStatus.Played), from, end]);
            else
            {
                playing = true;
                states.Add([e.Id, (int)EntryStatus.Playing, from, null!]);
            }
        }
        if (states.Count == 0) return;
        await script.Do("air", new { station = w.Id, states }, () =>
        {
            playlist.Mutate(entries =>
            {
                foreach (var s in states)
                {
                    var e = entries.First(x => x.Id == (long)s[0]);
                    (e.Status, e.StartedAtUtc, e.EndedAtUtc) = ((EntryStatus)(int)s[1], (DateTime?)s[2], (DateTime?)s[3]);
                }
            });
            return Task.FromResult(true);
        });
    }

    private async Task ByHand(StationWorld w)
    {
        var playlist = script.Store(w.Id).Playlist;
        var pending = playlist.Snapshot().Select((e, i) => (e, i)).Where(x => x.e.Status == EntryStatus.Queued).ToList();
        if (pending.Count == 0) return;
        var (entry, index) = r.Of(pending);
        if (r.One(2)) await script.Do("playlist_remove", new { station = w.Id, id = entry.Id }, () => Task.FromResult(playlist.Remove(entry.Id)));
        else
        {
            int ms = r.Range(5, 200) * 1000;
            await script.Do("playlist_insert", new { station = w.Id, index, title = "Annonce", ms }, () => Task.FromResult(playlist.Insert(index, new PlaylistEntry
            {
                Title = "Annonce",
                FilePath = "/m/annonce.wav",
                DurationMs = ms,
                Cues = new CuePointsDto(0, ms, null, null, null, null, null, 0),
                Origin = EntryOrigin.Manual,
            }).Id));
        }
    }

    private async Task Loaded(StationWorld w)
    {
        var store = script.Store(w.Id);
        var now = _now;
        var hour = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc);
        if (r.One(3)) hour = hour.AddHours(1);
        switch (r.Below(9))
        {
            case 0:
            case 1:
            {
                int seed = r.Below(100_000);
                var p = await script.Do("regenerate", new { station = w.Id, hour, now, confirmed = false, token = (string?)null, seed }, () => script.Loader.RegenerateLoadedHourAsync(w.Id, store, hour, () => now, false, null, "Sam", "Poste 1", seed));
                if (p?.Refusal is null && !r.One(4))
                    await script.Do("regenerate", new { station = w.Id, hour, now, confirmed = true, token = p?.PreviewToken, seed }, () => script.Loader.RegenerateLoadedHourAsync(w.Id, store, hour, () => now, true, p?.PreviewToken, "Sam", "Poste 1", seed));
                break;
            }
            case 2:
            case 3:
            {
                await Edit(w, true);
                bool keep = !r.One(4);
                var p = await script.Do("reload", new { station = w.Id, hour, now, confirmed = false, token = (string?)null, keep }, () => script.Loader.ReloadLoadedHourAsync(w.Id, store, hour, () => now, false, null, keep, "Sam", "Poste 1"));
                if (p?.Refusal is null) await script.Do("reload", new { station = w.Id, hour, now, confirmed = true, token = p?.PreviewToken, keep }, () => script.Loader.ReloadLoadedHourAsync(w.Id, store, hour, () => now, true, p?.PreviewToken, keep, "Sam", "Poste 1"));
                break;
            }
            case 4:
            {
                bool free = !r.One(3);
                await script.Do("loaded_free", new { station = w.Id, hour, free, now }, () => script.Loader.SetLoadedHourFreeAsync(w.Id, store, hour, free, () => now, null, "Sam", "Poste 1"));
                break;
            }
            case 5: await script.Do("load_next", new { station = w.Id, now }, () => script.Loader.LoadNextHourAsync(w.Id, store, now)); break;
            case 6:
            {
                bool current = r.One(2);
                await script.Do("load_hour", new { station = w.Id, hour, now, current }, () => script.Loader.LoadHourAsync(w.Id, store, hour, now, current));
                break;
            }
            case 7:
            {
                // « Vider » : les lignes en attente partent, leurs heures sont rendues.
                var hours = store.Playlist.Snapshot().Where(e => e.IsPending && e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().ToList();
                await script.Do("playlist_clear", new { station = w.Id }, () => { store.Playlist.Clear(); return Task.FromResult(true); });
                await script.Do("release", new { station = w.Id, hours, now }, () => script.Loader.ReleaseRemovedHoursAsync(w.Id, store, hours, now));
                break;
            }
            default: await ByHand(w); break;
        }
    }

    /// <summary>L'horloge avance ; les stations chargent leurs heures dues et jouent.</summary>
    public async Task Tick(int minutes)
    {
        _now = _now.AddMinutes(minutes).AddSeconds(r.Below(60));
        foreach (var w in stations)
        {
            var store = script.Store(w.Id);
            var now = _now;
            await script.Do("load_due", new { station = w.Id, now, horizon = 15 }, () => script.Loader.LoadDueHoursAsync(w.Id, store, now, TimeSpan.FromMinutes(15)));
            await Air(w);
            await script.Do("realign", new { station = w.Id, now }, () => script.Loader.RealignAfterFreeHoursAsync(w.Id, store, now));
            if (r.One(2)) await Loaded(w);
        }
    }

    public async Task Run(int hours, int edits, int ticks)
    {
        await Programming();
        foreach (var w in stations) await Generate(w, start, start.AddHours(hours), all: !r.One(4));
        for (int i = 0; i < edits; i++)
        {
            var w = r.Of(stations);
            switch (r.Below(16))
            {
                case 0:
                case 1: await Read(w); break;
                case 2: await Bulk(w); break;
                case 3: await Free(w); break;
                case 4:
                case 5: await ScreenEdit(w); break;
                case 6: await Transfer(w); break;
                case 7:
                case 8: await Voice(w); break;
                case 9: await Refused(w); break;
                case 10: var h = Hour(0, 20); await Generate(w, h, h.AddHours(r.Range(1, 4)), r.One(2), !r.One(3), r.One(2), r.One(4) && w.Screens.Count > 0 ? r.Of(w.Screens).Id : 0, r.One(4) ? (r.Below(24), r.Below(24)) : null); break;
                case 11:
                    int seed = r.Below(9999);
                    var at = Hour(0, 20);
                    await script.Do("regenerate_hour", new { station = w.Id, hour = at, seed, list = 0 }, () => Svc.RegenerateHourAsync(w.Id, at, seed));
                    break;
                default: await Edit(w, false); break;
            }
        }
        for (int i = 0; i < ticks; i++)
        {
            await Tick(r.Pick(8, 15, 20, 35, 50));
            if (r.One(3)) await Edit(r.Of(stations), false);
            if (r.One(4)) await Free(r.Of(stations));
            if (r.One(6)) await Voice(r.Of(stations));
            if (r.One(6)) await Bulk(r.Of(stations));
        }
    }
}
