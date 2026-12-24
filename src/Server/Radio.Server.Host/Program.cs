using System.Globalization;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Configuration;
using Microsoft.Extensions.Logging;
using Radio.Audio;
using Radio.Audio.Analysis;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Audio.Mixing;
using Radio.Automation;
using Radio.Contracts;
using Radio.Automation.Actions;
using Radio.Automation.Remote;
using Radio.Server.Api;
using Radio.Server.Api.Hosting;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Alerts;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Migration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.Health;
using Radio.Server.Core.Reporting;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Diagnostics;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;
using Serilog;
using Serilog.Extensions.Logging;

// ---------------------------------------------------------------------------
// radio-server : serveur d'antenne Radio Playout. Ligne de commande (base, stations, mediatheque, programmation, encodeurs, comptes, rapports)
// et service « run » (antenne, API REST + WebSocket des postes). Aide complete : radio-server sans argument (Usage, en fin de fichier).
// Config : variables d'environnement RADIO_* (docs/configuration.md).
// ---------------------------------------------------------------------------

CultureInfo.DefaultThreadCurrentCulture = CultureInfo.InvariantCulture;
try { Console.OutputEncoding = System.Text.Encoding.UTF8; } catch (Exception) { }

// Configuration : variables d'environnement RADIO_* seulement (RADIO_DB → config["DB"], RADIO_Logging__Directory → config["Logging:Directory"]).
var config = new ConfigurationBuilder()
    .AddEnvironmentVariables("RADIO_")
    .Build();

// Journal (complement ADR-0042) : console toujours ; fichiers journaliers sauf RADIO_Logging__Directory=off (conteneur : stdout seul, collecte
// par le cluster) ; RADIO_LOG_FORMAT=json pour une ligne JSON par evenement (horodatage complet, proprietes structurees) ; RADIO_LOG_LEVEL.
string logDir = config["Logging:Directory"] ?? Path.Combine(AppContext.BaseDirectory, "logs");
bool logToFile = !logDir.Equals("off", StringComparison.OrdinalIgnoreCase) && logDir.Length > 0;
var logLevel = Enum.TryParse<Serilog.Events.LogEventLevel>(config["LOG_LEVEL"], ignoreCase: true, out var parsedLevel) ? parsedLevel : Serilog.Events.LogEventLevel.Information;
var logConfig = new LoggerConfiguration()
    .MinimumLevel.Is(logLevel)
    .MinimumLevel.Override("Microsoft.EntityFrameworkCore", Serilog.Events.LogEventLevel.Warning)
    // Une ligne par requete (sondes du kubelet toutes les 5 s, postes) noierait le journal d'antenne ; demarrage et arret restent ecrits.
    .MinimumLevel.Override("Microsoft.AspNetCore", Serilog.Events.LogEventLevel.Warning);
logConfig = string.Equals(config["LOG_FORMAT"], "json", StringComparison.OrdinalIgnoreCase)
    ? logConfig.WriteTo.Console(new Serilog.Formatting.Json.JsonFormatter(renderMessage: true))
    : logConfig.WriteTo.Console(outputTemplate: "{Timestamp:HH:mm:ss} {Level:u3} {Message:lj}{NewLine}{Exception}");
if (logToFile)
{
    Directory.CreateDirectory(logDir);
    logConfig = logConfig.WriteTo.File(Path.Combine(logDir, "radio-server-.log"), rollingInterval: RollingInterval.Day, retainedFileCountLimit: 30, shared: true);
}
Log.Logger = logConfig.CreateLogger();
var loggerFactory = new SerilogLoggerFactory(Log.Logger);
// Synchronisation des postes (ADR-0048) : un increment de version en echec est ecrit dans le journal (jamais l'enregistrement metier).
SyncVersionStore.Log = loggerFactory.CreateLogger("Radio.Server.Data.SyncVersionStore");
// kubectl exec sur un hote dont containerd empile les profils AppArmor : le ramasse-miettes arreterait la commande sans message.
if (AppArmorConfinement.CurrentLabel() is { } appArmorLabel && AppArmorConfinement.IsStacked(appArmorLabel))
    Log.Warning("Profil AppArmor empile ({Label}), typique de kubectl exec : les signaux entre threads sont refuses et le ramasse-miettes peut "
        + "arreter la commande sans message (code 139). Lancer migrate-mairlist, scan ou analyze dans un pod ponctuel, ou poser "
        + "podSecurityContext.appArmorProfile.type: Unconfined (docs/kubernetes.md, « Precautions et limites »)", appArmorLabel);

var provider = RadioDbOptions.ParseProvider(config["DB_PROVIDER"]);
string connectionString = config["DB"]
    ?? (provider == DbProvider.Sqlite ? "Data Source=radio.db" : "Server=localhost;Port=3306;Database=radio;User=radio;Password=radio");
RadioDbContext Db() => new(RadioDbOptions.Build(provider, connectionString));

// Identite du serveur dans le verrou d'antenne (ADR-0008) : le nom de la machine par defaut. En conteneur le nom change a chaque pod
// (Deployment) : RADIO_INSTANCE_ID fixe une identite stable pour que le serveur relance reconnaisse son propre bail et reprenne tout de suite (ADR-0042).
string instanceId = string.IsNullOrWhiteSpace(config["INSTANCE_ID"]) ? Environment.MachineName : config["INSTANCE_ID"]!.Trim();
// Attente de la base au demarrage de run et migrate (ADR-0042) : en secondes, 0 par defaut ; dans un conteneur ou un cluster la base peut
// demarrer apres le serveur, mieux vaut attendre que boucler en CrashLoopBackOff.
int dbWaitSeconds = int.TryParse(config["DB_WAIT"], out var dbw) ? Math.Max(0, dbw) : 0;
string? ffmpeg = config["FFMPEG"] ?? FfmpegDecoderFactory.Locate();
string vtRoot = config["VT_ROOT"] ?? Path.Combine(AppContext.BaseDirectory, "voicetracks");
// Dossiers de donnees : variables RADIO_* (l'image Docker les place sous /var/lib/radio-server, volume persistant), sinon a cote du binaire.
// Flux de mise a jour du poste Windows (ADR-0037), servi sous /updates/ : RADIO_UPDATES_ROOT.
string updatesRoot = config["UPDATES_ROOT"] ?? Path.Combine(AppContext.BaseDirectory, "updates");
// Certificat TLS auto-signe de l'API (ADR-0039) : RADIO_TLS_DIR.
string tlsDir = config["TLS_DIR"] ?? Path.Combine(AppContext.BaseDirectory, "tls");
// Presets et licence de Stereo Tool integre (ADR-0041) : RADIO_STEREOTOOL_DIR.
string stereoToolRoot = StereoToolStore.DefaultRoot(config["STEREOTOOL_DIR"], AppContext.BaseDirectory);
// Mediatheque montee (ex. /srv/audio) : l'administration web n'accepte de racine de scan que dessous (ADR-0044) ; absente, la ligne de commande seule en ajoute.
string? mediaRoot = string.IsNullOrWhiteSpace(config["MEDIA_ROOT"]) ? null : config["MEDIA_ROOT"]!.Trim();
// Interface Stereo Tool publiee par l'ingress d'administration (chart : stereoToolIngress) : lien affiche par l'administration web.
string? stereoToolUiUrl = string.IsNullOrWhiteSpace(config["STEREOTOOL_UI_URL"]) ? null : config["STEREOTOOL_UI_URL"]!.Trim();
AudioAnalyzer? Analyzer() => ffmpeg is null ? null : new AudioAnalyzer(new FfmpegDecoderFactory(ffmpeg));

try
{
    return await RunAsync(args);
}
// Un droit mal ecrit, le dernier super administrateur : le refus d'une commande de compte se lit en une ligne, sans pile d'appels.
catch (Exception ex) when (args.FirstOrDefault() == "user" && ex is ArgumentException or InvalidOperationException or AccountPermissionException)
{
    Log.Warning("{Message}", ex.Message);
    return 1;
}
catch (Exception ex)
{
    Log.Fatal(ex, "Commande en echec");
    return 1;
}
finally
{
    await Log.CloseAndFlushAsync();
}

/// <summary>
/// Attend que la base reponde, au plus RADIO_DB_WAIT secondes (ADR-0042) ; sans attente configuree, ne fait rien (la premiere requete echoue
/// comme avant). Au-dela du delai, la suite echoue avec l'erreur d'origine. SQLite (fichier local, absent avant migrate) n'est jamais attendu.
/// </summary>
async Task WaitForDatabaseAsync()
{
    if (dbWaitSeconds <= 0 || provider == DbProvider.Sqlite) return;
    var deadline = DateTime.UtcNow.AddSeconds(dbWaitSeconds);
    var delay = TimeSpan.FromSeconds(1);
    while (true)
    {
        try
        {
            using var db = Db();
            if (await db.Database.CanConnectAsync()) return;
        }
        catch (Exception ex) when (DateTime.UtcNow < deadline) { Log.Debug("Base pas encore joignable : {Error}", ex.Message); }
        if (DateTime.UtcNow >= deadline) { Log.Warning("Base injoignable apres {Seconds} s d'attente ({Db})", dbWaitSeconds, Mask(connectionString)); return; }
        Log.Information("En attente de la base ({Db}), nouvel essai dans {Delay} s", Mask(connectionString), delay.TotalSeconds);
        await Task.Delay(delay);
        delay = TimeSpan.FromSeconds(Math.Min(delay.TotalSeconds * 2, 10));
    }
}

async Task<int> RunAsync(string[] a)
{
    if (a.Length == 0) { Usage(); return 2; }
    var opts = ParseOptions(a, out var pos);
    if (pos.Count == 0) { Usage(); return 2; } // ex. --help seul
    switch (pos[0])
    {
        case "migrate":
        {
            await WaitForDatabaseAsync();
            using var db = Db();
            Log.Information("Fournisseur {Provider}, base {Db}", provider, Mask(connectionString));
            await db.InitializeSchemaAsync();
            var pending = db.IsMySql ? (await db.Database.GetPendingMigrationsAsync()).Count() : 0;
            Log.Information("Schema pret ({Pending} migration(s) en attente)", pending);
            // Droits par compte (ADR-0059) : les comptes d'avant recoivent des regles qui donnent exactement leurs droits ; rien n'est efface.
            await IamAccounts.MigrateAsync(Db, loggerFactory.CreateLogger("Iam"));
            return 0;
        }
        case "station" when pos.Count >= 2 && pos[1] == "list":
        {
            using var db = Db();
            foreach (var s in await db.Stations.OrderBy(s => s.Code).ToListAsync())
            {
                int count = await db.MediaItems.CountAsync(m => m.StationId == s.Id && !m.IsMissing);
                Console.WriteLine($"{s.Id,3}  {s.Code,-12} {s.Name,-32} {s.TimeZone,-16} {count} titres");
            }
            return 0;
        }
        case "station" when pos.Count >= 3 && pos[1] is "set" or "show":
        {
            // Bouche-trous et secours (complements ADR-0011 / ADR-0015 du 2026-09-29) : reglages serveur lus a chaque demande par le serveur
            // a l'antenne, donc pris en compte sans redemarrage. « default » (ou « - ») rend la valeur par defaut.
            Station st;
            List<Category> cats;
            using (var db = Db())
            {
                st = await Station(db, pos[2]);
                cats = await db.Categories.AsNoTracking().Where(c => c.StationId == st.Id).ToListAsync();
            }
            if (pos[1] == "set")
            {
                var store = new ServerSettingsStore(Db);
                string Canon(string code) => (cats.FirstOrDefault(c => c.Code == code) ?? cats.FirstOrDefault(c => c.Code.Equals(code, StringComparison.OrdinalIgnoreCase)))?.Code
                    ?? throw new ArgumentException($"Categorie inconnue pour {st.Code} : {code} (codes connus : {string.Join(", ", cats.Select(c => c.Code).OrderBy(c => c, StringComparer.OrdinalIgnoreCase).Take(30))}{(cats.Count > 30 ? ", ..." : "")})");
                static bool IsDefault(string v) => v.Trim().ToLowerInvariant() is "" or "-" or "default" or "defaut" or "none" or "aucune" or "aucun" or "heure" or "hour";
                async Task SetAsync(string option, string key, bool single)
                {
                    if (!opts.TryGetValue(option, out var value)) return;
                    if (IsDefault(value)) { await store.RemoveAsync(key); Log.Information("{Key} : valeur par defaut", key); return; }
                    var codes = AirFillSettings.ParseCodes(value).Select(Canon).ToList();
                    if (single && codes.Count != 1) throw new ArgumentException($"--{option} attend un seul code de categorie");
                    await store.SetAsync(key, string.Join(",", codes));
                    Log.Information("{Key} = {Value}", key, string.Join(",", codes));
                }
                await SetAsync("filler-short", ServerSettingsStore.FillerShortKey(st.Code), false);
                await SetAsync("filler-long", ServerSettingsStore.FillerLongKey(st.Code), false);
                await SetAsync("emergency-category", ServerSettingsStore.EmergencyCategoryKey(st.Code), true);
                // Generation automatique (complement ADR-0011 du 2026-09-30) : --auto-generate on|off, --auto-generate-at HH:mm,
                // --auto-generate-days N (jours d'avance), --auto-generate-alert N (seuil d'incident) ; « default » rend la valeur par defaut.
                async Task SetAutoAsync(string option, string key, Func<string, string?> canon, string expected)
                {
                    if (!opts.TryGetValue(option, out var value)) return;
                    if (value.Trim().ToLowerInvariant() is "default" or "defaut" or "-") { await store.RemoveAsync(key); Log.Information("{Key} : valeur par defaut", key); return; }
                    string v = canon(value) ?? throw new ArgumentException($"--{option} : valeur illisible « {value} » ({expected})");
                    await store.SetAsync(key, v);
                    Log.Information("{Key} = {Value}", key, v);
                }
                static string? Days(string v) => int.TryParse(v, NumberStyles.Integer, CultureInfo.InvariantCulture, out var n) && n is >= 0 and <= AutoGenerateSettings.MaxDays ? n.ToString(CultureInfo.InvariantCulture) : null;
                await SetAutoAsync("auto-generate", ServerSettingsStore.AutoGenerateEnabledKey(st.Code), v => AutoGenerateSettings.ParseSwitch(v) is { } on ? (on ? "on" : "off") : null, "on ou off");
                await SetAutoAsync("auto-generate-at", ServerSettingsStore.AutoGenerateTimeKey(st.Code), v => AutoGenerateSettings.ParseTime(v)?.ToString("HH:mm", CultureInfo.InvariantCulture), "heure locale HH:mm");
                await SetAutoAsync("auto-generate-days", ServerSettingsStore.AutoGenerateDaysKey(st.Code), v => Days(v) is { } d && d != "0" ? d : null, $"1 a {AutoGenerateSettings.MaxDays} jours");
                await SetAutoAsync("auto-generate-alert", ServerSettingsStore.AutoGenerateAlertDaysKey(st.Code), Days, $"0 a {AutoGenerateSettings.MaxDays} jours");
            }
            Console.WriteLine($"Station {st.Code} : bouche-trous et secours (reglages lus a chaque demande, sans redemarrage)");
            foreach (var line in await AirFillLinesAsync(st, null)) Console.WriteLine("  " + line);
            var auto = await AutoGenerateSettings.ReadAsync(new ServerSettingsStore(Db), st.Code);
            Console.WriteLine($"Station {st.Code} : generation automatique de la programmation (lue a chaque tour par run, sans redemarrage)");
            Console.WriteLine($"  {auto.Describe()}  [{ServerSettingsStore.AutoGenerateEnabledKey(st.Code)}, .time, .days, .alertDays]");
            return 0;
        }
        case "station" when pos.Count >= 4 && pos[1] == "add":
        {
            // station add <code> <nom> [--tz Europe/Paris] [--if-missing] : --if-missing (initialisation d'un conteneur) ne fait rien et sort en
            // succes si la station existe deja, sans rien modifier. Fuseau par defaut : TZ s'il designe un fuseau connu, sinon Europe/Paris.
            // Regles partagees avec l'administration web (StationAdminService, ADR-0044).
            try
            {
                var (created, isNew) = await new StationAdminService(Db).CreateAsync(pos[2], string.Join(' ', pos.Skip(3)), opts.GetValueOrDefault("tz"), opts.ContainsKey("if-missing"));
                if (isNew) Log.Information("Station {Code} creee (id {Id}, fuseau {Tz})", created.Code, created.Id, created.TimeZone);
                else Log.Information("Station {Code} deja presente : rien a creer", created.Code);
                return 0;
            }
            catch (InvalidOperationException ex)
            {
                Log.Warning("{Message}", ex.Message);
                return 1;
            }
        }
        case "category" when pos.Count >= 5 && pos[1] == "add":
        {
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            var kind = Enum.TryParse<ItemKind>(opts.GetValueOrDefault("kind"), true, out var k) ? k : ItemKind.Music;
            var cat = await new MediaAdminService(Db).CreateCategoryAsync(st.Id, pos[3], string.Join(' ', pos.Skip(4)), kind, opts.GetValueOrDefault("color"));
            Log.Information("Categorie {Code} ({Kind}) creee", cat.Code, cat.Kind);
            return 0;
        }
        case "root" when pos.Count >= 4 && pos[1] == "add":
        {
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            var kind = Enum.TryParse<ItemKind>(opts.GetValueOrDefault("kind"), true, out var k) ? k : ItemKind.Music;
            var root = await new MediaAdminService(Db).AddRootAsync(st.Id, pos[3], !opts.ContainsKey("no-recursive"), kind, opts.GetValueOrDefault("category"));
            Log.Information("Racine {Path} ajoutee (id {Id})", root.Path, root.Id);
            return 0;
        }
        case "scan" when pos.Count >= 2:
        {
            List<ScanRoot> roots;
            using (var db = Db())
            {
                var st = await Station(db, pos[1]);
                roots = pos.Count >= 3
                    ? new List<ScanRoot> { await db.ScanRoots.FirstOrDefaultAsync(r => r.StationId == st.Id && r.Path == Path.GetFullPath(pos[2])) ?? new ScanRoot { StationId = st.Id, Path = Path.GetFullPath(pos[2]) } }
                    : await new MediaAdminService(Db).EnabledRootsAsync(st.Id);
            }
            if (roots.Count == 0) { Log.Warning("Aucune racine de scan : `root add` d'abord"); return 1; }
            bool analyze = !opts.ContainsKey("no-analyze");
            if (analyze && ffmpeg is null) { Log.Warning("ffmpeg introuvable : scan sans analyse (RADIO_FFMPEG pour le designer)"); analyze = false; }
            var scanner = new MediaScanner(Db, analyze ? Analyzer() : null, loggerFactory.CreateLogger<MediaScanner>());
            var scanOpts = new ScanOptions(Analyze: analyze, ForceReanalyze: opts.ContainsKey("force"), KeepMetadata: opts.ContainsKey("keep-metadata"),
                MaxParallelAnalysis: int.TryParse(opts.GetValueOrDefault("parallel"), out var par) ? par : 0);
            var watchers = new List<MediaWatcher>();
            foreach (var root in roots)
            {
                var sw = System.Diagnostics.Stopwatch.StartNew();
                int lastSeen = -1;
                var progress = new Progress<ScanProgress>(p => { if (p.Seen / 100 != lastSeen / 100) { lastSeen = p.Seen; Log.Information("  {Seen} vus, {Added} ajoutes, {Updated} mis a jour, {Dup} doublons, {Err} erreurs", p.Seen, p.Added, p.Updated, p.Duplicates, p.Errors); } });
                var run = await scanner.ScanAsync(root, scanOpts, progress);
                Log.Information("Scan {Path} : {Seen} fichiers, +{Added} ~{Updated} doublons {Dup} manquants {Missing} erreurs {Err} en {Sec:F1} s",
                    root.Path, run.FilesSeen, run.Added, run.Updated, run.Duplicates, run.Missing, run.Errors, sw.Elapsed.TotalSeconds);
                if (opts.ContainsKey("watch"))
                {
                    var w = new MediaWatcher(root, scanner, log: loggerFactory.CreateLogger<MediaWatcher>(), excluded: await MediaScanner.ForeignRootsUnderAsync(Db, root));
                    w.FileProcessed += (p, item) => Log.Information("Surveillance : {Path} -> {State}", p, item is null ? "supprime" : $"{item.Artist} - {item.Title}");
                    watchers.Add(w);
                }
            }
            if (watchers.Count > 0)
            {
                Log.Information("Surveillance active sur {N} racine(s). Ctrl+C pour arreter.", watchers.Count);
                var tcs = new TaskCompletionSource();
                Console.CancelKeyPress += (_, e) => { e.Cancel = true; tcs.TrySetResult(); };
                await tcs.Task;
                foreach (var w in watchers) w.Dispose();
            }
            return 0;
        }
        case "analyze" when pos.Count >= 2:
        {
            var an = Analyzer() ?? throw new InvalidOperationException("ffmpeg introuvable (RADIO_FFMPEG).");
            var sw = System.Diagnostics.Stopwatch.StartNew();
            var r = an.Analyze(pos[1]);
            var tags = TagReader.Read(pos[1]);
            Console.WriteLine($"{tags.Artist} - {tags.Title}  [{tags.Codec} {tags.SampleRate} Hz {tags.BitrateKbps} kbps]");
            Console.WriteLine($"Duree         : {TimeSpan.FromMilliseconds(r.DurationMs):mm\\:ss\\.fff}");
            // Un fichier muet mesure moins l'infini.
            Console.WriteLine($"Loudness      : {(double.IsFinite(r.IntegratedLufs) ? $"{r.IntegratedLufs:F1} LUFS" : "fichier muet")}  LRA {r.LoudnessRangeLu:F1} LU  true peak {(double.IsFinite(r.TruePeakDbtp) ? $"{r.TruePeakDbtp:F1} dBTP" : "aucun")}  ReplayGain {r.ReplayGainDb:+0.0;-0.0} dB");
            Console.WriteLine($"Cue-in        : {r.Cues.CueInMs} ms   cue-out : {r.Cues.CueOutMs} ms");
            Console.WriteLine($"Fade-in       : {(r.Cues.FadeInEndMs is { } fi ? fi + " ms" : "—")}   outro : {(r.Cues.OutroStartMs is { } o ? o + " ms" : "—")}   segue : {(r.Cues.SegueMs is { } s ? s + " ms" : "—")}");
            Console.WriteLine($"Analyse en {sw.Elapsed.TotalSeconds:F2} s");
            return 0;
        }
        case "search" when pos.Count >= 3:
        {
            using var db = Db();
            var st = await Station(db, pos[1]);
            var req = new MediaSearchRequest(st.Id, string.Join(' ', pos.Skip(2)),
                Kind: Enum.TryParse<ItemKind>(opts.GetValueOrDefault("kind"), true, out var k) ? k : null,
                Take: int.TryParse(opts.GetValueOrDefault("take"), out var take) ? take : 50);
            var sw = System.Diagnostics.Stopwatch.StartNew();
            var list = await MediaSearch.RunAsync(db, req);
            foreach (var m in list)
                Console.WriteLine($"{m.Id,6}  {m.Kind,-10} {m.Artist,-28} {m.Title,-40} {TimeSpan.FromMilliseconds(m.DurationMs):mm\\:ss}  {(m.LoudnessLufs is { } l ? l.ToString("F1") + " LUFS" : "")}");
            Console.WriteLine($"{list.Count} resultat(s) en {sw.ElapsedMilliseconds} ms");
            return 0;
        }
        case "stream" when pos.Count >= 5 && pos[1] == "add":
        {
            // stream add <station> <nom> <url> [--duration 3600] [--category CODE] : element « Flux » de la mediatheque (ADR-0030)
            using var db = Db();
            var st = await Station(db, pos[2]);
            string url = pos[4];
            if (!PlaylistEntry.IsUrlPath(url)) throw new ArgumentException("URL attendue (http://, https://, icecast://, srt://, rtmp://, rtsp://, udp://)");
            var cat = opts.TryGetValue("category", out var cc) ? await db.Categories.FirstOrDefaultAsync(c => c.StationId == st.Id && c.Code == cc.ToUpperInvariant()) ?? throw new ArgumentException($"Categorie inconnue : {cc}") : null;
            int ms = Math.Max(1, Int(opts, "duration", 3600)) * 1000;
            string hash = RadioDbContext.HashPath(url);
            var item = await db.MediaItems.FirstOrDefaultAsync(m => m.StationId == st.Id && m.FilePathHash == hash);
            if (item is null) { item = new MediaItem { StationId = st.Id, FilePath = url, FilePathHash = hash }; db.MediaItems.Add(item); }
            item.Kind = ItemKind.Stream; item.Title = pos[3]; item.Artist = ""; item.DurationMs = ms; item.AutoCueOutMs = ms; item.CategoryId = cat?.Id; item.IsEnabled = true; item.IsMissing = false; item.UpdatedAt = DateTime.UtcNow;
            item.SearchText = RadioDbContext.NormalizeSearchText("", pos[3], null, null);
            await db.SaveChangesAsync();
            Log.Information("Flux #{Id} « {Name} » : {Url} ({Sec} s nominal)", item.Id, pos[3], url, ms / 1000);
            return 0;
        }
        case "command" when pos.Count >= 4 && pos[1] == "add":
        {
            // command add <station> <nom> --actions "InsertList list=ECRAN15; PlayNext" [--category CODE] : element « Commande » de la mediatheque (ADR-0030)
            using var db = Db();
            var st = await Station(db, pos[2]);
            string actions = (opts.GetValueOrDefault("actions") ?? throw new ArgumentException("--actions \"Action1; Action2\" obligatoire")).Trim();
            ActionList.ParseText(actions); // valide la syntaxe avant d'ecrire
            var cat = opts.TryGetValue("category", out var cc) ? await db.Categories.FirstOrDefaultAsync(c => c.StationId == st.Id && c.Code == cc.ToUpperInvariant()) ?? throw new ArgumentException($"Categorie inconnue : {cc}") : null;
            string path = PlaylistEntry.CommandScheme + actions;
            string hash = RadioDbContext.HashPath(path);
            var item = await db.MediaItems.FirstOrDefaultAsync(m => m.StationId == st.Id && m.FilePathHash == hash);
            if (item is null) { item = new MediaItem { StationId = st.Id, FilePath = path, FilePathHash = hash }; db.MediaItems.Add(item); }
            item.Kind = ItemKind.Command; item.Title = pos[3]; item.Artist = ""; item.DurationMs = 0; item.AutoCueOutMs = 0; item.CategoryId = cat?.Id; item.IsEnabled = true; item.IsMissing = false; item.UpdatedAt = DateTime.UtcNow;
            item.SearchText = RadioDbContext.NormalizeSearchText("", pos[3], null, null);
            await db.SaveChangesAsync();
            Log.Information("Commande #{Id} « {Name} » : {Actions}", item.Id, pos[3], actions);
            return 0;
        }
        case "migrate-mairlist" when pos.Count >= 2:
        {
            // migrate-mairlist <station> --source "Server=…;Database=mairlist_src;…" --root /srv/audio [--prefix "D:\mairlist"] [--mapping correspondance.json]
            //                  [--screen-prefix ECRAN] [--print-mapping] [--dry-run] [--no-asrun] [--asrun-from yyyy-MM-dd] [--no-check-files]
            // Correspondance (familles des dossiers, rotation, listes d'ecran) : docs/migration-mairlist.md.
            string source = opts.GetValueOrDefault("source") ?? throw new ArgumentException("--source <chaine de connexion MySQL de la base mAirList> obligatoire");
            var mapping = MairListMappingFromOptions(opts);
            if (opts.ContainsKey("print-mapping"))
            {
                // Correspondance deduite de la base (JSON commente), a corriger puis a passer a --mapping ; rien n'est ecrit en base.
                Console.Write(mapping.Describe(await new MairListSource(source).LoadAsync()));
                return 0;
            }
            using var db = Db();
            var st = await Station(db, pos[1]);
            string root = opts.GetValueOrDefault("root") ?? throw new ArgumentException("--root <racine locale des medias> obligatoire (ex. /srv/audio)");
            var o = new MairListImportOptions(st.Id, root, opts.GetValueOrDefault("prefix"), DryRun: opts.ContainsKey("dry-run"), ImportAsRun: !opts.ContainsKey("no-asrun"),
                AsRunFromLocal: opts.TryGetValue("asrun-from", out var af) ? DateTime.ParseExact(af, "yyyy-MM-dd", CultureInfo.InvariantCulture) : null, CheckFiles: !opts.ContainsKey("no-check-files"),
                Mapping: mapping);
            var importer = new MairListImporter(Db, loggerFactory.CreateLogger<MairListImporter>());
            var report = await importer.ImportAsync(new MairListSource(source), o);
            Console.WriteLine(report.ToString());
            if (report.DryRun)
            {
                Console.WriteLine("Correspondance appliquee :");
                foreach (var mline in report.Mapping) Console.WriteLine("  " + mline);
            }
            if (report.Warnings.Count > 0 || report.DryRun)
            {
                string reportPath = Path.Combine(Path.GetTempPath(), $"migrate-mairlist-{DateTime.UtcNow:yyyyMMdd-HHmmss}.txt");
                await File.WriteAllLinesAsync(reportPath, new[] { report.ToString(), "", "Correspondance appliquee :" }.Concat(report.Mapping.Select(l => "  " + l)).Append("").Concat(report.Warnings));
                Console.WriteLine($"{report.Warnings.Count} avertissement(s), rapport complet dans {reportPath}");
                foreach (var wline in report.Warnings.Take(15)) Console.WriteLine("  " + wline);
            }
            return 0;
        }
        case "clock" when pos.Count >= 3 && pos[1] == "screens":
        {
            // clock screens <station> [--from-mairlist --source "Server=…;Database=mairlist_src;…"] [--mapping correspondance.json] [--screen-prefix ECRAN] [--dry-run]
            // Ecrans dans l'heure (complement ADR-0011 du 2026-09-30) : ecrans pub (AdBreak) de liste principale sans campagne → creneaux Ecran
            // vers la liste inseree a la meme minute (sinon code ECRAN15, ECRAN45…) ; avec --from-mairlist, creneaux Ecran aux positions des
            // AllFromSubPlaylist d'origine (meme correspondance que migrate-mairlist).
            using var db = Db();
            var st = await Station(db, pos[2]);
            IMairListSource? mairlist = null;
            if (opts.ContainsKey("from-mairlist"))
                mairlist = new MairListSource(opts.GetValueOrDefault("source") ?? throw new ArgumentException("--from-mairlist demande --source <chaine de connexion MySQL de la base mAirList d'origine> (ex. Database=mairlist_src)"));
            var report = await new ScreenSlotConverter(Db, loggerFactory.CreateLogger<ScreenSlotConverter>()).RunAsync(st.Id, mairlist, opts.ContainsKey("dry-run"), MairListMappingFromOptions(opts));
            Console.WriteLine($"Créneaux Écran — station {st.Code}{(report.DryRun ? " (simulation)" : "")}");
            Console.WriteLine(report.ToString());
            return 0;
        }
        case "mask" when pos.Count >= 3:
        {
            // mask <station> <id> [--allow "lun,mar 6-9"] [--deny "all 0-5"] [--set <168 x 0/1>] [--clear] ; mask import <station> <fichier> (lignes « id;masque168 », # = commentaire)
            using var db = Db();
            if (pos[1].Equals("import", StringComparison.OrdinalIgnoreCase) && pos.Count >= 4)
            {
                var st2 = await Station(db, pos[2]);
                int n = 0, lineNo = 0;
                foreach (var raw in await File.ReadAllLinesAsync(pos[3]))
                {
                    lineNo++;
                    var line = raw.Trim();
                    if (line.Length == 0 || line.StartsWith('#')) continue;
                    var f = line.Split(';');
                    if (f.Length < 2 || !long.TryParse(f[0].Trim(), out long mid) || f[1].Trim().Length != WeekMasks.Length || !WeekMasks.IsValid(f[1].Trim()))
                        throw new ArgumentException($"Ligne {lineNo} : attendu « id;masque de 168 caracteres 0/1 »");
                    var item = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == mid && x.StationId == st2.Id);
                    if (item is null) { Log.Warning("Ligne {Line} : element #{Id} inconnu, ignore", lineNo, mid); continue; }
                    item.WeekMask = WeekMasks.Normalize(f[1].Trim()); item.DaypartHoursMask = 0; item.DaypartDaysMask = 0; item.UpdatedAt = DateTime.UtcNow;
                    n++;
                }
                await db.SaveChangesAsync();
                Log.Information("{N} masque(s) de diffusion importe(s)", n);
                return 0;
            }
            var st = await Station(db, pos[1]);
            long id = long.Parse(pos[2], CultureInfo.InvariantCulture);
            var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == id && x.StationId == st.Id) ?? throw new ArgumentException($"Element #{id} inconnu pour {st.Code}");
            string mask = m.WeekMask ?? WeekMasks.FromLegacy(m.DaypartHoursMask, m.DaypartDaysMask);
            bool changed = false;
            if (opts.ContainsKey("clear")) { mask = WeekMasks.Full; changed = true; }
            if (opts.TryGetValue("set", out var set)) { if (set.Length != WeekMasks.Length || !WeekMasks.IsValid(set)) throw new ArgumentException("--set attend 168 caracteres 0/1"); mask = set; changed = true; }
            void ApplySpec(string spec, bool allow)
            {
                var parts = spec.Split(' ', 2, StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
                if (parts.Length != 2) throw new ArgumentException("Attendu « jours heures », ex. \"lun,mar 6-9\" ou \"all 0-5\"");
                var days = parts[0].Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 7).ToList() : parts[0].Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Select(ParseDay).ToList();
                var hours = parts[1].Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 24).ToList() : ParseHours(parts[1]).ToList();
                foreach (var d in days) foreach (var h in hours) mask = WeekMasks.Set(mask, (DayOfWeek)d, h, allow);
                changed = true;
            }
            if (opts.TryGetValue("allow", out var allowSpec)) ApplySpec(allowSpec, true);
            if (opts.TryGetValue("deny", out var denySpec)) ApplySpec(denySpec, false);
            if (changed)
            {
                if (mask.All(c => c == '0')) throw new ArgumentException("Le masque ne laisse aucune heure de diffusion");
                m.WeekMask = WeekMasks.Normalize(mask); m.DaypartHoursMask = 0; m.DaypartDaysMask = 0; m.UpdatedAt = DateTime.UtcNow;
                await db.SaveChangesAsync();
            }
            Console.WriteLine($"#{m.Id} {m.Artist} - {m.Title} : {WeekMasks.Count(m.WeekMask)}/168 heures diffusables{(m.WeekMask is null ? " (aucune restriction)" : "")}");
            Console.WriteLine("        0         1         2");
            Console.WriteLine("        012345678901234567890123");
            foreach (int d in new[] { 1, 2, 3, 4, 5, 6, 0 }) Console.WriteLine($"  {DayLabel(d)}   {mask.Substring(d * 24, 24).Replace('1', '#').Replace('0', '.')}");
            return 0;
        }
        case "stats" when pos.Count >= 2:
        {
            using var db = Db();
            var st = await Station(db, pos[1]);
            var items = db.MediaItems.Where(m => m.StationId == st.Id);
            Console.WriteLine($"Station {st.Code} : {await items.CountAsync()} elements, {await items.CountAsync(m => m.IsMissing)} manquants, {await items.CountAsync(m => m.DuplicateOfId != null)} doublons, {await items.CountAsync(m => m.AnalyzedAt != null)} analyses");
            foreach (var g in await items.GroupBy(m => m.Kind).Select(g => new { g.Key, N = g.Count(), Dur = g.Sum(m => (long)m.DurationMs) }).ToListAsync())
                Console.WriteLine($"  {g.Key,-10} {g.N,6}  {TimeSpan.FromMilliseconds(g.Dur):d\\.hh\\:mm\\:ss}");
            var last = await db.ScanRuns.Where(r => r.StationId == st.Id).OrderByDescending(r => r.StartedAt).FirstOrDefaultAsync();
            if (last is not null) Console.WriteLine($"  dernier scan {last.StartedAt:u} : {last.FilesSeen} vus, +{last.Added} ~{last.Updated}, {last.Errors} erreurs");
            return 0;
        }
        case "media" when pos.Count >= 4 && pos[1] == "delete":
        {
            // media delete <station> <id>... [--confirm] : suppression definitive (complement ADR-0035 du 2026-11-07), memes regles et meme audit que l'API.
            // Sans --confirm, l'apercu seul : rien n'est ecrit.
            using var db = Db();
            var st = await Station(db, pos[2]);
            var ids = pos.Skip(3).Select(p => long.Parse(p, CultureInfo.InvariantCulture)).ToList();
            var deletion = new MediaDeletionService(Db, loggerFactory.CreateLogger<MediaDeletionService>(), new[] { vtRoot });
            var result = await deletion.DeleteAsync(st.Id, new MediaDeleteRequest(ids, opts.ContainsKey("confirm")), "ligne de commande", null, Environment.MachineName);
            if (result.Ignored > 0) Log.Warning("{N} element(s) inconnu(s) pour {Station}", result.Ignored, st.Code);
            foreach (var r in result.Refused) Log.Warning("#{Id} {Label} : non supprime, {Reason}", r.Id, r.Label, r.Reason);
            if (!result.Applied)
            {
                if (result.ConfirmQuestion is null) { Log.Warning("Rien a supprimer"); return 1; }
                Console.WriteLine(result.ConfirmQuestion);
                Console.WriteLine(result.ConfirmDetail);
                Console.WriteLine("Rien n'a ete supprime : relancez avec --confirm pour supprimer definitivement.");
                return 1;
            }
            foreach (var d in result.Deleted) Log.Information("#{Id} {Label} supprime ({Path} : {File})", d.Id, d.Label, d.FilePath, d.File);
            if (result.LinesReplaced + result.LinesRemoved > 0) Log.Information("Heures a venir : {Replaced} ligne(s) remplacee(s), {Removed} retiree(s) ou videe(s)", result.LinesReplaced, result.LinesRemoved);
            foreach (var note in result.Notes ?? Array.Empty<string>()) Log.Warning("{Note}", note);
            return result.Deleted.Count > 0 && result.Refused.Count == 0 ? 0 : 1;
        }
        case "media" when pos.Count >= 4 && pos[1] == "restore":
        {
            // media restore <station> <id> : remet en diffusion une fiche hors diffusion (ancienne corbeille, migration).
            using var db = Db();
            var st = await Station(db, pos[2]);
            long id = long.Parse(pos[3], CultureInfo.InvariantCulture);
            var item = await db.MediaItems.AsNoTracking().FirstOrDefaultAsync(m => m.Id == id && m.StationId == st.Id) ?? throw new ArgumentException($"Element #{id} inconnu pour {st.Code}");
            bool ok = await new MediaLibraryService(Db).RestoreAsync(id);
            if (ok) Log.Information("#{Id} {Artist} - {Title} : remis en diffusion", id, item.Artist, item.Title);
            else Log.Warning("#{Id} {Artist} - {Title} : deja diffusable", id, item.Artist, item.Title);
            if (ok) await new AuditService(Db).LogAsync("ligne de commande", "media.restore", st.Id, $"#{id} {item.Artist} – {item.Title} : remis en diffusion", null);
            return ok ? 0 : 1;
        }
        case "media" when pos.Count >= 2 && pos[1] == "trash":
            Log.Error("media trash n'existe plus (plus de corbeille) : media delete <station> <id> [--confirm] supprime definitivement la fiche et son fichier");
            return 2;
        case "playlist" when pos.Count >= 3 && pos[1] == "fill":
        {
            using var db = Db();
            var st = await Station(db, pos[2]);
            int count = int.TryParse(opts.GetValueOrDefault("count"), out var n) ? n : 20;
            var items = await db.MediaItems.Where(m => m.StationId == st.Id && !m.IsMissing && m.IsEnabled && m.DuplicateOfId == null)
                .OrderBy(m => m.LastPlayedAt).ThenBy(m => m.Id).Take(count).ToListAsync();
            if (items.Count == 0) { Log.Warning("Aucun element en mediatheque : scanner d'abord"); return 1; }
            await using var writer = new DurableWriter(Db, loggerFactory.CreateLogger<DurableWriter>());
            var store = new PlaylistStore(st.Id, Db, writer, loggerFactory.CreateLogger<PlaylistStore>());
            await store.LoadAsync();
            DateTime? hardAt = null;
            if (opts.TryGetValue("hard", out var hardText) && TimeOnly.TryParse(hardText, CultureInfo.InvariantCulture, out var t))
            {
                var local = DateTime.Today.Add(t.ToTimeSpan());
                if (local < DateTime.Now) local = local.AddDays(1);
                hardAt = local.ToUniversalTime();
            }
            for (int i = 0; i < items.Count; i++)
            {
                bool isHard = hardAt is not null && i == items.Count / 2;
                store.Playlist.Append(PlaylistStore.FromMedia(items[i], isHard ? EntryTiming.Hard : EntryTiming.Normal, isHard ? hardAt : null));
            }
            if (!await writer.FlushAsync(TimeSpan.FromSeconds(10))) Log.Warning("Playlist non ecrite : base injoignable ({Error})", writer.LastError);
            Log.Information("{N} element(s) ajoutes a la playlist de {Station}{Hard}", items.Count, st.Code, hardAt is null ? "" : $" (heure fixe {hardAt:HH:mm} UTC au milieu)");
            return 0;
        }
        case "playlist" when pos.Count >= 3 && pos[1] == "show":
        {
            using var db = Db();
            var st = await Station(db, pos[2]);
            await using var writer = new DurableWriter(Db);
            var store = new PlaylistStore(st.Id, Db, writer);
            var pl = await store.LoadAsync();
            var result = pl.With(list => Backtiming.Compute(list, DateTime.UtcNow, null));
            foreach (var e in pl.Snapshot())
                Console.WriteLine($"{e.Id,5} {(e.ScheduledAtUtc?.ToLocalTime().ToString("HH:mm:ss") ?? "        "),8} {Labels(e.Timing),1} {e.Status,-8} {e.Kind,-10} {e.Artist,-24} {e.Title,-36} {e.AirLength:mm\\:ss} {e.Note}");
            foreach (var c in result.Conflicts) Console.WriteLine($"  ! {c.Kind}: {c.Message}");
            return 0;
        }
        case "program" when pos.Count >= 3:
        {
            // Programmation musicale (jalon 6) : horloges, grille, exceptions, regles, generation, log, editeur, chargement.
            var sched = new SchedulingService(Db, loggerFactory.CreateLogger<SchedulingService>());
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            var tz = GridResolver.FindTimeZone(st.TimeZone);
            switch (pos[1])
            {
                case "demo":
                {
                    var clock = await sched.CreateDefaultProgrammingAsync(st.Id, opts.GetValueOrDefault("code") ?? "STD");
                    Log.Information("Horloge {Code} ({N} creneaux) creee et affectee a toute la grille de {Station}", clock.Code, clock.Slots.Count, st.Code);
                    return 0;
                }
                case "clocks":
                {
                    var screenLists = (await sched.GetListsAsync(st.Id)).ToDictionary(l => l.Id);
                    foreach (var c in await sched.GetClocksAsync(st.Id))
                    {
                        Console.WriteLine($"{c.Id,3}  {c.Code,-12} {c.Name}");
                        var judged = ClockConditions.JudgedOffsetsMs(c.Slots);
                        for (int n = 0; n < c.Slots.Count; n++)
                        {
                            var s = c.Slots[n];
                            Console.WriteLine($"      {s.Position + 1,2}. {(s.Kind == ClockSlotKind.ListInsert ? "Ecran" : s.Kind.ToString()),-8} {Offset(s.OffsetMs),5} {TimingLabel(s.Timing)} {s.Label ?? "",-16}" +
                                (s.LogListId is { } sl ? $" liste {(screenLists.TryGetValue(sl, out var li) ? li.Code : "#" + sl)}" : "") +
                                (s.MediaItemId is { } m ? $" element #{m}" : "") + (s.MusicTemplateId is { } t ? $" modele #{t}" : "") +
                                (s.Kind == ClockSlotKind.Template && s.MusicTemplateId is null ? $" sequence de la case, bloc {s.Block}" : "") +
                                (s.Kind == ClockSlotKind.Fill && s.MusicTemplateId is null && s.Source.CategoryId is null && s.Source.VirtualFolderId is null && s.Source.YearFrom is null && s.Source.YearTo is null && s.Source.Genre is null && s.Source.Mood is null && s.Source.EnergyMin is null && s.Source.EnergyMax is null
                                    ? $" sequence de la case, bloc {s.Block}" : s.Kind is ClockSlotKind.Pick or ClockSlotKind.Fill ? " " + Describe(s.Source) : "") +
                                (s.FillUntilMs is { } f ? $" jusqu'a {Offset(f)}" : "") + (s.MaxItems is { } mx ? $" max {mx}" : "") +
                                (s.Kind == ClockSlotKind.VoiceTrack ? $" voix a enregistrer, {VoiceSlotRules.Nominal(s.DurationMs) / 1000} s" : "") +
                                (s.Kind == ClockSlotKind.Condition ? $" selon le jour et l'heure, jugee a {ClockConditions.Offset(judged[n])} de l'heure" : ""));
                            // Creneau Condition (contrat 1.30) : ses cas, dans l'ordre ; le premier qui correspond gagne.
                            if (s.Kind != ClockSlotKind.Condition) continue;
                            var cases = s.Branches ?? Array.Empty<ClockSlotBranchDto>();
                            if (cases.Count == 0) Console.WriteLine("            (aucun cas : creneau a rouvrir dans l'onglet HORLOGES)");
                            for (int k = 0; k < cases.Count; k++)
                            {
                                var b = cases[k];
                                string when = ClockConditions.Describe(b).Replace('–', '-').Replace("é", "e");
                                string what = b.Kind switch
                                {
                                    null => "rien",
                                    ClockSlotKind.Item => $"element #{b.MediaItemId}",
                                    ClockSlotKind.Pick => b.Source is null ? "source vide" : Describe(b.Source),
                                    var other => other.ToString()!,
                                };
                                Console.WriteLine($"            {(ClockConditions.IsAlways(b) ? "sinon" : $"cas {k + 1}"),-6} {(ClockConditions.IsAlways(b) ? "" : when + " : ")}{what}{(string.IsNullOrWhiteSpace(b.Label) ? "" : $" ({b.Label})")}");
                            }
                        }
                    }
                    var sequences = await sched.GetTemplatesAsync(st.Id);
                    foreach (var t in sequences)
                    {
                        Console.WriteLine($"{t.Id,3}  sequence {t.Code,-12} {t.Name}");
                        foreach (var block in t.Slots.GroupBy(x => x.Block).OrderBy(g => g.Key))
                            Console.WriteLine($"      bloc {block.Key} : " + string.Join(" > ", block.Select(x => x.Label ?? Describe(x.Source))));
                    }
                    var grid = await sched.GetGridAsync(st.Id);
                    var exceptions = await sched.GetExceptionsAsync(st.Id, DateOnly.FromDateTime(DateTime.Today));
                    int withSeq = grid.Count(g => g.MusicTemplateId is not null);
                    Console.WriteLine($"Grille : {grid.Count}/168 cases affectees ({withSeq} avec sequence) ; {exceptions.Count} exception(s) a venir");
                    foreach (var x in exceptions) Console.WriteLine($"  {x.Date:yyyy-MM-dd} {(x.Hour is { } h ? h + "h" : "journee"),-8} -> horloge #{x.ClockId}{(x.MusicTemplateId is { } mt ? $" sequence #{mt}" : "")} {x.Note}");
                    var r = await sched.GetRulesAsync(st.Id);
                    Console.WriteLine($"Regles : artiste {r.ArtistSeparationMin} min, titre {r.TitleSeparationMin} min, album {r.AlbumSeparationMin} min, deux lents de suite {(r.NoConsecutiveSlow ? "interdit" : "autorise")}, fenetre {r.RandomWindowPercent} %, tolerance {r.HourToleranceSec} s");
                    return 0;
                }
                case "grid" when pos.Count >= 6:
                {
                    int clockId = pos[5].Equals("none", StringComparison.OrdinalIgnoreCase) ? 0 : (await ClockByCode(sched, st.Id, pos[5])).Id;
                    string rotation = opts.GetValueOrDefault("rotation") ?? GridRotation.Default;
                    int listId = await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list"));
                    var days = pos[3].Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 7) : new[] { ParseDay(pos[3]) };
                    var hours = pos[4].Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 24) : ParseHours(pos[4]);
                    int? sequenceId = opts.TryGetValue("sequence", out var seqCode) && !seqCode.Equals("none", StringComparison.OrdinalIgnoreCase) ? (await SequenceByCode(sched, st.Id, seqCode)).Id : null;
                    var cells = days.SelectMany(d => hours.Select(h => new GridAssignmentDto(d, h, clockId, rotation, listId, sequenceId))).ToList();
                    await sched.SetGridAsync(st.Id, cells);
                    Log.Information("{N} case(s) de grille ({Rotation}, liste {List}) -> {Clock}{Seq}", cells.Count, rotation, listId, pos[5], sequenceId is null ? "" : " + sequence " + seqCode);
                    return 0;
                }
                case "sequences":
                {
                    foreach (var t in await sched.GetTemplatesAsync(st.Id))
                    {
                        Console.WriteLine($"{t.Id,3}  {t.Code,-12} {t.Name}");
                        foreach (var block in t.Slots.GroupBy(x => x.Block).OrderBy(g => g.Key))
                            Console.WriteLine($"      bloc {block.Key} : " + string.Join(" > ", block.Select(x => x.Label ?? Describe(x.Source))));
                    }
                    return 0;
                }
                case "sequence" when pos.Count >= 5 && pos[3] == "set":
                {
                    // program sequence set <station> <code> --name "Journee" --b1 SUPERHIT,JC,HIT --b2 ... (codes de categories, JC = code)
                    using var db = Db();
                    var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == st.Id).ToListAsync();
                    var slots = new List<MusicTemplateSlotDto>();
                    int position = 0;
                    for (int block = 1; block <= 16; block++)
                    {
                        if (!opts.TryGetValue("b" + block, out var list)) continue;
                        foreach (var code in list.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
                        {
                            var cat = cats.FirstOrDefault(c => c.Code.Equals(code, StringComparison.OrdinalIgnoreCase)) ?? throw new ArgumentException($"Categorie inconnue : {code} (bloc {block})");
                            slots.Add(new MusicTemplateSlotDto(0, position++, cat.Code, new PickSourceDto(cat.Id, null, null, null, null, null, null, null), block));
                        }
                    }
                    if (slots.Count == 0) throw new ArgumentException("Aucun creneau : donner au moins --b1 CODE,CODE");
                    var existing = (await sched.GetTemplatesAsync(st.Id)).FirstOrDefault(t => t.Code.Equals(pos[4], StringComparison.OrdinalIgnoreCase));
                    var saved = await sched.SaveTemplateAsync(new MusicTemplateDto(existing?.Id ?? 0, st.Id, pos[4].ToUpperInvariant(), opts.GetValueOrDefault("name") ?? existing?.Name ?? pos[4], opts.GetValueOrDefault("notes") ?? existing?.Notes, slots));
                    Log.Information("Sequence {Code} (#{Id}) : {Blocks} bloc(s), {Slots} creneau(x)", saved.Code, saved.Id, saved.Slots.Select(x => x.Block).Distinct().Count(), saved.Slots.Count);
                    return 0;
                }
                case "sequence" when pos.Count >= 5 && pos[3] == "import":
                {
                    // program sequence import <station> <fichier.csv> : une ligne par bloc « CODE;Nom;bloc;CAT1,CAT2,... » (# = commentaire).
                    // Fichier produit depuis la base mAirList (musictemplates) une fois les dossiers convertis en categories (migration mAirList).
                    using var db = Db();
                    var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == st.Id).ToListAsync();
                    var byCode = new Dictionary<string, (string Name, List<MusicTemplateSlotDto> Slots)>(StringComparer.OrdinalIgnoreCase);
                    var unknown = new SortedSet<string>(StringComparer.OrdinalIgnoreCase);
                    int lineNo = 0;
                    foreach (var raw in await File.ReadAllLinesAsync(pos[4]))
                    {
                        lineNo++;
                        var line = raw.Trim();
                        if (line.Length == 0 || line.StartsWith('#')) continue;
                        var f = line.Split(';');
                        if (f.Length < 4 || !int.TryParse(f[2].Trim(), out int block) || block < 1) throw new ArgumentException($"Ligne {lineNo} : attendu « CODE;Nom;bloc;CAT1,CAT2,... »");
                        string code = f[0].Trim().ToUpperInvariant();
                        if (!byCode.TryGetValue(code, out var acc)) byCode[code] = acc = (f[1].Trim().Length == 0 ? code : f[1].Trim(), new List<MusicTemplateSlotDto>());
                        foreach (var c in f[3].Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
                        {
                            var cat = cats.FirstOrDefault(x => x.Code.Equals(c, StringComparison.OrdinalIgnoreCase));
                            if (cat is null) { unknown.Add(c); continue; }
                            acc.Slots.Add(new MusicTemplateSlotDto(0, acc.Slots.Count, cat.Code, new PickSourceDto(cat.Id, null, null, null, null, null, null, null), block));
                        }
                    }
                    if (unknown.Count > 0) throw new ArgumentException("Categories inconnues (creer d'abord avec « category add ») : " + string.Join(", ", unknown));
                    if (byCode.Count == 0) throw new ArgumentException("Aucune sequence dans le fichier");
                    var existingAll = await sched.GetTemplatesAsync(st.Id);
                    foreach (var (code, (name, slots)) in byCode)
                    {
                        if (slots.Count == 0) { Log.Warning("Sequence {Code} ignoree : aucun creneau", code); continue; }
                        var ex = existingAll.FirstOrDefault(t => t.Code.Equals(code, StringComparison.OrdinalIgnoreCase));
                        var saved = await sched.SaveTemplateAsync(new MusicTemplateDto(ex?.Id ?? 0, st.Id, code, name, ex?.Notes ?? "Import mAirList", slots));
                        Log.Information("Sequence {Code} (#{Id}) {Verb} : {Blocks} bloc(s), {Slots} creneau(x)", saved.Code, saved.Id, ex is null ? "creee" : "remplacee", saved.Slots.Select(x => x.Block).Distinct().Count(), saved.Slots.Count);
                    }
                    return 0;
                }
                case "campaigns":
                {
                    var lists = await sched.GetListsAsync(st.Id);
                    foreach (var c in await sched.GetCampaignsAsync(st.Id, opts.ContainsKey("all")))
                    {
                        Console.WriteLine($"{c.Id,3}  {c.Name,-28} {(c.IsActive ? "active  " : "inactive")} {c.StartDate:yyyy-MM-dd} -> {c.EndDate:yyyy-MM-dd} prio {c.Priority,2}  spot #{c.MediaItemId} {c.MediaTitle} ({(c.MediaDurationMs is { } d ? Offset(d) : "?")})  {c.WeeklyBookings} passage(s)/semaine{(c.Advertiser is null ? "" : "  " + c.Advertiser)}");
                        foreach (var g in c.Slots.GroupBy(s => s.LogListId))
                            Console.WriteLine($"      {lists.FirstOrDefault(l => l.Id == g.Key)?.Code ?? "#" + g.Key,-8} " + string.Join("  ", g.GroupBy(s => s.DayOfWeek).OrderBy(x => (x.Key + 6) % 7)
                                .Select(x => DayLabel(x.Key) + " " + string.Join(",", x.OrderBy(s => s.Hour).Select(s => s.Hour + "h" + (s.Count > 1 ? "x" + s.Count : ""))))));
                    }
                    return 0;
                }
                case "campaign" when pos.Count >= 5 && pos[3] == "add":
                {
                    // program campaign add <station> <nom> --media ID --from yyyy-MM-dd --to yyyy-MM-dd [--priority 0] [--advertiser X] [--notes ...] [--inactive]
                    if (!long.TryParse(opts.GetValueOrDefault("media"), out long mediaId)) throw new ArgumentException("--media <id du spot> obligatoire (voir « search »)");
                    var from = DateOnly.ParseExact(opts.GetValueOrDefault("from") ?? throw new ArgumentException("--from yyyy-MM-dd obligatoire"), "yyyy-MM-dd", CultureInfo.InvariantCulture);
                    var to = DateOnly.ParseExact(opts.GetValueOrDefault("to") ?? throw new ArgumentException("--to yyyy-MM-dd obligatoire"), "yyyy-MM-dd", CultureInfo.InvariantCulture);
                    var existing = (await sched.GetCampaignsAsync(st.Id, true)).FirstOrDefault(c => c.Name.Equals(pos[4], StringComparison.OrdinalIgnoreCase));
                    var saved = await sched.SaveCampaignAsync(new AdCampaignDto(existing?.Id ?? 0, st.Id, pos[4], opts.GetValueOrDefault("advertiser") ?? existing?.Advertiser, mediaId, from, to,
                        Int(opts, "priority", existing?.Priority ?? 0), !opts.ContainsKey("inactive"), opts.GetValueOrDefault("notes") ?? existing?.Notes, existing?.Slots ?? Array.Empty<AdCampaignSlotDto>()));
                    Log.Information("Campagne {Name} (#{Id}) {Verb} : spot #{Media}, {From} -> {To}, priorite {Prio}", saved.Name, saved.Id, existing is null ? "creee" : "mise a jour", saved.MediaItemId, saved.StartDate, saved.EndDate, saved.Priority);
                    return 0;
                }
                case "campaign" when pos.Count >= 7 && pos[3] is "book" or "unbook":
                {
                    // program campaign book|unbook <station> <id|nom> <jour|all> <heure|6-9|all> [--list ECRAN15] [--count 1]
                    var c = await CampaignByRef(sched, st.Id, pos[4]);
                    int listId = await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list"));
                    var days = pos[5].Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 7) : new[] { ParseDay(pos[5]) };
                    var hours = pos[6].Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 24).ToList() : ParseHours(pos[6]).ToList();
                    var slots = c.Slots.ToList();
                    int n = 0;
                    foreach (var d in days)
                        foreach (var h in hours)
                        {
                            slots.RemoveAll(x => x.LogListId == listId && x.DayOfWeek == d && x.Hour == h);
                            if (pos[3] == "book") slots.Add(new AdCampaignSlotDto(d, h, listId, Int(opts, "count", 1)));
                            n++;
                        }
                    var saved = await sched.SaveCampaignAsync(c with { Slots = slots });
                    Log.Information("Campagne {Name} : {N} case(s) {Verb} (liste {List}) -> {Total} passage(s)/semaine", saved.Name, n, pos[3] == "book" ? "reservee(s)" : "liberee(s)", listId, saved.WeeklyBookings);
                    return 0;
                }
                case "campaign" when pos.Count >= 5 && pos[3] == "remove":
                {
                    var c = await CampaignByRef(sched, st.Id, pos[4]);
                    Log.Information("Campagne {Name} : {Result}", c.Name, await sched.DeleteCampaignAsync(st.Id, c.Id) ? "supprimee" : "introuvable");
                    return 0;
                }
                case "campaign" when pos.Count >= 5 && pos[3] == "report":
                {
                    // program campaign report <station> <id|nom> [--from yyyy-MM-dd] [--to yyyy-MM-dd] (defaut : la periode de la campagne)
                    var c = await CampaignByRef(sched, st.Id, pos[4]);
                    var fromD = opts.TryGetValue("from", out var f) ? DateOnly.ParseExact(f, "yyyy-MM-dd", CultureInfo.InvariantCulture) : c.StartDate;
                    var toD = opts.TryGetValue("to", out var t) ? DateOnly.ParseExact(t, "yyyy-MM-dd", CultureInfo.InvariantCulture) : c.EndDate;
                    var r = await sched.CampaignReportAsync(st.Id, c.Id, GridResolver.LocalHourToUtc(fromD, 0, tz), GridResolver.LocalHourToUtc(toD.AddDays(1), 0, tz));
                    Console.WriteLine($"Campagne {r.Name} (#{r.CampaignId}) spot #{r.MediaItemId} {r.MediaTitle} : {r.Booked} passage(s) reserve(s), {r.Played} diffuse(s) du {fromD:yyyy-MM-dd} au {toD:yyyy-MM-dd}");
                    foreach (var p in r.Plays) Console.WriteLine($"  {TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(p.StartedAtUtc, DateTimeKind.Utc), tz):yyyy-MM-dd HH:mm:ss}  {Offset(p.PlayedMs)}  {p.Source}{(p.Note is null ? "" : "  " + p.Note)}");
                    return 0;
                }
                case "campaign" when pos.Count >= 5 && pos[3] == "import":
                {
                    // program campaign import <station> <fichier.csv> : « Nom;Annonceur;spot(id);debut;fin;priorite;liste;jours(lun,mar|all);heures(6-9,12|all)[;count] », # = commentaire
                    var lists = await sched.GetListsAsync(st.Id);
                    var all = await sched.GetCampaignsAsync(st.Id, true);
                    var byName = new Dictionary<string, AdCampaignDto>(StringComparer.OrdinalIgnoreCase);
                    int lineNo = 0;
                    foreach (var raw in await File.ReadAllLinesAsync(pos[4]))
                    {
                        lineNo++;
                        var line = raw.Trim();
                        if (line.Length == 0 || line.StartsWith('#')) continue;
                        var f = line.Split(';');
                        if (f.Length < 9) throw new ArgumentException($"Ligne {lineNo} : 9 champs attendus (Nom;Annonceur;spot;debut;fin;priorite;liste;jours;heures[;count])");
                        string name = f[0].Trim();
                        if (!byName.TryGetValue(name, out var c))
                        {
                            var ex = all.FirstOrDefault(x => x.Name.Equals(name, StringComparison.OrdinalIgnoreCase));
                            c = new AdCampaignDto(ex?.Id ?? 0, st.Id, name, f[1].Trim().Length == 0 ? null : f[1].Trim(), long.Parse(f[2].Trim(), CultureInfo.InvariantCulture),
                                DateOnly.ParseExact(f[3].Trim(), "yyyy-MM-dd", CultureInfo.InvariantCulture), DateOnly.ParseExact(f[4].Trim(), "yyyy-MM-dd", CultureInfo.InvariantCulture),
                                int.Parse(f[5].Trim(), CultureInfo.InvariantCulture), true, "Import mAirList", new List<AdCampaignSlotDto>());
                            byName[name] = c;
                        }
                        string listCode = f[6].Trim();
                        int listId = listCode.Length == 0 || listCode.Equals("MAIN", StringComparison.OrdinalIgnoreCase) ? 0
                            : (lists.FirstOrDefault(l => l.Code.Equals(listCode, StringComparison.OrdinalIgnoreCase)) ?? throw new ArgumentException($"Ligne {lineNo} : liste {listCode} inconnue")).Id;
                        var days = f[7].Trim().Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 7) : f[7].Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Select(ParseDay);
                        var hours = f[8].Trim().Equals("all", StringComparison.OrdinalIgnoreCase) ? Enumerable.Range(0, 24).ToList() : ParseHours(f[8].Trim()).ToList();
                        int count = f.Length >= 10 && int.TryParse(f[9].Trim(), out int cnt) ? cnt : 1;
                        var slots = (List<AdCampaignSlotDto>)c.Slots;
                        foreach (var d in days) foreach (var h in hours) slots.Add(new AdCampaignSlotDto(d, h, listId, count));
                    }
                    if (byName.Count == 0) throw new ArgumentException("Aucune campagne dans le fichier");
                    foreach (var c in byName.Values)
                    {
                        var saved = await sched.SaveCampaignAsync(c);
                        Log.Information("Campagne {Name} (#{Id}) : {N} passage(s)/semaine, {From} -> {To}", saved.Name, saved.Id, saved.WeeklyBookings, saved.StartDate, saved.EndDate);
                    }
                    return 0;
                }
                case "lists":
                {
                    foreach (var l in await sched.GetListsAsync(st.Id))
                        Console.WriteLine($"{l.Id,3}  {l.Code,-12} {l.Name,-32} {(l.InsertOffsetMin is { } m ? $"insertion H+{m:00}" : "")}");
                    return 0;
                }
                case "list" when pos.Count >= 5 && pos[3] == "add":
                {
                    var l = await sched.SaveListAsync(new LogListDto(0, st.Id, pos[4], opts.GetValueOrDefault("name") ?? pos[4], int.TryParse(opts.GetValueOrDefault("minute"), out var mi) ? mi : null, Int(opts, "order", 0),
                        opts.TryGetValue("target", out var targetSec) ? int.Parse(targetSec, CultureInfo.InvariantCulture) * 1000 : null));
                    Log.Information("Liste {Code} (#{Id}) enregistree", l.Code, l.Id);
                    return 0;
                }
                case "list" when pos.Count >= 5 && pos[3] == "remove":
                {
                    int id = await ListIdByCode(sched, st.Id, pos[4]);
                    Log.Information("Liste {Code} : {Result}", pos[4], await sched.DeleteListAsync(st.Id, id) ? "supprimee (grille, exceptions et heures comprises)" : "introuvable");
                    return 0;
                }
                case "preview" when pos.Count >= 4:
                {
                    DateTime from = GridResolver.LocalHourToUtc(DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture), 0, tz);
                    int hours = pos.Count >= 5 ? int.Parse(pos[4], CultureInfo.InvariantCulture) : 24;
                    var p = await sched.PreviewAsync(st.Id, from, from.AddHours(hours), await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list")));
                    foreach (var h in p.Hours)
                        Console.WriteLine($"{TimeZoneInfo.ConvertTimeFromUtc(h.HourStartUtc, tz):ddd dd/MM HH:mm}  {(h.ClockName ?? "(trou de grille)"),-32} {(h.Exists ? (h.State == 1 ? "CHARGEE" : h.IsManuallyEdited ? "planifiee, modifiee a la main" : "planifiee") : "non generee"),-30} {h.ExceptionNote}");
                    return 0;
                }
                case "export" when pos.Count >= 5:
                {
                    var hour = GridResolver.LocalHourToUtc(DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture), int.Parse(pos[4], CultureInfo.InvariantCulture), tz);
                    string body = await sched.ExportHourAsync(st.Id, hour, opts.GetValueOrDefault("format") ?? "xml", await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list")));
                    if (opts.GetValueOrDefault("out") is { } outFile) { await File.WriteAllTextAsync(outFile, body); Log.Information("Heure exportee dans {File}", outFile); }
                    else Console.Write(body);
                    return 0;
                }
                case "import" when pos.Count >= 6:
                {
                    var hour = GridResolver.LocalHourToUtc(DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture), int.Parse(pos[4], CultureInfo.InvariantCulture), tz);
                    var h = await sched.ImportHourAsync(st.Id, hour, await File.ReadAllTextAsync(pos[5]), await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list")));
                    Log.Information("Heure importee : {N} ligne(s), ecart {Delta}", h.Entries.Count, Signed(h.DeltaMs));
                    return 0;
                }
                case "exception" when pos.Count >= 6:
                {
                    var clock = await ClockByCode(sched, st.Id, pos[5]);
                    var date = DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture);
                    int? hour = pos[4].Equals("day", StringComparison.OrdinalIgnoreCase) ? null : int.Parse(pos[4], CultureInfo.InvariantCulture);
                    int? exSeq = opts.TryGetValue("sequence", out var exSeqCode) ? (await SequenceByCode(sched, st.Id, exSeqCode)).Id : null;
                    var x = await sched.AddExceptionAsync(st.Id, new GridExceptionDto(0, date, hour, clock.Id, opts.GetValueOrDefault("note"), MusicTemplateId: exSeq));
                    Log.Information("Exception {Date} {Hour} -> {Clock} (id {Id})", date, hour is { } hh ? hh + "h" : "journee", clock.Code, x.Id);
                    return 0;
                }
                case "rules":
                {
                    var r = await sched.GetRulesAsync(st.Id);
                    if (opts.Count > 0)
                    {
                        r = r with
                        {
                            ArtistSeparationMin = Int(opts, "artist", r.ArtistSeparationMin),
                            TitleSeparationMin = Int(opts, "title", r.TitleSeparationMin),
                            AlbumSeparationMin = Int(opts, "album", r.AlbumSeparationMin),
                            RandomWindowPercent = Int(opts, "window", r.RandomWindowPercent),
                            HourToleranceSec = Int(opts, "tolerance", r.HourToleranceSec),
                            NoConsecutiveSlow = opts.TryGetValue("slow", out var slow) ? !slow.Equals("off", StringComparison.OrdinalIgnoreCase) : r.NoConsecutiveSlow,
                            TrackSeparationMin = Int(opts, "track", r.TrackSeparationMin),
                            MaxPenalty = Int(opts, "max-penalty", r.MaxPenalty),
                            TrackPenalty = Int(opts, "p-track", r.TrackPenalty),
                            TitlePenalty = Int(opts, "p-title", r.TitlePenalty),
                            ArtistPenalty = Int(opts, "p-artist", r.ArtistPenalty),
                            AlbumPenalty = Int(opts, "p-album", r.AlbumPenalty),
                            EnergyPenalty = Int(opts, "p-energy", r.EnergyPenalty),
                        };
                        await sched.SaveRulesAsync(st.Id, r);
                    }
                    Console.WriteLine($"Separation piste {r.TrackSeparationMin} min ; penalites piste {r.TrackPenalty} / titre {r.TitlePenalty} / artiste {r.ArtistPenalty} / album {r.AlbumPenalty} / energie {r.EnergyPenalty} ; budget accepte (MaxPenalty) {r.MaxPenalty}");
                    Console.WriteLine($"Separation artiste {r.ArtistSeparationMin} min, titre {r.TitleSeparationMin} min, album {r.AlbumSeparationMin} min ; deux lents de suite : {(r.NoConsecutiveSlow ? "interdit" : "autorise")} (energie <= {r.SlowEnergyMax}) ; fenetre de tirage {r.RandomWindowPercent} % ; tolerance {r.HourToleranceSec} s");
                    return 0;
                }
                case "category-rules":
                {
                    using var db = Db();
                    var cats = await db.Categories.AsNoTracking().Where(c => c.StationId == st.Id).ToDictionaryAsync(c => c.Id);
                    var rules = await sched.GetCategoryRulesAsync(st.Id);
                    if (rules.Count == 0) Console.WriteLine("Aucune surcharge par categorie (les regles de la station s'appliquent partout).");
                    foreach (var r in rules)
                    {
                        static string V(int? v) => v is { } x ? x.ToString(CultureInfo.InvariantCulture) : "-";
                        Console.WriteLine($"{(cats.TryGetValue(r.CategoryId, out var c) ? c.Code : "#" + r.CategoryId),-14} titre {V(r.TitleSeparationMin),4}  artiste {V(r.ArtistSeparationMin),4}  piste {V(r.TrackSeparationMin),4}  album {V(r.AlbumSeparationMin),4}  max/h {V(r.MaxPerHour),3}  budget {V(r.MaxPenalty),4}");
                    }
                    return 0;
                }
                case "category-rule" when pos.Count >= 5:
                {
                    // program category-rule <station> <CODE> [--title N|none] [--artist N|none] [--track N|none] [--album N|none] [--max-per-hour N|none] [--max-penalty N|none] ; --clear retire la surcharge
                    using var db = Db();
                    var cat = await db.Categories.AsNoTracking().FirstOrDefaultAsync(c => c.StationId == st.Id && c.Code == pos[4].ToUpperInvariant()) ?? throw new ArgumentException($"Categorie inconnue : {pos[4]}");
                    var current = (await sched.GetCategoryRulesAsync(st.Id)).FirstOrDefault(r => r.CategoryId == cat.Id) ?? new CategoryRuleDto(cat.Id, null, null, null);
                    int? Opt(string key, int? fallback) => !opts.TryGetValue(key, out var v) ? fallback : v.Equals("none", StringComparison.OrdinalIgnoreCase) ? null : int.Parse(v, CultureInfo.InvariantCulture);
                    var next = opts.ContainsKey("clear") ? new CategoryRuleDto(cat.Id, null, null, null) : current with
                    {
                        TitleSeparationMin = Opt("title", current.TitleSeparationMin),
                        ArtistSeparationMin = Opt("artist", current.ArtistSeparationMin),
                        TrackSeparationMin = Opt("track", current.TrackSeparationMin),
                        AlbumSeparationMin = Opt("album", current.AlbumSeparationMin),
                        MaxPerHour = Opt("max-per-hour", current.MaxPerHour),
                        MaxPenalty = Opt("max-penalty", current.MaxPenalty),
                    };
                    await sched.SaveCategoryRuleAsync(next);
                    Log.Information("Categorie {Code} : {Result}", cat.Code, next.IsEmpty ? "surcharge retiree" : $"titre {next.TitleSeparationMin?.ToString() ?? "-"} / artiste {next.ArtistSeparationMin?.ToString() ?? "-"} / piste {next.TrackSeparationMin?.ToString() ?? "-"} / album {next.AlbumSeparationMin?.ToString() ?? "-"} min, max/h {next.MaxPerHour?.ToString() ?? "-"}, budget {next.MaxPenalty?.ToString() ?? "-"}");
                    return 0;
                }
                case "generate":
                {
                    DateTime from = pos.Count >= 4 ? GridResolver.LocalHourToUtc(DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture), 0, tz) : GridResolver.FloorHour(DateTime.UtcNow);
                    int hours = pos.Count >= 5 ? int.Parse(pos[4], CultureInfo.InvariantCulture) : 24;
                    // Toutes les listes (ecrans d'abord, puis la principale qui reserve leur place) sauf --list explicite (MAIN = principale seule).
                    // Une seule generation a la fois par station : si la generation automatique du serveur tourne, on attend jusqu'a 2 min.
                    bool allLists = !opts.ContainsKey("list");
                    var report = await sched.GenerateAsync(st.Id, from, from.AddHours(hours), new GenerationOptions(!opts.ContainsKey("keep"), int.TryParse(opts.GetValueOrDefault("seed"), out var seed) ? seed : null,
                        await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list")), opts.ContainsKey("keep-manual"), "ligne de commande", Environment.MachineName, AllLists: allLists, LockWait: TimeSpan.FromMinutes(2)));
                    PrintReport(report, tz);
                    return report.Errors > 0 ? 1 : 0;
                }
                case "vt":
                {
                    // Voix a preparer (complement ADR-0014 du 2026-11-02) : emplacements a enregistrer ou enregistres, voix libres et posees, heure par
                    // heure, avec ce qui les entoure ; le meme service que GET S/log/voicetracks et la page « Voice tracks ».
                    var first = opts.TryGetValue("date", out var dv) ? DateOnly.ParseExact(dv, "yyyy-MM-dd", CultureInfo.InvariantCulture) : DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, tz));
                    int days = Int(opts, "days", 1);
                    var plan = await new VoiceTrackScheduleService(Db).GetAsync(st.Id, first, first.AddDays(Math.Max(1, days) - 1));
                    string Secs(int ms) => $"{Math.Round(ms / 1000.0):0} s";
                    string Around(VoiceTrackContextDto? c) => c is null ? "-" : string.IsNullOrWhiteSpace(c.Artist) ? c.Title : $"{c.Artist} - {c.Title}";
                    Console.WriteLine($"Voix de {st.Code} du {plan.From:yyyy-MM-dd} au {plan.To:yyyy-MM-dd} (heure de la station) : {plan.ToRecord} a enregistrer ({Secs(plan.ToRecordMs)}), {plan.Recorded} enregistree(s)");
                    foreach (var d in plan.Days)
                    {
                        Console.WriteLine($"=== {d.Date:ddd dd/MM} | {(d.GeneratedHours == 0 ? "non generee" : $"{d.GeneratedHours} heure(s) generee(s)")} | {d.ToRecord} a enregistrer | {d.Recorded} enregistree(s)");
                        foreach (var h in d.Hours)
                        {
                            Console.WriteLine($"  {h.Hour:00}h | {h.ToRecord} a enregistrer ({Secs(h.ToRecordMs)}) | {h.Recorded} enregistree(s){(h.Editable ? "" : $" | non modifiable : {h.ReadOnlyReason}")}");
                            foreach (var v in h.Items)
                            {
                                string kind = v.Kind switch { VoiceTrackScheduleKind.Slot => "emplacement", VoiceTrackScheduleKind.Free => "voix libre", _ => "voix posee" };
                                string state = v.State == VoiceTrackScheduleState.ToRecord ? "A ENREGISTRER" : $"enregistree{(string.IsNullOrEmpty(v.RecordedBy) ? "" : " par " + v.RecordedBy)}";
                                Console.WriteLine($"    {v.LogEntryId,6} {TimeZoneInfo.ConvertTimeFromUtc(v.ScheduledAtUtc, tz):HH:mm:ss} {kind,-11} {state,-24} {Secs(v.DurationMs),5} {v.Label ?? v.Title ?? ""}"
                                    + (v.Host is { } host ? $" | pendant {host.Title}" : "") + $" | apres {Around(v.Previous)} | avant {Around(v.Next)}");
                            }
                        }
                    }
                    return 0;
                }
                case "log" when pos.Count >= 4:
                {
                    var date = DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture);
                    DateTime from = GridResolver.LocalHourToUtc(date, 0, tz), to = GridResolver.LocalHourToUtc(date.AddDays(1), 0, tz);
                    if (pos.Count >= 5) { from = GridResolver.LocalHourToUtc(date, int.Parse(pos[4], CultureInfo.InvariantCulture), tz); to = from.AddHours(1); }
                    var list = await sched.GetHoursAsync(st.Id, from, to, includeEntries: true, logListId: await ListIdByCode(sched, st.Id, opts.GetValueOrDefault("list")));
                    if (list.Count == 0) Console.WriteLine("Aucune heure generee sur cette plage.");
                    foreach (var h in list)
                    {
                        int integratedMs = h.Entries.Where(e => e.ScreenListId is not null).Sum(e => e.AirLengthMs);
                        Console.WriteLine($"=== {TimeZoneInfo.ConvertTimeFromUtc(h.HourStartUtc, tz):ddd dd/MM HH:mm} {h.ClockName} | {h.Entries.Count} elements | {Signed(h.DeltaMs)}"
                            + (integratedMs > 0 ? $" (ecrans integres : {Offset(integratedMs)})" : "") + (h.ScreensMs > 0 ? $" (ecrans compris : {Offset(h.ScreensMs)} reserves)" : "")
                            + $" | {(h.State == 1 ? "CHARGEE dans la playlist" : h.State == ScreenIntegration.IntegratedState ? "INTEGREE a l'heure principale" : "planifiee")}");
                        for (int k = 0; k < h.Entries.Count; k++)
                        {
                            var e = h.Entries[k];
                            // Ecrans dans l'heure : en-tete de groupe « ÉCRAN PUB H15 · 1:35 » au-dessus des lignes d'un ecran integre.
                            if (e.ScreenListId is { } sid && (k == 0 || h.Entries[k - 1].ScreenListId != sid))
                                Console.WriteLine($"       -- {ScreenGroupText.Header(e.ScreenName ?? "Écran", h.Entries.Skip(k).TakeWhile(x => x.ScreenListId == sid).Sum(x => (long)x.AirLengthMs))}");
                            Console.WriteLine($"{e.Id,6} {TimeZoneInfo.ConvertTimeFromUtc(e.ScheduledAtUtc, tz):HH:mm:ss} {TimingLabel(e.Timing),1} {e.Kind,-10} {e.Artist,-24} {e.Title,-36} {TimeSpan.FromMilliseconds(e.AirLengthMs):mm\\:ss} {e.SourceLabel} {e.Note}");
                        }
                        foreach (var c in h.Conflicts.OrderByDescending(c => c.Severity).ThenBy(c => c.Position ?? int.MaxValue)) PrintConflict(c, "   ! ");
                    }
                    return 0;
                }
                case "replace" when pos.Count >= 4:
                {
                    var h = await sched.ReplaceEntryAsync(st.Id, long.Parse(pos[3], CultureInfo.InvariantCulture), long.TryParse(opts.GetValueOrDefault("item"), out var item) ? item : null);
                    var e = h.Entries.FirstOrDefault(x => x.Note is not null && x.Note.StartsWith("remplac", StringComparison.Ordinal));
                    Log.Information("Ligne remplacee : {Artist} - {Title} ({Note}) ; heure {Delta}", e?.Artist, e?.Title, e?.Note, Signed(h.DeltaMs));
                    return 0;
                }
                case "remove" when pos.Count >= 4:
                {
                    var h = await sched.RemoveEntryAsync(st.Id, long.Parse(pos[3], CultureInfo.InvariantCulture));
                    Log.Information("Ligne retiree ; heure {Delta}, {N} elements", Signed(h.DeltaMs), h.Entries.Count);
                    return 0;
                }
                case "move" when pos.Count >= 5:
                {
                    var h = await sched.MoveEntryAsync(st.Id, long.Parse(pos[3], CultureInfo.InvariantCulture), int.Parse(pos[4], CultureInfo.InvariantCulture) - 1);
                    Log.Information("Ligne deplacee ; heure {Delta}", Signed(h.DeltaMs));
                    return 0;
                }
                case "load":
                {
                    await using var writer = new DurableWriter(Db, loggerFactory.CreateLogger<DurableWriter>());
                    var store = new PlaylistStore(st.Id, Db, writer, loggerFactory.CreateLogger<PlaylistStore>());
                    await store.LoadAsync();
                    int n = await new LogLoader(Db, loggerFactory.CreateLogger<LogLoader>()).LoadDueHoursAsync(st.Id, store, DateTime.UtcNow, TimeSpan.FromMinutes(Int(opts, "horizon", (int)LogLoader.DefaultHorizon.TotalMinutes)));
                    if (!await writer.FlushAsync(TimeSpan.FromSeconds(10))) Log.Warning("Playlist non ecrite : base injoignable ({Error})", writer.LastError);
                    Log.Information("{N} element(s) du log charges dans la playlist de {Station}", n, st.Code);
                    return 0;
                }
                default:
                    Usage();
                    return 2;
            }
        }
        case "event" or "binding" or "actionlist" when pos.Count >= 3:
        {
            // Evenements horodates et liaisons declencheur -> actions (jalon 7). Les actions s'ecrivent en texte :
            //   "InsertMedia id=12 position=Top timing=Hard; PlayNext; SetMode mode=Auto; Log level=Info message=\"...\""
            var events = new EventService(Db, loggerFactory.CreateLogger<EventService>());
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            var tz = GridResolver.FindTimeZone(st.TimeZone);
            string ActionsXml() => ActionList.ParseText(opts.GetValueOrDefault("actions") ?? throw new ArgumentException("--actions \"...\" obligatoire")).ToXml();
            switch (pos[0], pos[1])
            {
                case ("event", "list"):
                {
                    var list = await events.GetEventsAsync(st.Id);
                    if (list.Count == 0) Console.WriteLine("Aucun evenement.");
                    foreach (var e in list)
                        Console.WriteLine($"{e.Id,4} {(e.IsEnabled ? " " : "x")} {e.Name,-24} {EventSchedule.From(e.Schedule).Describe(),-60} prochain {(e.NextUtc is { } n ? TimeZoneInfo.ConvertTimeFromUtc(n, tz).ToString("ddd dd/MM HH:mm:ss") : "—"),-22} dernier {(e.LastFiredUtc is { } l ? TimeZoneInfo.ConvertTimeFromUtc(l, tz).ToString("dd/MM HH:mm") : "—"),-12} {ActionList.FromXml(e.ActionsXml).ToText()}");
                    return 0;
                }
                case ("event", "add") when pos.Count >= 4:
                {
                    EventSchedule schedule;
                    int lead = Int(opts, "lead", 0);
                    if (opts.TryGetValue("once", out var once))
                        schedule = EventSchedule.Once(DateTime.Parse(once, CultureInfo.InvariantCulture), lead);
                    else if (opts.TryGetValue("at", out var at))
                    {
                        var t = TimeOnly.Parse(at, CultureInfo.InvariantCulture);
                        int days = EventSchedule.ParseDaysMask(opts.GetValueOrDefault("days"));
                        schedule = new EventSchedule(days == 0x7F ? ScheduleKind.Daily : ScheduleKind.Weekly, DaysMask: days, HoursMask: 1 << t.Hour, Minutes: t.Minute.ToString(CultureInfo.InvariantCulture), Second: t.Second, LeadSeconds: lead);
                    }
                    else if (opts.TryGetValue("hourly", out var minutes))
                    {
                        int days = EventSchedule.ParseDaysMask(opts.GetValueOrDefault("days"));
                        schedule = new EventSchedule(days == 0x7F ? ScheduleKind.Daily : ScheduleKind.Weekly, DaysMask: days, HoursMask: EventSchedule.ParseHoursMask(opts.GetValueOrDefault("hours")), Minutes: minutes, Second: Int(opts, "second", 0), LeadSeconds: lead);
                    }
                    else throw new ArgumentException("Planification : --at HH:mm[:ss] | --hourly 0,20,40 [--hours 6-9] | --once yyyy-MM-ddTHH:mm");
                    schedule = schedule with
                    {
                        FromDate = opts.TryGetValue("from", out var f) ? DateOnly.ParseExact(f, "yyyy-MM-dd", CultureInfo.InvariantCulture) : null,
                        ToDate = opts.TryGetValue("to", out var to) ? DateOnly.ParseExact(to, "yyyy-MM-dd", CultureInfo.InvariantCulture) : null,
                    };
                    var saved = await events.SaveEventAsync(new EventDto(0, st.Id, pos[3], !opts.ContainsKey("disabled"), schedule.ToDto(), ActionsXml(), null, null), Environment.UserName);
                    Log.Information("Evenement {Name} enregistre (id {Id}) : {Schedule} ; prochain {Next}", saved.Name, saved.Id, schedule.Describe(), saved.NextUtc is { } nx ? TimeZoneInfo.ConvertTimeFromUtc(nx, tz).ToString("ddd dd/MM HH:mm:ss") : "—");
                    return 0;
                }
                case ("event", "remove") when pos.Count >= 4:
                    Log.Information(await events.DeleteEventAsync(st.Id, pos[3]) ? "Evenement {Name} supprime" : "Evenement {Name} inconnu", pos[3]);
                    return 0;
                case ("event", "test") when pos.Count >= 4:
                {
                    var e = (await events.GetEventsAsync(st.Id)).FirstOrDefault(x => x.Name.Equals(pos[3], StringComparison.OrdinalIgnoreCase)) ?? throw new ArgumentException($"Evenement inconnu : {pos[3]}");
                    var schedule = EventSchedule.From(e.Schedule);
                    Console.WriteLine($"{e.Name} : {schedule.Describe()}");
                    Console.WriteLine("Actions : " + ActionList.FromXml(e.ActionsXml).ToText());
                    var after = DateTime.UtcNow;
                    for (int i = 0; i < Int(opts, "count", 5); i++)
                    {
                        var next = schedule.NextNominalUtc(after, tz);
                        if (next is not { } n) { Console.WriteLine("  (plus d'occurrence)"); break; }
                        Console.WriteLine($"  {TimeZoneInfo.ConvertTimeFromUtc(n, tz):ddd dd/MM/yyyy HH:mm:ss}  (actions a {TimeZoneInfo.ConvertTimeFromUtc(schedule.FireTimeUtc(n), tz):HH:mm:ss})");
                        after = n;
                    }
                    return 0;
                }
                case ("event", "export") when pos.Count >= 4:
                    await File.WriteAllTextAsync(pos[3], await events.ExportXmlAsync(st.Id));
                    Log.Information("Export ecrit : {File}", Path.GetFullPath(pos[3]));
                    return 0;
                case ("event", "import") when pos.Count >= 4:
                {
                    var (ne, nb, nl) = await events.ImportXmlAsync(st.Id, await File.ReadAllTextAsync(pos[3]), opts.ContainsKey("replace"));
                    Log.Information("Import : {E} evenement(s), {B} liaison(s), {L} liste(s){Replace}", ne, nb, nl, opts.ContainsKey("replace") ? " (definitions precedentes remplacees)" : "");
                    return 0;
                }
                case ("binding", "list"):
                {
                    var list = await events.GetBindingsAsync(st.Id);
                    if (list.Count == 0) Console.WriteLine("Aucune liaison.");
                    foreach (var b in list) Console.WriteLine($"{b.Id,4} {(b.IsEnabled ? " " : "x")} {b.Kind,-12} {b.Key,-20} {b.Name ?? "",-20} {ActionList.FromXml(b.ActionsXml).ToText()}");
                    return 0;
                }
                case ("binding", "add") when pos.Count >= 5:
                {
                    var kind = Enum.Parse<TriggerKind>(pos[3], true);
                    var saved = await events.SaveBindingAsync(new TriggerBindingDto(0, st.Id, kind, pos[4], opts.GetValueOrDefault("name"), !opts.ContainsKey("disabled"), ActionsXml()));
                    Log.Information("Liaison {Kind}:{Key} enregistree (id {Id})", saved.Kind, saved.Key, saved.Id);
                    return 0;
                }
                case ("binding", "remove") when pos.Count >= 4:
                    Log.Information(await events.DeleteBindingAsync(st.Id, long.Parse(pos[3], CultureInfo.InvariantCulture)) ? "Liaison supprimee" : "Liaison inconnue");
                    return 0;
                case ("actionlist", "list"):
                {
                    var list = await events.GetListsAsync(st.Id);
                    if (list.Count == 0) Console.WriteLine("Aucune liste.");
                    foreach (var l in list) Console.WriteLine($"{l.Id,4} {l.Name,-24} {ActionList.FromXml(l.Xml).ToText()}");
                    return 0;
                }
                case ("actionlist", "add") when pos.Count >= 4:
                {
                    var saved = await events.SaveListAsync(new ActionListDto(0, st.Id, pos[3], ActionsXml()));
                    Log.Information("Liste {Name} enregistree (id {Id})", saved.Name, saved.Id);
                    return 0;
                }
                case ("actionlist", "remove") when pos.Count >= 4:
                    Log.Information(await events.DeleteListAsync(st.Id, pos[3]) ? "Liste {Name} supprimee" : "Liste {Name} inconnue", pos[3]);
                    return 0;
                default:
                    Usage();
                    return 2;
            }
        }
        case "encoder" when pos.Count >= 2 && pos[1] == "listen":
        {
            // Mini serveur Icecast de diagnostic : verifie un encodeur (le notre ou un autre) sans Icecast installe.
            int port = Int(opts, "port", 8000);
            // --strict : comme un vrai Icecast, source muette deconnectee au bout de --source-timeout s (10 par defaut) et titres refuses (400) pour un
            // mount sans source : de quoi voir les chiens de garde des encodeurs a l'oeuvre (complement ADR-0013 du 2026-10-08).
            bool strict = opts.ContainsKey("strict");
            using var mini = new MiniIcecastServer(port, opts.GetValueOrDefault("user") ?? "source", opts.GetValueOrDefault("password") ?? "hackme")
            {
                RefuseBusyMount = true,
                SourceTimeout = strict ? TimeSpan.FromSeconds(Int(opts, "source-timeout", 10)) : null,
                RejectMetadataWithoutSource = strict,
            };
            mini.Log += m => Log.Information("mini-icecast : {Message}", m);
            mini.Start();
            Log.Information("Mini Icecast a l'ecoute sur 127.0.0.1:{Port} (source / {Password}). Ctrl+C pour arreter.", mini.Port, opts.GetValueOrDefault("password") ?? "hackme");
            var stopListen = new TaskCompletionSource();
            Console.CancelKeyPress += (_, e) => { e.Cancel = true; stopListen.TrySetResult(); };
            long last = 0;
            while (!stopListen.Task.IsCompleted)
            {
                await Task.WhenAny(stopListen.Task, Task.Delay(5000));
                if (mini.BytesReceived != last) { Log.Information("  {Total} octets recus ({Rate:F1} ko/s), {Sources} connexion(s) source, dernier titre : {Song}", mini.BytesReceived, (mini.BytesReceived - last) / 5000.0, mini.SourceConnections, mini.Metadata.LastOrDefault() ?? "—"); last = mini.BytesReceived; }
            }
            return 0;
        }
        case "encoder" or "nowplaying" when pos.Count >= 2:
        {
            var profiles = new EncoderProfileService(Db);
            Station st;
            using (var db = Db()) st = await Station(db, pos[0] == "nowplaying" ? pos[1] : pos[2]);
            if (pos[0] == "nowplaying")
            {
                var np = await profiles.GetNowPlayingAsync(st.Id, st.Code);
                if (opts.Count > 0)
                {
                    np = np with
                    {
                        TitleFormat = opts.GetValueOrDefault("format") ?? np.TitleFormat,
                        TextFile = opts.GetValueOrDefault("text") ?? np.TextFile,
                        JsonFile = opts.GetValueOrDefault("json") ?? np.JsonFile,
                        XmlFile = opts.GetValueOrDefault("xml") ?? np.XmlFile,
                        WebhookUrl = opts.GetValueOrDefault("webhook") ?? np.WebhookUrl,
                        ResetOnOtherKinds = opts.ContainsKey("reset") || np.ResetOnOtherKinds,
                        Kinds = opts.TryGetValue("kinds", out var kinds) ? kinds.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries).Select(k => Enum.Parse<ItemKind>(k, true)).ToList() : np.KindsValue,
                    };
                    await profiles.SaveNowPlayingAsync(st.Id, np);
                }
                Console.WriteLine($"Format « {np.TitleFormat} », types {string.Join(",", np.KindsValue)}, autres types : {(np.ResetOnOtherKinds ? "titre par defaut" : "titre precedent conserve")}");
                Console.WriteLine($"Texte {np.TextFile ?? "—"} | JSON {np.JsonFile ?? "—"} | XML {np.XmlFile ?? "—"} | webhook {np.WebhookUrl ?? "—"}");
                return 0;
            }
            switch (pos[1])
            {
                case "list":
                {
                    var list = await profiles.GetAsync(st.Id);
                    var relays = await profiles.GetRelaysAsync(st.Id);
                    if (list.Count == 0) Console.WriteLine("Aucun encodeur.");
                    foreach (var p in list)
                        Console.WriteLine($"{p.Id,3} {(p.IsEnabled ? " " : "x")} {p.Name,-16} {p.ServerKind,-10} {p.Host}:{p.Port}{(p.ServerKind == StreamServerKind.Icecast2 ? p.Mount : "")}  {FfmpegStreamEncoder.Describe(p.Codec, p.BitrateKbps)} {p.SampleRate} Hz {(p.Channels == 1 ? "mono" : "stereo")}  metadonnees {p.MetadataMode}{(p.MetadataMode == MetadataMode.Delayed ? $" {p.MetadataDelaySeconds} s" : "")}{(p.MetadataMount is not null ? "  titres -> " + p.MetadataMount : "")}{(p.ProcessorCommand is not null ? "  processeur : " + p.ProcessorCommand : "")}  signal {EncoderProfileService.SignalLabel(p.SignalSource)}{(relays.TryGetValue(p.Id, out var relayFrom) ? "  relais depuis " + relayFrom : "")}");
                    return 0;
                }
                case "add" when pos.Count >= 4:
                {
                    // Options -> profil (codec mp3|aac|opus|flac, --metadata-mount) dans EncoderProfileService.FromOptions : teste sans passer par ce programme.
                    var existing = (await profiles.GetAsync(st.Id)).FirstOrDefault(p => p.Name.Equals(pos[3], StringComparison.OrdinalIgnoreCase));
                    var dto = EncoderProfileService.FromOptions(st.Id, st.Name, pos[3], opts, existing);
                    var saved = await profiles.SaveAsync(dto);
                    Log.Information("Encodeur {Name} enregistre (id {Id}) : {Kind} {Host}:{Port}{Mount} {Format}{Titles}", saved.Name, saved.Id, saved.ServerKind, saved.Host, saved.Port, saved.ServerKind == StreamServerKind.Icecast2 ? saved.Mount : "", FfmpegStreamEncoder.Describe(saved.Codec, saved.BitrateKbps), saved.MetadataMount is null ? "" : ", titres -> " + saved.MetadataMount);
                    Log.Information("Signal : {Source} (pris en compte par le serveur en marche sous 60 s)", EncoderProfileService.SignalLabel(saved.SignalSource));
                    return 0;
                }
                case "remove" when pos.Count >= 4:
                    Log.Information(await profiles.DeleteAsync(st.Id, pos[3]) ? "Encodeur {Name} supprime" : "Encodeur {Name} inconnu", pos[3]);
                    return 0;
                case "relay" when pos.Count >= 5:
                {
                    // Relais (ADR-0051) : le processus de secours recopie un montage local vers cette sortie ; le serveur ne l'encode plus (dans les 60 s, ou tout de suite depuis l'administration).
                    var mount = await profiles.SetRelayAsync(st.Id, pos[3], pos[4]);
                    if (mount is null) Log.Information("Sortie {Name} : relais retire, le serveur la reprend sous 60 s", pos[3]);
                    else Log.Information("Sortie {Name} : relayee depuis {Mount} par le processus de secours (radio-server secours) ; le serveur l'arrete sous 60 s", pos[3], mount);
                    return 0;
                }
                case "enable" or "disable" when pos.Count >= 4:
                    Log.Information(await profiles.SetEnabledAsync(st.Id, pos[3], pos[1] == "enable") ? "Encodeur {Name} {State}" : "Encodeur {Name} inconnu", pos[3], pos[1] == "enable" ? "active" : "desactive");
                    return 0;
                case "test" when pos.Count >= 4:
                {
                    // Envoie un sinus 1 kHz au serveur pendant N secondes : valide identifiants, montage, codec, metadonnees.
                    if (ffmpeg is null) { Log.Error("ffmpeg introuvable (RADIO_FFMPEG)"); return 1; }
                    var p = (await profiles.GetAsync(st.Id)).FirstOrDefault(x => x.Name.Equals(pos[3], StringComparison.OrdinalIgnoreCase)) ?? throw new ArgumentException($"Encodeur inconnu : {pos[3]}");
                    int seconds = Int(opts, "seconds", 20);
                    await using var enc = new StreamEncoder(p, ffmpeg, new TonePcmSource(new AudioFormat(p.SampleRate, p.Channels)), log: loggerFactory.CreateLogger<StreamEncoder>());
                    enc.StatusChanged += s => Log.Information("  {State,-10} {Target} {Error}", s.State, s.Target, s.LastError ?? "");
                    enc.Start();
                    await Task.Delay(3000);
                    enc.SetMetadata($"Test {st.Code} - sinus 1 kHz");
                    var end = DateTime.UtcNow.AddSeconds(seconds);
                    while (DateTime.UtcNow < end)
                    {
                        await Task.Delay(1000);
                        var s = enc.Status;
                        Log.Information("  {State,-10} {Bytes} octets envoyes, {Reconnects} reconnexion(s), titre {Song}", s.State, s.BytesSent, s.Reconnects, s.LastMetadata ?? "—");
                    }
                    var final = enc.Status;
                    Log.Information("Test termine : {State}, {Bytes} octets{Error}", final.State, final.BytesSent, final.LastError is null ? "" : ", derniere erreur : " + final.LastError);
                    return final.State == EncoderState.Streaming ? 0 : 1;
                }
                default:
                    Usage();
                    return 2;
            }
        }
        case "stereotool" when pos.Count >= 3:
        {
            // Traitement Stereo Tool integre (ADR-0041) : reglages en base et fichiers sous RADIO_STEREOTOOL_DIR ; le serveur en marche les relit en 2 s.
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            var settings = new ServerSettingsStore(Db);
            var store = new StereoToolStore(stereoToolRoot, st.Code);
            switch (pos[1])
            {
                case "status":
                {
                    var s = await settings.GetManyAsync(new[] { ServerSettingsStore.StereoToolEnabledKey(st.Code), ServerSettingsStore.StereoToolCommandKey(st.Code), ServerSettingsStore.StereoToolWebPortKey(st.Code), ServerSettingsStore.StereoToolDelayKey(st.Code), ServerSettingsStore.StereoToolBypassKey(st.Code), ServerSettingsStore.StereoToolLowLatencyKey(st.Code), ServerSettingsStore.StereoToolOutputGainKey(st.Code) });
                    bool env = !string.IsNullOrWhiteSpace(config["STEREOTOOL_CMD"]);
                    bool on = env || s.GetValueOrDefault(ServerSettingsStore.StereoToolEnabledKey(st.Code)) is "on" or "true" or "1";
                    Console.WriteLine($"Traitement integre : {(on ? "ACTIVE" : "desactive")}{(env ? " (RADIO_STEREOTOOL_CMD)" : "")}");
                    Console.WriteLine($"Binaire           : {(env ? config["STEREOTOOL_CMD"] : s.GetValueOrDefault(ServerSettingsStore.StereoToolCommandKey(st.Code)) ?? "/opt/stereotool/stereo_tool_cmd")}");
                    Console.WriteLine($"Interface web     : port {s.GetValueOrDefault(ServerSettingsStore.StereoToolWebPortKey(st.Code)) ?? "8091"} (boucle locale + pare-feu ; ouverte par le poste via l'API)");
                    Console.WriteLine($"Retard de sortie  : {s.GetValueOrDefault(ServerSettingsStore.StereoToolDelayKey(st.Code)) ?? "2000"} ms");
                    string lowLatency = s.GetValueOrDefault(ServerSettingsStore.StereoToolLowLatencyKey(st.Code)) ?? "0";
                    Console.WriteLine($"Faible latence    : {(lowLatency == "0" ? "non (-l non passe, recommande)" : $"-l {lowLatency} (deconseille : Stereo Tool peut ajouter du silence quand son entree arrive en retard)")}");
                    Console.WriteLine($"Bypass demande    : {(s.GetValueOrDefault(ServerSettingsStore.StereoToolBypassKey(st.Code)) == "on" ? "OUI (son brut)" : "non")}");
                    double gainDb = StereoToolSettings.ParseOutputGainDb(s.GetValueOrDefault(ServerSettingsStore.StereoToolOutputGainKey(st.Code)));
                    Console.WriteLine($"Reduction         : {(gainDb < 0 ? $"{-gainDb:0.0} dB sur les sorties traite, brut de remplacement compris (sorties brut inchangees)" : "aucune")}");
                    var sts = store.Active();
                    Console.WriteLine($"Preset actif      : {(sts is null ? "aucun (reglages par defaut de Stereo Tool)" : $"{sts.Name} ({sts.SizeBytes} octets, depose le {sts.UploadedAtUtc.ToLocalTime():dd/MM/yyyy HH:mm}{(sts.UploadedBy is null ? "" : " par " + sts.UploadedBy)})")}");
                    var lic = store.LicenceInfo();
                    Console.WriteLine($"Licence           : {StereoToolStore.LicenceText(lic.Registered, lic.Suffix)}");
                    if (File.Exists(store.StatusPath))
                    {
                        // Etat ecrit par le serveur en marche toutes les 2 s : TRAITÉ, BYPASS, SECOURS BRUT, DÉMARRAGE.
                        using var doc = System.Text.Json.JsonDocument.Parse(File.ReadAllText(store.StatusPath));
                        var root = doc.RootElement;
                        var written = root.GetProperty("writtenAtUtc").GetDateTime();
                        var status = root.GetProperty("status");
                        double age = (DateTime.UtcNow - written.ToUniversalTime()).TotalSeconds;
                        Console.WriteLine($"Etat (serveur)    : {status.GetProperty("stateLabel").GetString()} — {status.GetProperty("detail").GetString()}");
                        Console.WriteLine($"                    ecrit il y a {age:F0} s{(age > 10 ? " (serveur arrete ?)" : "")} ; latence {(status.TryGetProperty("latencyMs", out var l) && l.ValueKind == System.Text.Json.JsonValueKind.Number ? l.GetDouble().ToString("F0") + " ms" : "—")}, relances {status.GetProperty("restarts").GetInt32()}");
                    }
                    else Console.WriteLine("Etat (serveur)    : aucun etat ecrit (serveur jamais lance avec cette version ?)");
                    return 0;
                }
                case "enable":
                {
                    // Memes cles et memes bornes que l'administration web (StereoToolSettings, ADR-0044).
                    await StereoToolSettings.EnableAsync(settings, store, st.Code, opts.GetValueOrDefault("cmd"),
                        opts.ContainsKey("port") ? Int(opts, "port", 8091) : null,
                        opts.ContainsKey("delay") ? Int(opts, "delay", 2000) : null,
                        opts.ContainsKey("low-latency") ? Int(opts, "low-latency", 0) : null);
                    Log.Information("Traitement Stereo Tool integre ACTIVE pour {Code} : le serveur en marche demarre Stereo Tool sous 2 s (sorties « traité » d'abord en brut, le temps de calibrer sa latence)", st.Code);
                    Log.Information("Rappel : l'interface web de Stereo Tool ecoute sur toutes les interfaces sans mot de passe : ne laisser son port joignable que par le serveur (pare-feu, NetworkPolicy du chart Helm)");
                    return 0;
                }
                case "disable":
                    await StereoToolSettings.DisableAsync(settings, st.Code);
                    Log.Information("Traitement Stereo Tool integre DESACTIVE pour {Code} (les sorties prennent le bus, au niveau regle){Env}", st.Code, string.IsNullOrWhiteSpace(config["STEREOTOOL_CMD"]) ? "" : " — attention : RADIO_STEREOTOOL_CMD l'active quand meme");
                    return 0;
                case "bypass" when pos.Count >= 4 && pos[3] is "on" or "off":
                    await StereoToolSettings.SetBypassAsync(settings, st.Code, pos[3] == "on");
                    Log.Information(pos[3] == "on" ? "Bypass ACTIVE pour {Code} : son brut aligne a l'antenne sous 2 s, Stereo Tool continue de tourner" : "Bypass RETIRE pour {Code} : retour au traite sous 2 s", st.Code);
                    return 0;
                case "reduce" when pos.Count >= 4:
                {
                    // Reduction positive (« 6 » = -6 dB) : un argument « -6 » serait pris pour une option.
                    if (!double.TryParse(pos[3].Replace(',', '.'), NumberStyles.Float, CultureInfo.InvariantCulture, out double reduction) || !double.IsFinite(reduction))
                    {
                        Log.Warning("Reduction illisible : {Value} (dB, de 0 a {Max})", pos[3], -StereoToolSettings.MinOutputGainDb);
                        return 2;
                    }
                    double kept = await StereoToolSettings.SetOutputGainAsync(settings, st.Code, -Math.Abs(reduction));
                    Log.Information("Sorties « traité » de {Code} reduites de {Db} dB, brut de remplacement compris (sorties « brut » inchangees) : applique en fondu par le serveur en marche sous 2 s", st.Code, -kept);
                    return 0;
                }
                case "sts":
                {
                    if (opts.ContainsKey("list"))
                    {
                        foreach (var h in store.History()) Console.WriteLine($"{(h.IsActive ? "*" : " ")} {h.FileName,-48} {h.Name}  {h.SizeBytes} octets  {h.UploadedAtUtc.ToLocalTime():dd/MM/yyyy HH:mm}{(h.UploadedBy is null ? "" : "  " + h.UploadedBy)}");
                        return 0;
                    }
                    if (opts.TryGetValue("restore", out var restore))
                    {
                        var activated = store.Activate(restore);
                        Log.Information("Preset {Name} reactive : le serveur en marche relance Stereo Tool sans couture sous 2 s", activated.Name);
                        return 0;
                    }
                    if (opts.TryGetValue("export", out var export))
                    {
                        var path = store.ActiveFilePath ?? throw new ArgumentException("Aucun preset actif a exporter.");
                        File.Copy(path, export, overwrite: true);
                        Log.Information("Preset actif copie vers {File}", export);
                        return 0;
                    }
                    if (pos.Count < 4) { Usage(); return 2; }
                    string file = pos[3];
                    if (!File.Exists(file)) throw new ArgumentException($"Fichier introuvable : {file}");
                    await using var fs = File.OpenRead(file);
                    var (saved, check) = await store.SaveStsAsync(fs, Path.GetFileName(file), Environment.UserName, fs.Length);
                    foreach (var w in check.Warnings) Log.Warning("Preset : {Warning}", w);
                    Log.Information("Preset {Name} enregistre et actif ({Size} octets, sha256 {Sha}) : le serveur en marche relance Stereo Tool sans couture sous 2 s", saved.Name, saved.SizeBytes, saved.Sha256[..12]);
                    return 0;
                }
                case "licence":
                {
                    if (opts.ContainsKey("clear"))
                    {
                        Log.Information(store.ClearLicence() ? "Licence retiree (Stereo Tool ajoutera son annonce au prochain demarrage, sous 2 s)" : "Aucune licence enregistree");
                        return 0;
                    }
                    string key = ReadSecret("Collez la cle Stereo Tool (« <…> ») puis Entree : ");
                    store.SetLicence(key);
                    var lic = store.LicenceInfo();
                    Log.Information("{Text} : le serveur en marche relance Stereo Tool sans couture sous 2 s", StereoToolStore.LicenceText(lic.Registered, lic.Suffix));
                    return 0;
                }
                default:
                    Usage();
                    return 2;
            }
        }
        case "tls" when pos.Count >= 2:
        {
            // Certificat auto-signe de l'API (ADR-0039) : fingerprint l'affiche (et le genere s'il manque), renew le remplace.
            int code = TlsCommands.Run(pos[1], opts.GetValueOrDefault("dir") ?? tlsDir, Console.Out);
            if (code == 2) Usage();
            return code;
        }
        case "user" when pos.Count >= 2:
        {
            // Comptes de l'API : droits par regles (ADR-0059) ; --role reste accepte comme raccourci qui ecrit les regles de cet ancien role.
            var users = new UserService(Db);
            switch (pos[1])
            {
                case "list":
                {
                    var totpStates = await users.TotpStatesAsync();
                    foreach (var u in await users.ListAsync())
                        Console.WriteLine($"{u.Id,3} {(u.IsEnabled ? " " : "x")} {u.Username,-20} {(u.IsSuperAdmin == true ? "super administrateur" : $"{u.Rules?.Count ?? 0} regle(s)"),-20} {u.DisplayName,-24} {(u.LastLoginUtc is { } l ? "vu " + l.ToLocalTime().ToString("dd/MM HH:mm") : "jamais connecte"),-16} {(totpStates.GetValueOrDefault(u.Id) is { Confirmed: true } ? "telephone relie" : "telephone a relier")}");
                    return 0;
                }
                case "show" when pos.Count >= 3:
                {
                    // Ce que le compte peut faire reellement, puis ses regles telles qu'elles sont ecrites.
                    var shown = (await users.ListAsync()).FirstOrDefault(u => u.Username == pos[2]);
                    if (shown is null) { Log.Warning("Compte {User} inconnu", pos[2]); return 1; }
                    List<string> codes;
                    using (var db = Db()) codes = await db.Stations.AsNoTracking().Select(s => s.Code).ToListAsync();
                    var rights = shown.Access();
                    var lines = AccessSummary.Lines(rights, codes);
                    if (AccessSummary.Sentence(rights, lines) is { } sentence) Console.WriteLine(sentence);
                    foreach (var line in lines) Console.WriteLine($"{line.Category} ({line.Where}) : {string.Join(", ", line.Labels)}");
                    foreach (var rule in shown.Rules ?? Array.Empty<PermissionRuleDto>()) Console.WriteLine("  " + PermissionCatalog.Text(rule));
                    return 0;
                }
                case "totp-reset" when pos.Count >= 3:
                {
                    // Dernier administrateur enferme dehors (ADR-0056) : efface son second facteur, sans passer par l'API ; il en reliera un a sa prochaine connexion par mot de passe.
                    bool removed;
                    try { removed = await users.ResetTotpAsync(pos[2]); }
                    catch (InvalidOperationException ex)
                    {
                        Log.Warning("{Message}", ex.Message);
                        return 1;
                    }
                    await new AuditService(Db).LogAsync(pos[2], "totp.reset", null, removed ? "téléphone et codes de secours effacés (ligne de commande)" : "rien à effacer (ligne de commande)", null);
                    Log.Information(removed ? "Compte {User} : telephone et codes de secours effaces ; il en reliera un a sa prochaine connexion par mot de passe" : "Compte {User} : aucun telephone relie, rien a effacer", pos[2]);
                    return 0;
                }
                case "add" or "set" when pos.Count >= 3:
                {
                    var existing = (await users.ListAsync()).FirstOrDefault(u => u.Username == pos[2]);
                    string? password = opts.GetValueOrDefault("password");
                    if (existing is null && password is null) { password = UserService.GeneratePassword(); Console.WriteLine($"Mot de passe genere pour {pos[2]} : {password}  (a transmettre, non conserve)"); }
                    // --allow et --deny s'ajoutent aux regles du compte (« antenne.*,piges.voir@RADIO ») ; --clear repart de rien. --role, raccourci des anciens scripts : remplace ses regles par celles de cet ancien role, sur --stations. Sans rien de tout cela, un compte neuf n'a aucun droit.
                    bool shortcut = opts.ContainsKey("role") || opts.ContainsKey("stations");
                    bool editsRules = opts.ContainsKey("allow") || opts.ContainsKey("deny") || opts.ContainsKey("clear");
                    if (shortcut && editsRules) { Log.Warning("--role et --stations remplacent toutes les regles : ne les melangez pas avec --allow, --deny ou --clear"); return 2; }
                    IReadOnlyList<PermissionRuleDto>? rules = existing is null && !shortcut ? Array.Empty<PermissionRuleDto>() : null;
                    if (editsRules)
                    {
                        var kept = opts.ContainsKey("clear") ? new List<PermissionRuleDto>() : (existing?.Rules ?? Array.Empty<PermissionRuleDto>()).ToList();
                        static IEnumerable<string> Each(string? list) => (list ?? "").Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
                        foreach (string text in Each(opts.GetValueOrDefault("allow"))) kept.Add(PermissionCatalog.Parse(text, deny: false));
                        foreach (string text in Each(opts.GetValueOrDefault("deny"))) kept.Add(PermissionCatalog.Parse(text, deny: true));
                        // Une station mal ecrite ferait une regle qui ne decide jamais rien : refusee comme un droit inconnu.
                        using (var check = Db())
                        {
                            var knownStations = await check.Stations.AsNoTracking().Select(s => s.Code).ToListAsync();
                            if (kept.Where(r => r.Station is not null).Select(r => r.Station!).FirstOrDefault(s => !knownStations.Contains(s, StringComparer.OrdinalIgnoreCase)) is { } unknownStation)
                                throw new ArgumentException($"Station inconnue : « {unknownStation} ».");
                        }
                        rules = kept;
                    }
                    var role = opts.TryGetValue("role", out var rl) ? Enum.Parse<UserRole>(rl, true) : existing?.Role ?? UserRole.Observer;
                    bool? super = opts.ContainsKey("super") ? true : opts.ContainsKey("no-super") ? false : null;
                    IReadOnlyList<string>? stationsArgument = opts.TryGetValue("stations", out var sts) ? sts.Split(',', StringSplitOptions.RemoveEmptyEntries) : existing?.AllowedStations;
                    var change = await users.ChangeAsync(new UserUpsertRequest(pos[2], opts.GetValueOrDefault("name") ?? existing?.DisplayName ?? pos[2], password, role,
                        !opts.ContainsKey("disabled") && (existing?.IsEnabled ?? true), stationsArgument, super, rules));
                    await new AuditService(Db).LogAsync("ligne de commande", "user.upsert", null, change.Summary, null);
                    Log.Information("Compte {User} : {Rights}", change.User.Username, change.User.IsSuperAdmin == true ? "super administrateur" : $"{change.User.Rules?.Count ?? 0} regle(s)");
                    return 0;
                }
                case "remove" when pos.Count >= 3:
                {
                    bool deleted = await users.DeleteAsync(pos[2]);
                    if (deleted) await new AuditService(Db).LogAsync("ligne de commande", "user.delete", null, pos[2], null);
                    Log.Information(deleted ? "Compte {User} supprime" : "Compte {User} inconnu", pos[2]);
                    return 0;
                }
                case "enable" or "disable" when pos.Count >= 3:
                {
                    var existing = (await users.ListAsync()).FirstOrDefault(u => u.Username == pos[2]) ?? throw new ArgumentException($"Compte inconnu : {pos[2]}");
                    var toggled = await users.ChangeAsync(new UserUpsertRequest(existing.Username, existing.DisplayName, null, existing.Role, pos[1] == "enable", existing.AllowedStations));
                    await new AuditService(Db).LogAsync("ligne de commande", "user.upsert", null, toggled.Summary, null);
                    Log.Information("Compte {User} {State}", pos[2], pos[1] == "enable" ? "active" : "desactive");
                    return 0;
                }
                default:
                    Usage();
                    return 2;
            }
        }
        case "report" when pos.Count >= 5:
        {
            // Journal de diffusion : resume et exports (CSV, XML, SACEM, SABAM, SUISA). Dates = jours locaux de la station, fin exclue.
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            var tz = GridResolver.FindTimeZone(st.TimeZone);
            var from = GridResolver.LocalHourToUtc(DateOnly.ParseExact(pos[3], "yyyy-MM-dd", CultureInfo.InvariantCulture), 0, tz);
            var to = GridResolver.LocalHourToUtc(DateOnly.ParseExact(pos[4], "yyyy-MM-dd", CultureInfo.InvariantCulture), 0, tz);
            var reports = new ReportService(Db);
            if (pos[1] == "summary")
            {
                var s = await reports.SummaryAsync(st.Id, from, to);
                Console.WriteLine($"{st.Code} du {pos[3]} au {pos[4]} (exclu) : {s.Entries} elements, {s.MusicEntries} titres musicaux, musique {TimeSpan.FromMilliseconds(s.MusicMs):d\\.hh\\:mm\\:ss} sur {TimeSpan.FromMilliseconds(s.TotalMs):d\\.hh\\:mm\\:ss}");
                foreach (var (kind, n) in s.ByKind.OrderByDescending(k => k.Value)) Console.WriteLine($"  {kind,-10} {n,6}");
                Console.WriteLine($"  Titres sans auteur / compositeur / ISRC : {s.MissingRightsData}");
                Console.WriteLine("  Titres les plus diffuses :");
                foreach (var (artist, title, plays) in s.TopTitles.Take(10)) Console.WriteLine($"    {plays,4}  {artist} - {title}");
                return 0;
            }
            if (pos[1] == "export")
            {
                var format = Enum.TryParse<AsRunExportFormat>(opts.GetValueOrDefault("format"), true, out var f) ? f : AsRunExportFormat.Csv;
                string content = await reports.ExportAsync(st.Id, from, to, format, st.Code);
                string file = Path.Combine(opts.GetValueOrDefault("out") ?? ".", ReportService.FileNameFor(st.Code, format, TimeZoneInfo.ConvertTimeFromUtc(from, tz), TimeZoneInfo.ConvertTimeFromUtc(to, tz)));
                Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(file))!);
                await File.WriteAllTextAsync(file, content, new System.Text.UTF8Encoding(false));
                Log.Information("Export {Format} : {File} ({Lines} ligne(s))", format, Path.GetFullPath(file), content.Count(c => c == '\n') - (format == AsRunExportFormat.Xml ? 0 : 1));
                return 0;
            }
            Usage();
            return 2;
        }
        case "vt" when pos.Count >= 3:
        {
            // Voice tracks : liste, purge, enregistrement d'un WAV a la main (test sans client).
            var vts = new VoiceTrackService(Db, vtRoot, loggerFactory.CreateLogger<VoiceTrackService>());
            Station st;
            using (var db = Db()) st = await Station(db, pos[2]);
            switch (pos[1])
            {
                case "list":
                {
                    int days = Int(opts, "days", 7);
                    var list = await vts.ListAsync(st.Id, DateTime.UtcNow.AddDays(-days), DateTime.UtcNow.AddDays(1));
                    if (list.Count == 0) Console.WriteLine($"Aucun voice track sur {days} jour(s).");
                    foreach (var v in list) Console.WriteLine($"{v.MediaItemId,6} {v.RecordedAtUtc.ToLocalTime():dd/MM HH:mm} {TimeSpan.FromMilliseconds(v.DurationMs):m\\:ss} {v.RecordedBy,-16} {v.Title}  {v.FilePath}");
                    return 0;
                }
                case "purge":
                {
                    int days = Int(opts, "days", 30);
                    int n = await vts.PurgeAsync(st.Id, TimeSpan.FromDays(days));
                    Log.Information("{N} voice track(s) de plus de {Days} jours supprime(s) (non references par le log ni la playlist)", n, days);
                    return 0;
                }
                case "register" when pos.Count >= 4:
                {
                    var an = Analyzer();
                    int duration = an is not null ? an.Analyze(pos[3]).DurationMs : 0;
                    var cues = new CuePointsDto(0, duration > 0 ? duration : null, null, null, null, null, 300, 0);
                    await using var stream = File.OpenRead(pos[3]);
                    // --after-log <ligne> : apres la ligne ; --before-log <ligne> : avant elle ; --over-log <ligne> --at <s> : posee pendant elle (contrat 1.6).
                    // --slot <ligne> : remplit l'emplacement voice track de cette ligne (contrat 1.13).
                    var req = new RegisterVoiceTrackRequest(st.Id, Path.GetFileName(pos[3]), duration, cues, null, null,
                        long.TryParse(opts.GetValueOrDefault("after-log"), out var after) ? after : null, null,
                        opts.GetValueOrDefault("by") ?? Environment.UserName, DateTime.UtcNow, opts.GetValueOrDefault("title") ?? "VT " + Path.GetFileNameWithoutExtension(pos[3]),
                        LogEntryIdAfter: long.TryParse(opts.GetValueOrDefault("before-log"), out var beforeLog) ? beforeLog : null,
                        LogEntryIdSlot: long.TryParse(opts.GetValueOrDefault("slot"), out var slotLine) ? slotLine : null);
                    var placed = await vts.RegisterAndInsertAsync(req, stream, editedBy: Environment.UserName, editedFrom: "cli");
                    Log.Information("Voice track #{Id} enregistre : {Path}{Hour}", placed.Track.MediaItemId, placed.Track.FilePath, placed.Hour is null ? "" : $" ; insere dans l'heure {placed.Hour.HourStartUtc:HH:mm} UTC ({placed.Hour.Entries.Count} elements)");
                    if (long.TryParse(opts.GetValueOrDefault("over-log"), out var overLog))
                    {
                        double at = double.TryParse(opts.GetValueOrDefault("at"), System.Globalization.NumberStyles.Float, System.Globalization.CultureInfo.InvariantCulture, out var s) ? s : 0;
                        var overlay = new VoiceOverlayDto(placed.Track.MediaItemId, placed.Track.FilePath, placed.Track.Title, placed.Track.DurationMs, 0, placed.Track.DurationMs, (int)(at * 1000));
                        var hour = await vts.SetOverlayAsync(st.Id, overLog, overlay, Environment.UserName, "cli");
                        Log.Information("Voix posee pendant la ligne {Line} a {At:0.0} s (heure {Hour:HH:mm} UTC)", overLog, at, hour.HourStartUtc);
                    }
                    return 0;
                }
                case "clear" when pos.Count >= 4:
                {
                    // Vide un emplacement voice track : il redevient « a enregistrer », le precedent retrouve ses marqueurs.
                    var hour = await vts.ClearSlotAsync(st.Id, long.Parse(pos[3], CultureInfo.InvariantCulture), Environment.UserName, "cli");
                    Log.Information("Emplacement {Line} vide (heure {Hour:HH:mm} UTC)", pos[3], hour.HourStartUtc);
                    return 0;
                }
                default:
                    Usage();
                    return 2;
            }
        }
        case "secours":
        {
            // Flux de secours (ADR-0051) : processus a part, jamais une ecriture en base (contexte en lecture seule) : un encodeur permanent vers /<station>-secours et les relais ;
            // la source de /<station> perdue, le titre reprend a la position du serveur. Stations : --stations, RADIO_SECOURS_STATIONS, sinon celles de « run » (RADIO_STATIONS, RADIO_STATION).
            if (ffmpeg is null) { Log.Error("ffmpeg introuvable : impossible d'encoder et de decoder (RADIO_FFMPEG)"); return 1; }
            string? selection = opts.GetValueOrDefault("stations") ?? config["SECOURS_STATIONS"];
            if (string.IsNullOrWhiteSpace(selection)) selection = config["STATIONS"];
            if (string.IsNullOrWhiteSpace(selection)) selection = config["STATION"];
            if (string.IsNullOrWhiteSpace(selection)) throw new ArgumentException("Stations du secours : --stations A,B (ou *), ou RADIO_SECOURS_STATIONS, RADIO_STATIONS, RADIO_STATION");
            IReadOnlyList<string>? stationCodes = selection.Trim() == "*" ? null : selection.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries);
            string? gainText = opts.GetValueOrDefault("gain-db") ?? config["SECOURS_GAIN_DB"];
            double gainDb = double.TryParse(gainText, NumberStyles.Float, CultureInfo.InvariantCulture, out var parsedGain) ? parsedGain : 0;
            if (gainDb is < -40 or > 12 || !double.IsFinite(gainDb)) throw new ArgumentException($"Gain du secours hors bornes : {gainDb} dB (-40 a 12)");
            var secoursOptions = new Radio.Server.Core.Secours.SecoursOptions
            {
                FfmpegPath = ffmpeg,
                StationCodes = stationCodes,
                Icecast = HouseIcecastOptions.FromConfig(key => config[key]),
                SampleRate = Int(opts, "rate", 48000),
                GainDb = gainDb,
                PollInterval = TimeSpan.FromMilliseconds(Math.Clamp(Int(opts, "poll-ms", 500), 50, 10_000)),
                ReturnDelay = TimeSpan.FromSeconds(Math.Clamp(Int(opts, "return-delay", 3), 0, 300)),
            };
            if (secoursOptions.Icecast is null) Log.Warning("RADIO_ICECAST_HOST absent : la sortie locale d'une station est celle qui vise /<code en minuscules>, quel que soit son hote");
            // Une seule copie des options : les gardes de lecture seule (ADR-0051) sont dedans, aucune autre fabrique de contexte n'existe dans cette commande.
            var readOnlyOptions = RadioDbReadOnly.Build(provider, connectionString);
            RadioDbContext ReadOnlyDb() => new(readOnlyOptions);
            await using var secours = new Radio.Server.Core.Secours.SecoursService(ReadOnlyDb, secoursOptions, loggers: loggerFactory,
                stationLoggers: code => new StationLoggerFactory(loggerFactory, code));
            secours.Start();
            int secoursProbePort = int.TryParse(opts.GetValueOrDefault("probe-port") ?? config["SECOURS_PROBE_PORT"], out var sp) ? sp : 0;
            using var secoursProbe = secoursProbePort > 0 ? new Radio.Server.Core.Secours.SecoursHealthEndpoint(secoursProbePort, secours) : null;
            Log.Information("Flux de secours : stations {Stations}, gain {Gain} dB, sondage toutes les {Poll} ms ({Provider}, lecture seule). Ctrl+C pour arreter.", selection, gainDb, secoursOptions.PollInterval.TotalMilliseconds, provider);
            var stopSecours = new TaskCompletionSource();
            Console.CancelKeyPress += (_, e) => { e.Cancel = true; stopSecours.TrySetResult(); };
            System.Runtime.InteropServices.PosixSignalRegistration? secoursSigterm = null;
            try { secoursSigterm = System.Runtime.InteropServices.PosixSignalRegistration.Create(System.Runtime.InteropServices.PosixSignal.SIGTERM, c => { c.Cancel = true; stopSecours.TrySetResult(); }); }
            catch (PlatformNotSupportedException) { }
            using var secoursSigtermRegistration = secoursSigterm;
            int secoursMinutes = Int(opts, "minutes", 0);
            await Task.WhenAny(stopSecours.Task, secoursMinutes > 0 ? Task.Delay(TimeSpan.FromMinutes(secoursMinutes)) : Task.Delay(Timeout.Infinite));
            Log.Information("Flux de secours : arret demande");
            return 0;
        }
        case "run":
        {
            // Serveur headless a l'antenne : horloge logicielle (pas de carte son), automation AUTO, arbitre du verrou.
            // Les encodeurs (profils en base) prennent le son sur le bus ON AIR ; --no-encoders pour les inhiber.
            // Le moteur d'actions (evenements horodates, liaisons) tourne avec l'antenne ; definitions rechargees toutes les 60 s.
            // Le log genere est charge automatiquement dans la playlist (l'heure suivante --horizon minutes avant son debut, 15 par defaut : vers H:45 ; toutes les 30 s) sauf --no-autoload.
            // Hebergement (ADR-0049) : « run <code> », sinon RADIO_STATION (image Docker, chart Helm) = une seule station, exactement comme
            // avant ; « run --all », sinon RADIO_STATIONS=* (ou une liste « A,B ») = toutes les stations actives de la base, RADIO_MAX_STATIONS
            // au plus (10), demarrees et arretees a chaud. Chaque station garde son propre moteur (StationHost).
            StationHostingOptions? multi;
            string? stationCode = null;
            string? maxStations = opts.GetValueOrDefault("max-stations") ?? config["MAX_STATIONS"];
            if (pos.Count >= 2) { stationCode = pos[1]; multi = null; }
            else if (opts.ContainsKey("all")) multi = StationHostingOptions.Parse("*", maxStations);
            else if ((multi = StationHostingOptions.Parse(config["STATIONS"], maxStations)) is not null) { }
            else if (config["STATION"] is { Length: > 0 } envStation) stationCode = envStation.Trim();
            else throw new ArgumentException("Station a tenir : « run <code> », « run --all », ou variable RADIO_STATIONS (* ou A,B) / RADIO_STATION (une station)");
            Station? stRow = null;
            await WaitForDatabaseAsync();
            if (stationCode is not null) using (var db = Db()) stRow = await Station(db, stationCode);
            if (ffmpeg is null) { Log.Error("ffmpeg introuvable : impossible de decoder (RADIO_FFMPEG)"); return 1; }
            // Icecast maison (ADR-0049) : rempli par le chart quand icecast.enabled ; chaque station y recoit sa sortie « web » vers /<code>.
            var icecast = HouseIcecastOptions.FromConfig(key => config[key]);
            if (icecast is not null) Log.Information("Icecast maison : {Icecast}", icecast);
            // Flux de secours (ADR-0051) : le chart dit quelles stations il couvre ; le serveur avertit quand l'une d'elles n'a plus de sortie locale active, et au redemarrage
            // reprend la suite la ou le secours l'a menee (complement du 2026-11-08). Il ne lui parle jamais.
            var secoursCoverage = Radio.Server.Core.Secours.SecoursCoverage.Parse(config["SECOURS_STATIONS"]);
            var hostOptions = new StationHostOptions
            {
                FfmpegPath = ffmpeg,
                InstanceId = instanceId,
                SampleRate = int.TryParse(opts.GetValueOrDefault("rate"), out var rate) ? rate : 48000,
                LoggerRoot = opts.GetValueOrDefault("logger-root") ?? config["LOGGER_ROOT"] ?? Path.Combine(AppContext.BaseDirectory, "airlog"),
                VoiceTrackRoot = vtRoot,
                StereoToolRoot = stereoToolRoot,
                StereoToolCommand = config["STEREOTOOL_CMD"],
                Actions = !opts.ContainsKey("no-actions"),
                Encoders = !opts.ContainsKey("no-encoders"),
                AudioLogger = !opts.ContainsKey("no-logger"),
                AutoLoad = !opts.ContainsKey("no-autoload"),
                AutoGenerate = !opts.ContainsKey("no-autogenerate"),
                HorizonMinutes = Int(opts, "horizon", (int)LogLoader.DefaultHorizon.TotalMinutes),
                SilenceThresholdDbfs = double.TryParse(opts.GetValueOrDefault("silence-dbfs"), NumberStyles.Float, CultureInfo.InvariantCulture, out var thr) ? thr : -50,
                SilenceSeconds = Int(opts, "silence-seconds", 10),
                EmergencyCategory = opts.GetValueOrDefault("emergency-category"),
                LoggerDays = opts.ContainsKey("logger-days") ? Int(opts, "logger-days", AudioLoggerOptions.DefaultRetentionDays) : null,
                LoggerBitrateKbps = opts.ContainsKey("logger-bitrate") ? Int(opts, "logger-bitrate", AircheckConventions.DefaultBitrateKbps) : null,
                VoiceTrackRetentionDays = Int(opts, "vt-days", 30),
                Icecast = icecast,
                SecoursCoverage = secoursCoverage,
                MediaRoot = mediaRoot,
                MultiStation = multi is not null,
            };

            StationHost? single = null;
            StationHostManager? manager = null;
            if (stRow is not null)
            {
                single = await StationHost.StartAsync(stRow, hostOptions, Db, loggerFactory);
            }
            else
            {
                // Une station qui ne demarre pas reste « en erreur » (raison ecrite) sans empecher les autres ni le processus de demarrer.
                manager = new StationHostManager(Db, (row, ct) => StationHost.StartAsync(row, hostOptions, Db, new StationLoggerFactory(loggerFactory, row.Code), ct),
                    multi!, loggerFactory.CreateLogger<StationHostManager>());
                Log.Information("Hebergement de plusieurs stations : {Mode}{List}, {Max} au plus (RADIO_MAX_STATIONS)", multi!.Mode == "all" ? "toutes les stations actives" : "liste",
                    multi.Mode == "list" ? " " + string.Join(",", multi.Codes) : "", multi.MaxStations);
                await manager.StartAsync();
            }

            // --- GPIO serie (boitiers USB) et console DHD RM2200D (ADR-0038) : materiel de la machine, rattache a la station unique ---
            var gpioDevices = new List<SerialGpioDevice>();
            DhdRm2200dDevice? consoleDevice = null;
            if (single is null && (opts.ContainsKey("gpio") || opts.ContainsKey("console")))
                Log.Warning("--gpio et --console ignores en mode plusieurs stations : le materiel d'un studio se rattache a une station (run <code>)");
            if (single is not null)
            {
                var singleActions = single.Runtime.Actions;
                var singleService = single.Service;
                foreach (var spec in opts.TryGetValue("gpio", out var gpioSpecs) ? gpioSpecs.Split(';', StringSplitOptions.RemoveEmptyEntries) : Array.Empty<string>())
                {
                    var device = SerialGpioDevice.FromSpec(spec, loggerFactory.CreateLogger<SerialGpioDevice>());
                    device.Triggered += key => { Log.Information("GPIO {Key}", key); if (singleActions is not null) _ = singleActions.TriggerAsync(TriggerKind.Gpio, key); };
                    device.Fault += m => singleService.RaiseIncident(new IncidentDto(DateTime.UtcNow, "gpio", $"{device.Name} : {m}", null, "server"));
                    device.Start();
                    gpioDevices.Add(device);
                }
                // --- Console de studio DHD RM2200D (ADR-0038) : trames TCP 2200 a sens unique -> declencheurs Gpio « dhd:frame:<hex> » et,
                // avec un fichier de regles apprises sur un poste (--console-mapping), « dhd:<regle>:up|down » ---
                if (opts.TryGetValue("console", out var consoleSpec))
                {
                    consoleDevice = DhdRm2200dDevice.FromSpec(consoleSpec, loggerFactory.CreateLogger<DhdRm2200dDevice>());
                    ConsoleMatcher? consoleMatcher = null;
                    if (opts.TryGetValue("console-mapping", out var mappingPath))
                    {
                        if (!File.Exists(mappingPath)) throw new ArgumentException($"Fichier de regles de console introuvable : {mappingPath}");
                        var mapping = ConsoleMapping.Load(mappingPath);
                        var triggers = mapping.Triggers().ToList();
                        consoleMatcher = new ConsoleMatcher(triggers, consoleDevice.Framing);
                        Log.Information("Console : {Count} declencheur(s) appris charges depuis {File}", triggers.Count, mappingPath);
                    }
                    var consoleName = consoleDevice.Name;
                    consoleDevice.FrameReceived += frame =>
                    {
                        if (consoleMatcher is null) return;
                        foreach (var edge in consoleMatcher.Feed(frame))
                        {
                            string key = $"{consoleName}:{edge.Key}:{edge.Edge}";
                            Log.Information("Console {Key}", key);
                            if (singleActions is not null) _ = singleActions.TriggerAsync(TriggerKind.Gpio, key);
                        }
                    };
                    consoleDevice.Triggered += key => { if (singleActions is not null) _ = singleActions.TriggerAsync(TriggerKind.Gpio, key); };
                    consoleDevice.Fault += m => singleService.RaiseIncident(new IncidentDto(DateTime.UtcNow, "console", $"{consoleName} : {m}", null, "server"));
                    consoleDevice.Start();
                    Log.Information("Console DHD RM2200D : {Host}:{Port} ({Framing}), sens unique", consoleDevice.Host, consoleDevice.Port, consoleDevice.Framing);
                }
            }

            // --- API REST + WebSocket ---
            IStationHosting hosting = manager is not null ? manager : new SingleStationHosting(single!.Runtime);
            // Stockage S3 des piges (ADR-0057) : reglages en base, cle secrete chiffree avec RADIO_SECRETS_KEY ou le fichier secrets.key de RADIO_TLS_DIR. Seul ce processus, qui tient l'antenne, en a un ;
            // --no-aircheck-s3 ou RADIO_AIRCHECK_S3=off pour un essai sur une copie de la base : sans cela, cette copie enverrait dans le bucket de production, et y purgerait.
            var secretBox = Radio.Server.Core.Security.ServerSecretBox.FromConfiguration(config["SECRETS_KEY"], tlsDir, loggerFactory.CreateLogger("Radio.Server.Secrets"));
            Radio.Server.Core.Airchecks.AircheckArchiveService? aircheckArchive = null;
            AircheckArchiveObserver? aircheckObserver = null;
            if (!opts.ContainsKey("no-aircheck-s3") && AutoGenerateSettings.ParseSwitch(config["AIRCHECK_S3"]) != false)
            {
                aircheckArchive = new Radio.Server.Core.Airchecks.AircheckArchiveService(Db, secretBox, log: loggerFactory.CreateLogger<Radio.Server.Core.Airchecks.AircheckArchiveService>());
                aircheckObserver = new AircheckArchiveObserver(aircheckArchive);
                await hosting.ObserveAsync(aircheckObserver);
                aircheckArchive.Start();
            }
            // Alertes Discord (ADR-0053) : seul ce processus, qui tient l'antenne, en envoie ; --no-alerts ou RADIO_ALERTS=off pour un essai sur une copie de la base.
            AlertHub? alerts = null;
            StationAlertWatcher? alertWatcher = null;
            if (!opts.ContainsKey("no-alerts") && AutoGenerateSettings.ParseSwitch(config["ALERTS"]) != false)
            {
                alerts = new AlertHub(Db, log: loggerFactory.CreateLogger<AlertHub>());
                await alerts.StartAsync();
                alertWatcher = new StationAlertWatcher(hosting, Db, alerts.Raise, log: loggerFactory.CreateLogger<StationAlertWatcher>(), secours: new Radio.Server.Core.Secours.SecoursWatch(Db, secoursCoverage, icecast),
                    archive: aircheckArchive is null ? null : aircheckArchive.StatusOf);
                await alertWatcher.StartAsync();
                _ = alerts.RaiseServerStartedAsync(single?.StationCode, ServerVersion(), hosting.Runtimes.Count);
            }
            // Versions du poste (ADR-0055) : reprises de RADIO_UPDATES_SOURCE si elles vont avec ce serveur, servies sous /updates/. Un reglage invalide n'empeche pas l'antenne.
            Radio.Server.Core.Updates.PosteFeedMirror? posteFeed = null;
            if (config["UPDATES_SOURCE"] is { Length: > 0 } updatesSource)
            {
                try
                {
                    posteFeed = new Radio.Server.Core.Updates.PosteFeedMirror(new Radio.Server.Core.Updates.PosteFeedMirrorOptions(new Uri(updatesSource), updatesRoot, config["UPDATES_SOURCE_USER"], config["UPDATES_SOURCE_PASSWORD"],
                        int.TryParse(config["UPDATES_SOURCE_MINUTES"], out var feedMinutes) && feedMinutes > 0 ? TimeSpan.FromMinutes(feedMinutes) : null), loggerFactory.CreateLogger<Radio.Server.Core.Updates.PosteFeedMirror>());
                    Log.Information("Versions du poste : reprises de {Source}", posteFeed.SourceLabel);
                }
                catch (Exception ex) when (ex is ArgumentException or UriFormatException) { Log.Warning("RADIO_UPDATES_SOURCE ignorée : {Error}", ex.Message); }
            }
            ApiServer? api = null;
            if (!opts.ContainsKey("no-api"))
            {
                var users = new UserService(Db);
                if (await users.CountAsync() == 0)
                {
                    // RADIO_ADMIN_PASSWORD (Secret du cluster, ADR-0042) : mot de passe initial fourni, jamais ecrit au journal ; sinon tire au sort et
                    // ecrit une fois au journal comme avant.
                    string? given = config["ADMIN_PASSWORD"];
                    string pwd = string.IsNullOrWhiteSpace(given) ? UserService.GeneratePassword() : given;
                    await users.UpsertAsync(new UserUpsertRequest("admin", "Administrateur", pwd, UserRole.Admin, true, null));
                    if (string.IsNullOrWhiteSpace(given))
                        Log.Warning("Aucun compte : administrateur « admin » cree avec le mot de passe {Password} (change-le : radio-server user set admin --password ...)", pwd);
                    else
                        Log.Warning("Aucun compte : administrateur « admin » cree avec le mot de passe de RADIO_ADMIN_PASSWORD");
                }
                // TLS (ADR-0039) : auto-signe par defaut sur 8443 ; HTTP en clair « public » par defaut (sondes, ingress, anciens postes) ;
                // « local » le limite a la boucle locale, « off » l'eteint.
                api = await ApiServer.StartAsync(new ApiOptions(opts.GetValueOrDefault("api-bind") ?? config["API_BIND"] ?? "0.0.0.0", Int(opts, "api-port", int.TryParse(config["API_PORT"], out var ap) ? ap : 8080), config["API_SECRET"], VoiceTrackRoot: vtRoot, ServerVersion: ServerVersion(),
                        Tls: opts.GetValueOrDefault("api-tls") ?? config["API_TLS"] ?? "auto",
                        TlsPort: Int(opts, "api-tls-port", int.TryParse(config["API_TLS_PORT"], out var tp) ? tp : 8443),
                        TlsKey: config["API_TLS_KEY"], TlsPfxPassword: config["API_TLS_PFX_PASSWORD"], TlsDirectory: tlsDir,
                        Http: opts.GetValueOrDefault("api-http") ?? config["API_HTTP"] ?? "public",
                        ProbePort: int.TryParse(config["PROBE_PORT"], out var pp) ? pp : 0,
                        MetricsPort: int.TryParse(config["METRICS_PORT"], out var mp) ? mp : 0,
                        TrustedProxies: config["TRUSTED_PROXIES"],
                        Oidc: Radio.Server.Api.Oidc.OidcOptions.FromConfiguration(key => config[key], loggerFactory.CreateLogger("Oidc")),
                        Totp: TotpService.ParseRequired(config["TOTP"]),
                        // Sessions des postes (contrat 1.23) : code du telephone redemande toutes les 2 h par defaut, « Rester connecté » 30 jours sans reprise par defaut.
                        TotpReverify: SessionService.ParseDuration(config["TOTP_REVERIFY"], SessionService.DefaultReverify, SessionService.MinReverify, SessionService.MaxReverify, "RADIO_TOTP_REVERIFY"),
                        SessionRemember: SessionService.ParseDuration(config["SESSION_REMEMBER"], SessionService.DefaultRemember, SessionService.MinRemember, SessionService.MaxRemember, "RADIO_SESSION_REMEMBER") ?? TimeSpan.Zero),
                    new ApiContext
                    {
                        Db = Db,
                        Hosting = hosting,
                        VoiceTrackRoot = vtRoot,
                        ServerVersion = ServerVersion(),
                        Analyzer = Analyzer(),
                        UpdatesRoot = updatesRoot,
                        PosteFeed = posteFeed,
                        MediaRoot = mediaRoot,
                        StereoToolUiUrl = stereoToolUiUrl,
                        Icecast = icecast,
                        SecoursCoverage = secoursCoverage,
                        Alerts = alerts,
                        AircheckArchive = aircheckArchive,
                        Secrets = secretBox
                    }, loggerFactory);
            }

            posteFeed?.Start();
            using var systemd = new SystemdNotifier();
            systemd.Ready(single is not null ? $"Station {single.StationCode} : {single.Service.State}" : $"{manager!.Hosts.Count} station(s) a l'antenne");
            var nextFeed = DateTime.UtcNow;
            if (systemd.IsEnabled) Log.Information("Watchdog systemd actif (intervalle {Feed} s)", systemd.FeedInterval.TotalSeconds);
            if (single is not null) Log.Information("Station {Code} : automation demarree ({Provider}). Ctrl+C pour arreter.", single.StationCode, provider);
            else Log.Information("{N} station(s) a l'antenne ({Provider}) ; les autres demarrent des qu'elles sont actives. Ctrl+C pour arreter.", manager!.Hosts.Count, provider);
            var stop = new TaskCompletionSource();
            Console.CancelKeyPress += (_, e) => { e.Cancel = true; stop.TrySetResult(); };
            // SIGTERM (kill, docker stop sans stop_signal, arret systeme) : meme arret propre que SIGINT (Ctrl+C), sinon le
            // runtime quitte sans passer par l'arret du moteur et la position de la ligne a l'antenne n'est pas notee (complement ADR-0008 du 2026-10-03).
            System.Runtime.InteropServices.PosixSignalRegistration? sigterm = null;
            try { sigterm = System.Runtime.InteropServices.PosixSignalRegistration.Create(System.Runtime.InteropServices.PosixSignal.SIGTERM, c => { c.Cancel = true; stop.TrySetResult(); }); }
            catch (PlatformNotSupportedException) { }
            using var sigtermRegistration = sigterm;
            var minutes = int.TryParse(opts.GetValueOrDefault("minutes"), out var mn) ? mn : 0;
            var deadline = minutes > 0 ? DateTime.UtcNow.AddMinutes(minutes) : DateTime.MaxValue;
            var nextGcReport = DateTime.UtcNow.AddMinutes(2);
            var proc = System.Diagnostics.Process.GetCurrentProcess();
            // Boucle du processus : watchdog et compteurs memoire ; chaque station a sa propre boucle (securite d'antenne, log, generation, ligne d'etat).
            while (!stop.Task.IsCompleted && DateTime.UtcNow < deadline)
            {
                if (DateTime.UtcNow >= nextFeed)
                {
                    nextFeed = DateTime.UtcNow + systemd.FeedInterval;
                    if (single is not null)
                    {
                        // Watchdog nourri seulement si la sante n'est pas en panne.
                        var report = single.Health.Evaluate();
                        if (report.IsHealthy) systemd.Watchdog();
                        else Log.Error("Sante en panne : watchdog non nourri ({Details})", string.Join(" ; ", report.Checks.Where(c => c.Status == HealthStatus.Failed).Select(c => c.Name + " : " + c.Message)));
                        systemd.Status($"{single.Service.State} | {report.Status} | " + string.Join(", ", report.Checks.Select(c => $"{c.Name}={c.Status}")));
                    }
                    else
                    {
                        // Plusieurs stations : le processus n'est en panne que si toutes ses stations le sont (une station seule est redemarree a part).
                        var reports = manager!.Hosts.Select(h => (h.StationCode, Report: h.Health.Evaluate())).ToList();
                        bool allFailed = reports.Count > 0 && reports.All(r => !r.Report.IsHealthy);
                        if (!allFailed) systemd.Watchdog();
                        else Log.Error("Sante en panne sur toutes les stations : watchdog non nourri");
                        systemd.Status($"{reports.Count} station(s) | " + string.Join(", ", reports.Select(r => $"{r.StationCode}={r.Report.Status}")));
                    }
                }
                if (DateTime.UtcNow >= nextGcReport)
                {
                    // Endurance (--gc-minutes) : tas retenu apres collection complete, la seule mesure fiable d'une fuite. Sinon rien de force : un GC bloquant
                    // toutes les 5 min sur un serveur d'antenne pour une ligne de journal coute plus qu'il n'apprend, le tas du dernier GC suffit.
                    bool forceGc = int.TryParse(opts.GetValueOrDefault("gc-minutes"), out var gm);
                    nextGcReport = DateTime.UtcNow.AddMinutes(forceGc ? gm : 5);
                    long before = GC.GetTotalMemory(false);
                    long retained = forceGc ? GC.GetTotalMemory(true) : GC.GetGCMemoryInfo(GCKind.Any).HeapSizeBytes;
                    proc.Refresh();
                    var buses = single is not null ? new[] { single.Bus } : manager!.Hosts.Select(h => h.Bus).ToArray();
                    var stats = buses.Select(b => b.Stats.Snapshot()).ToList();
                    Log.Information("Memoire : tas {Before} Mo -> {Retained} Mo retenus apres {GcKind} | working set {Ws} Mo | GC gen0 {G0} gen1 {G1} gen2 {G2} | threads {Threads} | handles {Handles} | audio : {Overruns} overrun(s), rendu max {MaxRender:F2} ms, trou max {Gap:F1} ms",
                        before / 1_048_576, retained / 1_048_576, forceGc ? "GC complet" : "le dernier GC", proc.WorkingSet64 / 1_048_576, GC.CollectionCount(0), GC.CollectionCount(1), GC.CollectionCount(2), proc.Threads.Count, proc.HandleCount,
                        stats.Sum(s => s.Overruns), stats.Count == 0 ? 0 : stats.Max(s => s.MaxRenderMs), stats.Count == 0 ? 0 : stats.Max(s => s.MaxCallbackGapMs));
                }
                await Task.WhenAny(stop.Task, Task.Delay(1000));
            }
            Log.Information("Arret demande");
            systemd.Stopping();
            // Alertes d'abord, sans attendre : l'arret des stations n'est pas une panne, et Discord ne retient jamais l'arret de l'antenne (quelques secondes au plus).
            if (alertWatcher is not null) await alertWatcher.DisposeAsync();
            if (posteFeed is not null) await posteFeed.DisposeAsync();
            // Piges S3 : l'envoi en cours s'interrompt, il reprendra au prochain demarrage ; quelques secondes au plus.
            if (aircheckObserver is not null) hosting.Unobserve(aircheckObserver);
            if (aircheckArchive is not null) await aircheckArchive.DisposeAsync();
            var alertsStopped = alerts?.DisposeAsync().AsTask() ?? Task.CompletedTask;
            api?.BeginStopping();
            if (api is not null) await api.DisposeAsync();
            foreach (var g in gpioDevices) g.Dispose();
            consoleDevice?.Dispose();
            // Moteur arrete avant les encodeurs : la ligne a l'antenne garde la position du dernier son diffuse et l'instant de l'arret,
            // sans etre marquee jouee ; au redemarrage elle reprend la (complement ADR-0008 du 2026-10-03). Verrou rendu, encodeurs fermes.
            if (single is not null) await single.DisposeAsync();
            if (manager is not null) await manager.DisposeAsync();
            await alertsStopped;
            return 0;
        }
        default:
            Usage();
            return 2;
    }
}

/// <summary>Reglages des bouche-trous et du secours d'une station, en clair (station set / show, demarrage de run).</summary>
Task<List<string>> AirFillLinesAsync(Station st, string? cliEmergency) => AirFillSettings.DescribeAsync(Db, st, cliEmergency);

static string Labels(EntryTiming t) => t switch { EntryTiming.Hard => "H", EntryTiming.Soft => "S", _ => " " };
static string ServerVersion() => typeof(Program).Assembly.GetName().Version?.ToString(3) ?? "1.0.0";

static string TimingLabel(int t) => t switch { 1 => "H", 2 => "S", _ => " " };
static string Offset(int ms) => TimeSpan.FromMilliseconds(ms).ToString(@"mm\:ss");
static string Signed(int ms) => (ms < 0 ? "-" : "+") + TimeSpan.FromMilliseconds(Math.Abs(ms)).ToString(@"m\:ss");
static int Int(Dictionary<string, string> o, string key, int fallback) => int.TryParse(o.GetValueOrDefault(key), NumberStyles.Integer, CultureInfo.InvariantCulture, out var v) ? v : fallback;
static string Describe(PickSourceDto s)
{
    var parts = new List<string>();
    if (s.CategoryId is { } c) parts.Add("categorie #" + c);
    if (s.VirtualFolderId is { } f) parts.Add("dossier #" + f);
    if (s.YearFrom is not null || s.YearTo is not null) parts.Add($"annees {s.YearFrom}-{s.YearTo}");
    if (s.EnergyMin is not null || s.EnergyMax is not null) parts.Add($"energie {s.EnergyMin}-{s.EnergyMax}");
    if (s.Genre is not null) parts.Add(s.Genre);
    if (s.Mood is not null) parts.Add(s.Mood);
    return parts.Count == 0 ? "toute la mediatheque" : string.Join(", ", parts);
}
static int ParseDay(string s) => s.ToLowerInvariant() switch
{
    "0" or "dim" or "sun" => 0,
    "1" or "lun" or "mon" => 1,
    "2" or "mar" or "tue" => 2,
    "3" or "mer" or "wed" => 3,
    "4" or "jeu" or "thu" => 4,
    "5" or "ven" or "fri" => 5,
    "6" or "sam" or "sat" => 6,
    _ => throw new ArgumentException($"Jour inconnu : {s} (0-6, lun..dim, all)"),
};
/// <summary>Identifiant d'une liste de log par code (null, vide ou MAIN = principale).</summary>
static async Task<int> ListIdByCode(SchedulingService s, int stationId, string? code)
{
    if (string.IsNullOrWhiteSpace(code) || code.Equals("MAIN", StringComparison.OrdinalIgnoreCase)) return 0;
    var l = (await s.GetListsAsync(stationId)).FirstOrDefault(x => x.Code.Equals(code, StringComparison.OrdinalIgnoreCase))
            ?? throw new ArgumentException($"Liste de log « {code} » inconnue (program lists <station>)");
    return l.Id;
}

/// <summary>« 6 », « 6-9 » ou « 6,12,18 » -> heures.</summary>
static IEnumerable<int> ParseHours(string s)
{
    foreach (var part in s.Split(',', StringSplitOptions.RemoveEmptyEntries))
    {
        int dash = part.IndexOf('-');
        if (dash > 0) { int a = int.Parse(part[..dash], CultureInfo.InvariantCulture), b = int.Parse(part[(dash + 1)..], CultureInfo.InvariantCulture); for (int h = a; h <= b; h++) yield return h; }
        else yield return int.Parse(part, CultureInfo.InvariantCulture);
    }
}

static async Task<AdCampaignDto> CampaignByRef(SchedulingService s, int stationId, string idOrName)
{
    var all = await s.GetCampaignsAsync(stationId, true);
    return (int.TryParse(idOrName, out int id) ? all.FirstOrDefault(c => c.Id == id) : null) ?? all.FirstOrDefault(c => c.Name.Equals(idOrName, StringComparison.OrdinalIgnoreCase))
        ?? throw new ArgumentException($"Campagne « {idOrName} » inconnue (program campaigns <station>)");
}

static string DayLabel(int d) => d switch { 1 => "lun", 2 => "mar", 3 => "mer", 4 => "jeu", 5 => "ven", 6 => "sam", _ => "dim" };

static async Task<MusicTemplateDto> SequenceByCode(SchedulingService s, int stationId, string code)
    => (await s.GetTemplatesAsync(stationId)).FirstOrDefault(t => t.Code.Equals(code, StringComparison.OrdinalIgnoreCase)) ?? throw new ArgumentException($"Sequence musicale inconnue : {code} (voir « program sequences »)");

static async Task<ClockDto> ClockByCode(SchedulingService s, int stationId, string code)
    => (await s.GetClocksAsync(stationId)).FirstOrDefault(c => c.Code.Equals(code, StringComparison.OrdinalIgnoreCase)) ?? throw new ArgumentException($"Horloge inconnue : {code} (voir `program clocks`)");
static void PrintReport(GenerationReportDto r, TimeZoneInfo tz)
{
    Console.WriteLine($"Generation {TimeZoneInfo.ConvertTimeFromUtc(r.FromUtc, tz):ddd dd/MM HH:mm} -> {TimeZoneInfo.ConvertTimeFromUtc(r.ToUtc, tz):ddd dd/MM HH:mm} : {r.HoursGenerated} heure(s) generee(s), {r.HoursSkipped} ignoree(s), {r.Entries} elements · {ScheduleConflictText.Summary(r.Errors, r.Warnings)} · {r.ElapsedSeconds:F2} s");
    // Toutes les listes : les ecrans d'abord, puis la principale (qui reserve leur place dans l'heure).
    foreach (var l in r.Lists ?? Array.Empty<GenerationListReportDto>())
        Console.WriteLine($"  {l.Name,-28} {l.HoursGenerated,4} heure(s) generee(s), {l.HoursSkipped,4} ignoree(s), {l.Entries,6} elements");
    foreach (var g in r.Conflicts.GroupBy(c => c.HourStartUtc).OrderBy(g => g.Key))
    {
        string counts = ScheduleConflictText.Counts(g.Count(c => c.Severity == ConflictSeverity.Error), g.Count(c => c.Severity == ConflictSeverity.Warning));
        Console.WriteLine($"  {TimeZoneInfo.ConvertTimeFromUtc(g.Key, tz):ddd dd/MM HH:mm} : {(counts.Length == 0 ? "informations seulement" : counts)}");
        foreach (var c in g.OrderByDescending(c => c.Severity).ThenBy(c => c.Position ?? int.MaxValue)) PrintConflict(c, "     ");
    }
    if (r.Conflicts.Count == 0) Console.WriteLine("  Aucun conflit.");
}

/// <summary>Un conflit en trois lignes : gravite + libelle + position, la phrase, le conseil (« -> »). Le detail technique reste dans l'API.</summary>
static void PrintConflict(ScheduleConflictDto c, string indent)
{
    Console.WriteLine($"{indent}{ScheduleConflictText.SeverityLabel(c.Severity),-11} {ScheduleConflictText.Label(c.Kind, c.Severity)}{(c.Position is { } p ? " #" + (p + 1) : "")}");
    Console.WriteLine($"{indent}   {c.Message}");
    Console.WriteLine($"{indent}   -> {c.Advice ?? ScheduleConflictText.DefaultAdvice(c.Kind, c.Severity)}");
}

static async Task<Station> Station(RadioDbContext db, string code)
    => await db.Stations.FirstOrDefaultAsync(s => s.Code == code) ?? throw new ArgumentException($"Station inconnue : {code}");

/// <summary>Correspondance mAirList : fichier --mapping (sinon regles par nom integrees), prefixe des listes d'ecran --screen-prefix (l'emporte).</summary>
static MairListMapping MairListMappingFromOptions(Dictionary<string, string> opts)
{
    var mapping = opts.TryGetValue("mapping", out var file) ? MairListMapping.Load(file) : new MairListMapping();
    if (opts.TryGetValue("screen-prefix", out var prefix)) { mapping.ScreenCodePrefix = prefix.Trim(); mapping.Validate(); }
    return mapping;
}

static Dictionary<string, string> ParseOptions(string[] args, out List<string> positional)
{
    var opts = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
    positional = new List<string>();
    for (int i = 0; i < args.Length; i++)
    {
        if (args[i].StartsWith("--", StringComparison.Ordinal))
        {
            string key = args[i][2..];
            bool hasValue = i + 1 < args.Length && !args[i + 1].StartsWith("--", StringComparison.Ordinal)
                && (key is "tz" or "kind" or "color" or "category" or "parallel" or "take" or "count" or "hard" or "minutes" or "rate"
                    or "code" or "note" or "artist" or "title" or "album" or "window" or "tolerance" or "slow" or "seed" or "item" or "horizon"
                    or "at" or "hourly" or "once" or "days" or "hours" or "from" or "to" or "lead" or "second" or "actions" or "name"
                    or "gain-db" or "poll-ms" or "return-delay" or "probe-port" or "host" or "port" or "mount" or "password" or "user" or "codec" or "bitrate" or "stream-name" or "description" or "genre" or "url" or "metadata" or "delay" or "metadata-mount"
                    or "processor" or "ffmpeg-args" or "seconds" or "format" or "text" or "json" or "xml" or "webhook" or "kinds" or "gc-minutes"
                    or "days" or "by" or "after-log" or "before-log" or "over-log" or "vt-days" or "date" or "slot"
                    or "out" or "emergency-category" or "filler-short" or "filler-long" or "silence-dbfs" or "silence-seconds" or "logger-root" or "logger-bitrate" or "logger-days"
                    or "role" or "stations" or "api-port" or "api-bind" or "api-tls" or "api-tls-port" or "api-http" or "dir" or "gpio" or "console" or "console-mapping"
                    or "rotation" or "list" or "minute" or "order" or "sequence" or "target" or "media" or "priority" or "advertiser" or "notes" or "track" or "max-penalty"
                    or "p-track" or "p-title" or "p-artist" or "p-album" or "p-energy" or "max-per-hour" or "allow" or "deny" or "set" or "duration" or "source" or "root" or "prefix" or "asrun-from"
                    or "cmd" or "low-latency" or "restore" or "export" or "mapping" or "screen-prefix" or "conversation" or "max-stations"
                    || System.Text.RegularExpressions.Regex.IsMatch(key, "^b[0-9]+$"));
            opts[key] = hasValue ? args[++i] : "true";
        }
        else positional.Add(args[i]);
    }
    return opts;
}

static string Mask(string cs) => System.Text.RegularExpressions.Regex.Replace(cs, @"(?i)(password|pwd)=[^;]*", "$1=***");

static void Usage()
{
    Console.WriteLine("""
        radio-server <commande>      (exemples : station RADIO « Ma radio », medias sous /srv/audio)
          migrate                                          schema de la base a jour (idempotent ; attend la base jusqu'a RADIO_DB_WAIT secondes)
          station add <code> <nom> [--tz Europe/Paris] [--if-missing] | station list
                                                           --tz : fuseau IANA (defaut : TZ s'il est valide, sinon Europe/Paris) ;
                                                           --if-missing : sort en succes sans rien changer si la station existe (initialisation)
          station set <code> [--filler-short CODE,CODE|default] [--filler-long CODE,CODE|default] [--emergency-category CODE|default] | station show <code>
                                                           bouche-trous avant une heure fixe et secours apres un silence, pris en compte a chaud :
                                                           courts = trous < 60 s (defaut : aucun), longs = defaut « musique de l'heure », secours
                                                           (--emergency-category de run l'emporte) ; musique seulement, 7 min au plus, rotation respectee
          station set <code> [--auto-generate on|off] [--auto-generate-at 03:30] [--auto-generate-days 14] [--auto-generate-alert 7]   ("default" = valeur par defaut)
                                                           generation automatique de la programmation par run (a chaud) : chaque nuit a l'heure locale,
                                                           toutes les listes de l'heure suivante a J+N sans toucher aux heures existantes, incident sous le seuil
          category add <station> <code> <nom> [--kind Music|Jingle|Ad|News|Voicetrack|Bed|Sweeper|Id] [--color #hex]
          root add <station> <dossier> [--kind Music] [--category CODE] [--no-recursive]
          scan <station> [<dossier>] [--no-analyze] [--force] [--watch] [--parallel N] [--keep-metadata]
          analyze <fichier>
          migrate-mairlist <station> --source "<MySQL mAirList>" --root /srv/audio [--prefix "D:\mairlist"] [--mapping correspondance.json] [--screen-prefix ECRAN]
                           [--dry-run] [--no-asrun] [--asrun-from yyyy-MM-dd] [--no-check-files]
                                                           migration complete d'une base mAirList (ADR-0032, docs/migration-mairlist.md) ; relancer = mise a jour ;
                                                           --prefix : dossier commun des stockages mAirList (defaut : deduit de la base) ;
                                                           --mapping : familles des dossiers, dossiers de rotation, listes d'ecran (defaut : regles par nom)
          migrate-mairlist <station> --source "<MySQL mAirList>" --print-mapping [--mapping f] [--screen-prefix X]
                                                           ecrit la correspondance deduite (JSON commente), a corriger puis a passer a --mapping
          clock screens <station> [--from-mairlist --source "<MySQL mAirList>"] [--mapping correspondance.json] [--screen-prefix ECRAN] [--dry-run]
                                                           ecrans dans l'heure : ecran pub (AdBreak) de liste principale sans campagne → creneau Ecran
                                                           vers la liste inseree a la meme minute (heure gardee) ; --from-mairlist : creneaux Ecran aux positions
                                                           des AllFromSubPlaylist d'origine (horloges sans creneau Ecran) ; --dry-run : rapport sans ecrire
          search <station> <texte...> [--kind X] [--take N]
          mask <station> <id> [--allow "lun,mar 6-9"] [--deny "all 0-5"] [--set <168 x 0/1>] [--clear]   masque de diffusion 168 h (ADR-0028)
          mask import <station> <fichier>                lignes « id;masque168 » (item_restrictions mAirList converties)
          stream add <station> <nom> <url> [--duration 3600] [--category CODE]        element « Flux » (ADR-0030), relaye par FFmpeg
          command add <station> <nom> --actions "InsertList list=ECRAN15; PlayNext" [--category CODE]   element « Commande » (ADR-0030)
          media delete <station> <id>... [--confirm]     suppression definitive de la fiche et de son fichier (complement ADR-0035 du 2026-11-07) ;
                                                           sans --confirm : apercu (refus, heures a venir touchees), rien n'est ecrit
          media restore <station> <id>                    remet en diffusion une fiche hors diffusion (ancienne corbeille)
          stats <station>
          playlist fill <station> [--count N] [--hard HH:mm] | playlist show <station>
          program demo <station> [--code STD]              horloge standard + grille complete
          program clocks <station>                         horloges, grille, exceptions, regles
          program grid <station> <jour|all> <heure|6-9|all> <horloge|none> [--rotation w1of2|month-first] [--list ECRAN15] [--sequence CODE|none]
          program sequences <station>                      sequences musicales (couleur par bloc, affectees par case de grille)
          program sequence set <station> <code> [--name X] --b1 CAT,CAT,... [--b2 ...] [--b3 ...]
          program sequence import <station> <fichier.csv>  lignes « CODE;Nom;bloc;CAT1,CAT2,... » (modeles mAirList convertis)
          program lists <station> | program list add <station> <code> [--name X] [--minute 15] [--target 80] | program list remove <station> <code>
                                                           --target : duree cible d'un ecran en secondes (comblage et conflits calcules dessus)
          program campaigns <station> [--all]              campagnes pub : spot, periode, priorite, passages reserves par ecran
          program campaign add <station> <nom> --media ID --from yyyy-MM-dd --to yyyy-MM-dd [--priority 0] [--advertiser X] [--inactive]
          program campaign book|unbook <station> <id|nom> <jour|all> <heure|6-9|all> [--list ECRAN15] [--count 1]
          program campaign report <station> <id|nom> [--from yyyy-MM-dd] [--to yyyy-MM-dd]     preuve de passage (as-run)
          program campaign remove <station> <id|nom> | program campaign import <station> <fichier.csv>
          program preview <station> <yyyy-MM-dd> [<heures>=24] [--list X]     apercu avant generation
          program export <station> <yyyy-MM-dd> <heure> [--format xml|m3u] [--out fichier] [--list X]
          program import <station> <yyyy-MM-dd> <heure> <fichier> [--list X]
          program exception <station> <yyyy-MM-dd> <heure|day> <horloge> [--note ...]
          program rules <station> [--artist 60] [--title 180] [--album 30] [--track 180] [--window 15] [--tolerance 30] [--slow on|off]
                        [--max-penalty 0] [--p-track 100] [--p-title 80] [--p-artist 50] [--p-album 20] [--p-energy 10]   tirage par penalites (ADR-0027)
          program category-rules <station> | program category-rule <station> <CODE> [--title N|none] [--artist N|none] [--track N|none] [--album N|none] [--max-per-hour N|none] [--max-penalty N|none] [--clear]
          program generate <station> [<yyyy-MM-dd> [<heures>=24]] [--seed N] [--keep] [--keep-manual] [--list X]
                                                           toutes les listes (ecrans d'abord, puis la principale qui reserve leur place) ; --list X : une seule
                                                           liste (MAIN = principale seule) ; une seule generation a la fois par station (attend 2 min au plus)
          program log <station> <yyyy-MM-dd> [<heure>]
          program vt <station> [--date yyyy-MM-dd] [--days 1]    voix a preparer (14 jours au plus) : emplacements a enregistrer ou enregistres,
                                                           voix libres et posees, heure par heure, avec le precedent et le suivant
          program replace <station> <ligne> [--item ID] | program remove <station> <ligne> | program move <station> <ligne> <position>
          program load <station> [--horizon 15]            charge les heures planifiees dans la playlist (horizon en minutes)
          event list <station> | event add <station> <nom> (--at HH:mm[:ss] | --hourly 0,20,40 [--hours 6-9] | --once yyyy-MM-ddTHH:mm)
                    [--days lun,mar|we|all] [--from yyyy-MM-dd] [--to yyyy-MM-dd] [--lead 60] [--disabled] --actions "InsertMedia id=12 timing=Hard; PlayNext"
                    actions : InsertMedia, InsertFromSource, InsertList, InsertHook count=3 (extraits a venir, ADR-0029), PlayNext, Fade, Stop, SkipNext, Resume, SetMode, TriggerCart, StopCarts, Log, RunList
          event remove <station> <nom> | event test <station> <nom> [--count 5] | event export <station> <fichier> | event import <station> <fichier> [--replace]
          binding add <station> <Button|Hotkey|Gpio|Rest|ItemStart|ItemEnd|Silence|Startup|ModeChanged> <cle> [--name X] --actions "..."
          binding list <station> | binding remove <station> <id>
          actionlist add <station> <nom> --actions "..." | actionlist list <station> | actionlist remove <station> <nom>
          encoder add <station> <nom> [--kind icecast2|shoutcast] --host H --port P [--mount /live] --password X [--user source] [--codec mp3|aac|opus|flac]
                      [--bitrate 128] [--rate 48000] [--mono] [--stream-name ...] [--genre ...] [--url ...] [--public] [--metadata off|immediate|delayed] [--delay 8]
                      [--metadata-mount /live] [--source traite|brut] [--processor "<commande de traitement externe>"] [--disabled]
                      --source : signal pris quand Stereo Tool est integre (ADR-0041) : traite (defaut, sortie de Stereo Tool ou brut pendant un bypass / un secours) ou brut
                      --codec flac : sans perte (Ogg, debit ignore), par exemple vers un mount d'entree lu par un traitement externe ; Icecast ignore les
                      titres d'un mount Ogg : --metadata-mount /live les envoie au mount public (ou --metadata off). « --metadata-mount - » efface le reglage.
          encoder list <station> | encoder remove <station> <nom> | encoder enable|disable <station> <nom> | encoder test <station> <nom> [--seconds 20]
          encoder relay <station> <nom> <montage|off>      sortie relayee depuis un montage local par le flux de secours (ADR-0051) : ffmpeg -c copy, format identique exige ; off : le serveur la reprend
          encoder listen [--port 8000] [--user source] [--password hackme] [--strict [--source-timeout 10]]
                                                                         mini serveur Icecast de diagnostic (une source par point de montage ; --strict :
                                                                         source muette deconnectee, titres refuses sans source, comme Icecast)
          stereotool status <station>                      traitement Stereo Tool integre (ADR-0041) : etat ecrit par le serveur (TRAITÉ, BYPASS, SECOURS BRUT), preset, licence
          stereotool enable <station> [--cmd /opt/stereotool/stereo_tool_cmd] [--port 8091] [--delay 2000] [--low-latency 0] | stereotool disable <station>
                      --port : interface web de Stereo Tool (fermee au reseau par le pare-feu, ouverte par le poste via l'API ; 0 = aucune) ; --delay : retard commun du traite et du brut (ms, 100 a 5000) ; --low-latency : -l de Stereo Tool (0 = non passe, recommande)
          stereotool bypass <station> on|off               son brut aligne a l'antenne, Stereo Tool continue de tourner (persiste ; applique en 2 s par le serveur)
          stereotool reduce <station> <dB>                 baisse le son traite de 0 a 24 dB (0 = tel que Stereo Tool le rend) ; brut inchange, applique en fondu sous 2 s
          stereotool sts <station> <fichier.sts> | stereotool sts <station> --list | --restore <nom stocke> | --export <fichier>   preset (10 derniers gardes)
          stereotool licence <station> [--clear]           cle lue sur l'entree standard (jamais en argument) ; stockee 0600, jamais affichee
          nowplaying <station> [--format "{artist} - {title}"] [--kinds Music,News] [--reset] [--text f] [--json f] [--xml f] [--webhook url]
          vt list <station> [--days 7] | vt purge <station> [--days 30] | vt register <station> <fichier.wav> [--by nom] [--title titre] [--after-log <ligne> | --before-log <ligne> | --over-log <ligne> --at <s> | --slot <ligne>]
          vt clear <station> <ligne>                       vide un emplacement voice track (il redevient « a enregistrer »)
          report summary <station> <yyyy-MM-dd> <yyyy-MM-dd> | report export <station> <de> <a> [--format csv|xml|sacem|sabam|suisa] [--out dossier]
          user list | user show <login> | user add|set <login> [--password X] [--name "..."] [--allow DROITS] [--deny DROITS] [--clear] [--super|--no-super] [--disabled]
                                                           DROITS : codes separes par des virgules, joker de categorie ou *, station en option : antenne.*,piges.ecouter@RADIO (ADR-0059). Un compte neuf n'a aucun droit
                                                           raccourci des anciens scripts : --role admin|programmer|host|observer [--stations RADIO,RADIO2] ecrit les regles de cet ancien role
          user enable|disable|remove <login>
          user totp-reset <login>                          telephone perdu : efface le code par telephone et les codes de secours du compte (ADR-0056) ; il en reliera un a sa prochaine connexion ; auditee, ne coupe aucune session
          tls fingerprint [--dir dossier]                  empreinte SHA-256 du certificat auto-signe de l'API (ADR-0039), genere s'il manque : a communiquer aux studios
          tls renew [--dir dossier]                        remplace le certificat auto-signe (nouvelle empreinte : les postes devront oublier l'ancienne), puis redemarrer
          run [<station>] [--minutes N] [--rate 48000] [--no-autoload] [--horizon 15] [--no-actions] [--no-encoders] [--vt-days 30]   serveur a l'antenne (horloge logicielle, AUTO) ; station : RADIO_STATION par defaut
          run --all [--max-stations 10] [options de run]  toutes les stations actives de la base dans ce processus (ADR-0049), un moteur par station ;
                                                           creees, activees ou desactivees : demarrees ou arretees a chaud ; au-dela de la limite : en attente
              ordre : « run <code> », puis --all, puis RADIO_STATIONS non vide (* ou A,B), puis RADIO_STATION (une station) ; --gpio et --console : une station seulement
              --horizon : minutes d'avance avec lesquelles l'heure suivante est chargee dans la playlist (15 = vers H:45)
              [--no-autogenerate] : pas de generation automatique pour ce lancement (reglage : station set --auto-generate)
              [--no-alerts] : pas d'alerte Discord pour ce lancement (RADIO_ALERTS=off ; webhooks : administration web, ADR-0053)
              [--no-aircheck-s3] : ni envoi ni purge S3 des piges pour ce lancement (RADIO_AIRCHECK_S3=off ; reglages : administration web, ADR-0057) ; indispensable sur une copie de la base
              [--emergency-category CODE] [--silence-dbfs -50] [--silence-seconds 10] [--no-logger] [--logger-root dossier] [--logger-bitrate 128] [--logger-days 30]
              --emergency-category : categorie de secours pour ce lancement, l'emporte sur « station set --emergency-category » (reglage en base)
              --logger-days : retention des piges (30 par defaut) ; ne sert qu'au premier lancement (ou l'emporte pour ce lancement) : ensuite reglable depuis le client (Piges), conservee en base
              --logger-bitrate : qualite des piges en kb/s (128 par defaut ; 64, 96, 128, 160, 192, 256 ou 320), memes regles que --logger-days ; un changement vaut pour le fichier suivant (heure ronde)
              [--api-port 8080] [--api-bind 0.0.0.0] [--api-tls auto|off|/chemin/cert.pem] [--api-tls-port 8443] [--api-http public|local|off] [--no-api]
              --api-tls : HTTPS sur --api-tls-port avec un certificat auto-signe genere au premier demarrage (auto, defaut) ou fourni (PEM + RADIO_API_TLS_KEY, ou .pfx + RADIO_API_TLS_PFX_PASSWORD)
              --api-http : le HTTP en clair de --api-port reste public (defaut : anciens postes), passe en boucle locale (local) ou s'eteint (off)
              [--gpio "COM3:9600:pupitre;/dev/ttyUSB0:115200:regie"]
              [--console dhd:192.168.1.50[:2200][:dhd|:raw|:blocks16]] [--console-mapping console.json]
              --console : console DHD RM2200D ecoutee en TCP (sens unique), messages « FD LEN charge utile » decodes (ADR-0038) ; declencheurs Gpio :
                          « dhd:fader:<n>:open|close » (fader ouvert et voie ON : a l'antenne), « dhd:fader:<n>:on|off » (voie ON), « dhd:key:<id hex 4>:down|up »,
                          « dhd:onkey:<n>:down|up » (touche ON du fader n) et, brut, « dhd:frame:<hex> » pour chaque trame
              --console-mapping : regles d'un poste (Parametres > Console > Exporter : fader a l'antenne, voie ON, touche, ou trame apprise) -> « dhd:<regle>:up|down »
          secours [--stations A,B|*] [--gain-db 0] [--rate 48000] [--poll-ms 500] [--return-delay 3] [--probe-port 8082] [--minutes N]
                                                           flux de secours (ADR-0051), processus a part, jamais une ecriture en base : silence sur /<station>-secours, reprise du titre
                                                           a la position du serveur quand la source de /<station> disparait, relais des sorties « encoder relay » ; --rate : celui de run
        Variables (liste complete, valeurs par defaut : docs/configuration.md) :
          base         RADIO_DB (chaine de connexion), RADIO_DB_PROVIDER (mariadb|sqlite), RADIO_DB_WAIT (secondes d'attente de la base)
          antenne      RADIO_STATION (station de « run » sans argument), RADIO_INSTANCE_ID (identite stable dans le verrou d'antenne), RADIO_ADMIN_PASSWORD
                       (mot de passe du compte admin cree au premier demarrage sans compte), RADIO_FFMPEG
          stations     RADIO_STATIONS (* = toutes les stations actives, ou A,B ; l'emporte sur RADIO_STATION), RADIO_MAX_STATIONS (10)
          Icecast      RADIO_ICECAST_HOST, RADIO_ICECAST_PORT (8000), RADIO_ICECAST_SOURCE_PASSWORD, RADIO_ICECAST_SOURCE_USER (source),
                       RADIO_ICECAST_PUBLIC_URL : sortie « web » MP3 128 kb/s vers /<code> creee pour chaque station qui n'en a pas
          API          RADIO_API_PORT (8080), RADIO_API_BIND, RADIO_API_HTTP (public|local|off), RADIO_API_TLS (auto|off|chemin .pem/.pfx), RADIO_API_TLS_PORT (8443),
                       RADIO_API_TLS_KEY, RADIO_API_TLS_PFX_PASSWORD, RADIO_API_SECRET, RADIO_PROBE_PORT (sondes /healthz/*), RADIO_METRICS_PORT (export Prometheus /metrics), RADIO_TRUSTED_PROXIES (mandataires crus), RADIO_TOTP (on|off : code par telephone aux connexions par mot de passe, ADR-0056),
                       RADIO_TOTP_REVERIFY (2h : code redemande sur une session ouverte ; off), RADIO_SESSION_REMEMBER (30d : « Rester connecté » sans reprise ; off)
          dossiers     RADIO_VT_ROOT, RADIO_LOGGER_ROOT, RADIO_UPDATES_ROOT, RADIO_TLS_DIR, RADIO_STEREOTOOL_DIR, RADIO_Logging__Directory (off = console seule)
          journal      RADIO_LOG_FORMAT (json), RADIO_LOG_LEVEL ; Stereo Tool : RADIO_STEREOTOOL_CMD (active le traitement integre ; plusieurs stations : binaire seulement)
          piges S3     RADIO_SECRETS_KEY (cle de chiffrement de la cle secrete ; absente : fichier secrets.key de RADIO_TLS_DIR), RADIO_AIRCHECK_S3 (off : ni envoi ni purge)
          applications RADIO_OIDC_CLIENTS (JSON ; vide = aucune route), RADIO_OIDC_ISSUER, RADIO_OIDC_EMAIL_DOMAIN, RADIO_OIDC_ACCESS_TOKEN_MINUTES (5), RADIO_OIDC_PLAIN_BACKCHANNEL (false)
        """);
}

/// <summary>
/// Secret lu sur l'entree standard, jamais en argument (historique du shell, ps) : redirigee (echo … | radio-server …) on lit une ligne ;
/// au clavier, sans echo (une etoile par caractere).
/// </summary>
static string ReadSecret(string prompt)
{
    if (Console.IsInputRedirected) return (Console.In.ReadLine() ?? "").Trim();
    Console.Write(prompt);
    var sb = new System.Text.StringBuilder();
    while (true)
    {
        var k = Console.ReadKey(intercept: true);
        if (k.Key == System.ConsoleKey.Enter) break;
        if (k.Key == System.ConsoleKey.Backspace) { if (sb.Length > 0) { sb.Length--; Console.Write("\b \b"); } continue; }
        if (!char.IsControl(k.KeyChar)) { sb.Append(k.KeyChar); Console.Write('*'); }
    }
    Console.WriteLine();
    return sb.ToString().Trim();
}
