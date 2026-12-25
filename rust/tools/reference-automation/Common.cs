using System.Globalization;
using Radio.Automation;
using Radio.Contracts;

/// <summary>Lignes de playlist tirées au sort et leur écriture en texte. L'ordre des tirages fait partie de la référence.</summary>
internal static class Common
{
    public static readonly DateTime T0 = new(2026, 10, 1, 14, 0, 0, DateTimeKind.Utc);
    private static readonly string[] Titles = ["Été indien", "Titre 🎵 long", "A", "« Citation »", "News 12h"];

    public static DateTime Ms(this DateTime t, long ms) => t.AddTicks(ms * TimeSpan.TicksPerMillisecond);
    public static DateTime Near(Rng r, DateTime now) => now.Ms(r.Range(-900_000, 5_400_000));
    public static int? Maybe(Rng r, int oneIn, int from, int to) => r.One(oneIn) ? r.Range(from, to) : null;

    public static CuePointsDto Cues(Rng r, int dur)
    {
        int cueIn = r.One(3) ? r.Range(0, 3000) : 0;
        int? cueOut = r.One(2) ? r.Range(dur / 2, dur + 1000) : null;
        int? intro = Maybe(r, 3, 0, 20_000);
        int? outro = Maybe(r, 4, 0, dur + 1);
        int? segue = r.One(2) ? r.Range(dur / 2, dur + 500) : null;
        int? fadeIn = Maybe(r, 5, -5, 40_000);
        int? fadeOut = Maybe(r, 4, -5, 40_000);
        float gain = r.Range(-40, 40) / 4f;
        int? loopIn = Maybe(r, 5, 0, 2000);
        int? loopOut = Maybe(r, 5, 0, 8000);
        int? anchor = Maybe(r, 5, 0, 4000);
        return new CuePointsDto(cueIn, cueOut, intro, outro, segue, fadeIn, fadeOut, gain, LoopInMs: loopIn, LoopOutMs: loopOut, AnchorMs: anchor);
    }

    public static ItemKind Kind(Rng r) => r.Pick(ItemKind.Music, ItemKind.Music, ItemKind.Music, ItemKind.Music, ItemKind.Jingle, ItemKind.Ad, ItemKind.News, ItemKind.Voicetrack,
        ItemKind.Bed, ItemKind.Command, ItemKind.Stream, ItemKind.Hook);

    public static PlaylistEntry Entry(Rng r, long id, DateTime now, EntryStatus status)
    {
        var kind = Kind(r);
        int n = r.Below(1000);
        string title = r.Pick(Titles) + " " + n.ToString(CultureInfo.InvariantCulture);
        int dur = r.One(12) ? 0 : r.Range(300, 400_000);
        string path = kind switch
        {
            ItemKind.Command => "command:PlayNext",
            ItemKind.Hook => "hook:" + r.Range(0, 12).ToString(CultureInfo.InvariantCulture),
            ItemKind.Stream => "http://flux/" + n.ToString(CultureInfo.InvariantCulture),
            _ => "/m/" + n.ToString(CultureInfo.InvariantCulture) + ".wav",
        };
        var cues = Cues(r, dur);
        var timing = r.Pick(EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Normal, EntryTiming.Hard, EntryTiming.Hard, EntryTiming.Soft);
        DateTime? due = r.One(timing == EntryTiming.Normal ? 20 : 1) ? Near(r, now) : null;
        if (timing != EntryTiming.Normal && r.One(15)) due = null;
        int fade = r.Range(0, 4) * 1000;
        var origin = (EntryOrigin)r.Below(4);
        DateTime? hour = r.One(2) ? T0.AddHours(r.Range(-1, 2)) : null;
        string? screen = r.One(4) ? r.Pick("Écran pub H15", "Écran pub H45") : null;
        DateTime? scheduled = r.One(2) ? Near(r, now) : null;
        DateTime? started = r.One(3) ? Near(r, now) : null;
        DateTime? ended = r.One(3) ? Near(r, now) : null;
        string? note = r.One(4) ? r.Pick("log", "", "à la main") : null;
        return new PlaylistEntry
        {
            Id = id, Kind = kind, Title = title, Artist = "artiste", FilePath = path, DurationMs = dur, Cues = cues, Timing = timing, FixedTimeUtc = due, FadeOutMs = fade, Status = status,
            Origin = origin, LogHourUtc = hour, Screen = screen, ScheduledAtUtc = scheduled, StartedAtUtc = started, EndedAtUtc = ended, Note = note,
        };
    }

    public static EntryStatus Done(Rng r) => r.Pick(EntryStatus.Played, EntryStatus.Played, EntryStatus.Skipped, EntryStatus.Error);

    /// <summary>Une playlist : lignes passées, parfois une à l'antenne, lignes à venir ; une fois sur six, des états en désordre.</summary>
    public static List<PlaylistEntry> List(Rng r, DateTime now)
    {
        var list = new List<PlaylistEntry>();
        bool messy = r.One(6);
        int done = r.Below(4), pending = r.Below(9);
        bool playing = !r.One(3);
        for (int i = 0; i < done; i++) list.Add(Entry(r, list.Count + 1, now, Done(r)));
        if (playing) list.Add(Entry(r, list.Count + 1, now, EntryStatus.Playing));
        for (int i = 0; i < pending; i++)
        {
            var status = messy ? (EntryStatus)r.Below(6) : i == 0 && r.One(2) ? EntryStatus.Loaded : EntryStatus.Queued;
            list.Add(Entry(r, list.Count + 1, now, status));
        }
        return list;
    }

    public static string T(DateTime? t) => t is { } v ? v.Ticks.ToString(CultureInfo.InvariantCulture) : "-";
    public static string N(long? v) => v is { } n ? n.ToString(CultureInfo.InvariantCulture) : "-";
    public static string Txt(CuePointsDto c) => string.Join(',', N(c.CueInMs), N(c.CueOutMs), N(c.IntroEndMs), N(c.OutroStartMs), N(c.SegueMs), N(c.FadeInMs), N(c.FadeOutMs),
        N((long)(c.GainDb * 100)), N(c.LoopInMs), N(c.LoopOutMs), N(c.AnchorMs));
    public static string Txt(PlaylistEntry e) => string.Join('|', N(e.Id), N((int)e.Kind), e.Title, e.FilePath, N(e.DurationMs), Txt(e.Cues), N((int)e.Timing), T(e.FixedTimeUtc), N(e.FadeOutMs),
        N((int)e.Status), N((int)e.Origin), T(e.LogHourUtc), e.Screen ?? "-", T(e.ScheduledAtUtc), T(e.StartedAtUtc), T(e.EndedAtUtc), e.Note ?? "-");
    public static string Ids(IEnumerable<PlaylistEntry> list) => string.Join(' ', list.Select(e => $"{e.Id}:{(int)e.Status}"));
}
