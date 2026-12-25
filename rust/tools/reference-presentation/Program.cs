using System.Globalization;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

// Ecrit les references des magasins de demonstration : golden.json (empreintes et petites valeurs) et full.json (tout en clair, pour chercher un ecart).
var fr = CultureInfo.GetCultureInfo("fr-FR");
CultureInfo.CurrentCulture = fr; CultureInfo.DefaultThreadCurrentCulture = fr;
string outDir = args[0];
var golden = new JsonObject(); var full = new JsonObject();
var web = new JsonSerializerOptions(JsonSerializerDefaults.Web);
var refNow = DateTime.UtcNow;

ulong h = 0;
void Byte(byte b) { h ^= b; h *= 1099511628211UL; }
void Bytes(ReadOnlySpan<byte> bs) { foreach (var b in bs) Byte(b); }
void Walk(JsonNode? n)
{
    switch (n)
    {
        case null: Byte((byte)'n'); break;
        case JsonObject o: Byte((byte)'{'); foreach (var kv in o) { Bytes(Encoding.UTF8.GetBytes(kv.Key)); Byte(0); Walk(kv.Value); } Byte((byte)'}'); break;
        case JsonArray a: Byte((byte)'['); foreach (var x in a) Walk(x); Byte((byte)']'); break;
        case JsonValue v:
            var e = v.Deserialize<JsonElement>();
            if (e.ValueKind == JsonValueKind.True) Byte((byte)'t');
            else if (e.ValueKind == JsonValueKind.False) Byte((byte)'f');
            else if (e.ValueKind == JsonValueKind.String) { Byte((byte)'"'); Bytes(Encoding.UTF8.GetBytes(e.GetString()!)); Byte(0); }
            else { Byte((byte)'#'); Bytes(BitConverter.GetBytes(e.GetDouble())); }
            break;
    }
}
string Hash(JsonNode? n) { h = 14695981039346656037UL; Walk(n); return h.ToString("x16"); }

var dates = new HashSet<string> { "analyzedAt", "addedAt", "updatedAt", "lastPlayedAt", "lastPlayedAtUtc", "startedAtUtc", "endedAtUtc" };
var stamps = new HashSet<string> { "generatedAtUtc", "editedAtUtc", "recordedAtUtc", "timeZone", "elapsedSeconds" };
JsonNode? Norm(JsonNode? n, bool relative)
{
    if (n is JsonObject o)
    {
        foreach (var k in o.Select(x => x.Key).ToList())
        {
            var v = o[k];
            if (stamps.Contains(k)) o[k] = null;
            else if (relative && dates.Contains(k) && v is not null) o[k] = Math.Round((DateTime.Parse(v.GetValue<string>(), CultureInfo.InvariantCulture, DateTimeStyles.RoundtripKind) - refNow).TotalSeconds / 60);
            else if (v is JsonValue s && s.TryGetValue<string>(out var t))
            {
                if (k == "detail" && t.StartsWith("planifié ")) o[k] = null; // minutes au-dela de l'heure : corrigees dans le crate
                else o[k] = Regex.Replace(t, @"enregistré le \d\d/\d\d à \d\d:\d\d", "enregistré");
            }
            else Norm(v, relative);
        }
    }
    else if (n is JsonArray a) foreach (var x in a) Norm(x, relative);
    return n;
}
void Put(string name, object? value, bool keep = false, bool relative = false)
{
    var node = Norm(value is JsonNode j ? j : JsonSerializer.SerializeToNode(value, web), relative);
    golden[name] = keep ? node?.DeepClone() : Hash(node);
    full[name] = node?.DeepClone();
}
void Try(string name, Func<object?> f, bool relative = false)
{
    object? v;
    try { v = f(); } catch (Exception e) { v = new JsonObject { ["error"] = (e is AggregateException a ? a.InnerException! : e).Message }; }
    Put(name, v, relative: relative);
}

// ------------------------------------------------------------------ System.Random
var random = new JsonArray();
foreach (int seed in new[] { 0, 1, 7, 11, 42, -1, -7919, 7919, 104729, int.MaxValue, int.MinValue, 161803398 })
{
    var r = new Random(seed);
    random.Add(new JsonObject
    {
        ["seed"] = seed, ["next"] = new JsonArray(r.Next(), r.Next(), r.Next()), ["max"] = new JsonArray(r.Next(40), r.Next(12), r.Next(1), r.Next(0), r.Next(int.MaxValue)),
        ["range"] = new JsonArray(r.Next(3, 10), r.Next(-5, 5), r.Next(4, 4), r.Next(int.MinValue, int.MaxValue), r.Next(-2, int.MaxValue)), ["double"] = new JsonArray(r.NextDouble(), r.NextDouble(), r.NextDouble()),
        ["after500"] = Enumerable.Range(0, 500).Select(_ => r.Next()).ToArray()[^1],
    });
}
Put("random", random, keep: true);
var hashes = new JsonArray();
foreach (var d in new[] { new DateTime(1, 1, 1), new DateTime(2026, 10, 2, 14, 0, 0, DateTimeKind.Utc), new DateTime(2031, 3, 4, 7, 0, 0, DateTimeKind.Utc), new DateTime(9999, 12, 31, 23, 0, 0) })
    hashes.Add(new JsonArray(d.Ticks.ToString(), d.GetHashCode()));
Put("dateHash", hashes, keep: true);

// ------------------------------------------------------------------ ordre des textes en francais
var chars = Enumerable.Range(32, 95).Select(i => ((char)i).ToString()).Concat("àâäçéèêëîïôöùûüÿœæÀÂÄÇÉÈÊËÎÏÔÖÙÛÜŸŒÆ’‘“”«»—–…·°\u00a0\u202f€".Select(c => c.ToString())).ToList();
Put("order", string.Join("", chars.OrderBy(c => c, StringComparer.CurrentCulture)), keep: true);
var words = new[] { "", " ", "a", "A", "à", "À", "ab", "Ab", "aB", "a b", "a-b", "a'b", "a’b", "co-op", "coop", "co op", "COOP", "cote", "coté", "côte", "côté", "Cote", "Zaz", "zaz", "ZAZ", "Éa", "Eb", "éa", "eb", "œuvre", "oeuvre", "Œuvre", "ofu", "odu", "10", "9", "2", "M", "m", "La Femme", "LaFemme", "La femme", "Feu! Chatterton", "Feu Chatterton", "a\u0001b", "ab\u0001", "a.b", "a,b", "a_b", "a+b", "#1", "1#", "æon", "aeon", "straße", "strasse", "naïve", "naive", "naïf", "Ça", "ca", "cb", "DJ Goja", "D'or", "Dor", "Dès", "Des fleurs", "Dès lors", "ŷ", "ÿ" };
var orderPairs = new StringBuilder();
foreach (var a in words) foreach (var b in words) orderPairs.Append(Math.Sign(string.Compare(a, b, StringComparison.CurrentCulture)) switch { < 0 => '<', 0 => '=', _ => '>' });
Put("words", new JsonObject { ["words"] = JsonSerializer.SerializeToNode(words), ["pairs"] = orderPairs.ToString() }, keep: true);

// ------------------------------------------------------------------ ondes
Put("peaks", new JsonArray(new[] { (7919, 185_000), (42 * 7919, 200_000), (104_729, 8_000), (-7919, 10), (3, 60_019) }.Select(x => { var p = DemoCueStore.SynthesizePeaks(x.Item1, x.Item2); return (JsonNode)new JsonArray(x.Item1, x.Item2, p.Length, Hash(new JsonArray(p.Select(b => (JsonNode)(int)b).ToArray())), p[p.Length / 2]); }).ToArray()), keep: true);

// ------------------------------------------------------------------ mediatheque
{
    var m = new DemoMediaStore(new[] { "/demo/a.wav", "/demo/b.mp3", "/demo/c.flac" });
    refNow = m.DetailAsync(1).Result!.AnalyzedAt!.Value.AddDays(30);
    Put("media.categories", m.CategoriesAsync().Result, keep: true);
    Put("media.tree", m.TreeAsync().Result, keep: true);
    for (int id = 1; id <= 54; id++) Put("media.detail." + id, m.DetailAsync(id).Result, keep: id is 1 or 11 or 37 or 45, relative: true);
    for (int id = 1; id <= 54; id += 5) Put("media.history." + id, m.HistoryAsync(id).Result, keep: id == 1, relative: true);
    var plain = new DemoMediaStore();
    Put("media.plainFile", plain.DetailAsync(5).Result!.FilePath, keep: true);
    foreach (string order in new[] { "", "title", "year", "added", "lastplayed", "duration", "album", "kind" })
        foreach (bool desc in new[] { false, true })
            Put($"media.page.{order}.{desc}", new JsonArray(m.PageAsync(new MediaQueryDto(OrderBy: order, Descending: desc, Take: 100, Filter: "all")).Result.Items.Select(i => (JsonNode)i.Id).ToArray()), keep: true);
    Put("media.page.search", m.PageAsync(new MediaQueryDto(Text: "ÉTÉ  a", Take: 5)).Result, relative: true);
    Put("media.page.skip", m.PageAsync(new MediaQueryDto(Skip: 20, Take: 7, Kind: ItemKind.Music)).Result, relative: true);
    Put("media.page.category", new JsonArray(m.PageAsync(new MediaQueryDto(CategoryId: 10)).Result.Items.Select(i => (JsonNode)i.Id).ToArray()), keep: true);
    Put("media.page.folder", new JsonArray(m.PageAsync(new MediaQueryDto(FolderId: 1)).Result.Items.Select(i => (JsonNode)i.Id).ToArray()), keep: true);
    Put("media.page.folder2", new JsonArray(m.PageAsync(new MediaQueryDto(FolderId: 2)).Result.Items.Select(i => (JsonNode)i.Id).ToArray()), keep: true);
    // Gestes
    Try("media.secondary", () => m.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new long[] { 1, 2, 3, 40, 999, 2 }, 2, false)).Result);
    Try("media.secondary.again", () => m.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new long[] { 1, 2, 3 }, 2, false)).Result);
    Try("media.secondary.remove", () => m.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new long[] { 1, 2, 3 }, 2, true)).Result);
    Try("media.secondary.add", () => m.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new long[] { 1, 3, 9 }, 2, false)).Result);
    Try("media.categories.after", () => m.CategoriesAsync().Result);
    Try("media.tree.after", () => m.TreeAsync().Result);
    Try("media.move", () => m.MoveAsync(new MediaMoveRequest(new long[] { 1, 3, 40, 5, 777 }, 2, 1)).Result);
    Try("media.move.kind", () => m.MoveAsync(new MediaMoveRequest(new long[] { 1, 3, 9 }, 5)).Result);
    var undo = m.MoveAsync(new MediaMoveRequest(new long[] { 9, 12, 4 }, 3, 2, 1)).Result;
    Put("media.move.folders", undo);
    Try("media.undo", () => m.UndoMoveAsync(undo.Undo!).Result);
    Try("media.move.ask", () => m.MoveAsync(new MediaMoveRequest(Enumerable.Range(1, 54).Select(i => (long)i).ToArray(), 2)).Result);
    Try("media.move.unknown", () => m.MoveAsync(new MediaMoveRequest(new long[] { 1 }, 99)).Result);
    Try("media.page.after", () => m.PageAsync(new MediaQueryDto(CategoryId: 2, IncludeSecondary: true, Take: 100)).Result, relative: false);
    full.Remove("media.page.after"); golden.Remove("media.page.after");
    Put("media.page.after", new JsonArray(m.PageAsync(new MediaQueryDto(CategoryId: 2, IncludeSecondary: true, Take: 100)).Result.Items.Select(i => (JsonNode)i.Id).ToArray()), keep: true);
    Try("media.folder.create", () => m.CreateFolderAsync(" Noël ", 1).Result);
    Try("media.folder.create2", () => m.CreateFolderAsync("Cadeaux", 3).Result);
    Try("media.folder.dup", () => m.CreateFolderAsync("noël", 1).Result);
    Try("media.folder.slash", () => m.CreateFolderAsync("a/b").Result);
    Try("media.folder.move", () => m.MoveFolderAsync(3, 2).Result);
    Try("media.folder.itself", () => m.MoveFolderAsync(3, 4).Result);
    Try("media.folder.unknown", () => m.MoveFolderAsync(33, 4).Result);
    Try("media.folder.root", () => m.MoveFolderAsync(4, null).Result);
    Try("media.folder.delete", () => m.DeleteFolderAsync(2).Result);
    Try("media.folders", () => m.Folders);
    Try("media.delete.ask", () => m.DeleteAsync(new MediaDeleteRequest(new long[] { 6, 7, 500 })).Result);
    m.DeleteRefusals[7] = "est à l'antenne";
    Try("media.delete", () => m.DeleteAsync(new MediaDeleteRequest(new long[] { 6, 7, 500, 6 }, true)).Result);
    Try("media.category.create", () => m.CreateCategoryAsync(new CategoryCreateRequest("xmas", " Noël ", ItemKind.Jingle, "#aabbcc")).Result);
    Try("media.category.dup", () => m.CreateCategoryAsync(new CategoryCreateRequest("XMAS")).Result);
    Try("media.category.delete", () => m.DeleteCategoryAsync(15).Result);
    Try("media.category.blocked", () => m.DeleteCategoryAsync(3).Result);
    Try("media.category.unknown", () => m.DeleteCategoryAsync(77).Result);
    Put("media.tags", JsonSerializer.SerializeToNode(new[] { "Dua_Lipa - Houdini.mp3", "a.b - c.d.wav", "sansTiret.flac", " - x.mp3", "dossier/Artiste - Titre - Suite.mp3", ".wav", "a -  .mp3" }.Select(f => { var (a, t) = DemoMediaStore.GuessTags(f); return new[] { f, a, t }; })), keep: true);
    var cues = new DemoMediaCueStore(plain);
    Put("cues.1", cues.GetAsync(1).Result); Put("cues.37", cues.GetAsync(37).Result);
    Try("cues.save", () => cues.SaveAsync(1, ManualCuesDto.Empty with { CueInMs = 500, NoIntro = true }).Result);
    Try("cues.save.bad", () => cues.SaveAsync(1, ManualCuesDto.Empty with { CueInMs = 5000, CueOutMs = 100 }).Result);
    Try("cues.save.unknown", () => cues.SaveAsync(9999, ManualCuesDto.Empty).Result);
}

// ------------------------------------------------------------------ log
{
    var s = new DemoLogStore { CurrentUser = "alice", VoiceFilePath = "/vt/lisible.wav" };
    Put("log.lists", s.GetListsAsync(1).Result, keep: true); Put("log.clocks", s.GetClocksAsync(1).Result, keep: true);
    Put("log.grid0", s.GetGridAsync(1).Result); Put("log.grid1", s.GetGridAsync(1, 1).Result);
    Put("log.exceptions", s.GetExceptionsAsync(1).Result, keep: true); Put("log.rules", s.GetRulesAsync(1).Result, keep: true); Put("log.categoryRules", s.GetCategoryRulesAsync(1).Result, keep: true);
    Put("log.templates", s.GetTemplatesAsync(1).Result, keep: true); Put("log.categories", s.GetCategoriesAsync(1).Result, keep: true);
    var monday = DateOnly.FromDateTime(DateTime.Today); monday = monday.AddDays(-(((int)monday.DayOfWeek + 6) % 7));
    JsonNode Campaigns(bool ended)
    {
        var a = JsonSerializer.SerializeToNode(s.GetCampaignsAsync(1, ended).Result, web)!.AsArray();
        foreach (var c in a) foreach (var k in new[] { "startDate", "endDate" }) c![k] = DateOnly.Parse(c[k]!.GetValue<string>(), CultureInfo.InvariantCulture).DayNumber - monday.DayNumber;
        return a;
    }
    Put("log.campaigns", Campaigns(false)); Put("log.campaigns.ended", Campaigns(true), keep: true);

    var day = new DateTime(2031, 3, 3, 0, 0, 0, DateTimeKind.Utc);
    var past = new DateTime(2025, 1, 7, 0, 0, 0, DateTimeKind.Utc);
    // Heures tirees avec une graine : tout un jour a venir, une demi-journee passee (chargee).
    Try("log.generate.future", () => s.GenerateAsync(1, new GenerationRequestDto(day, day.AddHours(24), true, true, 42, 0, false)).Result);
    Try("log.generate.past", () => s.GenerateAsync(1, new GenerationRequestDto(past.AddHours(6), past.AddHours(13), true, true, 7, 0, false)).Result);
    for (int i = 0; i < 24; i++) Put($"log.hour.{i}", s.GetHoursAsync(1, day.AddHours(i), day.AddHours(i + 1)).Result[0], keep: i == 9);
    for (int i = 6; i < 13; i++) Put($"log.past.{i}", s.GetHoursAsync(1, past.AddHours(i), past.AddHours(i + 1)).Result[0], keep: i == 6);
    Try("log.generate.again", () => s.GenerateAsync(1, new GenerationRequestDto(day, day.AddHours(24), true, true, 43, 0, false)).Result);
    Try("log.screens", () => s.GenerateAsync(1, new GenerationRequestDto(day, day.AddHours(24), true, false, 42, 1, false)).Result);
    Try("log.screens.hours", () => s.GetHoursAsync(1, day, day.AddDays(1), 1).Result);
    Try("log.preview", () => s.PreviewGenerationAsync(1, day, day.AddDays(8)).Result);
    Try("log.preview.1", () => s.PreviewGenerationAsync(1, day.AddHours(-3), day.AddDays(1), 1).Result);
    Try("log.report", () => s.CampaignReportAsync(1, 1, day, day.AddDays(2)).Result);

    LogHourDto Hour(int i) => s.GetHoursAsync(1, day.AddHours(i), day.AddHours(i + 1)).Result[0];
    long Id(int hour, int index) => Hour(hour).Entries[index].Id;
    int Index(int hour, Func<LogEntryDto, bool> f) => Hour(hour).Entries.ToList().FindIndex(x => f(x));
    for (int i = 0; i < 24; i += 3)
    {
        int n = Hour(i).Entries.Count;
        Try($"log.edit.{i}.replace", () => s.ReplaceEntryAsync(1, Id(i, 3)).Result);
        Try($"log.edit.{i}.removeTop", () => s.RemoveEntryAsync(1, Id(i, 0)).Result);
        Try($"log.edit.{i}.moveDown", () => s.MoveEntryAsync(1, Id(i, 0), 9).Result);
        Try($"log.edit.{i}.moveUp", () => s.MoveEntryAsync(1, Id(i, n - 2), 4).Result);
        Try($"log.edit.{i}.moveSoft", () => s.MoveEntryAsync(1, Id(i, Index(i, x => x.Timing == 2)), int.MaxValue).Result);
        Try($"log.edit.{i}.insert", () => s.InsertEntryAsync(1, day.AddHours(i), 5, 123_457).Result);
        Try($"log.edit.{i}.insertEnd", () => s.InsertEntryAsync(1, day.AddHours(i), int.MaxValue, -9).Result);
        Try($"log.edit.{i}.screenLine", () => s.RemoveEntryAsync(1, Id(i, Index(i, x => x.ScreenListId == 1))).Result);
        Try($"log.edit.{i}.overlay", () => s.SetOverlayAsync(1, Id(i, Index(i, x => x.Kind == ItemKind.Music)), new VoiceOverlayDto(5, "/v.wav", "VT x", 9000, 100, 8900, 20_000)).Result);
        Try($"log.edit.{i}.overlayBad", () => s.SetOverlayAsync(1, Id(i, Index(i, x => x.Kind == ItemKind.Music)), new VoiceOverlayDto(5, "/v.wav", "VT x", 9000, 100, 8900, 2_000_000)).Result);
        Try($"log.edit.{i}.overlayOff", () => s.SetOverlayAsync(1, Id(i, Index(i, x => x.Kind == ItemKind.Music)), null).Result);
        var track = new VoiceTrackDto(77, "/vt/77.wav", 12_000, new CuePointsDto(100, 11_900, null, null, 11_000, null, 500, 0), day, "alice", "VT neuf");
        Try($"log.edit.{i}.vtBefore", () => s.InsertVoiceTrackAsync(1, Id(i, Index(i, x => x.Timing != 0)), true, track, null, null).Result);
        Try($"log.edit.{i}.vtAfter", () => s.InsertVoiceTrackAsync(1, Id(i, Index(i, x => x.Kind == ItemKind.Music)), false, track, new CuePointsDto(0, null, null, null, 150_000, null, 2500, 0), new VoiceDuckDto(-9, 300, 600)).Result);
        for (int p = 0; p < 26; p += 5)
        {
            int pp = p;
            Try($"log.edit.{i}.previewScreen.{p}", () => s.PreviewScreenMoveAsync(1, day.AddHours(i), 1, pp).Result);
        }
        Try($"log.edit.{i}.screenOff", () => s.RemoveScreenLineFromHourAsync(1, day.AddHours(i), 1, Id(i, Index(i, x => x.ScreenListId == 1) + 1)).Result);
        Try($"log.edit.{i}.screenMove", () => s.MoveScreenInHourAsync(1, day.AddHours(i), 1, 3, Hour(i).Version).Result);
        Try($"log.edit.{i}.screenMoveOld", () => s.MoveScreenInHourAsync(1, day.AddHours(i), 1, 3, 1).Result);
        // Ecran a heure fixe : la ligne qui prend la place herite du repere.
        int top = Index(i, x => x.ScreenListId == 2);
        Try($"log.edit.{i}.fixScreen", () => s.MoveScreenInHourAsync(1, day.AddHours(i), 2, 0, null, ScreenMoveTiming.KeepFixed).Result);
        Try($"log.edit.{i}.screenGone", () => s.RemoveScreenFromHourAsync(1, day.AddHours(i), 1).Result);
        Try($"log.edit.{i}.bulk", () => s.RemoveEntriesAsync(1, new[] { Id(i, 4), Id(i, 5), Id(i, 0), Id(i, Index(i, x => x.ScreenListId == 2)), 424242 }).Result);
        Try($"log.edit.{i}.free", () => s.SetHourFreeAsync(1, day.AddHours(i), true).Result);
        Try($"log.edit.{i}.unfree", () => s.SetHourFreeAsync(1, day.AddHours(i), false).Result);
    }
    // Voix preparees
    Try("log.voices", () => s.GetVoiceTrackScheduleAsync(1, new DateOnly(2031, 3, 3), 2).Result);
    Try("log.voices.past", () => s.GetVoiceTrackScheduleAsync(1, new DateOnly(2025, 1, 7), 1).Result);
    Try("log.voices.bad", () => s.GetVoiceTrackScheduleAsync(1, new DateOnly(2025, 1, 7), 15).Result);
    long slot = Id(10, Index(10, x => x.IsEmptyVoiceSlot));
    Try("log.slot.fill", () => s.FillVoiceSlotAsync(1, slot, new VoiceSlotFillRequest(88, new CuePointsDto(0, null, null, null, 100_000, null, 1500, 0), new VoiceDuckDto())).Result);
    Try("log.slot.refill", () => s.FillVoiceSlotAsync(1, slot, new VoiceSlotFillRequest(89, new CuePointsDto(0, null, null, null, 5_000, null, null, 0), null)).Result);
    Try("log.voices.filled", () => s.GetVoiceTrackScheduleAsync(1, new DateOnly(2031, 3, 3)).Result);
    Try("log.slot.locked", () => s.GenerateAsync(1, new GenerationRequestDto(day.AddHours(10), day.AddHours(11), true, true, 1, 0, false)).Result);
    Try("log.slot.clear", () => s.ClearVoiceSlotAsync(1, slot).Result);
    Try("log.slot.none", () => s.ClearVoiceSlotAsync(1, Id(10, 0)).Result);
    Try("log.slot.past", () => s.ClearVoiceSlotAsync(1, s.GetHoursAsync(1, past.AddHours(8), past.AddHours(9)).Result[0].Entries.First(x => x.IsVoiceSlot).Id).Result);
    // Heure chargee
    s.MarkLoaded(day.AddHours(13));
    Try("log.loaded.regen", () => s.RegenerateLoadedHourAsync(1, day.AddHours(13), false).Result);
    Try("log.loaded.regenBad", () => s.RegenerateLoadedHourAsync(1, day.AddHours(13), true, "autre").Result);
    Try("log.loaded.regenPlanned", () => s.RegenerateLoadedHourAsync(1, day.AddHours(14), false).Result);
    Try("log.loaded.regenNone", () => s.RegenerateLoadedHourAsync(1, day.AddHours(40), false).Result);
    Try("log.loaded.regenPast", () => s.RegenerateLoadedHourAsync(1, past.AddHours(7), false).Result);
    Try("log.loaded.reloadNothing", () => s.ReloadLoadedHourAsync(1, day.AddHours(13), false).Result);
    Try("log.loaded.edit", () => s.RemoveEntryAsync(1, Id(13, 1)).Result);
    Try("log.loaded.reload", () => s.ReloadLoadedHourAsync(1, day.AddHours(13), false).Result);
    Try("log.loaded.reloadBad", () => s.ReloadLoadedHourAsync(1, day.AddHours(13), true, "x").Result);
    Try("log.loaded.reloadYes", () => s.ReloadLoadedHourAsync(1, day.AddHours(13), true, "demo-reload-2").Result);
    Try("log.loaded.hour", () => Hour(13));
    Try("log.loaded.screen", () => s.RemoveScreenFromHourAsync(1, day.AddHours(13), 1).Result);
    Try("log.loaded.freeBefore", () => s.SetHourFreeAsync(1, day.AddHours(12), true).Result);
    Try("log.loaded.free", () => s.SetHourFreeAsync(1, day.AddHours(13), true).Result);
    Try("log.loaded.freePast", () => s.SetHourFreeAsync(1, past.AddHours(7), true).Result);
    Try("log.loaded.bulk", () => s.RemoveEntriesAsync(1, new[] { Id(13, 1), Id(14, 3), Id(14, 0) }).Result);
    // Ecrans dans leur liste
    var spots = s.GetHoursAsync(1, day.AddHours(16), day.AddHours(17), 1).Result[0].Entries;
    Try("log.bulk.screen", () => s.RemoveEntriesAsync(1, new[] { spots[2].Id, spots[1].Id }).Result);
    Try("log.export.m3u", () => s.ExportHourAsync(1, day.AddHours(16), "M3U").Result);
    Try("log.export.xml", () => s.ExportHourAsync(1, day.AddHours(16), "xml").Result);
    Try("log.export.none", () => s.ExportHourAsync(1, day.AddHours(16), "xml", 2).Result);
    Try("log.import", () => s.ImportHourAsync(1, day.AddHours(30), "#EXTM3U\na.mp3\n\nb.mp3\n #c\n <x").Result);
    Try("log.import.xml", () => s.ImportHourAsync(1, day.AddHours(31), " <LogHour><Entry a/><Entry b/><Entry/></LogHour>", 2).Result);
    Try("log.import.empty", () => s.ImportHourAsync(1, day.AddHours(30), "#rien").Result);
    // Referentiel
    Try("ref.list.save", () => s.SaveListAsync(new LogListDto(0, 1, "NEW", "Neuve", null, 3)).Result);
    Try("ref.list.delete", () => s.DeleteListAsync(1, 0).Result);
    Try("ref.clock.delete", () => s.DeleteClockAsync(1, 1).Result);
    Try("ref.clock.save", () => s.SaveClockAsync(new ClockDto(0, 1, " noël ", "Noël", null, null, new[] { new ClockSlotDto(0, 5, ClockSlotKind.Condition, "C", 0, 0, null, null, new PickSourceDto(null, null, null, null, null, null, null, null), null, null), new ClockSlotDto(0, 2, ClockSlotKind.Template, "T", 0, 0, null, 3, new PickSourceDto(null, null, null, null, null, null, null, null), null, null) })).Result);
    Try("ref.clock.same", () => s.SaveClockAsync(new ClockDto(0, 1, "std", "Autre", null, null, Array.Empty<ClockSlotDto>())).Result);
    Try("ref.clocks", () => s.GetClocksAsync(1).Result);
    Try("ref.templates", () => s.GetTemplatesAsync(1).Result);
    Try("ref.template.delete", () => s.DeleteTemplateAsync(1, 3).Result);
    Try("ref.template.save", () => s.SaveTemplateAsync(new MusicTemplateDto(0, 1, "éte", "Été", null, new[] { new MusicTemplateSlotDto(0, 3, null, new PickSourceDto(1, null, null, null, null, null, null, null), 2), new MusicTemplateSlotDto(0, 1, null, new PickSourceDto(1, null, null, null, null, null, null, null), 2), new MusicTemplateSlotDto(0, 9, null, new PickSourceDto(2, null, null, null, null, null, null, null), 1) })).Result);
    Try("ref.template.gone", () => s.SaveTemplateAsync(new MusicTemplateDto(99, 1, "X", "X", null, new[] { new MusicTemplateSlotDto(0, 3, null, new PickSourceDto(1, null, null, null, null, null, null, null), 2) })).Result);
    Try("ref.template.deleteOk", () => s.DeleteTemplateAsync(1, 4).Result);
    Try("ref.grid.bad", () => { s.SetGridAsync(1, new[] { new GridAssignmentDto(1, 1, 1, "zzz") }).Wait(); return null; });
    Try("ref.grid.seq", () => { s.SetGridAsync(1, new[] { new GridAssignmentDto(1, 1, 1, "default", 0, 55) }).Wait(); return null; });
    Try("ref.exception.add", () => s.AddExceptionAsync(1, new GridExceptionDto(0, new DateOnly(2026, 12, 25), null, 2, null)).Result);
    Try("ref.exceptions", () => s.GetExceptionsAsync(1).Result);
    Try("ref.campaign.bad", () => s.SaveCampaignAsync(new AdCampaignDto(0, 1, "X", null, 4, new DateOnly(2026, 2, 2), new DateOnly(2026, 2, 1), 1, true, null, Array.Empty<AdCampaignSlotDto>())).Result);
    Try("ref.campaign.save", () => s.SaveCampaignAsync(new AdCampaignDto(0, 1, "X", null, 4, new DateOnly(2026, 2, 2), new DateOnly(2026, 2, 3), 1, true, null, Array.Empty<AdCampaignSlotDto>())).Result);
    Try("ref.campaign.report", () => s.CampaignReportAsync(1, 9, day, day).Result);
}
var opts = new JsonSerializerOptions { WriteIndented = true, Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
File.WriteAllText(Path.Combine(outDir, "golden.json"), golden.ToJsonString(opts) + "\n");
File.WriteAllText(Path.Combine(outDir, "full.json"), full.ToJsonString(opts) + "\n");
