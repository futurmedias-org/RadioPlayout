using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Airchecks;
using Radio.Server.Core.Alerts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Security;
using Radio.Server.Data;
using Radio.Server.Encoders;

/// <summary>
/// Un scénario complet sur une base SQLite neuve : chaque étape est « service arguments » (JSON), sa valeur est ce que le service rend ou refuse. À la
/// fin, le contenu de toutes les tables. Les dates du jour deviennent « &lt;date&gt; », le dossier de travail « RACINE », les textes chiffrés « &lt;chiffré&gt; ».
/// </summary>
internal static partial class CoreSections
{
    private static readonly string[] Steps =
    {
        """station {"code":"RADIO","name":"Ma radio","timeZone":"Europe/Paris"}""",
        """station {"code":"radio","name":"Doublon","timeZone":"Europe/Paris"}""",
        """station {"code":"radio","ifMissing":true}""",
        """station {"code":"AUTRE","name":"  ","timeZone":"UTC"}""",
        """station {"code":"MA RADIO"}""",
        """station {"code":"X","timeZone":"Mars/Olympus"}""",
        """station-modifiee {"code":"AUTRE","name":"L'autre","timeZone":"Europe/Brussels","isEnabled":false}""",
        """station-retouchee {"code":"autre","isEnabled":true}""",
        """station-modifiee {"code":"RIEN","name":"x","timeZone":"UTC","isEnabled":true}""",
        """categorie {"code":"GOLD","name":"Classiques","kind":0,"color":"#112233"}""",
        """categorie {"code":"gold","name":"Doublon","kind":0}""",
        """categorie {"code":"CLUB","kind":0}""",
        """categorie {"code":"JIN","name":"Jingles","kind":1}""",
        """categorie {"code":"PUB","name":"Publicité","kind":4}""",
        """categorie {"code":"","kind":0}""",
        """categorie {"code":"X","kind":0,"color":"rouge"}""",
        """categorie {"code":"X","kind":77}""",
        """categorie-modifiee {"id":2,"name":"Club et danse","kind":0,"color":"#445566"}""",
        """categorie-modifiee {"id":99,"name":"x","kind":0}""",
        """dossier {"name":"Sélection"}""",
        """dossier {"name":"Rock","parentId":1}""",
        """dossier {"name":" rock ","parentId":1}""",
        """dossier {"name":"Été"}""",
        """dossier {"name":""}""",
        """dossier {"name":"a/b"}""",
        """racine {"path":"RACINE/medias/RADIO","recursive":true,"kind":0,"category":"gold","mediaRoot":"RACINE/medias"}""",
        """racine {"path":"RADIO","recursive":true,"kind":0,"mediaRoot":"RACINE/medias"}""",
        """racine {"path":"../ailleurs","recursive":true,"kind":0,"mediaRoot":"RACINE/medias"}""",
        """racine {"path":"absent","recursive":true,"kind":0,"mediaRoot":"RACINE/medias"}""",
        """racine {"path":"RACINE/spots","recursive":false,"kind":4}""",
        """racine {"path":"RACINE/spots","recursive":false,"kind":4,"station":2}""",
        """racine {"path":"RACINE/b","recursive":false,"kind":4,"category":"NON"}""",
        """racine-station {"station":2,"code":"AUTRE","mediaRoot":"RACINE/medias"}""",
        """racine-station {"station":1,"code":"RADIO","mediaRoot":"RACINE/medias"}""",
        """racine-active {"id":2,"enabled":false}""",
        """element {"title":"Un","artist":"Artiste A","category":1,"kind":0,"ms":180000}""",
        """element {"title":"Deux","artist":"Artiste B","category":1,"kind":0,"ms":200000}""",
        """element {"title":"Trois","artist":"Été","category":2,"kind":0,"ms":210000}""",
        """element {"title":"Spot","artist":"","category":4,"kind":4,"ms":30000}""",
        """element {"title":"Vrac","artist":"X","category":null,"kind":99,"ms":30000}""",
        """reperes {"id":1,"manual":{"cueInMs":500,"cueOutMs":170000,"introEndMs":9000,"segueMs":165000,"gainOverrideDb":-1.5,"hookInMs":20000,"hookOutMs":30000}}""",
        """reperes {"id":1,"manual":{"cueInMs":500,"noIntro":true}}""",
        """reperes {"id":2,"manual":{"cueInMs":190000,"cueOutMs":10}}""",
        """reperes {"id":2,"manual":{"cueInMs":-5}}""",
        """reperes {"id":99,"manual":{}}""",
        """fiche {"id":2,"r":{"title":" Deux bis ","artist":"Artiste B","album":"","year":1999,"genre":"Pop","kind":0,"categoryId":1,"isEnabled":true,"startDate":"2020-01-01T00:00:00","endDate":"2031-01-01T00:00:00","daypartHoursMask":0,"daypartDaysMask":0,"isrc":"frx012600001"}}""",
        """fiche {"id":2,"r":{"title":"","artist":"Artiste B","kind":0,"isEnabled":true,"daypartHoursMask":0,"daypartDaysMask":0}}""",
        """fiche {"id":2,"r":{"title":"x","artist":"y","kind":0,"categoryId":99,"isEnabled":true,"daypartHoursMask":0,"daypartDaysMask":0}}""",
        """fiche {"id":2,"r":{"title":"x","artist":"y","kind":0,"isEnabled":true,"weekMask":"101","daypartHoursMask":0,"daypartDaysMask":0}}""",
        """secondaire {"ids":[1,2,4,99],"categoryId":2}""",
        """secondaire {"ids":[1],"categoryId":2,"remove":true}""",
        """deplacer {"ids":[1,2],"folderId":1}""",
        """deplacer {"ids":[1],"folderId":3,"fromFolderId":1}""",
        """deplacer {"ids":[1,2,99],"categoryId":3}""",
        """deplacer {"ids":[1,2,99],"categoryId":3,"confirmed":true}""",
        """annuler {}""",
        """deplacer {"ids":[2],"categoryId":2,"confirmed":true}""",
        """annuler {}""",
        """deplacer {"ids":[]}""",
        """ranger {"ids":[3],"categoryId":3,"alignKind":true}""",
        """dossier-deplace {"id":2,"parentId":3}""",
        """dossier-deplace {"id":3,"parentId":2}""",
        """dossier-supprime {"id":1}""",
        """categorie-supprimee {"id":1}""",
        """categorie-supprimee {"id":3}""",
        """corbeille {"id":5}""",
        """page {"text":"artiste","take":10}""",
        """page {"categoryId":2,"includeSecondary":true,"orderBy":"title"}""",
        """page {"filter":"uncategorized"}""",
        """page {"filter":"disabled","take":10}""",
        """detail {"id":1}""",
        """detail {"id":99}""",
        """historique {"id":1}""",
        """arbre {}""",
        """cartwall {"version":1,"mode":0,"defaultFadeOutMs":300,"pages":[{"id":"page-1","name":"JINGLES","columns":4,"rows":3}]}""",
        """cartwall {"version":1,"mode":0,"defaultFadeOutMs":300,"pages":[{"id":"page-2","name":"X","columns":400,"rows":3}]}""",
        """alerte {"id":0,"name":"Salon","url":"URL","enabled":true,"stations":["RADIO"],"events":["*"],"severity":1,"group":30}""",
        """alerte {"id":0,"name":"Salon 2","url":"http://exemple.org","enabled":true,"stations":[],"events":["inconnu"],"severity":0,"group":30}""",
        """alerte {"id":0,"name":"","url":"URL","enabled":true,"stations":[],"events":[],"severity":0,"group":30}""",
        """alerte {"id":0,"name":"https://discord.com/api/x","url":"URL","enabled":true,"stations":[],"events":["*"],"severity":0,"group":30}""",
        """alerte {"id":1,"name":"Salon renommé","enabled":false,"stations":["RADIO","NON"],"events":["*"],"severity":2,"group":9999}""",
        """alerte {"id":1,"name":"Salon renommé","enabled":false,"stations":["RADIO"],"events":["*"],"severity":2,"group":60}""",
        """alerte {"id":7,"name":"Absent","url":"URL","enabled":true,"stations":[],"events":["*"],"severity":0,"group":30}""",
        """s3 {"enabled":true,"endpoint":"https://S3.exemple.org/","region":"","bucket":"piges","prefix":"/a/b/","accessKey":"cle","secretKey":"secret-de-test","pathStyle":true,"keep":24,"mbps":20}""",
        """s3 {"enabled":false,"endpoint":"http://127.0.0.1:9000","region":"eu-west-1","bucket":"piges","prefix":"","accessKey":"cle2","secretKey":"","pathStyle":false,"keep":0,"mbps":1}""",
        """s3 {"enabled":true,"endpoint":"https://a:b@s3.exemple.org","bucket":"piges","accessKey":"cle","keep":24,"mbps":20}""",
        """s3 {"enabled":true,"endpoint":"https://s3.exemple.org","bucket":"p","accessKey":"cle","keep":24,"mbps":20}""",
        """s3 {"enabled":true,"endpoint":"https://s3.exemple.org","bucket":"piges","accessKey":"cle","prefix":"../x","keep":24,"mbps":20}""",
        """s3 {"enabled":true,"endpoint":"https://s3.exemple.org","bucket":"piges","accessKey":"cle","keep":99999,"mbps":20}""",
        """s3 {"enabled":true,"endpoint":"https://s3.exemple.org","bucket":"piges","accessKey":"cle","prefix":"/a//b/","keep":24,"mbps":20}""",
        """s3-lu {}""",
        """maison {"ICECAST_HOST":"icecast"}""",
        """maison {"ICECAST_HOST":"icecast","ICECAST_SOURCE_PASSWORD":"secret-de-test","ICECAST_PUBLIC_URL":"https://ecoute.exemple.org"}""",
        """maison {"ICECAST_HOST":"icecast","ICECAST_SOURCE_PASSWORD":"secret-de-test","ICECAST_PUBLIC_URL":"https://ecoute.exemple.org"}""",
        """maison {"ICECAST_HOST":"icecast2","ICECAST_PORT":"8001","ICECAST_SOURCE_PASSWORD":"autre-de-test","ICECAST_PUBLIC_URL":"https://nouveau.exemple.org"}""",
        """encodeur {"name":"secours","opts":{"host":"127.0.0.1","codec":"aac","bitrate":"96","mount":"/secours","mono":"","source":"brut","metadata":"immediate","password":"x"}}""",
        """encodeur {"name":"secours","opts":{"bitrate":"64","disabled":""}}""",
        """encodeur {"name":"flac","opts":{"codec":"flac","mount":"/flac","password":"x"}}""",
        """encodeur {"name":"flac","opts":{"codec":"flac","mount":"/flac","password":"x","metadata-mount":"/live"}}""",
        """encodeur {"name":"x","opts":{"codec":"wma"}}""",
        """encodeur {"name":"x","opts":{"port":"0"}}""",
        """encodeur {"name":"x","opts":{"bitrate":"5"}}""",
        """encodeur {"name":"","opts":{}}""",
        """encodeur {"name":"x","opts":{"metadata":"1"}}""",
        """sortie {"id":0,"name":"Relais","isEnabled":true,"serverKind":0,"host":"relais.exemple.org","port":8000,"mount":"/relais","user":"source","password":"x","codec":0,"bitrateKbps":128,"sampleRate":48000,"channels":2}""",
        """sortie {"id":0,"name":"Shout","isEnabled":true,"serverKind":1,"host":"sc.exemple.org","port":8000,"mount":"","user":"","password":"x","codec":0,"bitrateKbps":128,"sampleRate":44100,"channels":2}""",
        """sortie {"id":999,"name":"Absente","isEnabled":true,"serverKind":0,"host":"h","port":8000,"mount":"/m","user":"source","codec":0,"bitrateKbps":128,"sampleRate":48000,"channels":2}""",
        """relais {"name":"Relais","mount":"radio"}""",
        """relais {"name":"Relais","mount":"/relais"}""",
        """relais {"name":"Shout","mount":"/absent"}""",
        """relais {"name":"secours","mount":"/radio"}""",
        """relais {"name":"Rien","mount":"/radio"}""",
        """relais {"name":"Relais","mount":null}""",
        """relais {"name":"Relais","mount":"/radio"}""",
        """relais-liste {}""",
        """encodeur-actif {"name":"Relais","enabled":false}""",
        """encodeurs {}""",
        """encodeur-supprime {"name":"Shout"}""",
        """titrage {"format":" {title} ","default":" ","kinds":[2,0,2],"reset":true}""",
        """titrage {"format":"","default":null,"kinds":[0],"reset":true}""",
        """titrage {"format":"{title}","default":null,"kinds":[],"reset":true}""",
        """titrage-lu {}""",
        """stereotool {"command":" /opt/st ","webPort":99999,"delayMs":-5,"lowLatency":99}""",
        """stereotool-niveau {"db":-3.3}""",
        """stereotool-bypass {"on":true}""",
        """stereotool-coupe {}""",
        """preset {"name":"C:\\presets\\Été n°1.sts","content":"[Stereo Tool]\nPreset=un\n","by":"admin"}""",
        """preset {"name":"deux.sts","content":"court","by":null}""",
        """preset {"name":"deux.sts","content":"[Stereo Tool]\nPreset=deux\n","by":null,"length":5000}""",
        """preset {"name":"deux.sts","content":"rien de connu dans ce fichier","by":null}""",
        """preset-actif {"index":1}""",
        """licence {"key":" <0123456789abcdef0123456789abcdef> "}""",
        """licence {"key":"court"}""",
        """preset-fichiers {}""",
        """licence {"key":null}""",
        """preset-fichiers {}""",
        """supprimer {"ids":[]}""",
        """supprimer {"ids":[4,5,99]}""",
        """supprimer {"ids":[4,5,99],"confirmed":true}""",
        """verrou {"holder":"poste-1","name":"Studio A","kind":2,"seconds":3600}""",
        """verrou {"holder":"poste-2","name":"Studio B","kind":2,"seconds":3600}""",
        """verrou {"holder":"poste-2","name":"Studio B","kind":2,"seconds":3600,"force":true}""",
        """station-supprimee {"code":"RADIO"}""",
        """station-supprimee {"code":"AUTRE"}""",
        """station-supprimee {"code":"RIEN"}""",
    };

    [GeneratedRegex(@"202[4-9]-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?|\d\d:\d\d:\d\d UTC|202[4-9]\d{4}-\d{6}")]
    private static partial Regex Today();
    [GeneratedRegex(@"v1\.[A-Za-z0-9+/=\\]+\.[A-Za-z0-9+/=\\]+\.[A-Za-z0-9+/=\\]+")]
    private static partial Regex Encrypted();
    [GeneratedRegex(@"\|\d{18}")]
    private static partial Regex Ticks();
    [GeneratedRegex(@"[0-9A-Fa-f]{8}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{4}-[0-9A-Fa-f]{12}")]
    private static partial Regex Ids();

    public static async Task ScenarioAsync()
    {
        using var lines = new Lines("scenario.txt");
        string work = Directory.CreateTempSubdirectory("radio-ref-").FullName;
        try
        {
            foreach (var d in new[] { "medias/RADIO", "medias/ailleurs", "spots", "b", "ailleurs" }) Directory.CreateDirectory(Path.Combine(work, d));
            var options = new DbContextOptionsBuilder<RadioDbContext>().UseSqlite($"Data Source={Path.Combine(work, "radio.db")}").Options;
            RadioDbContext Db() => new(options);
            using (var db = Db()) await db.Database.EnsureCreatedAsync();
            string Clean(string text)
            {
                text = Today().Replace(text.Replace(work, "RACINE"), "<date>");
                return Ids().Replace(Ticks().Replace(Encrypted().Replace(text, "<chiffré>"), "|<date>"), "<id>");
            }
            var run = new ScenarioRunner(Db, work);
            foreach (var step in Steps)
            {
                int space = step.IndexOf(' ');
                string json = step[(space + 1)..].Replace("RACINE", work);
                lines.Add(step, Clean(await TryAsync(async () => (await run.RunAsync(step[..space], JsonNode.Parse(json)!.AsObject())))));
            }
            await DumpAsync(Db, lines, Clean);
        }
        finally { Directory.Delete(work, true); }
    }

    /// <summary>Toutes les tables, une ligne par enregistrement : les colonnes par ordre alphabétique, comme SQLite les écrit (quote).</summary>
    private static async Task DumpAsync(Func<RadioDbContext> open, Lines lines, Func<string, string> clean)
    {
        using var db = open();
        async Task<List<string>> Texts(string sql) => await db.Database.SqlQueryRaw<string>(sql).ToListAsync();
        foreach (var table in await Texts("SELECT name AS Value FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite%' AND name NOT LIKE '\\_\\_EF%' ESCAPE '\\' ORDER BY name"))
        {
            var columns = await Texts($"SELECT name AS Value FROM pragma_table_info('{table}') ORDER BY name");
            string row = string.Join(" || ', ' || ", columns.Select(c => $"'{c}=' || quote(\"{c}\")"));
            var rows = await Texts($"SELECT {row} AS Value FROM \"{table}\" ORDER BY rowid");
            lines.Add("table " + table, rows.Count.ToString());
            for (int i = 0; i < rows.Count; i++) lines.Add($"table {table} {i + 1}", clean(rows[i]));
        }
    }

    private sealed class ScenarioRunner(Func<RadioDbContext> db, string work)
    {
        private const string Webhook = "https://discord.com/api/webhooks/123456789012345678/aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3-_aB3";
        private MediaMoveUndoDto? _undo;

        private static string Json<T>(T value) => JsonSerializer.Serialize(value, Web);
        private static string? Text(JsonObject a, string key) => a[key]?.GetValue<string>();
        private static int Int(JsonObject a, string key, int fallback = 0) => a[key]?.GetValue<int>() ?? fallback;
        private static bool Bool(JsonObject a, string key) => a[key]?.GetValue<bool>() ?? false;
        private static string Station(StationInfo s) => $"{s.Id}|{s.Code}|{s.Name}|{s.TimeZone}|{s.IsEnabled}|{s.MediaCount}";
        private static string Category(CategoryInfo c) => $"{c.Id}|{c.Code}|{c.Name}|{(int)c.Kind}|{c.Color}|{c.ParentId}|{c.ItemCount}";
        private static string Root(ScanRootInfo r) => $"{r.Id}|{r.Path}|{r.Recursive}|{r.IsEnabled}|{(int)r.DefaultKind}|{r.DefaultCategoryId}|{r.DefaultCategoryCode}";
        private static string Alert(AlertWebhookView w) => $"{w.Id}|{w.Name}|{w.MaskedUrl}|{w.UrlValid}|{w.IsEnabled}|{string.Join(",", w.Stations)}|{string.Join(",", w.Events)}|{w.MinSeverity}|{w.GroupSeconds}";

        public async Task<string?> RunAsync(string what, JsonObject a)
        {
            var stations = new StationAdminService(db);
            var admin = new MediaAdminService(db);
            var library = new MediaLibraryService(db);
            var encoders = new EncoderProfileService(db);
            var settings = new ServerSettingsStore(db);
            int station = Int(a, "station", 1);
            switch (what)
            {
                case "station":
                    var (created, isNew) = await stations.CreateAsync(Text(a, "code")!, Text(a, "name"), Text(a, "timeZone") ?? "Europe/Paris", Bool(a, "ifMissing"));
                    return $"{Station(created)}|{isNew}";
                case "station-modifiee": return Station(await stations.UpdateAsync(Text(a, "code")!, Text(a, "name"), Text(a, "timeZone")!, Bool(a, "isEnabled")));
                case "station-retouchee": return Station(await stations.PatchAsync(Text(a, "code")!, Text(a, "name"), Text(a, "timeZone"), a["isEnabled"]?.GetValue<bool>()));
                case "station-supprimee": return Station(await stations.DeleteAsync(Text(a, "code")!));
                case "categorie": return Category(await admin.CreateCategoryAsync(station, Text(a, "code")!, Text(a, "name"), (ItemKind)Int(a, "kind"), Text(a, "color")));
                case "categorie-modifiee": return Category(await admin.UpdateCategoryAsync(station, Int(a, "id"), Text(a, "name"), (ItemKind)Int(a, "kind"), Text(a, "color")));
                case "categorie-supprimee": return (await admin.DeleteCategoryAsync(station, Int(a, "id"))).ToString();
                case "dossier": return Json(await admin.CreateFolderAsync(station, Text(a, "name"), a["parentId"]?.GetValue<int>()));
                case "dossier-deplace": return Json(await admin.MoveFolderAsync(station, Int(a, "id"), a["parentId"]?.GetValue<int>()));
                case "dossier-supprime": return (await admin.DeleteFolderAsync(station, Int(a, "id"))).ToString();
                case "racine": return Root(await admin.AddRootAsync(station, Text(a, "path")!, Bool(a, "recursive"), (ItemKind)Int(a, "kind"), Text(a, "category"), Text(a, "mediaRoot")));
                case "racine-station":
                    var (root, reason) = await admin.EnsureStationRootAsync(station, Text(a, "code")!, Text(a, "mediaRoot")!);
                    return root is null ? reason : Root(root);
                case "racine-active": return (await admin.SetRootEnabledAsync(station, Int(a, "id"), Bool(a, "enabled"))).ToString();
                case "element":
                    using (var c = db())
                    {
                        string path = $"{work}/medias/RADIO/{Text(a, "title")}.mp3";
                        var m = new MediaItem
                        {
                            StationId = station, Title = Text(a, "title")!, Artist = Text(a, "artist")!, CategoryId = a["category"]?.GetValue<int>(), Kind = (ItemKind)Int(a, "kind"), DurationMs = Int(a, "ms"), AutoCueOutMs = Int(a, "ms"),
                            FilePath = path, FilePathHash = "empreinte-" + Text(a, "title"), SearchText = RadioDbContext.NormalizeSearchText(Text(a, "artist"), Text(a, "title")),
                            WaveformPeaks = new byte[8], AnalyzedAt = new DateTime(2020, 1, 1),
                        };
                        c.MediaItems.Add(m);
                        await c.SaveChangesAsync();
                        return m.Id.ToString();
                    }
                case "reperes": return Json(await new MediaCueService(db).SaveAsync(Int(a, "id"), a["manual"].Deserialize<ManualCuesDto>(Web)!));
                case "fiche": return Json(await library.UpdateAsync(Int(a, "id"), a["r"].Deserialize<MediaUpdateRequest>(Web)!));
                case "secondaire": return Json(await library.SetSecondaryCategoryAsync(station, a.Deserialize<MediaCategoryMembershipRequest>(Web)!));
                case "deplacer":
                    var moved = await library.MoveAsync(station, a.Deserialize<MediaMoveRequest>(Web)!);
                    if (moved.Undo is not null) _undo = moved.Undo;
                    return Json(moved);
                case "annuler": return Json(await library.UndoMoveAsync(station, _undo!));
                case "ranger":
                    var assigned = await library.AssignCategoryAsync(station, a["ids"].Deserialize<long[]>()!, Int(a, "categoryId"), Bool(a, "alignKind"));
                    return $"{assigned.Moved}|{assigned.KindChanged}|{assigned.SecondaryRemoved}";
                case "corbeille": return $"{await library.TrashAsync(Int(a, "id"))}|{await library.RestoreAsync(Int(a, "id"))}|{await library.TrashAsync(Int(a, "id"))}";
                case "page": return Json(await library.PageAsync(station, a.Deserialize<MediaQueryDto>(Web)!));
                case "detail": return Json(await library.DetailAsync(Int(a, "id")));
                case "historique": return Json(await library.HistoryAsync(Int(a, "id")));
                case "arbre": return Json(await library.TreeAsync(station));
                case "cartwall":
                    await new CartwallService(db).SaveAsync(station, CartwallLayout.FromJson(a.ToJsonString()), "studio");
                    return (await new CartwallService(db).GetAsync(station)).ToJson();
                case "alerte":
                    var input = new AlertWebhookInput(Text(a, "name")!, Text(a, "url") == "URL" ? Webhook : Text(a, "url"), Bool(a, "enabled"), a["stations"].Deserialize<string[]>()!,
                        a["events"].Deserialize<string[]>()!.SelectMany(e => e == "*" ? AlertEvents.All.Select(x => x.Key) : new[] { e }).ToList(), (AlertSeverity)Int(a, "severity"), Int(a, "group"));
                    var (view, urlChanged) = await new AlertWebhookService(db).SaveAsync(Int(a, "id"), input);
                    return Alert(view) + "|" + AlertWebhookService.AuditText(view, urlChanged, Int(a, "id") == 0);
                case "s3":
                    var s3 = await S3().SaveAsync(new AircheckS3Input(Bool(a, "enabled"), Text(a, "endpoint"), Text(a, "region"), Text(a, "bucket"), Text(a, "prefix"), Text(a, "accessKey"), Text(a, "secretKey"), Bool(a, "pathStyle"), Int(a, "keep"), Int(a, "mbps")));
                    return $"{s3.Settings}|{s3.Audit}";
                case "s3-lu":
                    var loaded = (await S3().LoadAsync()).Settings;
                    return loaded is null ? null : $"{loaded}|{loaded.Region}|{loaded.AccessKey}|{loaded.SecretKey.Length}|{loaded.PathStyle}|{loaded.LocalKeepHours}|{loaded.MaxUploadMbps}";
                case "maison":
                    var (outcome, profile) = await new HouseIcecast(db, HouseIcecastOptions.FromConfig(k => Text(a, k))!).EnsureEncoderAsync(station, "RADIO", "Ma radio");
                    return $"{outcome}|{(profile is null ? "" : Json(profile))}";
                case "encodeur":
                    var opts = a["opts"].Deserialize<Dictionary<string, string>>()!;
                    string name = Text(a, "name")!;
                    var existing = (await encoders.GetAsync(station)).FirstOrDefault(p => p.Name == name);
                    return Json(await encoders.SaveAsync(EncoderProfileService.FromOptions(station, "Ma radio", name, opts, existing)));
                case "sortie": return Json(await encoders.SaveOutputAsync(station, a.Deserialize<BroadcastOutputUpsertDto>(Web)!));
                case "relais": return await encoders.SetRelayAsync(station, Text(a, "name")!, Text(a, "mount"));
                case "relais-liste": return string.Join(",", (await encoders.GetRelaysAsync(station)).OrderBy(r => r.Key).Select(r => $"{r.Key}={r.Value}")) + "|" + await encoders.CountActiveRelaysAsync(station);
                case "encodeur-actif": return (await encoders.SetEnabledAsync(station, Text(a, "name")!, Bool(a, "enabled"))).ToString();
                case "encodeur-supprime": return (await encoders.DeleteAsync(station, Text(a, "name")!)).ToString();
                case "encodeurs": return Json(await encoders.GetServerEncodersAsync(station));
                case "titrage":
                    var kinds = a["kinds"].Deserialize<int[]>()!.Select(k => (ItemKind)k).ToList();
                    return Titles(await encoders.SaveNowPlayingDisplayAsync(station, "RADIO", Text(a, "format")!, Text(a, "default"), kinds, Bool(a, "reset")));
                case "titrage-lu": return Titles(await encoders.GetNowPlayingAsync(station, "RADIO"));
                case "stereotool":
                    await StereoToolSettings.EnableAsync(settings, Store(), "RADIO", Text(a, "command"), a["webPort"]?.GetValue<int>(), a["delayMs"]?.GetValue<int>(), a["lowLatency"]?.GetValue<int>());
                    return string.Join(",", Directory.GetDirectories(Path.Combine(work, "stereotool", "RADIO")).Select(Path.GetFileName).Order());
                case "stereotool-niveau": return (await StereoToolSettings.SetOutputGainAsync(settings, "RADIO", a["db"]!.GetValue<double>())).ToString(System.Globalization.CultureInfo.InvariantCulture);
                case "stereotool-bypass": await StereoToolSettings.SetBypassAsync(settings, "RADIO", Bool(a, "on")); return null;
                case "stereotool-coupe": await StereoToolSettings.DisableAsync(settings, "RADIO"); return null;
                case "preset":
                    var (sts, check) = await Store().SaveStsAsync(new MemoryStream(System.Text.Encoding.UTF8.GetBytes(Text(a, "content")!)), Text(a, "name")!, Text(a, "by"), a["length"]?.GetValue<int>());
                    return $"{Json(sts)}|{check.LooksLikeStereoTool}|{string.Join(",", check.Warnings)}";
                case "preset-actif": return Json(Store().Activate(Store().History()[Int(a, "index")].FileName));
                case "licence":
                    if (Text(a, "key") is not { } key) return Store().ClearLicence().ToString();
                    Store().SetLicence(key);
                    var licence = Store().LicenceInfo();
                    return $"{licence.Registered}|{licence.Suffix}|{Store().ReadLicence()}";
                case "preset-fichiers":
                    return string.Join("\n", Directory.GetFiles(Store().StationDirectory, "*", SearchOption.AllDirectories).Order(StringComparer.Ordinal).Select(f => $"{f} {Convert.ToString((int)File.GetUnixFileMode(f), 8)} : {File.ReadAllText(f)}"));
                case "supprimer":
                    File.WriteAllText($"{work}/medias/RADIO/Vrac.mp3", "son");
                    var deleted = await new MediaDeletionService(db).DeleteAsync(station, a.Deserialize<MediaDeleteRequest>(Web)!, "admin", "127.0.0.1", "poste");
                    return $"{Json(deleted)}|{File.Exists($"{work}/medias/RADIO/Vrac.mp3")}";
                case "verrou":
                    var locked = await new AirLockService(db).TryAcquireAsync(station, Text(a, "holder")!, Text(a, "name")!, (LockHolderKind)Int(a, "kind"), TimeSpan.FromSeconds(Int(a, "seconds")), Bool(a, "force"));
                    return $"{locked.Granted}|{locked.Message}|{locked.Lock.HolderName}|{locked.Lock.Forced}|{locked.Token is not null}";
                default: throw new NotSupportedException(what);
            }
        }

        private StereoToolStore Store() => new(Path.Combine(work, "stereotool"), "RADIO");
        private AircheckS3SettingsStore S3() => new(db, ServerSecretBox.FromKey(new byte[32]));

        private static string Titles(NowPlayingOptions o) => $"{o.TitleFormat}|{o.DefaultDisplay}|{string.Join(",", o.Kinds)}|{o.ResetOnOtherKinds}";
    }
}
