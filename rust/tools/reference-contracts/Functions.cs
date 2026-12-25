using System.Globalization;
using System.Text.Json; using Radio.Contracts;
/// Une ligne par appel : nom, arguments (tableau JSON), resultat (JSON). Rust relit les arguments et doit rendre le meme resultat.
static partial class Gen
{
    static string Str(object? o) => JsonSerializer.Serialize(o, Http);
    static string Fn(string name, object? result, params object?[] args) => $"{name}\t{Str(args)}\t{Str(result)}";
    static readonly string?[] Blank = { null, "", "  ", " Titre ", "Été" };
    static DateTime U(int y, int mo, int d, int h, int mi = 0, int s = 0) => new(y, mo, d, h, mi, s, DateTimeKind.Utc);

    static IEnumerable<string> Functions()
    {
        var r = new Rnd(2026);
        // --- listes
        yield return Fn("ScheduleConflictText.Catalogue", ScheduleConflictText.Catalogue);
        yield return Fn("PermissionCatalog.Categories", PermissionCatalog.Categories);
        yield return Fn("PermissionCatalog.All", PermissionCatalog.All);
        yield return Fn("PermissionCatalog.StationCodes", PermissionCatalog.StationCodes);
        yield return Fn("ThemeManifest.DesignTokens", ThemeManifest.DesignTokens);
        yield return Fn("ThemeManifest.FluentTokens", ThemeManifest.FluentTokens);
        yield return Fn("ThemeManifest.FluentAccents", ThemeManifest.FluentAccents);
        yield return Fn("ThemeManifest.Brushes", ThemeManifest.Brushes);
        yield return Fn("ThemeManifest.All", ThemeManifest.All);
        yield return Fn("ThemeManifest.Proposed", ThemeManifest.Proposed);
        yield return Fn("ThemeManifest.ContrastRules", ThemeManifest.ContrastRules);
        // Le poste fixe la culture française au démarrage : les nombres des messages portent une virgule.
        CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("fr-FR");
        yield return Fn("ThemeGuard.OriginPalette", ThemeGuard.OriginPalette);
        yield return Fn("GridRotation.All", GridRotation.All);
        yield return Fn("WeekMasks.Full", WeekMasks.Full);
        yield return Fn("ContractVersion.Full", ContractVersion.Full);
        yield return Fn("FreeHourOnAirRules.ImminentGuard", FreeHourOnAirRules.ImminentGuard);
        yield return Fn("LoadedHourRegeneration.ImminentGuard", LoadedHourRegeneration.ImminentGuard);
        // --- double authentification, synchro, station
        foreach (int? m in new int?[] { null, 0, -5, 60, 90, 120, 720, 1, 45 }) { yield return Fn("TotpGuide.ReverifyIntro", TotpGuide.ReverifyIntro(m), m); if (m is { } v) yield return Fn("TotpGuide.Every", TotpGuide.Every(v), v); }
        for (int i = -1; i < 4; i++) yield return Fn("TotpGuide.RecoveryLeft", TotpGuide.RecoveryLeft(i), i);
        foreach (var d in new[] { "media", "Media", "", "voice" }) yield return Fn("SyncDomains.IsKnown", SyncDomains.IsKnown(d), d);
        foreach (var d in new[] { double.MaxValue, 0, -3.5, -200, -201, double.MinValue }) yield return Fn("LevelsDto.Clamp", LevelsDto.Clamp(d), d);
        foreach (var (e, h) in new[] { (".mp3", 0), ("opus", 9), (".flac", 23), ("", 7) }) yield return Fn("AircheckConventions.FileName", AircheckConventions.FileName("DEMO", new DateOnly(2026, 9, 3), h, e), "DEMO", new DateOnly(2026, 9, 3), h, e);
        foreach (int d in new[] { -1, 0, 1, 64, 100, 128, 320, 365, 366 }) { yield return Fn("AircheckConventions.IsValidRetention", AircheckConventions.IsValidRetention(d), d); yield return Fn("AircheckConventions.IsValidBitrate", AircheckConventions.IsValidBitrate(d), d); }
        var lockDto = new AirLockDto(1, LockHolderKind.Client, "a", "b", U(2026, 1, 1, 0), false);
        foreach (var t in new[] { U(2026, 1, 1, 0), U(2025, 12, 31, 23), U(2026, 1, 1, 1) }) { yield return Fn("AirLockDto.IsHeldAt", lockDto.IsHeldAt(t), lockDto, t); yield return Fn("AirLockDto.IsHeldAt", AirLockDto.Free(4).IsHeldAt(t), AirLockDto.Free(4), t); }
        yield return Fn("AirLockDto.Free", AirLockDto.Free(4), 4);
        yield return Fn("ManualCuesDto.Empty", ManualCuesDto.Empty);
        // --- marqueurs
        foreach (int? a in new int?[] { null, 5 }) foreach (bool? b in new bool?[] { null, true, false }) { foreach (int? c in new int?[] { null, 9 }) yield return Fn("CueNoneRules.Resolve", CueNoneRules.Resolve(a, b, c), a, b, c); foreach (bool s in new[] { true, false }) yield return Fn("CueNoneRules.Merge", CueNoneRules.Merge(a, b, s), a, b, s); }
        for (int i = 0; i < 200; i++)
        {
            int? O() => r.Next(3) == 0 ? r.Next(9) == 0 ? -r.Next(50) : r.Next(22) == 0 ? 31_000 : r.Next(1300) : null;
            int len = r.Next(6) == 0 ? 0 : 800 + r.Next(500);
            var c = new CuePointsDto(r.Next(8) == 0 ? -4 : r.Next(4) * 90, O(), O(), O(), O(), O(), O(), Floats[r.Next(Floats.Length)] * (r.Next(8) == 0 ? 20 : 1), O(), O(), O(), O(), O(), O(), O(), O());
            var m = new ManualCuesDto(O(), O(), O(), O(), O(), O(), O(), r.Next(2) == 0 ? Doubles[r.Next(Doubles.Length)] : null, O(), O(), O(), O(), O(), O(), O(), O(), r.Next(3) == 0 ? r.Next(2) == 0 : null, r.Next(3) == 0 ? true : null, r.Next(3) == 0 ? true : null);
            yield return Fn("CueRules.Validate", CueRules.Validate(c, len), c, len);
            yield return Fn("CueRules.IntroPointsFromCueIn", CueRules.IntroPointsFromCueIn(c), c);
            yield return Fn("CueRules.AnchorOffsetMs", CueRules.AnchorOffsetMs(c), c);
            if (i < 80) yield return Fn("CueRules.Effective", CueRules.Effective(c, m, len), c, m, len);
        }
        // --- mediatheque
        yield return Fn("VirtualFolderMoveRules.IntoItself", VirtualFolderMoveRules.IntoItself("Été"), "Été");
        var parents = new int?[] { null, null, 1, 2, 3, 6, 5, 4 }; // 5 et 6 se citent l'un l'autre
        for (int f = 1; f < 8; f++) foreach (int? p in new int?[] { null, 1, 4, 5, 7 }) yield return Fn("VirtualFolderMoveRules.IsInsideItself", VirtualFolderMoveRules.IsInsideItself(f, p, x => parents[x]), f, p, parents);
        foreach (ItemKind a in Enum.GetValues<ItemKind>()) foreach (ItemKind b in Enum.GetValues<ItemKind>()) { yield return Fn("MediaMoveRules.KindAfterMove", MediaMoveRules.KindAfterMove(a, b), a, b); yield return Fn("MediaCategoryRules.CanAlsoBelong", MediaCategoryRules.CanAlsoBelong(a, b), a, b); }
        MediaCategoryRefusalDto[] cr = { new(1, "A — T", "refus."), new(2, "B", "autre.") };
        foreach (int c in new[] { 0, 1, 3 }) foreach (int u in new[] { 0, 1, 2 }) foreach (bool rem in new[] { false, true }) foreach (var l in new[] { null, "A — T" }) { var d = new MediaCategoryMembershipResultDto(c, u, 0, cr.Take(r.Next(3)).ToList()); yield return Fn("MediaCategoryRules.Summary", MediaCategoryRules.Summary(d, "Danse", rem, l), d, "Danse", rem, l); }
        foreach (var a in Blank) foreach (var t in Blank) yield return Fn("MediaDeleteRules.Label", MediaDeleteRules.Label(a, t), a, t);
        foreach (int c in new[] { 0, 1, 2 }) foreach (var l in new[] { null, "A — T" }) yield return Fn("MediaDeleteRules.Question", MediaDeleteRules.Question(c, l), c, l);
        foreach (int c in new[] { 1, 4 }) foreach (int f in new[] { 0, 1, 2 }) foreach (int k in new[] { 0, 1, 2, 7 }) { var refused = Enumerable.Range(0, k).Select(i => new MediaDeleteRefusalDto(i, "L" + i, "sert.")).ToList(); yield return Fn("MediaDeleteRules.Detail", MediaDeleteRules.Detail(c, f, refused, f), c, f, refused, f); }
        for (int i = 0; i < 30; i++)
        {
            var d = new MediaDeleteResultDto(true, 0, 0, Enumerable.Range(0, r.Next(3)).Select(x => new MediaDeleteRefusalDto(x, "L" + x, "sert.")).ToList(), Enumerable.Range(0, r.Next(3)).Select(x => new MediaDeletedDto(x, "M" + x, "/m", MediaFileOutcome.Deleted)).ToList(), 0, r.Next(3), r.Next(3), r.Next(3) == 0 ? new[] { "note", "deux" } : r.Next(2) == 0 ? Array.Empty<string>() : null);
            yield return Fn("MediaDeleteRules.Summary", MediaDeleteRules.Summary(d), d);
        }
        var masks = new string?[] { null, "", "1", "0", new string('1', 168), new string('0', 168), new string('1', 167), new string('x', 168), WeekMasks.FromLegacy(0x00F000, 0x15), new string('é', 168), "0" + new string('1', 167) };
        foreach (var m in masks)
        {
            yield return Fn("WeekMasks.IsValid", WeekMasks.IsValid(m), m); yield return Fn("WeekMasks.Normalize", WeekMasks.Normalize(m), m); yield return Fn("WeekMasks.Count", WeekMasks.Count(m), m);
            foreach (var (d, h) in new[] { (0, 0), (2, 13), (6, 23) }) { yield return Fn("WeekMasks.IsAllowed", WeekMasks.IsAllowed(m, (DayOfWeek)d, h), m, d, h); yield return Fn("WeekMasks.Set", WeekMasks.Set(m, (DayOfWeek)d, h, d == 2), m, d, h, d == 2); }
        }
        foreach (var (h, d) in new[] { (0, 0), (1, 1), (0xFFFFFF, 0x7F), (0x3C0, 0), (0, 0x41) }) yield return Fn("WeekMasks.FromLegacy", WeekMasks.FromLegacy(h, d), h, d);
        // --- voix
        foreach (var c in new[] { "Julie", "  Léa ", "" }) yield return Fn("VoiceTrackConventions.Comment", VoiceTrackConventions.Comment(c), c);
        foreach (var c in new[] { null, "VT par Julie ", "vt par x", "autre", "VT par " }) yield return Fn("VoiceTrackConventions.RecordedByFromComment", VoiceTrackConventions.RecordedByFromComment(c), c);
        foreach (int? m in new int?[] { null, 0, -1, 500, 20_500, 900_000 }) yield return Fn("VoiceSlotRules.Nominal", VoiceSlotRules.Nominal(m), m);
        foreach (var l in Blank) yield return Fn("VoiceSlotRules.Title", VoiceSlotRules.Title(l), l);
        yield return Fn("VoiceOverlayRules.Validate", VoiceOverlayRules.Validate(null!, 5), null, 5);
        for (int i = 0; i < 120; i++)
        {
            int N(int max) => r.Next(6) == 0 ? -r.Next(max) : r.Next(max);
            var o = new VoiceOverlayDto(r.Next(2) == 0 ? 4 : null, r.Next(3) == 0 ? " " : "/v.wav", "v", N(9000), N(3000), N(12000), N(9000), Doubles[r.Next(Doubles.Length)], N(7000), N(7000), Doubles[r.Next(Doubles.Length)]);
            int host = N(9000);
            yield return Fn("VoiceOverlayRules.Validate", VoiceOverlayRules.Validate(o, host), o, host);
            yield return Fn("VoiceOverlayRules.Normalize", VoiceOverlayRules.Normalize(o), o);
            if (i < 20) { var d = new VoiceDuckDto(o.DuckDb, o.DuckDownMs, o.DuckUpMs); yield return Fn("VoiceOverlayRules.NormalizeDuck", VoiceOverlayRules.Normalize(d), d); yield return Fn("VoiceOverlayRules.ClampGain", VoiceOverlayRules.ClampGain(o.GainDb), o.GainDb); }
        }
        foreach (ItemKind k in Enum.GetValues<ItemKind>()) foreach (var p in new[] { null, "/a.mp3", "command:x" }) yield return Fn("VoiceOverlayRules.CanHost", VoiceOverlayRules.CanHost(k, p), k, p);
        // --- retrait groupe
        for (int i = 0; i < 32; i++) { bool a = (i & 1) != 0, b = (i & 2) != 0, c = (i & 4) != 0; var at = U(2026, 1, 1, 10 + (i >> 3)); yield return Fn("LogBulkRemoval.Refusal", LogBulkRemoval.Refusal(a, b, c, at, U(2026, 1, 1, 11)), a, b, c, at, U(2026, 1, 1, 11)); }
        foreach (ItemKind k in new[] { ItemKind.Music, ItemKind.Voicetrack }) for (int i = 0; i < 4; i++) yield return Fn("LogBulkRemoval.HasRecordedVoice", LogBulkRemoval.HasRecordedVoice(k, (i & 1) != 0, (i & 2) != 0), k, (i & 1) != 0, (i & 2) != 0);
        for (int i = 0; i < 24; i++) { var e = (LogEntryDto)New(typeof(LogEntryDto), Mode.Mixed, new Rnd((uint)(i * 7919)), 0); int etat = i % 3 == 0 ? 1 : 0; if (i % 2 == 0) e = e with { ScreenListId = null }; if (i % 5 == 0) e = e with { Kind = ItemKind.Voicetrack }; yield return Fn("LogBulkRemoval.LineRefusal", LogBulkRemoval.Refusal(e, etat, U(2026, 5, 1, 0)), e, etat, U(2026, 5, 1, 0)); }
        string[] hs = { "14:00", "15:00", "16:00", "17:00", "18:00", "19:00" };
        for (int i = 0; i <= 6; i++) { yield return Fn("LogBulkRemoval.Hours", LogBulkRemoval.Hours(hs[..i]), (object)hs[..i]); yield return Fn("LogBulkRemoval.Names", LogBulkRemoval.Names(hs[..i]), (object)hs[..i]); yield return Fn("LogBulkRemoval.Question", LogBulkRemoval.Question(i, hs[..i]), i, hs[..i]); }
        string[] reasons = { LogBulkRemoval.KeptScreen, LogBulkRemoval.KeptPast, "", "été" };
        for (int i = 0; i < 40; i++)
        {
            var rem = Enumerable.Range(0, r.Next(4)).Select(x => (hs[x], (IReadOnlyList<string>)hs[..r.Next(7)])).ToList();
            var kept = Enumerable.Range(0, r.Next(9)).Select(x => (r.Next(4) == 0 ? "" : hs[r.Next(6)], "L" + x, reasons[r.Next(4)])).ToList();
            var ja = rem.Select(x => new { hour = x.Item1, lines = x.Item2 }).ToList(); var jk = kept.Select(x => new { hour = x.Item1, line = x.Item2, reason = x.Item3 }).ToList();
            yield return Fn("LogBulkRemoval.Detail", LogBulkRemoval.Detail(rem, kept), ja, jk);
            if (kept.Count > 0) yield return Fn("LogBulkRemoval.KeptSentence", LogBulkRemoval.KeptSentence(kept, i % 2 == 0), jk, i % 2 == 0);
        }
        // --- conflits, ecrans
        foreach (var k in Enum.GetValues<ScheduleConflictKind>().Append((ScheduleConflictKind)77))
        {
            yield return Fn("ScheduleConflictText.RepresentativeSeverity", ScheduleConflictText.RepresentativeSeverity(k), k);
            foreach (ConflictSeverity? s in new ConflictSeverity?[] { null, ConflictSeverity.Info, ConflictSeverity.Warning, ConflictSeverity.Error }) { yield return Fn("ScheduleConflictText.Explanation", ScheduleConflictText.Explanation(k, s), k, s); yield return Fn("ScheduleConflictText.DefaultAdvice", ScheduleConflictText.DefaultAdvice(k, s), k, s); if (s is { } v) { yield return Fn("ScheduleConflictText.Label", ScheduleConflictText.Label(k, v), k, v); yield return Fn("ScheduleConflictText.Entry", ScheduleConflictText.Entry(k, v), k, v); } }
        }
        foreach (int s in new[] { 0, 1, 2, 9 }) yield return Fn("ScheduleConflictText.SeverityLabel", ScheduleConflictText.SeverityLabel((ConflictSeverity)s), s);
        for (int e = -1; e < 4; e++) for (int w = -1; w < 4; w++) { yield return Fn("ScheduleConflictText.Counts", ScheduleConflictText.Counts(e, w), e, w); yield return Fn("ScheduleConflictText.Summary", ScheduleConflictText.Summary(e, w), e, w); }
        double[] secs = { 0, 0.04, 0.05, 0.15, 0.25, 0.35, 1.05, 1.15, 2.25, 9.95, 12.34, 99.949999, 1234.55, 1e6, 0.0499999999999999, 0.95, 3.4500000000000001 };
        for (int i = 0; i < secs.Length + 40; i++)
        {
            var conf = Enumerable.Range(0, r.Next(4)).Select(_ => new ScheduleConflictDto(ScheduleConflictKind.NoClock, (ConflictSeverity)r.Next(3), U(2026, 1, 1, 0), null, "m")).ToList();
            var lists = r.Next(2) == 0 ? null : Enumerable.Range(0, r.Next(4)).Select(x => new GenerationListReportDto(x, "C" + x, "Liste " + x, x * 24, 0, 5)).ToList();
            var g = new GenerationReportDto(1, U(2026, 1, 1, 0), U(2026, 1, 2, 0), r.Next(4), r.Next(3), r.Next(4) * 311 + r.Next(2), conf, i < secs.Length ? secs[i] : r.Next(1 << 20) / 2000.0, lists);
            yield return Fn("ScheduleConflictText.Describe", ScheduleConflictText.Describe(g), g);
        }
        foreach (long ms in new long[] { -5, 0, 499, 500, 1500, 95_000, 3_599_499, 3_599_500, 3_600_000, 5_025_000, 90_000_000, 172_800_000 }) foreach (var n in new[] { "Écran pub h15", " ", " straße ", "œuvre ı" }) yield return Fn("ScreenGroupText.Header", ScreenGroupText.Header(n, ms), n, ms);
        // --- conditions
        foreach (var c in new[] { null, "", "1.30", "1.29", "1.39", "2.0", "0.99", "1", "1.x", " 1.31 ", "1.30.2", "+1.30", "1. 30", "1.-3", "99999999999.1", "1." }) yield return Fn("ClockConditions.Understands", ClockConditions.Understands(c), c);
        for (int m = -3; m <= 130; m++) yield return Fn("ClockConditions.Days", ClockConditions.Days(m), m);
        foreach (int m in new[] { -1441, -1, 0, 5, 390, 1439, 1440, 1500, 3000 }) yield return Fn("ClockConditions.Time", ClockConditions.Time(m), m);
        foreach (int m in new[] { -5, 0, 999, 60_000, 3_599_999, 3_600_000, 7_300_000 }) yield return Fn("ClockConditions.Offset", ClockConditions.Offset(m), m);
        PickSourceDto Src(int i) => new(i == 0 ? 3 : null, null, null, null, null, i == 1 ? 4 : null, i == 2 ? " " : i == 3 ? "rock" : null, i == 4 ? "calme" : null);
        for (int i = 0; i < 6; i++) yield return Fn("ClockConditions.IsEmpty", ClockConditions.IsEmpty(i == 5 ? null : Src(i)), i == 5 ? null : Src(i));
        string[] zones = { "Europe/Paris", "UTC", "America/New_York", "Asia/Kolkata", "Australia/Lord_Howe" };
        DateTime[] starts = { U(2026, 3, 29, 0), U(2026, 3, 29, 1), U(2026, 10, 25, 0), U(2026, 10, 25, 1), U(2026, 11, 1, 5), U(2026, 11, 1, 6), U(2026, 7, 3, 22), new(2026, 12, 31, 23, 0, 0), U(2026, 2, 28, 23) };
        ClockSlotBranchDto Branch(bool wild)
        {
            int Min(int max) => wild && r.Next(12) == 0 ? new[] { -1, 1441, 0 }[r.Next(3)] : r.Next(max / 30 + 1) * 30;
            int k = r.Next(wild ? 6 : 4);
            return new(wild && r.Next(12) == 0 ? new[] { 0, 128, -4 }[r.Next(3)] : 1 + r.Next(127), Min(1410), Min(1440), k == 0 ? null : k is 1 or 4 ? ClockSlotKind.Item : k == 5 ? ClockSlotKind.Fill : ClockSlotKind.Pick, r.Next(3) == 0 ? null : r.Next(4), r.Next(3) == 0 ? null : Src(r.Next(5)), r.Next(5) switch { 0 => "Cas", 1 => " ", 2 when wild => new string('é', 63 + r.Next(3)), 3 => " x ", _ => null });
        }
        for (int i = 0; i < 160; i++)
        {
            var b = Branch(true);
            yield return Fn("ClockConditions.DescribeBranch", ClockConditions.Describe(b), b);
            var at = new DateTime(2026, 1, 4, 0, 0, 0).AddMinutes(r.Next(7 * 48) * 30).AddTicks(r.Next(3) - 1);
            var n = Branch(false); yield return Fn("ClockConditions.Covers", ClockConditions.Covers(n, at), n, at);
        }
        yield return Fn("ClockConditions.DescribeBranch", ClockConditions.Describe(ClockConditions.Otherwise()), ClockConditions.Otherwise());
        yield return Fn("ClockConditions.Otherwise", ClockConditions.Otherwise(ClockSlotKind.Item, 5, null, "L"), ClockSlotKind.Item, 5, null, "L");
        for (int i = 0; i < 120; i++)
        {
            var slots = Enumerable.Range(0, 1 + r.Next(6)).Select(p =>
            {
                var kind = r.Next(2) == 0 ? ClockSlotKind.Condition : (ClockSlotKind)r.Next(10);
                var br = r.Next(9) == 0 ? null : Enumerable.Range(0, r.Next(20) == 0 ? 13 : r.Next(5)).Select(_ => Branch(r.Next(3) == 0)).ToList();
                if (br is { Count: > 0 } && r.Next(2) == 0) br.Add(ClockConditions.Otherwise(ClockSlotKind.Pick, null, Src(0)));
                if (br is { Count: > 0 } && r.Next(9) == 0) br.Insert(0, ClockConditions.Otherwise());
                return new ClockSlotDto(p, p, kind, r.Next(2) == 0 ? "Créneau" : null, r.Next(60) * 60_000, r.Next(3) == 0 ? r.Next(3) : 0, r.Next(2) == 0 ? 8 : null, null, Src(r.Next(5)), r.Next(3) == 0 ? r.Next(60) * 60_000 : null, 2, 1, null, null, br);
            }).ToList();
            int target = r.Next(3) == 0 ? 180_000 : 3_600_000, li = r.Next(2);
            string z = zones[r.Next(zones.Length)]; var tz = TimeZoneInfo.FindSystemTimeZoneById(z); var start = starts[r.Next(starts.Length)];
            int at = r.Next(slots.Count), bi = r.Next(6) - 1;
            yield return Fn("ClockConditions", new { judged = ClockConditions.JudgedOffsetsMs(slots, target), resolved = ClockConditions.Resolve(slots, start, tz, target), listProblem = ClockConditions.ListProblem(li, slots), problem = ClockConditions.Problem(slots[at]),
                normalized = ClockConditions.Normalize(slots[at].Branches), effective = ClockConditions.Effective(slots[at], bi), hits = ClockConditions.Hits(slots, at, target) }, slots, start, z, target, li, at, bi);
        }
        foreach (var s in starts) foreach (var z in zones) yield return Fn("ClockConditions.LocalAt", ClockConditions.LocalAt(s, 1_800_001, TimeZoneInfo.FindSystemTimeZoneById(z)), s, 1_800_001, z);
        // --- sequences, grille
        for (int i = 0; i < 8; i++) { var cc = hs[..((i & 1) * 2)]; yield return Fn("SequenceDeletion.Blockers", SequenceDeletion.Blockers("SEQ", cc, (i & 2) * 3, (i & 4) / 2), "SEQ", cc, (i & 2) * 3, (i & 4) / 2); }
        foreach (var k in GridRotation.All.Concat(new[] { "DEFAULT", "Month-First", "w2OF3", "W2of3", "w3of2", "w0of2", "w1of1", "w1of", "wof22", "w 2of3", "w+2of 3 ", "w12of15", "w1of99999999999", "é", "", "wéof3", "autre" }))
        {
            yield return Fn("GridRotation.IsValid", GridRotation.IsValid(k), k); yield return Fn("GridRotation.WeekCycle", GridRotation.WeekCycle(k) is { } c ? new[] { c.Week, c.Of } : null, k); yield return Fn("GridRotation.Specificity", GridRotation.Specificity(k), k); yield return Fn("GridRotation.Label", GridRotation.Label(k), k);
            foreach (var d in new[] { new DateOnly(2023, 5, 1), new(2024, 1, 1), new(2026, 2, 7), new(2026, 2, 21), new(2026, 2, 22), new(2028, 2, 23), new(2026, 11, 30), new(2027, 1, 4) }) yield return Fn("GridRotation.Matches", GridRotation.Matches(k, d), k, d);
        }
        for (int i = 0; i < 30; i++) { var d = new DateOnly(2023, 12, 20).AddDays(r.Next(1500) + i); yield return Fn("GridRotation.WeekIndex", GridRotation.WeekIndex(d), d); }
        // --- heure libre, ecrans dans l'heure
        for (int i = 0; i < 80; i++)
        {
            var t = U(2026, 1, 1, 21); var lines = new List<(DateTime, int, int?)>(); for (int x = r.Next(7); x > 0; x--) { int l = r.Next(6) == 0 ? 0 : r.Next(6) * 60_000; lines.Add((t, l, r.Next(2) == 0 ? 1 + r.Next(2) : null)); t = t.AddMilliseconds(l); }
            var at = U(2026, 1, 1, 21).AddMinutes(r.Next(22)); var j = lines.Select(x => new object?[] { x.Item1, x.Item2, x.Item3 }).ToList();
            yield return Fn("FreeHourRules.ResumeIndex", FreeHourRules.ResumeIndex(lines, at), j, at); yield return Fn("FreeHourRules.ExpiredCount", FreeHourRules.ExpiredCount(lines.Select(x => (x.Item1, x.Item2)).ToList(), at), j, at);
            var sc = Enumerable.Range(0, r.Next(9)).Select(_ => r.Next(3) == 0 ? (int?)null : 1 + r.Next(2)).ToList(); int p = r.Next(11);
            yield return Fn("ScreenBlocks.Range", ScreenBlocks.Range(sc, p, x => x) is var g ? new[] { g.Start, g.End } : null, sc, p); yield return Fn("ScreenBlocks.Snap", ScreenBlocks.Snap(sc, p, x => x, i % 2 == 0), sc, p, i % 2 == 0); yield return Fn("ScreenBlocks.Lines", ScreenBlocks.Lines(sc, 1, x => x), sc, 1); yield return Fn("ScreenBlocks.IsContiguous", ScreenBlocks.IsContiguous(sc, 1, x => x), sc, 1);
        }
        foreach (var s in new[] { 0.0, -4, 0.5, 1.5, 2.5, 3485, 3800.4999, 3800.5, 90000 }) { var l = TimeSpan.FromSeconds(s); yield return Fn("FreeHourRules.Length", FreeHourRules.Length(l), l); yield return Fn("FreeHourRules.Overrun", FreeHourRules.Overrun(l, "21:03:20"), l, "21:03:20"); }
        foreach (var res in new[] { null, "21:03:20" }) foreach (var ti in new[] { null, "Titre" }) for (int k = 0; k <= 6; k++) foreach (int nl in new[] { 0, 1, 6, 20 }) foreach (bool fr in new[] { false, true }) { if (fr && k > 1) continue; var l = TimeSpan.FromSeconds(3800); yield return Fn("FreeHourRules.Banner", FreeHourRules.Banner(l, "21 h", res, ti, hs[..k], nl, fr), l, "21 h", res, ti, hs[..k], nl, fr); }
        foreach (int s in new[] { 19, 20, 21, -5 }) yield return Fn("FreeHourOnAirRules.BeforeItsStart", FreeHourOnAirRules.BeforeItsStart(U(2026, 1, 1, 10, 0, s < 0 ? 0 : s), U(2026, 1, 1, 10)), U(2026, 1, 1, 10, 0, s < 0 ? 0 : s), U(2026, 1, 1, 10));
        yield return Fn("LogListDto.Main", LogListDto.Main(7), 7);
        yield return Fn("LoadedHourRegenerationDto.Refused", LoadedHourRegenerationDto.Refused(U(2026, 1, 1, 10), "non"), U(2026, 1, 1, 10), "non");
        yield return Fn("LoadedHourReloadDto.Refused", LoadedHourReloadDto.Refused(U(2026, 1, 1, 10), "non"), U(2026, 1, 1, 10), "non");
        yield return Fn("LoadedHourRegeneration.Question", LoadedHourRegeneration.Question("14:00"), "14:00"); yield return Fn("LoadedHourReload.Question", LoadedHourReload.Question("14:00"), "14:00");
        LoadedHourLineDto Line(int i) => new(i, r.Next(3) == 0 ? ItemKind.Ad : ItemKind.Music, r.Next(4) == 0 ? "" : "Titre " + i, r.Next(3) == 0 ? " " : "Artiste", null, 1000, r.Next(3) switch { 0 => null, 1 => LoadedHourRegeneration.KeptAfterStop, _ => "raison" });
        List<LoadedHourLineDto> Lines(int max) => Enumerable.Range(0, r.Next(max)).Select(Line).ToList();
        for (int i = 0; i < 90; i++)
        {
            string? from = i % 3 == 0 ? null : "14:23:40"; int n = r.Next(4), u = r.Next(3); var kept = Lines(8); var stop = r.Next(2) == 0 ? null : Line(1); string? until = r.Next(4) == 0 ? null : "14:50:00", clock = Blank[r.Next(5)];
            yield return Fn("LoadedHourRegeneration.Detail", LoadedHourRegeneration.Detail("14:23:40", n, clock, u, kept, until, stop, u), "14:23:40", n, clock, u, kept, until, stop, u);
            var a = Lines(7); var b = Lines(4); var c = Lines(3); var d = Lines(3); var e = Lines(7);
            yield return Fn("LoadedHourReload.Detail", LoadedHourReload.Detail(from, n, a, b, c, d, kept, e), from, n, a, b, c, d, kept, e);
        }
        for (int i = 0; i < 24; i++) { var h = (LogHourDto)New(typeof(LogHourDto), Mode.Min, r, 0) with { State = i % 3, LogListId = i % 4 == 0 ? 1 : 0, Version = 1 + i % 5, LoadedVersion = i % 7 == 0 ? null : 2 }; yield return Fn("LoadedHourReload.ChangedSinceLoad", LoadedHourReload.ChangedSinceLoad(h), h); }
        // --- generation suivie
        foreach (int? f in new int?[] { null, -1, 0, 6, 23, 24 }) foreach (int? t in new int?[] { null, 0, 6, 10, 23, 24 })
        {
            var q = new GenerationRequestDto(U(2026, 1, 1, 0), U(2026, 1, 2, 0), HourFrom: f, HourTo: t); object? res; try { res = TrackedGeneration.Window(q) is { } w ? new[] { w.From, w.To } : null; } catch (ArgumentException e) { res = new { erreur = e.Message }; }
            yield return Fn("TrackedGeneration.Window", res, q);
        }
        for (int i = 0; i < 90; i++)
        {
            string z = zones[r.Next(zones.Length)]; var tz = TimeZoneInfo.FindSystemTimeZoneById(z); var now = U(2026, 11, 9, 11).AddSeconds(r.Next(90_000)); var at = now.AddSeconds(-r.Next(50_000));
            var job = new GenerationJobDto("j", 1, (GenerationJobState)(r.Next(3) == 0 ? r.Next(3) : 0), "admin", r.Next(3) switch { 0 => null, 1 => "", _ => "10.1.2.3" }, at, null, new GenerationRequestDto(at, now), (GenerationStep)r.Next(6), r.Next(5) == 0 ? 0 : 1 + r.Next(1500), r.Next(4) == 0 ? r.Next(3) : r.Next(1600), r.Next(4) switch { 0 => null, 1 => "", _ => "Liste principale" }, 1 + r.Next(3), r.Next(4), r.Next(3) == 0 ? null : at);
            yield return Fn("TrackedGeneration.Fraction", TrackedGeneration.Fraction(job), job); yield return Fn("TrackedGeneration.Who", TrackedGeneration.Who(job), job);
            yield return Fn("TrackedGeneration.Progress", TrackedGeneration.Progress(job, tz), job, z); yield return Fn("TrackedGeneration.Busy", TrackedGeneration.Busy(job, tz, now), job, z, now);
            yield return Fn("TrackedGeneration.Hour", TrackedGeneration.Hour(at, tz), at, z); yield return Fn("TrackedGeneration.When", TrackedGeneration.When(at, tz, now), at, z, now);
            (int, int)? win = r.Next(5) == 0 ? null : (r.Next(12), 11 + r.Next(13)); yield return Fn("TrackedGeneration.InWindow", TrackedGeneration.InWindow(at, tz, win), at, z, win is { } w ? new[] { w.Item1, w.Item2 } : null);
        }
        // --- droits
        foreach (var k in Perm.AirCommands.Append("Inconnue").Append("loadhour")) yield return Fn("Perm.ForAirCommand", Perm.ForAirCommand(k), k);
        yield return Fn("Perm.Application", Perm.Application("grafana"), "grafana");
        string[] patterns = { "*", "antenne.*", "antenne.voir", "antenne.", "antenne", ".*", "*.*", "stations.*", "stations.creer", "comptes.*", "applications.*", "applications.grafana", "applications.Grafana", "applications.", "applications.-a", "applications.a_b.c-1", "applications." + new string('a', 64), "applications." + new string('a', 65), "inconnu.voir", "piges.telecharger", "", " ", "serveur.journal", "Antenne.voir", "applications." + new string('a', 100) };
        string[] codes = { "antenne.voir", "antenne.", "antenne", "stations.creer", "applications.grafana", "", "comptes.voir" };
        foreach (var p in patterns)
        {
            yield return Fn("PermissionCatalog.IsValidPattern", PermissionCatalog.IsValidPattern(p), p); yield return Fn("PermissionCatalog.AppliesToStations", PermissionCatalog.AppliesToStations(p), p); yield return Fn("PermissionCatalog.LabelOf", PermissionCatalog.LabelOf(p), p); yield return Fn("PermissionCatalog.Find", PermissionCatalog.Find(p), p);
            yield return Fn("PermissionCatalog.Expand", PermissionCatalog.Expand(p, new[] { "applications.a", "applications.a", "antenne.voir" }), p, new[] { "applications.a", "applications.a", "antenne.voir" });
            foreach (var c in codes) yield return Fn("PermissionCatalog.Matches", PermissionCatalog.Matches(p, c), p, c);
        }
        yield return Fn("PermissionCatalog.WithApplications", PermissionCatalog.WithApplications(new[] { ("a", "Appli A"), ("b", "B") }), (object)new[] { new[] { "a", "Appli A" }, new[] { "b", "B" } });
        foreach (var t in new[] { "antenne.*", " antenne.voir @ demo ", "a@b@c", "@", "" }) { yield return Fn("PermissionCatalog.Parse", PermissionCatalog.Parse(t, t.Length % 2 == 0), t, t.Length % 2 == 0); }
        string[] st = { "DEMO", "NORD", "SUD" }; string[] rp = { "*", "antenne.*", "antenne.voir", "piges.*", "piges.telecharger", "comptes.*", "stations.creer", "applications.*", "mediatheque.*", "programmation.*", "voix.*", "cartwall.*", "diffusion.*", "traitement.*", "rapports.*", "stations.*", "serveur.*", "serveur.journal", "antenne.forcer", "traitement.voir" };
        for (int i = 0; i < 120; i++)
        {
            var rules = Enumerable.Range(0, r.Next(i % 3 == 0 ? 25 : 8)).Select(_ => new PermissionRuleDto(rp[r.Next(rp.Length)], r.Next(3) == 0 ? new[] { "DEMO", "nord", " sud ", "Été", " " }[r.Next(5)] : null, r.Next(6) == 0)).ToList();
            object? res; try { res = PermissionCatalog.Normalize(rules); } catch (ArgumentException e) { res = new { erreur = e.Message }; }
            yield return Fn("PermissionCatalog.Normalize", res, rules);
            var acc = new AccountAccess(r.Next(12) != 0, r.Next(12) == 0, rules.Select(x => x with { Station = x.Station is null || x.Station == " " ? null : x.Station.Trim() }).ToList()); object A(AccountAccess a) => new { isEnabled = a.IsEnabled, isSuperAdmin = a.IsSuperAdmin, rules = a.Rules };
            string[] ac = { "antenne.voir", "piges.telecharger", "comptes.voir", "stations.creer" }; string?[] at = { null, "demo", "Nord" };
            var names = st[..r.Next(4)]; var (role, rs) = LegacyRoles.Deduce(acc, names); var ls = AccessSummary.Lines(acc, names);
            yield return Fn("AccountAccess", new { can = ac.Select(c => at.Select(s => acc.Can(c, s))), grant = ac.Select(c => at.Select(s => acc.HoldsForGrant(c, s))), anywhere = ac.Select(acc.CanAnywhere), everywhere = ac.Select(acc.CanEverywhere),
                see = acc.CanSeeStation("sud"), fingerprint = acc.Fingerprint, within = A(acc.Within(Perm.KeptWhileCodeDue)), administration = Perm.OpensAdministration(acc), role, stations = rs, lines = ls, sentence = AccessSummary.Sentence(acc, ls), text = AccessSummary.StationsText(acc, names) }, A(acc), ac, at, names);
            if (rules.Count > 0) yield return Fn("PermissionCatalog.Text", PermissionCatalog.Text(rules[0]), rules[0]);
        }
        foreach (var role in Enum.GetValues<UserRole>()) foreach (var ss in new[] { null, Array.Empty<string>(), new[] { " demo", "DEMO", "nord", "" } }) foreach (bool en in new[] { true, false })
        {
            var a = LegacyRoles.Access(role, ss, en); yield return Fn("LegacyRoles.Access", new { isEnabled = a.IsEnabled, isSuperAdmin = a.IsSuperAdmin, rules = a.Rules }, role, ss, en); yield return Fn("LegacyRoles.IsSuperAdmin", LegacyRoles.IsSuperAdmin(role, ss), role, ss);
            var (dr, ds) = LegacyRoles.Deduce(a, st); yield return Fn("LegacyRoles.Deduce", new object[] { dr, ds }, new { isEnabled = a.IsEnabled, isSuperAdmin = a.IsSuperAdmin, rules = a.Rules }, st);
            var u = new UserDto(1, "u", "U", role, en, ss ?? Array.Empty<string>(), null); var ua = u.Access(); yield return Fn("UserDto.Access", new { isEnabled = ua.IsEnabled, isSuperAdmin = ua.IsSuperAdmin, rules = ua.Rules }, u);
        }
        // --- themes
        foreach (var t in new[] { "#FF4A4A", "#80ff4a4a", " #123456 ", "#12345", "123456", "#GG0000", "", "#+12345", "# 12345", "#1234567", "#123456789" }) yield return Fn("ThemeColor.TryParse", ThemeColor.TryParse(t, out var c) ? c.ToString() : null, t);
        for (int i = 0; i < 80; i++)
        {
            ThemeColor C() => new((byte)r.Next(256), (byte)r.Next(256), (byte)r.Next(256), (byte)r.Next(256)); var a = C(); var b = C(); if (i % 9 == 0) a = new(255, a.R, a.R, a.R); double k = r.Next(1 << 20) / 900000.0, h = r.Next(1 << 20) / 1000.0 - 400;
            var hsl = a.ToHsl(); yield return Fn("ThemeColor.ToHsl", new[] { hsl.Hue, hsl.Saturation, hsl.Lightness }, a.ToString()); yield return Fn("ThemeColor.Luminance", a.Luminance, a.ToString()); yield return Fn("ThemeColor.Contrast", ThemeColor.Contrast(a, b), a.ToString(), b.ToString());
            yield return Fn("ThemeColor.Mix", a.Mix(b, k).ToString(), a.ToString(), b.ToString(), k); yield return Fn("ThemeColor.Scaled", a.Scaled(k).ToString(), a.ToString(), k); yield return Fn("ThemeColor.FromHsl", ThemeColor.FromHsl(h, k, 1 - k / 1.3, a.A).ToString(), h, k, 1 - k / 1.3, a.A);
        }
        foreach (var t in new[] { null, "", "  ", " bleu nuit ", new string('a', 300), new string('a', 301), "ligne\nsuite\t\u0085fin", "abc \0\0 def", "aaaa 😀😀", "aaaaaa 😀" }) { yield return Fn("ThemeGuard.CleanDescription", ThemeGuard.CleanDescription(t), t); foreach (int m in new[] { 3, 9, 40 }) if (ThemeGuard.CleanText(t, m) is not { } k0 || !char.IsHighSurrogate(k0[^1])) yield return Fn("ThemeGuard.CleanText", ThemeGuard.CleanText(t, m), t, m); }
        var origin = ThemeManifest.Proposed.ToDictionary(t => t.Key, t => t.Origin);
        for (int i = 0; i < 66; i++)
        {
            Dictionary<string, string>? p = i == 0 ? null : new(origin);
            if (p is not null)
            {
                if (i == 1) p.Clear();
                int style = i % 6, hue = r.Next(360);
                foreach (var k in p.Keys.ToList())
                {
                    bool surface = ThemeManifest.Find(k)!.Group == ThemeManifest.GroupSurfaces;
                    if (style == 1) p[k] = $"#{r.Next(1 << 24):X6}";
                    if (style == 2) p[k] = ThemeColor.FromHsl(hue, r.Next(100) / 100.0, surface ? r.Next(30) / 100.0 : 0.4 + r.Next(60) / 100.0).ToString();
                    if (style == 3 && r.Next(4) == 0) p[k] = r.Next(2) == 0 ? "rouge" : $"#{r.Next(1 << 24):X6}80";
                    if (style == 4) p[k] = ThemeColor.FromHsl(330 + r.Next(60), 0.5 + r.Next(50) / 100.0, surface ? 0.05 + r.Next(20) / 100.0 : 0.6).ToString();
                    if (style == 5 && r.Next(3) == 0) p.Remove(k);
                    if (style == 0 && r.Next(5) == 0) p[k] = $"#{r.Next(1 << 24):X6}";
                }
                p["Brush.OnAir"] = "#FF00FF00"; p["inconnu"] = "#000000";
            }
            var g = ThemeGuard.Repair(p);
            yield return Fn("ThemeGuard", new { repaired = g, problems = ThemeGuard.Validate(p), again = g.IsAccepted ? ThemeGuard.Validate(g.Colors) : null, palette = g.IsAccepted && i < 20 ? ThemeGuard.Expand(g.Colors) : null }, p);
        }
    }
}
