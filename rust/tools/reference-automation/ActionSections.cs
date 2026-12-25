using System.Globalization;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;
using static Common;

internal static class ActionSections
{
    private static EventSchedule Schedule(Rng r)
    {
        var kind = r.Pick(ScheduleKind.Once, ScheduleKind.Daily, ScheduleKind.Daily, ScheduleKind.Weekly);
        var near = PureSections.Around(r);
        DateTime? once = r.One(6) ? null : DateTime.SpecifyKind(near.AddHours(r.Range(-2, 12)), DateTimeKind.Unspecified);
        int days = r.One(4) ? 0 : r.Below(128);
        int hours = r.One(3) ? 0 : r.Pick(1 << 2, 1 << 1 | 1 << 3, r.Below(1 << 24));
        string minutes = r.Pick("0", "", "15,45", " 30 ; 5", "59 0 59", r.One(5) ? "60" : "2", "+7");
        int second = r.Pick(0, 0, 30, 75, -3);
        DateOnly? from = r.One(3) ? DateOnly.FromDateTime(near).AddDays(r.Range(-3, 9)) : null;
        DateOnly? to = r.One(3) ? DateOnly.FromDateTime(near).AddDays(r.Range(-3, 9)) : null;
        return new EventSchedule(kind, once, days, hours, minutes, second, from, to, r.Pick(0, 60, -5));
    }

    private static string Try(Func<string> f)
    {
        try { return f(); }
        catch (Exception ex) when (ex is FormatException or OverflowException or ArgumentException) { return "ERREUR " + ex.Message; }
    }

    public static void Schedules(Lines o)
    {
        var r = new Rng(31);
        var zones = PureSections.Zones();
        for (int i = 0; i < 600; i++)
        {
            var s = Schedule(r);
            var after = PureSections.Around(r);
            var zone = r.Pick(zones);
            o.Raw(Try(() =>
            {
                var next = new List<string>();
                DateTime? at = after;
                for (int k = 0; k < 4 && at is { } a; k++) { at = s.NextNominalUtc(a, zone); next.Add(T(at)); }
                return string.Join(' ', next) + " " + T(at is { } n ? s.FireTimeUtc(n) : null);
            }) + " | " + Try(s.Describe));
        }
    }

    public static void Masks(Lines o)
    {
        foreach (var text in new[] { "all", "ALL", "", " ", "6-9,12,18", "0", "23", "24", "9-6", "a", " 5 , 7 - 8", "1-", "-1", "1-2-3", "+4", "99999999999", ",", "6-9,,1" })
            o.Raw($"heures {text} -> {Try(() => EventSchedule.ParseHoursMask(text).ToString(CultureInfo.InvariantCulture))}");
        foreach (var text in new[] { "all", "", "lun,mar", "MON, tue", "0,6", "we", "weekend", "semaine", "weekdays,dim", "7", "lundi", "LUN", "é" })
            o.Raw($"jours {text} -> {Try(() => EventSchedule.ParseDaysMask(text).ToString(CultureInfo.InvariantCulture))}");
    }

    private static readonly string[] Handwritten =
    [
        "InsertMedia id=12 position=Next timing=Hard; PlayNext; SetMode mode=Auto", "insertmedia FILE=\"/m/a b.wav\" offset=-5\nSTOP fade=0", "", " ; ;", "PlayNext x", "PlayNext =1", "PlayNext a=b=c",
        "InsertMedia", "InsertMedia id=", "InsertMedia id=x", "InsertMedia id=99999999999999999999", "InsertMedia id=1 offset=99999999999", "InsertMedia id=1 offset=1.5", "InsertMedia id=\" 7 \"",
        "InsertMedia id=1 position=2", "InsertMedia id=1 position=77", "InsertMedia id=1 position=bas", "InsertMedia id=1 timing=soft,hard", "InsertMedia id=1 timing=\"Hard, Soft\"", "InsertMedia id=1 timing=-1",
        "InsertFromSource category=3 count=2", "InsertFromSource folder=3 count=0", "InsertFromSource count=51", "InsertList list=H15", "InsertList name=\"H 45\" timing=Hard offset=2700", "InsertList",
        "InsertHook", "InsertHook count=11", "InsertHook count=5", "Fade", "Fade seconds=2.5", "Fade seconds=1e3", "Fade seconds=\"1,5\"", "Fade seconds=NaN", "Fade seconds=Infinity", "Fade seconds=-0",
        "Fade seconds=0.1", "Fade seconds=1e400", "Fade seconds=.5", "Fade seconds=5.", "Fade seconds=(1)", "Fade seconds=+1", "Fade seconds=1e-7", "Fade seconds=123456789012345678", "Stop", "Stop fade=TRUE", "Stop fade=oui",
        "SetMode", "SetMode mode=live", "SetMode mode=1", "SetMode mode=vide", "TriggerCart", "TriggerCart index=3", "TriggerCart page=\"P 1\" index=0", "StopCarts fade=false", "Log", "Log message=\"a; b\" level=Error",
        "Log message=\"non fermé", "Log message=\"\"", "Log message=\"a\tb\"", "RunList", "RunList name=X", "Danse", "\"PlayNext\"", "RunList name=\"é \u2028\"", "Log message=<&'>", "SkipNext;Resume", "PlayNext\r\nStop",
    ];

    private static readonly string[] Xmls =
    [
        "<ActionList version=\"1\" name=\"A\"><PlayNext/></ActionList>", "<ActionList/>", "<ActionList version=\"2\"/>", "<ActionList version=\"x\"/>", "<Autre/>", "<ActionList><Danse/></ActionList>",
        "<ActionList version=\" 1 \"><InsertMedia mediaItemId=\"5\" timing=\"hard\" offsetSeconds=\"3\"/></ActionList>", "<ActionList><stop fade=\"False\"/><STOP/></ActionList>", "", "<ActionList>", "<ActionList><Fade seconds=\"2,5\"/></ActionList>",
        "<?xml version=\"1.0\"?><!-- c --><ActionList name=\"&lt;é&#10;&gt;\"><Log message=\"a&quot;b\"><X/></Log>texte</ActionList>", "<a:ActionList xmlns:a=\"u\"><a:PlayNext/></a:ActionList>",
        "<ActionList name=\"\"><RunList Name=\"x\"/></ActionList>", "<ActionList><InsertMedia id=\"1\" file=\"\"/><InsertMedia filePath=\"a  b&#9;c\"/></ActionList>",
    ];

    /// <summary>Erreur de l'analyseur XML : le texte vient de la bibliothèque, seul le refus compte.</summary>
    private static string TryXml(Func<string> f)
    {
        try { return Try(f); }
        catch (System.Xml.XmlException) { return "ERREUR XML"; }
    }

    private static string Value(Rng r) => r.Pick("1", "12", "0", "-3", "x", "true", "\"a b\"", "Next", "Top", "Hard", "2.5", "", "Auto", "50");

    private static string Statement(Rng r)
    {
        var parts = new List<string> { r.Pick("InsertMedia", "InsertFromSource", "InsertList", "InsertHook", "Fade", "Stop", "SetMode", "TriggerCart", "StopCarts", "Log", "RunList", "PlayNext", "resume") };
        int n = r.Below(5);
        for (int i = 0; i < n; i++)
            parts.Add(r.Pick("id", "mediaItemId", "file", "filePath", "position", "timing", "offset", "offsetSeconds", "count", "category", "folder", "list", "name", "seconds", "fade", "mode", "page", "index", "level", "message") + "=" + Value(r));
        return string.Join(r.One(9) ? "  " : " ", parts);
    }

    public static void Texts(Lines o)
    {
        var r = new Rng(32);
        var texts = Handwritten.Concat(Enumerable.Range(0, 900).Select(_ => string.Join(r.Pick(";", " ; ", "\n"), Enumerable.Range(0, r.Range(1, 2)).Select(_ => Statement(r)))));
        foreach (var text in texts)
        {
            o.Raw($"texte\t{Lines.Esc(text)}\t{Lines.Esc(Try(() =>
            {
                var list = ActionList.ParseText(text, "n&<\"é\n");
                string xml = list.ToXml();
                return list.ToText() + "\t" + xml + "\t" + (ActionList.FromXml(xml).ToXml() == xml ? "=" : "autre") + "\t" + list;
            }))}");
        }
        foreach (var xml in Xmls)
            o.Raw($"xml\t{Lines.Esc(xml)}\t{Lines.Esc(TryXml(() => { var l = ActionList.FromXml(xml); return l.ToXml() + "\t" + l.ToText() + "\t" + (l.Name ?? "-"); }))}");
    }

    private sealed class Host(Lines o) : IActionHost
    {
        private static string F(DateTime? t) => T(t);
        private void Say(string what) { o.Raw("    " + what); if (what.Contains("panne")) throw new InvalidOperationException("panne simulée"); }
        public Task InsertMediaAsync(long? id, string? path, InsertPosition p, EntryTiming t, DateTime? at, CancellationToken ct) { Say($"media {N(id)} {path ?? "-"} {p} {t} {F(at)}"); return Task.CompletedTask; }
        public Task<int> InsertFromSourceAsync(int? c, int? f, int n, InsertPosition p, EntryTiming t, DateTime? at, CancellationToken ct) { Say($"source {N(c)} {N(f)} {n} {p} {t} {F(at)}"); return Task.FromResult(n / 2); }
        public Task<int> InsertListAsync(string l, InsertPosition p, EntryTiming t, DateTime? at, DateTime nominal, CancellationToken ct) { Say($"liste {l} {p} {t} {F(at)} {F(nominal)}"); return Task.FromResult(l.Length > 2 ? 0 : 3); }
        public void PlayNext() => Say("next");
        public void Fade(TimeSpan? fade) => Say($"fade {N(fade?.Ticks)}");
        public void Stop(bool fade) => Say($"stop {fade}");
        public void SkipNext() => Say("skip");
        public void Resume() => Say("resume");
        public void SetMode(PlayoutMode mode) => Say($"mode {mode}");
        public void TriggerCart(string? page, int index) => Say($"cart {page ?? "-"} {index}");
        public void StopCarts(bool fade) => Say($"carts {fade}");
        public void Log(string level, string message) => Say($"log {level} {message}");
    }

    private static readonly string[] Lists =
    [
        "PlayNext", "InsertMedia id=7 timing=Hard; PlayNext", "InsertMedia id=7 offset=30 timing=Soft; Log message=panne; Fade seconds=1.5", "InsertFromSource category=3 count=4", "InsertList list=H1 timing=Hard",
        "InsertList list=H45", "InsertHook count=4 position=Top", "RunList name=a", "RunList name=B; Stop", "RunList name=inconnue; Resume", "TriggerCart index=2; StopCarts fade=false; SetMode mode=Live", "Log",
        "RunList name=a; RunList name=A",
    ];

    /// <summary>Le moteur d'actions sur une horloge manuelle : événements dus, ratés, rechargés ; liaisons ; listes imbriquées.</summary>
    public static void Scheduler(Lines o)
    {
        var r = new Rng(33);
        var zones = PureSections.Zones();
        ActionList L(Rng rng, string? name) => ActionList.ParseText(rng.Pick(Lists), name);
        for (int i = 0; i < 80; i++)
        {
            var clock = new ManualClock(PureSections.Around(r));
            using var engine = new ActionEngine(new Host(o), clock, r.Pick(zones));
            o.Raw($"moteur {T(clock.UtcNow)}");
            engine.Incident += x => o.Raw($"    incident {x.Kind} {x.Message} {T(x.AtUtc)}");
            engine.EventFired += (e, at) => o.Raw($"    tir {e.Name} {T(at)}");
            engine.Executed += x => o.Raw($"    fait {x.ListName ?? "-"} {x.Context.Trigger} {x.Context.Key} {T(x.Context.FiredUtc)} {T(x.Context.NominalUtc)} {x.Context.SourceName ?? "-"} {x.Executed} {string.Join(" / ", x.Errors)}");
            engine.SetLists(new[] { L(r, "A"), L(r, "b"), L(r, "a"), L(r, null) });
            var bindings = new List<TriggerBinding>();
            for (int k = 0; k < 4; k++)
                bindings.Add(new TriggerBinding { Id = k, Kind = r.Pick(TriggerKind.Button, TriggerKind.Gpio), Key = r.Pick("*", "F1", "f2"), Name = r.One(2) ? null : "liaison", IsEnabled = !r.One(5), Actions = L(r, r.One(2) ? null : "l" + k) });
            engine.SetBindings(bindings);
            var events = new List<ScheduledEvent>();
            for (int k = 0; k < 4; k++)
            {
                var schedule = Schedule(r);
                if (schedule.Minutes == "60") schedule = schedule with { Minutes = "3" };
                events.Add(new ScheduledEvent { Id = k + 1, Name = "e" + k, IsEnabled = !r.One(6), Schedule = schedule, Actions = L(r, "e" + k) });
            }
            engine.SetEvents(events);
            for (int k = 0; k < 12; k++)
            {
                clock.Set(clock.UtcNow.AddSeconds(r.Pick(1, 30, 59, 61, 600, 1800, 3600, 7300)));
                switch (r.Below(8))
                {
                    case 0: engine.SetEvents(events); break;
                    case 1:
                    {
                        string key = r.Pick("F1", "F2", "x");
                        o.Raw($"  liaison {engine.TriggerAsync(TriggerKind.Button, key).GetAwaiter().GetResult().Count}");
                        break;
                    }
                    case 2:
                    {
                        string name = r.Pick("E1", "e9");
                        o.Raw($"  main {(engine.FireEventAsync(name).GetAwaiter().GetResult() is { } x ? N(x.Executed) : "-")}");
                        break;
                    }
                }
                o.Raw($"  {T(clock.UtcNow)} {engine.TickAsync().GetAwaiter().GetResult()} {string.Join(' ', engine.Upcoming().Select(u => $"{u.Event.Id}:{T(u.NextNominalUtc)}:{T(u.FireUtc)}"))}");
            }
        }
    }
}
