using System.Globalization;
using Radio.Audio;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;
using static Common;

internal static class PureSections
{
    private static string Txt(MixTransition m) => string.Join(',', m.PrevCueInMs, m.PrevCueOutMs, m.PrevSegueMs, m.PrevFadeOutMs, m.PrevDurationMs, m.NextCueInMs, N(m.NextCueOutMs),
        m.NextFadeInMs, m.NextDurationMs, m.OverlapMs, m.PrevAirLengthMs, m.FadeEndsBeforeCueOut ? 1 : 0, m.PreviewStartMs()) + " " + m.Describe() + " " + string.Join(" / ", m.Validate());

    public static void Mix(Lines o)
    {
        var r = new Rng(11);
        for (int i = 0; i < 400; i++)
        {
            int d1 = r.Range(0, 60_000), d2 = r.Range(0, 60_000);
            var prev = Cues(r, d1);
            var next = Cues(r, d2);
            var m = MixTransition.From(prev, d1, r.Range(-10, 35_000), next, d2);
            o.Raw(Txt(m));
            for (int k = 0; k < 3; k++)
            {
                int op = r.Below(8), ms = r.Range(-5000, 65_000);
                // Un cue-out avant le cue-in fait échouer Math.Clamp : pas un réglage que le mixeur permet.
                if (op == 0 && m.PrevCueInMs > m.PrevCueOutMs || op == 6 && m.PrevCueInMs > m.PrevCueOutMs) op = 2;
                m = op switch
                {
                    0 => m.WithSegue(ms), 1 => m.WithPrevCueOut(ms), 2 => m.WithPrevFadeOut(ms), 3 => m.WithPrevFadeEnd(ms), 4 => m.WithNextCueIn(ms), 5 => m.WithNextFadeIn(ms),
                    6 => m.Shift(ms / 10), _ => m.WithNextFadeEnd(ms),
                };
            }
            o.Raw(Txt(m));
            o.Raw(Common.Txt(m.ApplyToPrevious(prev)) + " " + Common.Txt(m.ApplyToNext(next)));
        }
    }

    public static void AirTimes(Lines o)
    {
        var r = new Rng(12);
        for (int i = 0; i < 300; i++)
        {
            var e = Entry(r, 1, T0, EntryStatus.Queued);
            var next = Entry(r, 2, T0, EntryStatus.Queued);
            long at = r.Range(0, 100_000), len = r.Range(0, 100_000);
            long? due = r.One(3) ? null : r.Range(0, 200_000);
            var start = Near(r, T0);
            o.Raw(string.Join(' ', AirTime.NextStartMs(e.Cues, e.DurationMs), AirTime.LineMs(e.Kind, e.FilePath, e.Cues, e.DurationMs), AirTime.NextStartAt(at, len, next.Timing, due),
                T(AirTime.NextStartAt(start, TimeSpan.FromMilliseconds(len), next.Timing, next.FixedTimeUtc)), AirTime.Effective(e, start, next).Ticks, AirTime.Effective(e, start, null).Ticks,
                e.AirLength.Ticks, e.FullLength.Ticks, e.AnchorOffset.Ticks, T(e.HardStartUtc), N(e.IntroMs), e.HasLoop ? 1 : 0, e.IsCommand ? 1 : 0, e.IsStream ? 1 : 0,
                e.IsHookPlaceholder ? 1 : 0, e.HookCount) + " " + e);
        }
        foreach (var kind in new[] { "PlayNext", "Fade", "Stop", "StopEntry", "FadeEntry", "Pause", "Unpause", "Resume", "PlayNow", "SetMode", "playnext", "", null })
            o.Raw($"{kind ?? "-"} {string.Join(' ', Enum.GetValues<PlayoutMode>().Select(m => AutoTransportLock.Blocks(m, kind) ? 1 : 0))}");
        o.Raw(AutoTransportLock.Refusal);
        foreach (var path in new[] { "http://a", "HTTPS://a", "icecast://x", "srt://x", "rtmp://x", "rtsp://x", "udp://x", "ftp://x", "/m/http://", "", "command:x", "hook:3", "hook:", "hook:x", "hook: 4", "hook:99", "hook:-2" })
        {
            var e = new PlaylistEntry { FilePath = path };
            o.Raw($"{path} {(e.IsStream ? 1 : 0)} {(e.IsCommand ? 1 : 0)} {e.HookCount} {e.CommandText}");
        }
    }

    public static void Backtimings(Lines o)
    {
        var r = new Rng(13);
        var paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
        for (int i = 0; i < 250; i++)
        {
            var list = List(r, T0);
            TimeSpan? remaining = r.One(4) ? null : TimeSpan.FromMilliseconds(r.Range(0, 300_000));
            var options = new BacktimingOptions(TimeSpan.FromMilliseconds(r.Pick(0, 1000, 30_000)), TimeSpan.FromMilliseconds(r.Pick(0, 500, 10_000)), r.One(2) ? paris : TimeZoneInfo.Utc);
            var res = Backtiming.Compute(list, T0, remaining, options);
            o.Raw($"{res.OffsetFromSchedule.Ticks} {T(res.EndOfPlaylistUtc)} {string.Join(' ', list.Select(e => T(e.ScheduledAtUtc)))}");
            foreach (var c in res.Conflicts) o.Raw($"  {(int)c.Kind} {c.EntryId} {c.Amount.Ticks} {c.Message}");
        }
    }

    public static void Retentions(Lines o)
    {
        var r = new Rng(14);
        TimeZoneInfo[] zones = Zones();
        for (int i = 0; i < 150; i++)
        {
            var now = Around(r);
            var zone = r.Pick(zones);
            var p = new Playlist();
            var lines = List(r, now);
            p.Mutate(list => list.AddRange(lines));
            int max = r.Pick(0, 1, 2, 40);
            var hour = PlaylistRetention.HourStartUtc(now, zone);
            int removed = PlaylistRetention.Apply(p, now, zone, max);
            o.Raw($"{T(hour)} {removed} {p.Version} {Ids(p.Snapshot())}");
        }
    }

    public static TimeZoneInfo[] Zones() => new[] { "Europe/Paris", "America/New_York", "Australia/Lord_Howe", "Asia/Kolkata", "UTC" }.Select(TimeZoneInfo.FindSystemTimeZoneById).ToArray();

    /// <summary>Un instant proche d'un changement d'heure (Europe, États-Unis, Lord Howe), ou au milieu de l'année.</summary>
    public static DateTime Around(Rng r)
    {
        var at = r.Pick(new DateTime(2026, 3, 29, 1, 0, 0, DateTimeKind.Utc), new DateTime(2026, 10, 25, 1, 0, 0, DateTimeKind.Utc), new DateTime(2026, 3, 8, 7, 0, 0, DateTimeKind.Utc),
            new DateTime(2026, 11, 1, 6, 0, 0, DateTimeKind.Utc), new DateTime(2026, 10, 3, 15, 30, 0, DateTimeKind.Utc), new DateTime(2026, 4, 4, 15, 0, 0, DateTimeKind.Utc), T0);
        return at.AddSeconds(r.Range(-100_000, 40_000));
    }

    private static string Txt(PlaylistEditVerdict v) => $"{v.Index} {v.Snapped ?? "-"} {v.Moved ?? "-"} {v.Refusal ?? "-"}";

    public static void EditRules(Lines o)
    {
        var r = new Rng(15);
        for (int i = 0; i < 250; i++)
        {
            var lines = List(r, T0);
            var p = new Playlist();
            p.Mutate(list => list.AddRange(lines));
            // une fois sur deux, les heures sont resserrées autour de maintenant : c'est là que les gardes jouent
            if (r.One(2)) foreach (var e in lines) if (e.FixedTimeUtc is not null) e.FixedTimeUtc = T0.Ms(r.Range(-5000, 90_000));
            TimeSpan? remaining = r.One(4) ? null : TimeSpan.FromMilliseconds(r.Pick(0, r.Range(0, 60_000)));
            bool auto = !r.One(3), hard = !r.One(3);
            Func<long, bool>? committed = r.One(3) ? id => id % 5 == 0 : null;
            var ctx = new PlaylistEditContext(T0, remaining, auto, hard, committed);
            int n = lines.Count;
            for (int k = 0; k < 6; k++)
            {
                long id = r.Range(1, n + 1);
                var edit = (PlaylistEdit)r.Below(4);
                int to = r.Range(-1, n + 1);
                o.Raw($"{id} {(int)edit} {to} {Txt(PlaylistEditRules.Evaluate(lines, id, edit, ctx, to))}");
                o.Raw($"{to} {Txt(PlaylistEditRules.EvaluateInsert(lines, to, ctx))} {PlaylistEditRules.BoundInsertRefusal(lines, to, ctx) ?? "-"}");
            }
            long target = r.Range(1, n + 1);
            var gesture = (PlaylistEdit)r.Below(4);
            int where = r.Range(0, n + 1);
            o.Raw($"{Txt(PlaylistEditRules.Apply(p, target, gesture, ctx, where))} {p.Version} {Ids(p.Snapshot())}");
            int slot = r.Range(0, n + 1);
            var (verdict, inserted) = PlaylistEditRules.ApplyInsert(p, new PlaylistEntry { Id = 100, Title = "ajout" }, _ => slot, ctx);
            o.Raw($"{Txt(verdict)} {inserted.Id} {p.Version} {Ids(p.Snapshot())}");
        }
    }

    public static void Playlists(Lines o)
    {
        var r = new Rng(16);
        for (int i = 0; i < 25; i++)
        {
            var p = new Playlist();
            int changed = 0;
            p.Changed += () => changed++;
            for (int k = 0; k < 50; k++)
            {
                int op = r.Below(17);
                long id = r.Range(1, 40);
                int at = r.Range(0, 20);
                string res = op switch
                {
                    0 or 1 => N(p.Append(New(r)).Id),
                    2 => N(p.Insert(at, New(r)).Id),
                    3 => N(p.InsertBefore(id, New(r))?.Id),
                    4 => Hour(p, r, next: false),
                    5 => Hour(p, r, next: true),
                    6 => B(p.Remove(id)),
                    7 or 8 => B(p.Move(id, at)),
                    9 => N(p.Recycle(id)?.Id),
                    10 => B(p.UpdateCues(id, Cues(r, 100_000), r.One(2) ? at * 100 : null)),
                    11 => B(p.SetOverlay(id, r.One(3) ? null : new VoiceOverlayDto(null, "/v.wav", "voix", 5000, 100, 4000, r.Range(-10, 50_000), r.Range(-300, 10) / 4.0, r.Range(-10, 9000), 300, 1.5))),
                    12 => B(p.MakeNext(id)),
                    13 => r.One(4) ? N(p.ClearPending()) : N(p.RemovePending(e => e.Id % 4 == 0)),
                    14 => N(p.RemovePlayed(e => e.Id % 3 == 0)),
                    15 => Ids(p.AppendRange(new[] { New(r), New(r) })),
                    _ => Advance(p, r),
                };
                o.Raw($"{op} {id} {at} -> {res} | {p.Version} {changed} | {Ids(p.Snapshot())}");
            }
            foreach (var e in p.Snapshot()) o.Raw("  " + Common.Txt(e) + "|" + (e.Overlay is { } v ? Txt(v) : "-"));
        }
    }

    private static string B(bool b) => b ? "oui" : "non";
    private static PlaylistEntry New(Rng r) => Entry(r, 0, T0, EntryStatus.Queued);
    private static string Hour(Playlist p, Rng r, bool next)
    {
        var hour = T0.AddHours(r.Range(0, 2));
        var lines = Enumerable.Range(0, r.Below(4)).Select(_ => New(r)).ToList();
        return Ids(next ? p.InsertHourNext(hour, lines) : p.InsertHour(hour, lines));
    }
    /// <summary>L'antenne avance : la ligne en cours est finie, la suivante part.</summary>
    private static string Advance(Playlist p, Rng r)
    {
        var done = Done(r);
        p.Mutate(list =>
        {
            foreach (var e in list) if (e.Status == EntryStatus.Playing) e.Status = done;
            if (list.FirstOrDefault(e => e.IsPending) is { } first) first.Status = EntryStatus.Playing;
        });
        return "avance";
    }

    public static string Txt(VoiceOverlayDto v) => string.Join(',', N(v.MediaItemId), v.FilePath, v.Title, v.DurationMs, v.CueInMs, v.CueOutMs, v.OffsetMs, D(v.DuckDb), v.DuckDownMs, v.DuckUpMs, D(v.GainDb));
    public static string D(double d) => d.ToString("0.000", CultureInfo.InvariantCulture);

    public static void Voice(Lines o)
    {
        var r = new Rng(17);
        for (int i = 0; i < 120; i++)
        {
            var a = Entry(r, 1, T0, EntryStatus.Queued);
            var b = Entry(r, 2, T0, EntryStatus.Queued);
            bool withPrev = !r.One(4), withNext = !withPrev || !r.One(4);
            var prev = withPrev ? a : null;
            var next = withNext ? b : null;
            int dur = r.Pick(r.Range(0, 700), r.Range(0, 90_000));
            var rec = new RecordingResult("/v/prise.wav", dur, r.Range(-10, 9000), r.Range(-10, 3000), -6, AudioFormat.Studio48);
            VoiceTrackTimeline Timeline() => new(r.One(4) ? null : r.Range(0, 200_000), r.One(4) ? null : r.Range(-100, 60_000), dur);
            var options = new VoiceTrackOptions(r.Range(0, 9000), r.Range(-10, 500), r.Range(-10, 500), r.Pick(45_000, 1000), r.Range(-10, 5000));
            var plan = VoiceTrackPlanner.Build(prev, next, rec, Timeline(), options);
            Plan(o, plan, prev);
            plan = VoiceTrackPlanner.Revise(plan, prev, next, Timeline(), options);
            plan = VoiceTrackPlanner.WithSound(plan, r.Range(-100, 100) / 4.0, r.One(3) ? null : new VoiceDuckDto(r.Range(-300, 10) / 4.0, r.Range(-10, 9000), r.Range(-10, 9000)));
            Plan(o, plan, prev);
            o.Raw("  " + (plan.VoiceTrack.Duck is { } k ? $"{D(k.DuckDb)} {k.DownMs} {k.UpMs}" : "-"));

            var sound = new VoiceOverlaySound(r.Range(-300, 10) / 4.0, r.Range(-10, 9000), r.Range(-10, 9000), r.Range(-100, 100) / 4.0);
            var over = r.One(3)
                ? VoiceOverlayPlanner.FromFile(a, "/v/import.wav", dur, r.Range(-100, 300_000), sound, r.Pick(null, "", " Météo ", new string('é', 200)))
                : VoiceOverlayPlanner.Build(a, rec, r.One(3) ? null : r.Range(0, 300_000), r.Range(0, 100_000), sound, options);
            o.Raw($"  {Txt(over.Overlay)} {string.Join(" / ", over.Warnings)}");
            over = VoiceOverlayPlanner.Revise(over, a, r.Range(-100, 300_000));
            var range = VoiceOverlayPlanner.OffsetRange(a);
            o.Raw($"  {Txt(over.Overlay)} {string.Join(" / ", over.Warnings)} {range.Min} {range.Max} {VoiceOverlayPlanner.OverflowMs(over.Overlay, a)}");

            var p = new Playlist();
            a.Status = r.Pick(EntryStatus.Queued, EntryStatus.Loaded, EntryStatus.Playing);
            p.Mutate(l => { l.Add(a); l.Add(b); });
            p.NewId(); p.NewId();
            string placed;
            try { placed = N((r.One(2) ? p.InsertVoiceTrack(1, plan) : p.InsertVoiceTrackBefore(r.Range(1, 3), plan)).Id); }
            catch (InvalidOperationException ex) { placed = ex.Message; }
            o.Raw("  " + placed);
            foreach (var e in p.Snapshot()) o.Raw("    " + Common.Txt(e));
        }
    }

    private static void Plan(Lines o, VoiceTrackPlanResult plan, PlaylistEntry? prev)
    {
        var range = VoiceTrackPlanner.NextStartRange(plan);
        var before = VoiceTrackPlanner.PreviousPositionRange(plan, prev);
        o.Raw($"{Common.Txt(plan.VoiceTrack)} {(plan.PreviousCues is { } c ? Common.Txt(c) : "-")} {range.Min} {range.Max} {(before is { } x ? $"{x.Min} {x.Max}" : "-")} {string.Join(" / ", plan.Warnings)}");
    }
}
