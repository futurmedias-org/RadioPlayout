using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Health;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.Secours;
using Radio.Server.Data;

/// <summary>
/// L'antenne d'une station sur une base SQLite neuve : événements et actions, playlist en base, bouche-trous et secours tirés, lectures du flux de secours.
/// Chaque étape est « service arguments » (JSON), sa valeur est ce que le service rend ou refuse ; à la fin, le contenu de toutes les tables.
/// </summary>
internal static partial class CoreSections
{
    private const string Hooks = "<ActionList version=\\\"1\\\"><InsertHook count=\\\"2\\\"/></ActionList>";
    private const string Media = "<ActionList version=\\\"1\\\" name=\\\"Pub &amp; &lt;été&gt;\\\"><InsertMedia mediaItemId=\\\"3\\\" position=\\\"next\\\"/><SetMode mode=\\\"Auto\\\"/></ActionList>";
    private const string Output = "\"serverKind\":0,\"host\":\"127.0.0.1\",\"port\":8000,\"user\":\"source\",\"password\":\"x\",\"bitrateKbps\":128,\"sampleRate\":48000,\"channels\":2,\"isPublic\":true,\"metadataMode\":2,\"metadataDelaySeconds\":8,\"metadataMount\":\"/meta\"";
    private const string Cues = "{\"cueInMs\":500,\"cueOutMs\":180000,\"introEndMs\":9000,\"outroStartMs\":170000,\"segueMs\":176000,\"gainDb\":-1.5}";

    private static readonly string[] PlayoutSteps =
    {
        // Événements, liaisons et listes d'actions
        $$"""evenement {"id":0,"stationId":1,"name":"Pub du midi","isEnabled":true,"schedule":{"kind":1,"daysMask":0,"hoursMask":4096,"minutes":"0,30","second":5,"leadSeconds":10},"actionsXml":"{{Media}}"}""",
        $$"""evenement {"id":0,"stationId":1,"name":"Élection","isEnabled":true,"schedule":{"kind":0,"onceLocal":"2040-06-12T20:00:00","daysMask":0,"hoursMask":0,"minutes":"0","second":0,"leadSeconds":0},"actionsXml":"{{Hooks}}"}""",
        $$"""evenement {"id":0,"stationId":1,"name":"Semaine","isEnabled":false,"schedule":{"kind":2,"daysMask":62,"hoursMask":0,"minutes":"45, 0,15","second":0,"fromDate":"2026-01-01","toDate":"2026-12-31","leadSeconds":0},"actionsXml":"{{Hooks}}"}""",
        $$"""evenement {"id":0,"stationId":1,"name":"Pub du midi","isEnabled":true,"schedule":{"kind":1,"daysMask":0,"hoursMask":4096,"minutes":"15","second":0,"leadSeconds":0},"actionsXml":"{{Hooks}}"}""",
        $$"""evenement {"id":2,"stationId":1,"name":"Élection (renommé)","isEnabled":true,"schedule":{"kind":0,"onceLocal":"2040-06-12T20:00:00","daysMask":0,"hoursMask":0,"minutes":"0","second":0,"leadSeconds":0},"actionsXml":"{{Hooks}}"}""",
        $$"""evenement {"id":0,"stationId":1,"name":"Sans date","isEnabled":true,"schedule":{"kind":0,"daysMask":0,"hoursMask":0,"minutes":"0","second":0,"leadSeconds":0},"actionsXml":"{{Hooks}}"}""",
        $$"""evenement {"id":0,"stationId":1,"name":"Minute","isEnabled":true,"schedule":{"kind":1,"daysMask":0,"hoursMask":0,"minutes":"61","second":0,"leadSeconds":0},"actionsXml":"{{Hooks}}"}""",
        """evenement {"id":0,"stationId":1,"name":"Racine","isEnabled":true,"schedule":{"kind":1,"daysMask":0,"hoursMask":0,"minutes":"0","second":0,"leadSeconds":0},"actionsXml":"<Autre/>"}""",
        """evenement {"id":0,"stationId":1,"name":"Action","isEnabled":true,"schedule":{"kind":1,"daysMask":0,"hoursMask":0,"minutes":"0","second":0,"leadSeconds":0},"actionsXml":"<ActionList><Danser/></ActionList>"}""",
        """evenement {"id":0,"stationId":1,"name":"Version","isEnabled":true,"schedule":{"kind":1,"daysMask":0,"hoursMask":0,"minutes":"0","second":0,"leadSeconds":0},"actionsXml":"<ActionList version=\"9\"/>"}""",
        $$"""liaison {"id":0,"stationId":1,"kind":1,"key":"JINGLE","name":"Bouton","isEnabled":true,"actionsXml":"{{Media}}"}""",
        $$"""liaison {"id":0,"stationId":1,"kind":4,"key":"api","isEnabled":false,"actionsXml":"{{Hooks}}"}""",
        $$"""liaison {"id":0,"stationId":1,"kind":1,"key":"JINGLE","name":"Bouton","isEnabled":false,"actionsXml":"{{Hooks}}"}""",
        $$"""liaison {"id":0,"stationId":1,"kind":1,"key":" ","isEnabled":true,"actionsXml":"{{Hooks}}"}""",
        """liaison {"id":0,"stationId":1,"kind":1,"key":"K","isEnabled":true,"actionsXml":"<ActionList><InsertHook count=\"0\"/></ActionList>"}""",
        $$"""liste {"id":0,"stationId":1,"name":"Ouverture","xml":"{{Media}}"}""",
        $$"""liste {"id":0,"stationId":1,"name":"Fermeture","xml":"{{Hooks}}"}""",
        $$"""liste {"id":0,"stationId":1,"name":"Ouverture","xml":"{{Hooks}}"}""",
        $$"""liste {"id":0,"stationId":1,"name":"","xml":"{{Hooks}}"}""",
        """liste {"id":0,"stationId":1,"name":"L","xml":"<ActionList><RunList/></ActionList>"}""",
        """evenements {}""",
        """liaisons {}""",
        """listes {}""",
        """definitions {}""",
        """declenche {"id":1,"at":"2026-09-21T10:00:00Z"}""",
        """export {"station":1}""",
        """export {"station":9}""",
        """copie {"station":2,"replace":false}""",
        """import {"station":2,"xml":"<RadioEvents><Event name=\"Pub du midi\"><ActionList/></Event><Binding kind=\"rest\"><ActionList/></Binding><List name=\"Fermeture\"><ActionList/></List></RadioEvents>"}""",
        """evenements {"station":2}""",
        """liaisons {"station":2}""",
        """listes {"station":2}""",
        """import {"station":2,"replace":true,"xml":"<RadioEvents version=\"1\"><Event name=\"Seul\" kind=\"weekly\" days=\"3\" minutes=\"5\" from=\"2026-02-01\" enabled=\"false\" once=\"2026-02-01T10:20:30\"><ActionList/></Event></RadioEvents>"}""",
        """evenements {"station":2}""",
        """liaisons {"station":2}""",
        """import {"station":2,"xml":"<Autre/>"}""",
        """import {"station":2,"xml":"<RadioEvents version=\"2\"/>"}""",
        """import {"station":2,"xml":"<RadioEvents><Event name=\"a\"/></RadioEvents>"}""",
        """import {"station":2,"xml":"<RadioEvents><Event><ActionList/></Event></RadioEvents>"}""",
        """import {"station":2,"xml":"<RadioEvents><Binding><ActionList/></Binding></RadioEvents>"}""",
        """import {"station":2,"xml":"<RadioEvents><List><ActionList/></List></RadioEvents>"}""",
        """import {"station":2,"xml":"<RadioEvents><Autre><ActionList/></Autre></RadioEvents>"}""",
        """import {"station":2,"xml":"<RadioEvents><Event name=\"a\" minutes=\"75\"><ActionList/></Event></RadioEvents>"}""",
        """evenements {"station":2}""",
        """evenement-supprime {"name":"Semaine"}""",
        """evenement-supprime {"name":"Semaine"}""",
        """liaison-supprimee {"id":2}""",
        """liaison-supprimee {"id":2}""",
        """liste-supprimee {"name":"Fermeture"}""",
        """liste-supprimee {"name":"Fermeture"}""",
        // Bouche-trous et secours
        """reglages {}""",
        """reglages {"cli":"GOLD"}""",
        """trou {"seed":1,"gapMs":45000,"at":"2026-09-21T10:59:15Z"}""",
        """trou {"seed":1,"gapMs":400000,"at":"2026-09-21T10:53:20Z"}""",
        """trou {"seed":7,"gapMs":1500000,"at":"2026-09-21T11:35:00Z"}""",
        """secours {"seed":3,"count":3,"at":"2026-09-21T10:20:00Z"}""",
        """reglage {"key":"court","value":"jin; inconnue ,JIN"}""",
        """reglage {"key":"long","value":"club,GOLD,Z_HORS"}""",
        """reglage {"key":"secours","value":" club "}""",
        """reglages {}""",
        """reglages {"cli":"RIEN"}""",
        """trou {"seed":1,"gapMs":45000,"at":"2026-09-21T10:59:15Z"}""",
        """trou {"seed":2,"gapMs":61000,"at":"2026-09-21T10:58:59Z"}""",
        """trou {"seed":3,"gapMs":900000,"at":"2026-09-21T10:45:00Z"}""",
        """secours {"seed":4,"count":4,"at":"2026-09-21T10:40:00Z"}""",
        """secours {"seed":5,"count":2,"at":"2026-09-21T10:40:00Z","cli":2}""",
        """reglage {"key":"long","value":"Z_HORS"}""",
        """trou {"seed":3,"gapMs":300000,"at":"2026-09-21T10:55:00Z"}""",
        // Playlist en base
        $$"""lignes [{"id":0,"mediaItemId":1,"kind":0,"title":"À l'antenne","artist":"A","filePath":"/m/1.mp3","durationMs":180000,"cues":{{Cues}},"timing":0,"fadeOutMs":2500,"status":2,"startedAtUtc":"2026-09-21T10:28:00Z","note":"note"},{"id":0,"kind":1,"title":"Jingle","artist":"","filePath":"/m/j.mp3","durationMs":8000,"cues":{},"timing":2,"fixedTimeUtc":"2026-09-21T11:00:00Z","fadeOutMs":0,"status":1,"origin":1,"logHourUtc":"2026-09-21T11:00:00Z","scheduledAtUtc":"2026-09-21T11:00:00Z","screen":"Écran 1"},{"id":0,"mediaItemId":2,"kind":0,"title":"Sauté","artist":"B","filePath":"/m/2.mp3","durationMs":180000,"cues":{},"timing":1,"fixedTimeUtc":"2026-09-21T11:02:00Z","fadeOutMs":300,"status":4,"startedAtUtc":"2026-09-21T10:20:00Z","endedAtUtc":"2026-09-21T10:21:00Z"}]""",
        """base {}""",
        """jouees {"count":60}""",
        """retire {"title":"Jingle"}""",
        """base {}""",
        """recharge {}""",
        """base {}""",
        // Flux de secours : ce qu'il lit
        $$"""sortie {"id":0,"stationId":1,"name":"web","isEnabled":true,"mount":"/radio","codec":0,"processorCommand":"lame -",{{Output}}}""",
        $$"""sortie {"id":0,"stationId":1,"name":"externe","isEnabled":true,"mount":"/flux","codec":0,{{Output}}}""",
        $$"""sortie {"id":0,"stationId":1,"name":"aac","isEnabled":true,"mount":"/radio-aac","codec":1,{{Output}}}""",
        """relais {"name":"externe","mount":"radio"}""",
        """relais {"name":"externe","mount":"radio-aac"}""",
        """relais {"name":"aac","mount":"radio"}""",
        """relais {"name":"web","mount":"radio"}""",
        """verrou {"kind":2,"name":"Studio A","at":"2026-09-21T10:30:00Z","seconds":30}""",
        """stations {}""",
        """stations {"codes":["radio","AUTRE","RIEN"]}""",
        """direct {"at":"2026-09-21T10:30:10Z"}""",
        """direct {"at":"2026-09-21T10:45:00Z"}""",
        """plan {"at":"2026-09-21T10:30:10Z","hours":2}""",
        """libre {"hour":"2026-09-21T10:00:00Z"}""",
        """plan {"at":"2026-09-21T11:30:00Z","hours":1}""",
        """couverture {"text":null}""",
        """couverture {"text":" radio , autre,"}""",
        """couverture {"text":"*"}""",
        """couverture {"text":"RADIO,*"}""",
        """pret {"code":"RADIO"}""",
        """pret {"code":"RADIO","house":{"host":"127.0.0.1","port":8000}}""",
        """pret {"code":"RADIO","house":{"host":"localhost","port":8000}}""",
        """pret {"code":"RADIO","house":{"host":"icecast","port":8000}}""",
        """pret {"code":"AUTRE"}""",
        """pret {"code":"AUTRE","house":{"host":"127.0.0.1","port":8000}}""",
        """pret {"code":"RADIO","change":{"isEnabled":false}}""",
        """pret {"code":"RADIO","change":{"codec":2}}""",
        """pret {"code":"RADIO","change":{"codec":3}}""",
        """pret {"code":"RADIO","change":{"mount":"RADIO/"}}""",
        // Relevés d'Icecast
        """releve {"icestats":{}}""",
        """releve {"icestats":{"source":{"listenurl":"http://h:8000/radio","stream_start":"x"}}}""",
        """releve {"icestats":{"source":{"listenurl":"http://h:8000/radio","listeners":0}}}""",
        """releve {"icestats":{"source":[{"listenurl":"http://h:8000/b%C3%A9","stream_start_iso8601":null},{"listenurl":"http://h/a?x=1#y","stream_start":"x"},{"listenurl":"pas une adresse","stream_start":"x"},{"listenurl":5,"stream_start":"x"},{"stream_start":"x"},7,null]}}""",
        """releve {"icestats":{"source":"texte"}}""",
        """releve {"icestats":{"source":[]}}""",
        """releve {}""",
        // Codes, noms hors antenne et textes de santé
        """codes " MUS ;jin,,Mus; ÉTÉ,été ,"  """,
        """codes null""",
        """hors-antenne ["","  ","> Corbeille"," >x","Z","z","Z_HORS","Z ARCHIVES","ZZtop","Zouk","zz","Zéro","Z9","MUS",null]""",
        """niveau [0,-0.4,-0.5,-0.6,-1.5,-2.5,-12.5,-59.4,-99.4,-119.6,-120,-121]""",
        """encodeur {"state":2,"stalledSeconds":0.4}""",
        """encodeur {"state":2,"stalledSeconds":12.5,"restarts":1}""",
        """encodeur {"state":3,"lastError":"refus","reconnects":4}""",
        """encodeur {"state":3}""",
        """encodeur {"state":4,"lastError":"ffmpeg introuvable"}""",
        """encodeur {"state":0}""",
    };

    [GeneratedRegex("\"nextUtc\":(\"[^\"]*\"|null)")]
    private static partial Regex Next();

    [GeneratedRegex(@" le \d\d/\d\d \\u00E0 \d\d:\d\d par")]
    private static partial Regex Edited();

    [GeneratedRegex("exportedUtc=\\\\?\"[^\"]*\"")]
    private static partial Regex Exported();

    public static async Task PlayoutAsync()
    {
        using var lines = new Lines("playout.txt");
        string work = Directory.CreateTempSubdirectory("radio-ref-").FullName;
        try
        {
            var options = new DbContextOptionsBuilder<RadioDbContext>().UseSqlite($"Data Source={Path.Combine(work, "radio.db")}").Options;
            RadioDbContext Db() => new(options);
            await using var air = await PlayoutRunner.CreateAsync(Db);
            string Clean(string text) => Edited().Replace(Exported().Replace(CleanNow(text), "exportedUtc=<maintenant>"), " <maintenant> par");
            foreach (var step in PlayoutSteps)
            {
                string key = step.Trim();
                int at = key.IndexOf(' ');
                lines.Add(key, Clean(await TryAsync(() => air.RunAsync(key[..at], JsonNode.Parse(key[at..])))));
            }
            await air.FlushAsync();
            await DumpAsync(Db, lines, Clean);
        }
        finally { Directory.Delete(work, true); }
    }

    private sealed class PlayoutRunner : IAsyncDisposable
    {
        private static readonly DateTime Noon = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);
        private readonly Func<RadioDbContext> _db;
        private readonly DurableWriter _writer;
        private PlaylistStore _store;
        private readonly EventService _events;

        private PlayoutRunner(Func<RadioDbContext> db)
        {
            _db = db;
            _writer = new DurableWriter(db);
            _store = new PlaylistStore(1, db, _writer);
            _events = new EventService(db);
        }

        /// <summary>Deux stations ; pour la première, six catégories (dont deux hors antenne), cent titres et trois heures de log.</summary>
        public static async Task<PlayoutRunner> CreateAsync(Func<RadioDbContext> open)
        {
            using (var db = open())
            {
                await db.Database.EnsureCreatedAsync();
                foreach (var code in new[] { "RADIO", "AUTRE" })
                {
                    db.Stations.Add(new Station { Code = code, Name = "Station " + code, TimeZone = "Europe/Paris" });
                    await db.SaveChangesAsync();
                }
                foreach (var (code, name, kind, parent) in new (string, string, ItemKind, int?)[]
                {
                    ("MUS", "Musique", ItemKind.Music, null), ("GOLD", " Classiques ", ItemKind.Music, 1), ("CLUB", "", ItemKind.Music, null), ("JIN", "Jingles", ItemKind.Jingle, null),
                    ("Z_HORS", "Hors diffusion", ItemKind.Music, null), ("CORB", "> Corbeille", ItemKind.Music, 1),
                })
                {
                    db.Categories.Add(new Category { StationId = 1, Code = code, Name = name, Kind = kind, ParentId = parent });
                    await db.SaveChangesAsync();
                }
                for (int i = 0; i < 100; i++)
                {
                    int category = 1 + i % 6, ms = category == 4 ? 5000 + i * 100 : 150_000 + i * 37 % 60 * 1000;
                    if (i == 6) ms = 3_600_000; // une émission : jamais un bouche-trou
                    var item = new MediaItem
                    {
                        StationId = 1, CategoryId = category, Kind = category == 4 ? ItemKind.Jingle : ItemKind.Music, FilePath = $"/m/{i}.mp3", FilePathHash = RadioDbContext.HashPath($"/m/{i}.mp3"), Title = $"Titre {i:D3}",
                        Artist = $"Artiste {i % 23}", SearchText = "x", DurationMs = ms, AutoCueOutMs = ms, AutoSegueMs = ms - 3000, ReplayGainDb = -(i % 5) / 2.0, Energy = 1 + i % 10, AddedAt = Noon, UpdatedAt = Noon,
                    };
                    db.MediaItems.Add(item);
                    await db.SaveChangesAsync();
                }
                db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = 5, CategoryId = 3, AddedAt = Noon });
                db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = 7, CategoryId = 3, AddedAt = Noon });
                await db.SaveChangesAsync();
            }
            var scheduling = new SchedulingService(open);
            await scheduling.CreateDefaultProgrammingAsync(1);
            await scheduling.GenerateAsync(1, Noon, Noon.AddHours(3), new GenerationOptions(Seed: 3));
            var runner = new PlayoutRunner(open);
            await runner._store.LoadAsync();
            return runner;
        }

        public Task<bool> FlushAsync() => _writer.FlushAsync(TimeSpan.FromSeconds(20));

        public ValueTask DisposeAsync() => _writer.DisposeAsync();

        private static string Json<T>(T value) => JsonSerializer.Serialize(value, Web);
        private static T Dto<T>(JsonNode? value) => value.Deserialize<T>(Web)!;
        private static string Entries(IEnumerable<PlaylistEntry> entries) => Json(entries.Select(PlaylistStore.ToDto));
        private static string Schedule(EventDto e) => Next().Replace(Json(e), m => m.Value.EndsWith("null") ? m.Value : "\"nextUtc\":<date>");
        private static string? Text(JsonNode? a, string key) => a![key]?.GetValue<string>();
        private static DateTime At(JsonNode? a, string key = "at") => Dto<DateTime>(a![key]);

        public async Task<string?> RunAsync(string what, JsonNode? a)
        {
            int Int(string key, int fallback) => a![key]?.GetValue<int>() ?? fallback;
            int station = a is JsonObject o ? o["station"]?.GetValue<int>() ?? 1 : 1;
            switch (what)
            {
                case "evenement": return Schedule(await _events.SaveEventAsync(Dto<EventDto>(a), "prog"));
                case "liaison": return Json(await _events.SaveBindingAsync(Dto<TriggerBindingDto>(a)));
                case "liste": return Json(await _events.SaveListAsync(Dto<ActionListDto>(a)));
                case "evenements": return string.Join("\n", (await _events.GetEventsAsync(station)).Select(Schedule));
                case "liaisons": return Json(await _events.GetBindingsAsync(station));
                case "listes": return Json(await _events.GetListsAsync(station));
                case "definitions":
                    var d = await _events.LoadDefinitionsAsync(station);
                    return string.Join("\n", d.Events.Select(e => $"{e.Id}|{e.Name}|{e.IsEnabled}|{Json(e.Schedule.ToDto())}|{e.Actions.Name}|{e.Actions.ToXml()}")
                        .Concat(d.Bindings.Select(b => $"{b.Id}|{b.Kind}|{b.Key}|{b.Name}|{b.IsEnabled}|{b.Actions.Name}|{b.Actions.ToXml()}")).Concat(d.Lists.Select(l => $"{l.Name}|{l.ToXml()}")));
                case "declenche": await _events.MarkFiredAsync(Int("id", 0), At(a)); return null;
                case "export": return await _events.ExportXmlAsync(station);
                case "copie": return (await _events.ImportXmlAsync(station, await _events.ExportXmlAsync(1), a!["replace"]!.GetValue<bool>())).ToString();
                case "import": return (await _events.ImportXmlAsync(station, Text(a, "xml")!, a!["replace"]?.GetValue<bool>() ?? false)).ToString();
                case "evenement-supprime": return (await _events.DeleteEventAsync(1, Text(a, "name")!)).ToString();
                case "liaison-supprimee": return (await _events.DeleteBindingAsync(1, Int("id", 0))).ToString();
                case "liste-supprimee": return (await _events.DeleteListAsync(1, Text(a, "name")!)).ToString();

                case "reglage":
                    string value = Text(a, "value")!;
                    string key = Text(a, "key") switch { "court" => ServerSettingsStore.FillerShortKey("RADIO"), "long" => ServerSettingsStore.FillerLongKey("RADIO"), _ => ServerSettingsStore.EmergencyCategoryKey("RADIO") };
                    await new ServerSettingsStore(_db).SetAsync(key, value);
                    return null;
                case "reglages":
                    Station row;
                    using (var db = _db()) row = await db.Stations.AsNoTracking().SingleAsync(s => s.Id == 1);
                    return string.Join("\n", await AirFillSettings.DescribeAsync(_db, row, Text(a, "cli")));
                case "trou":
                {
                    var gap = TimeSpan.FromMilliseconds(Int("gapMs", 0));
                    var fill = await Fill(a!).PickGapFillerAsync(new GapFillRequest(gap, At(a), At(a) + gap), default);
                    return fill is null ? null : fill.Source + "\n" + Entries(fill.Entries);
                }
                case "secours":
                {
                    int before = _store.Playlist.Snapshot().Count;
                    int added = await Fill(a!).EmergencyFillAsync(Int("count", 1), default);
                    return added + "\n" + Entries(_store.Playlist.Snapshot().Skip(before));
                }

                case "lignes": _store.Playlist.AppendRange(Dto<List<PlaylistEntryDto>>(a).Select(PlaylistStore.FromDto)); return Entries(_store.Playlist.Snapshot());
                case "jouees":
                    _store.Playlist.AppendRange(Enumerable.Range(0, Int("count", 0)).Select(i => new PlaylistEntry
                    {
                        Title = $"Joué {i}", FilePath = "/m/x.mp3", DurationMs = 1000, Status = EntryStatus.Played, StartedAtUtc = Noon.AddSeconds(i), EndedAtUtc = Noon.AddSeconds(i + 1), AirAnchorUtc = Noon.AddSeconds(i),
                    }));
                    return null;
                case "retire": string title = Text(a, "title")!; _store.Playlist.Mutate(list => list.RemoveAll(e => e.Title == title)); return null;
                case "recharge": await FlushAsync(); _store = new PlaylistStore(1, _db, _writer); await _store.LoadAsync(); return Entries(_store.Playlist.Snapshot());
                case "base":
                    await FlushAsync();
                    using (var db = _db())
                        return string.Join("\n", (await db.PlaylistEntries.AsNoTracking().OrderBy(r => r.Sequence).ThenBy(r => r.Id).ToListAsync()).Select(r => $"{r.Id}|{r.Sequence}|{r.Title}|{r.Status}|{r.Timing}|{r.GainDb}|{r.FadeOutMs}"));

                case "sortie": var saved = await Profiles().SaveAsync(Dto<EncoderProfileDto>(a)); return Json(saved);
                case "relais": return await Profiles().SetRelayAsync(1, Text(a, "name")!, Text(a, "mount"));
                case "verrou":
                    using (var db = _db())
                    {
                        db.AirLocks.Add(new AirLock { StationId = 1, HolderKind = Int("kind", 0), HolderId = "poste", HolderName = Text(a, "name")!, LeaseUntilUtc = At(a).AddSeconds(Int("seconds", 0)), AcquiredAtUtc = At(a), Token = Guid.Parse("11111111-2222-3333-4444-555555555555"), RowVersion = 1 });
                        await db.SaveChangesAsync();
                    }
                    return null;
                case "stations":
                    return string.Join("\n", (await Reader().ReadStationsAsync(a!["codes"] is { } codes ? Dto<List<string>>(codes) : null)).Select(s => $"{s.Id}|{s.Code}|{s.Name}|{s.TimeZone.Id}"));
                case "direct":
                {
                    var live = await Reader().ReadLiveAsync(1, At(a));
                    return string.Join("\n", Entries(live.Lines), Json(live.Profiles), Json(live.Relays), $"{live.LockKind}|{live.LockHolder}|{Json(live.LockUntilUtc)}|{live.StudioHolds(At(a))}|{live.OnAirLine?.Title}");
                }
                case "plan":
                {
                    var info = (await Reader().ReadStationsAsync(new[] { "RADIO" })).Single();
                    var plan = await Reader().ReadPlanAsync(info, At(a), Int("hours", 1));
                    return string.Join("\n", plan.Hours.Select(h => $"{Json(h.HourStartUtc)}|{h.IsFree}|{Entries(h.Entries)}").Append($"{plan.NowPlaying.TitleFormat}|{plan.NowPlaying.DefaultDisplay}|{Json(plan.FreeHours)}"));
                }
                case "libre": var free = await new SchedulingService(_db).SetHourFreeAsync(1, At(a, "hour"), true, At(a, "hour").AddHours(-1), "prog"); return free.IsFree.ToString();
                case "couverture": var coverage = SecoursCoverage.Parse(Text(a, "text")); return $"{coverage.IsEmpty}|{coverage.Covers("Radio")}|{coverage.Covers("AUTRE")}|{coverage.Covers("X")}";
                case "pret":
                {
                    var live = await Reader().ReadLiveAsync(1, Noon);
                    string code = Text(a, "code")!;
                    var profiles = live.Profiles.ToList();
                    if (a!["change"] is JsonObject change)
                    {
                        var first = JsonNode.Parse(Json(profiles[0]))!.AsObject();
                        foreach (var (k, v) in change) first[k] = v?.DeepClone();
                        profiles[0] = Dto<EncoderProfileDto>(first);
                    }
                    var house = a["house"] is { } h ? new HouseIcecastOptions(Text(h, "host")!, h["port"]!.GetValue<int>(), null, null) : null;
                    var r = SecoursReadiness.Evaluate(code, profiles, live.Relays, house);
                    var primary = SecoursStation.SelectPrimary(profiles, live.Relays, code, house);
                    return $"{r.StationCode}|{r.Mount}|{r.FeedId}|{r.FeedName}|{r.Problem}|{r.CanTakeOver}|{r.Feeds(1)}|{primary?.Id}\n{(primary is null ? "" : Json(SecoursStation.SecoursProfile(primary)))}";
                }
                case "releve": var sample = IcecastStatusSample.Parse(a!.ToJsonString(), Noon); return $"{sample.Reachable}|{string.Join(",", sample.Sources.OrderBy(s => s, StringComparer.Ordinal))}|{sample.HasSource("radio")}|{sample.Error}";
                case "codes": return string.Join("|", AirFillSettings.ParseCodes(a?.GetValue<string>()));
                case "hors-antenne": return string.Join("|", a!.AsArray().Select(n => AirFillSettings.IsOffAirName(n?.GetValue<string>())));
                case "niveau": return string.Join("|", a!.AsArray().Select(n => AudioLevelText.Describe(n!.GetValue<double>())));
                case "encodeur":
                    return StationEncoderRunner.Problem(new EncoderStatusDto("icecast", (EncoderState)Int("state", 0), "cible", "MP3", null, 0, Int("reconnects", 0), 0, Text(a, "lastError"), null, null, null, Int("restarts", 0), a!["stalledSeconds"]?.GetValue<double>()));
                default: throw new NotSupportedException(what);
            }
        }

        private SecoursReader Reader() => new(_db);

        private EncoderProfileService Profiles() => new(_db);

        /// <summary>Un service neuf à chaque demande : le tirage repart de sa graine.</summary>
        private AirFillService Fill(JsonNode a)
        {
            var at = At(a);
            return new AirFillService(1, "RADIO", _store.Playlist, _db, new AirFillOptions { EmergencyCategoryId = a["cli"]?.GetValue<int>(), Seed = a["seed"]!.GetValue<int>(), UtcNow = () => at });
        }
    }
}
