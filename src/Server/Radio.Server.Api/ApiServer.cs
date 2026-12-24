using System.Globalization;
using System.Net;
using System.Text;
using System.Security.Claims;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Hosting.Server;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.StaticFiles;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.FileProviders;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Radio.Server.Api.Admin;
using Radio.Server.Api.Metrics;
using Radio.Server.Api.Oidc;
using Radio.Server.Api.Security;
using Radio.Server.Core;
using Radio.Server.Core.Actions;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.Reporting;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;
using Radio.Server.Encoders;

namespace Radio.Server.Api;

/// <summary>
/// Serveur HTTP (Kestrel) de l'API : REST sous /api, WebSocket sous /ws, flux de mise a jour sous /updates. Contrat verifie par
/// l'en-tete X-Radio-Contract (client d'une autre version majeure refuse avec 426), jeton porteur, droits par compte (ADR-0059 : chaque route declare sa
/// decision, <see cref="AccessGate"/> l'applique), audit des actions sensibles. Toute erreur metier devient une reponse JSON (ApiErrorDto), jamais une 500 muette.
/// Deux ecouteurs (ADR-0039) : HTTPS avec un certificat auto-signe (ou fourni) et, pendant la transition, HTTP en clair ; les memes
/// routes sont servies par les deux.
/// </summary>
public sealed class ApiServer : IAsyncDisposable
{
    private readonly WebApplication _app;
    private readonly Hosting.WsHubs _hubs;
    private readonly TlsMaterial? _tls;
    private readonly ApiContext _context;
    private readonly MetricsExporter? _metrics;

    private ApiServer(WebApplication app, Hosting.WsHubs hubs, TlsMaterial? tls, ApiContext context, MetricsExporter? metrics)
    {
        _app = app;
        _hubs = hubs;
        _tls = tls;
        _context = context;
        _metrics = metrics;
    }

    /// <summary>Toutes les routes et pages de ce serveur, pour les tests : chacune doit porter une decision d'acces (ADR-0059).</summary>
    internal IReadOnlyList<Microsoft.AspNetCore.Http.Endpoint> AllEndpoints => _app.Services.GetServices<Microsoft.AspNetCore.Routing.EndpointDataSource>().SelectMany(s => s.Endpoints).ToList();

    /// <summary>Generations suivies de ce serveur (tests : retenir une generation a une etape pour la regarder tourner).</summary>
    internal GenerationJobs Generations => _app.Services.GetRequiredService<GenerationJobs>();

    /// <summary>Export Prometheus actif (ADR-0052) ; null sans port, ou quand son port est inutilisable.</summary>
    internal MetricsExporter? Metrics => _metrics;

    /// <summary>Debut de l'arret (ADR-0042) : /healthz/ready passe a 503 ; l'API continue de repondre jusqu'a <see cref="DisposeAsync"/>.</summary>
    public void BeginStopping() => _context.IsStopping = true;

    /// <summary>
    /// Options des en-tetes X-Forwarded-For / X-Forwarded-Proto pour la liste « a.b.c.d,10.0.0.0/8,… » ; null si la liste est vide.
    /// Une entree illisible arrete le demarrage : un mandataire mal declare ne doit pas passer inapercu.
    /// </summary>
    internal static ForwardedHeadersOptions? ForwardedHeaders(string? trustedProxies)
    {
        if (string.IsNullOrWhiteSpace(trustedProxies)) return null;
        var o = new ForwardedHeadersOptions { ForwardedHeaders = Microsoft.AspNetCore.HttpOverrides.ForwardedHeaders.XForwardedFor | Microsoft.AspNetCore.HttpOverrides.ForwardedHeaders.XForwardedProto, ForwardLimit = 1 };
        // Par defaut ASP.NET ne croit que la boucle locale : la liste declaree la remplace.
        o.KnownProxies.Clear();
        o.KnownNetworks.Clear();
        foreach (var raw in trustedProxies.Split(',', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            int slash = raw.IndexOf('/');
            if (slash < 0)
            {
                if (!IPAddress.TryParse(raw, out var ip)) throw new ArgumentException($"RADIO_TRUSTED_PROXIES : adresse illisible « {raw} »");
                o.KnownProxies.Add(ip);
                continue;
            }
            if (!IPAddress.TryParse(raw[..slash], out var prefix) || !int.TryParse(raw[(slash + 1)..], NumberStyles.None, CultureInfo.InvariantCulture, out var length)
                || length > (prefix.AddressFamily == System.Net.Sockets.AddressFamily.InterNetworkV6 ? 128 : 32))
                throw new ArgumentException($"RADIO_TRUSTED_PROXIES : reseau illisible « {raw} » (attendu : 10.42.0.0/16)");
            o.KnownNetworks.Add(new Microsoft.AspNetCore.HttpOverrides.IPNetwork(prefix, length));
        }
        return o;
    }

    /// <summary>Adresse en clair (http) si le HTTP est expose, sinon l'adresse https ; 0.0.0.0 rendu comme localhost.</summary>
    public Uri BaseAddress { get; private set; } = new("http://localhost");
    /// <summary>Adresse https quand TLS est actif (ADR-0039) ; null sinon.</summary>
    public Uri? HttpsAddress { get; private set; }
    /// <summary>Empreinte SHA-256 du certificat servi (« AB:CD:… ») ; null sans TLS.</summary>
    public string? TlsFingerprint => _tls?.Fingerprint;
    /// <summary>WebSocket de la station unique (mode une station, tests) ; null quand plusieurs stations tournent ici.</summary>
    public WsHub? Hub => _hubs.Single;
    /// <summary>WebSocket d'une station a l'antenne ici (ADR-0049) ; null sinon.</summary>
    public WsHub? HubFor(string code) => _hubs.Get(code);

    public static async Task<ApiServer> StartAsync(ApiOptions options, ApiContext context, ILoggerFactory? loggerFactory = null, CancellationToken ct = default)
    {
        string http = (options.Http ?? "public").Trim().ToLowerInvariant();
        if (http is not ("public" or "local" or "off")) throw new ArgumentException($"RADIO_API_HTTP : valeur inconnue « {options.Http} » (public, local ou off)");
        var tls = TlsMaterial.Resolve(options.Tls, options.TlsKey, options.TlsPfxPassword, options.TlsDirectory);
        if (http == "off" && tls is null) throw new InvalidOperationException("API : HTTP desactive (RADIO_API_HTTP=off) et TLS desactive (RADIO_API_TLS=off) : rien a ecouter ; utilisez --no-api pour eteindre l'API");
        var tokens = await TokenService.CreateAsync(context.Db, options.JwtSecret, options.TokenLifetime, ct);
        var builder = WebApplication.CreateBuilder(new WebApplicationOptions { ApplicationName = "radio-server" });
        builder.Logging.ClearProviders();
        if (loggerFactory is not null) builder.Services.AddSingleton(loggerFactory);
        var bind = IPAddress.Parse(options.BindAddress);
        var log = loggerFactory?.CreateLogger<ApiServer>() ?? NullLogger<ApiServer>.Instance;
        int metricsPort = MetricsExporter.UsablePort(options, bind, tls is not null, log);
        builder.WebHost.ConfigureKestrel(k =>
        {
            // HTTP en clair : sur l'adresse de liaison (public), la boucle locale seule (local) ou pas du tout ; HTTPS sur l'adresse de liaison (ADR-0039).
            if (http != "off") k.Listen(http == "local" ? IPAddress.Loopback : bind, options.Port);
            if (tls is not null) k.Listen(bind, options.TlsPort, l => l.UseHttps(tls.Certificate));
            // Sondes (ADR-0042) : HTTP en clair joignable par le kubelet meme quand l'API en clair est « local » ou « off » ; rien d'autre n'y est servi.
            if (options.ProbePort > 0) k.Listen(bind, options.ProbePort);
            // Export Prometheus (ADR-0052) : HTTP en clair, sans authentification, qui ne sert que /metrics.
            if (metricsPort > 0) k.Listen(bind, metricsPort);
        });
        var forwarded = ForwardedHeaders(options.TrustedProxies);
        builder.Services.AddSingleton(tokens);
        builder.Services.AddSingleton(context);
        var users = new UserService(context.Db);
        builder.Services.AddSingleton(users);
        // Point de verification unique des droits (ADR-0059) ; un changement fait ici s'applique tout de suite dans ce processus.
        var accessService = new AccessService(context.Db, options.AccessCacheTtl, null, loggerFactory?.CreateLogger<AccessService>());
        users.Changed += accessService.Invalidate;
        builder.Services.AddSingleton(accessService);
        // Comptes crees ou changes par une image plus ancienne, et premier demarrage apres la mise a jour : des regles qui donnent exactement leurs droits d'avant.
        await IamAccounts.MigrateAsync(context.Db, loggerFactory?.CreateLogger<ApiServer>(), ct);
        var audit = new AuditService(context.Db, loggerFactory?.CreateLogger<AuditService>());
        builder.Services.AddSingleton(audit);
        builder.Services.AddSingleton(new StereoToolUiProxy());
        var loginThrottle = new LoginThrottle(options.LoginThrottle);
        builder.Services.AddSingleton(loginThrottle);
        // Double authentification (ADR-0056) : secrets chiffres avec la cle hors de la base (ADR-0057), memes limitation et audit que le mot de passe. Sans cle, ni l'antenne ni les sessions ouvertes
        // n'en souffrent : seules les connexions par mot de passe sont refusees, et le journal dit quoi faire.
        var totp = new TotpService(context.Db, tokens, context.Secrets, options.Totp, loginThrottle, audit, loggerFactory?.CreateLogger<TotpService>(), options.TotpClockForTests);
        builder.Services.AddSingleton(totp);
        if (totp.Required && totp.KeyProblem is { } keyProblem)
            log.LogError("Double authentification exigee, mais aucune cle de chiffrement : {Problem} Aucun compte ne pourra relier son telephone ni valider un code (les codes de secours passent, les sessions ouvertes continuent). Corrigez la cle, ou RADIO_TOTP=off pour repasser au mot de passe seul.", keyProblem);
        // Sessions des postes (contrat 1.23) : « Rester connecté », deconnexion, code redemande a intervalle regulier. Le code du par une session reduit ses droits aux lectures, jamais son antenne.
        var sessions = new SessionService(context.Db, () => totp.Required, options.TotpReverify,
            options.SessionRemember is { } keep ? (keep > TimeSpan.Zero ? keep : null) : SessionService.DefaultRemember, options.TotpClockForTests, loggerFactory?.CreateLogger<SessionService>());
        builder.Services.AddSingleton(sessions);
        accessService.Sessions = sessions;
        var authentication = builder.Services.AddAuthentication(TokenAuthenticationHandler.SchemeName).AddScheme<AuthenticationSchemeOptions, TokenAuthenticationHandler>(TokenAuthenticationHandler.SchemeName, null);
        // Administration web (ADR-0044) : cookie de session, Razor Pages, antiforgery, scans en tache de fond.
        AdminWeb.AddServices(builder.Services, authentication, context);
        // Generations suivies (contrat 1.27, complement ADR-0011 du 2026-11-09) : en tache de fond, jamais liees a la requete du poste.
        builder.Services.AddSingleton(_ => new GenerationJobs(context.Db, audit, loggerFactory));
        // Connexion des applications declarees : seulement s'il y en a ; rien n'est lu en base avant la premiere demande.
        OidcProvider? oidc = options.Oidc is { Clients.Count: > 0 } oidcOptions ? new OidcProvider(oidcOptions, context.Db, loggerFactory?.CreateLogger<OidcProvider>() ?? NullLogger<OidcProvider>.Instance) : null;
        if (oidc is not null) builder.Services.AddSingleton(oidc);
        builder.Services.ConfigureHttpJsonOptions(o => o.SerializerOptions.PropertyNamingPolicy = System.Text.Json.JsonNamingPolicy.CamelCase);
        // Compression des reponses texte (journee du log, grille, mediatheque, rapports) pour les postes qui l'acceptent ; jamais l'audio
        // (deja compresse, et les requetes Range doivent rester exactes).
        builder.Services.AddResponseCompression(o =>
        {
            o.EnableForHttps = true;
            o.Providers.Add<Microsoft.AspNetCore.ResponseCompression.BrotliCompressionProvider>();
            o.Providers.Add<Microsoft.AspNetCore.ResponseCompression.GzipCompressionProvider>();
            // Feuille de style et polices de l'administration web aussi (fichiers statiques sans secret) ; jamais les pages HTML (jetons antiforgery).
            o.MimeTypes = new[] { "application/json", "application/problem+json", "text/plain", "text/csv", "application/xml", "text/css", "font/ttf" };
        });
        builder.Services.Configure<Microsoft.AspNetCore.ResponseCompression.BrotliCompressionProviderOptions>(o => o.Level = System.IO.Compression.CompressionLevel.Fastest);
        builder.Services.Configure<Microsoft.AspNetCore.ResponseCompression.GzipCompressionProviderOptions>(o => o.Level = System.IO.Compression.CompressionLevel.Fastest);

        var app = builder.Build();
        // Un WebSocket par station a l'antenne ici (ADR-0049) : cree quand la station demarre, ferme avant qu'elle ne s'arrete.
        var hubs = new Hosting.WsHubs(options.WsPeriodValue, loggerFactory, context.Db);
        await context.Hosting.ObserveAsync(hubs);

        // Port des sondes : seulement /healthz/*, tout le reste en 404 (l'API n'est jamais exposee en clair par ce detour).
        if (options.ProbePort > 0)
        {
            int probePort = options.ProbePort;
            app.Use(async (ctx, next) =>
            {
                if (ctx.Connection.LocalPort == probePort && !ctx.Request.Path.StartsWithSegments("/healthz")) { ctx.Response.StatusCode = StatusCodes.Status404NotFound; return; }
                await next();
            });
        }
        // Port de l'export : seulement GET /metrics, avant tout le reste du pipeline ; /metrics n'existe sur aucun autre port (ADR-0052).
        MetricsExporter? metrics = null;
        if (metricsPort > 0)
        {
            var exporter = metrics = new MetricsExporter(context, log, options.Metrics);
            await context.Hosting.ObserveAsync(exporter);
            app.Use(async (ctx, next) =>
            {
                if (ctx.Connection.LocalPort == metricsPort) await exporter.ServeAsync(ctx);
                else await next();
            });
            log.LogInformation("Export Prometheus : http://{Bind}:{Port}/metrics", options.BindAddress, metricsPort);
        }
        // Derriere un Ingress qui termine TLS (ADR-0042) : schema et adresse du poste repris des en-tetes X-Forwarded-*, pour les seuls mandataires
        // declares ; l'audit note alors l'adresse du poste et le mandataire Stereo Tool voit une requete https.
        if (forwarded is not null)
        {
            app.UseForwardedHeaders(forwarded);
            log.LogInformation("Mandataires de confiance : {Proxies}", options.TrustedProxies);
        }

        // Pas de compression sur l'authentification : un jeton ne voyage jamais dans une reponse compressee (BREACH).
        app.UseWhen(ctx => !ctx.Request.Path.StartsWithSegments("/api/auth") && !ctx.Request.Path.StartsWithSegments(OidcEndpoints.BasePath), b => b.UseResponseCompression());

        // Flux de mise a jour du client Windows (ADR-0037) : fichiers statiques sous /updates/, hors des routes /api et /ws, sans jeton
        // ni en-tete de contrat (Setup.exe et Update.exe n'en envoient pas).
        if (!string.IsNullOrWhiteSpace(context.UpdatesRoot)) MapUpdates(app, context.UpdatesRoot, log);
        app.UseWebSockets(new WebSocketOptions { KeepAliveInterval = TimeSpan.FromSeconds(20) });
        app.Use(ContractMiddleware);
        // Administration web : en-tetes de securite et transport chiffre exige pour tout /admin (ADR-0044), et pour la page ou le navigateur porte sa session vers une application declaree.
        app.UseWhen(ctx => ctx.Request.Path.StartsWithSegments(AdminWeb.BasePath) || (oidc is not null && ctx.Request.Path.StartsWithSegments(OidcEndpoints.AuthorizePath)), b => b.Use((ctx, next) => AdminWeb.HeadersAndTransport(ctx, next, tls)));
        app.UseAuthentication();
        // Les droits de chaque route de l'API (ADR-0059) ; les pages de l'administration ont leur filtre, sur le meme service.
        app.Use(AccessGate.InvokeAsync);
        app.UseAuthorization();
        app.UseAntiforgery();
        Endpoints.Map(app, context, hubs, log, options, tls);
        AdminWeb.Map(app, context);
        if (oidc is not null)
        {
            OidcEndpoints.Map(app, oidc, log);
            log.LogInformation("Connexion des applications declarees (OIDC) : {Clients}, emetteur {Issuer}", string.Join(", ", oidc.Options.Clients.Select(c => c.Id)), oidc.Options.Issuer);
        }

        await app.StartAsync(ct);
        hubs.Start();
        var server = new ApiServer(app, hubs, tls, context, metrics);
        var addresses = app.Services.GetRequiredService<IServer>().Features.Get<IServerAddressesFeature>()?.Addresses ?? Array.Empty<string>();
        static Uri Local(string address) => new(address.Replace("0.0.0.0", "localhost").Replace("[::]", "localhost"));
        string? plain = addresses.FirstOrDefault(a => a.StartsWith("http://", StringComparison.OrdinalIgnoreCase));
        string? secure = addresses.FirstOrDefault(a => a.StartsWith("https://", StringComparison.OrdinalIgnoreCase));
        if (secure is not null && tls is not null)
        {
            server.HttpsAddress = Local(secure);
            tls.Port = server.HttpsAddress.Port;
        }
        server.BaseAddress = plain is not null ? Local(plain) : server.HttpsAddress ?? new Uri($"http://{options.BindAddress}:{options.Port}");
        if (plain is not null) log.LogInformation("API a l'ecoute sur {Address} (contrat {Contract}, HTTP en clair : {Exposure})", Local(plain), ContractVersion.Full, http == "local" ? "boucle locale seulement" : "public");
        if (server.HttpsAddress is not null && tls is not null)
            log.LogInformation("API chiffree a l'ecoute sur {Address} (contrat {Contract}) ; {Description} ; empreinte SHA-256 du certificat : {Fingerprint}", server.HttpsAddress, ContractVersion.Full, tls.Description, tls.Fingerprint);
        return server;
    }

    /// <summary>
    /// Sert le dossier du flux Velopack tel quel : manifestes (releases.*.json, assets.*.json, RELEASES) revalides a chaque requete
    /// (Cache-Control no-cache : le poste voit une version des qu'elle est deposee), paquets, Setup.exe et zip en octets bruts mis en cache
    /// une heure ; aucun listage de dossier. Le dossier est cree s'il manque ; s'il est inaccessible, l'API demarre sans flux
    /// (avertissement) plutot que de priver l'antenne de son API.
    /// </summary>
    private static void MapUpdates(WebApplication app, string root, ILogger log)
    {
        string full;
        try { full = Path.GetFullPath(root); Directory.CreateDirectory(full); }
        catch (Exception ex) { log.LogWarning("Flux de mise a jour : dossier {Root} inaccessible ({Message}) ; /updates/ non servi", root, ex.Message); return; }
        // Dossier de travail de la reprise des versions (.incoming, ADR-0055) : un fichier pas encore verifie n'est jamais servi. Le filtre du fournisseur de fichiers ne regarde que le nom du fichier, pas ses dossiers.
        app.Use(async (ctx, next) =>
        {
            if (ctx.Request.Path.StartsWithSegments("/updates", out var rest) && rest.Value is { } tail && tail.Split('/').Any(s => s.StartsWith('.')))
            {
                ctx.Response.StatusCode = StatusCodes.Status404NotFound;
                return;
            }
            await next();
        });
        var types = new FileExtensionContentTypeProvider();
        types.Mappings[".nupkg"] = "application/octet-stream";
        types.Mappings[".exe"] = "application/octet-stream";
        app.UseStaticFiles(new StaticFileOptions
        {
            FileProvider = new PhysicalFileProvider(full),
            RequestPath = "/updates",
            ContentTypeProvider = types,
            ServeUnknownFileTypes = true,
            DefaultContentType = "application/octet-stream",
            OnPrepareResponse = ctx =>
            {
                string name = ctx.File.Name;
                bool manifest = name.Equals("RELEASES", StringComparison.OrdinalIgnoreCase) || name.EndsWith(".json", StringComparison.OrdinalIgnoreCase);
                ctx.Context.Response.Headers.CacheControl = manifest ? "no-cache" : "public, max-age=3600";
            },
        });
        log.LogInformation("Flux de mise a jour du client servi depuis {Root} sous /updates/", full);
    }

    /// <summary>Un client qui n'annonce pas le bon contrat majeur est refuse avant toute logique : 426 avec le contrat du serveur.</summary>
    private static async Task ContractMiddleware(HttpContext ctx, Func<Task> next)
    {
        var path = ctx.Request.Path;
        // Le mandataire de l'interface Stereo Tool (navigateur integre du poste, ADR-0041) n'envoie pas d'en-tete de contrat : exempte. De meme
        // l'authentification externe d'un ingress (/api/admin/auth-check, ADR-0044).
        bool guarded = (path.StartsWithSegments("/api") && !path.StartsWithSegments("/api/health") && !path.StartsWithSegments("/api/version") && !StereoToolUiProxy.IsProxyPath(path)
            && !path.StartsWithSegments(AdminWeb.AuthCheckPath)) || path.StartsWithSegments("/ws");
        if (guarded)
        {
            string? header = ctx.Request.Headers["X-Radio-Contract"].FirstOrDefault() ?? ctx.Request.Query["contract"].FirstOrDefault();
            if (string.IsNullOrEmpty(header))
            {
                ctx.Response.StatusCode = StatusCodes.Status400BadRequest;
                await ctx.Response.WriteAsJsonAsync(new ApiErrorDto("contrat requis", "envoyez l'en-tête X-Radio-Contract: " + ContractVersion.Full, ContractVersion.Full));
                return;
            }
            int major = int.TryParse(header.Split('.')[0], out var m) ? m : -1;
            if (major != ContractVersion.Major)
            {
                ctx.Response.StatusCode = StatusCodes.Status426UpgradeRequired;
                await ctx.Response.WriteAsJsonAsync(new ApiErrorDto("version de client incompatible", $"ce serveur parle le contrat {ContractVersion.Full}, le client annonce {header} : mettez à jour le client", ContractVersion.Full));
                return;
            }
        }
        await next();
    }

    public async ValueTask DisposeAsync()
    {
        _context.Hosting.Unobserve(_hubs);
        if (_metrics is not null) { _context.Hosting.Unobserve(_metrics); _metrics.Dispose(); }
        await _hubs.DisposeAsync();
        // Generation en cours arretee avant l'arret de Kestrel (complement ADR-0011 du 2026-11-09) : elle le voit a l'heure suivante et rend son verrou, et
        // l'ancienne route qui l'attend repond aussitot au lieu de retenir l'arret jusqu'a la fin du delai ci-dessous. Le conteneur la libere ensuite (sans effet).
        try { await Generations.DisposeAsync(); } catch (Exception) { }
        try { using var cts = new CancellationTokenSource(TimeSpan.FromSeconds(5)); await _app.StopAsync(cts.Token); } catch (Exception) { }
        await _app.DisposeAsync();
        _tls?.Dispose();
    }
}

/// <summary>Les points d'entree. Groupes par domaine ; chaque route declare sa decision d'acces (ADR-0059), verifiee par <see cref="AccessGate"/>.</summary>
internal static class Endpoints
{
    private static IResult Error(int status, string error, string? detail = null) => Results.Json(new ApiErrorDto(error, detail), statusCode: status);

    private static string? Remote(HttpContext ctx) => ctx.Connection.RemoteIpAddress?.ToString();

    /// <summary>
    /// Ligne d'audit du retrait groupe (contrat 1.32) : « 3 retirée(s), 1 gardée(s) · retirées : 2026-11-17 13:00:00Z « A — B », … · gardées : « C — D »
    /// (déjà passée) ». Les totaux d'abord : l'audit coupe a 2048 caracteres (le journal du serveur garde la ligne entiere), les nombres restent justes.
    /// </summary>
    internal static string BulkRemovalAudit(LogEntriesRemovalDto done)
    {
        static string Name(LogEntryRemovalLineDto l) => l.Title.Length == 0 && l.Artist.Length == 0 ? $"ligne n° {l.EntryId}" : MediaDeleteRules.Label(l.Artist, l.Title);
        var parts = new List<string> { $"{done.Removed.Count} retirée(s), {done.Kept.Count} gardée(s)" };
        if (done.Removed.Count > 0)
            parts.Add("retirées : " + string.Join(" ; ", done.Removed.GroupBy(l => l.HourStartUtc).Select(g => $"{g.Key:u} {string.Join(", ", g.Select(l => $"« {Name(l)} »"))}")));
        if (done.Kept.Count > 0) parts.Add("gardées : " + string.Join(", ", done.Kept.Select(l => $"« {Name(l)} » ({l.Reason})")));
        return string.Join(" · ", parts);
    }

    public static void Map(WebApplication app, ApiContext c, Hosting.WsHubs hubs, ILogger log, ApiOptions options, TlsMaterial? tls = null)
    {
        var db = c.Db;
        var scheduling = new SchedulingService(db);
        var events = new EventService(db);
        var encoders = new EncoderProfileService(db);
        var cues = new MediaCueService(db, c.Analyzer, log);
        var cartwall = new CartwallService(db);
        var voiceTracks = new VoiceTrackService(db, c.VoiceTrackRoot);
        var reports = new ReportService(db);

        async Task<Station?> StationAsync(string code)
        {
            using var ctx = db();
            return await ctx.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Code == code);
        }

        // Le droit est verifie avant le gestionnaire (AccessGate, decision posee sur chaque route) : il reste a lire la station.
        var access = app.Services.GetRequiredService<AccessService>();
        // Generations suivies (contrat 1.27) : une seule file par station pour la generation suivie, l'ancienne route et « Régénérer l'heure ».
        var generations = app.Services.GetRequiredService<GenerationJobs>();
        async Task<(Station? Station, IResult? Error)> Guard(string code)
        {
            var st = await StationAsync(code);
            return st is null ? (null, Error(404, "station inconnue", code)) : (st, null);
        }

        // Station a l'antenne dans ce processus, par code (une seule en mode « single », plusieurs en mode « all », ADR-0049).
        StationRuntime? Runtime(string code) => c.Hosting.Get(code);
        // 404 d'une station dont l'antenne ne tourne pas ici (contrat 1.15) : code stable station_not_hosted, etat et raison dans le detail.
        async Task<IResult> NotHostedAsync(string code)
        {
            bool isEnabled = (await StationAsync(code))?.IsEnabled ?? false;
            var h = c.Hosting.Describe(code, isEnabled);
            string detail = c.Hosting.Mode == "single" && c.Runtime is { } single
                ? $"ce processus tient {single.StationCode}, pas {code}"
                : $"{code} : {StateLabel(h.State)}{(h.Reason is null ? "" : " — " + h.Reason)}";
            return Results.Json(new ApiErrorDto("station non tenue par ce serveur", detail, null, ApiErrorCodes.StationNotHosted), statusCode: 404);
        }

        // ------------------------------------------------------------------ public
        app.MapGet("/api/version", async () =>
        {
            using var ctx = db();
            var stations = await ctx.Stations.AsNoTracking().Where(s => s.IsEnabled).Select(s => s.Code).ToListAsync();
            return Results.Ok(new ServerInfoDto(c.ServerVersion, ContractVersion.Full, c.StartedUtc, stations));
        }).Public("version du serveur, avant toute connexion");
        app.MapGet("/api/health", () =>
        {
            var (status, _) = HostedHealth(c.Hosting);
            // Bloc tls (ADR-0039) : port et empreinte annonces en clair pour que le poste bascule en https et verifie ce qu'on lui presente.
            var tlsInfo = tls is null ? null : new HealthTlsDto(tls.Port, tls.Fingerprint, tls.SelfSigned);
            var single = c.Runtime;
            return Results.Json(new ServerHealthDto(status.ToString(), (int)(DateTime.UtcNow - c.StartedUtc).TotalSeconds, single?.StationCode, single?.Service.State.ToString(), tlsInfo,
                    c.Hosting.Mode, c.Hosting.Runtimes.Select(r => r.StationCode).ToList()),
                statusCode: status == HealthStatus.Failed ? 503 : 200);
        }).Public("santé publique, bloc TLS pour que le poste bascule en https");
        // Sondes Kubernetes (ADR-0042), sans jeton ni contrat, corps en texte court :
        //  - live : 503 seulement si la sante est en panne (horloge audio figee, controle en erreur), comme le watchdog systemd ; une base
        //    injoignable ou un encodeur coupe ne relancent jamais le pod (l'antenne continue et rejoue ses ecritures). Plusieurs stations
        //    (ADR-0049) : seulement si toutes sont en panne ; une station seule en panne est redemarree par le gestionnaire, sans les autres ;
        //  - ready : 503 pendant l'arret, pour que le Service n'envoie plus de postes vers un processus qui s'en va.
        app.MapGet("/healthz/live", () =>
        {
            var (status, failures) = HostedHealth(c.Hosting);
            bool failed = status == HealthStatus.Failed;
            return Results.Text(failed ? "failed: " + string.Join(" ; ", failures) : "ok", statusCode: failed ? 503 : 200);
        }).Public("sonde du kubelet");
        app.MapGet("/healthz/ready", () => c.IsStopping ? Results.Text("stopping", statusCode: 503) : Results.Text("ok")).Public("sonde du kubelet");

        // ------------------------------------------------------------------ auth
        app.MapPost("/api/auth/login", async (LoginRequest req, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, LoginThrottle throttle, TotpService totp, SessionService sessions) =>
        {
            // Limitation des tentatives (ADR-0044), partagee avec la connexion de l'administration web : au-dela du seuil, refus sans verifier.
            if (throttle.RetryAfter(Remote(ctx), req.Username) is { } wait)
            {
                await audit.LogAsync(req.Username ?? "?", "login", null, $"{req.ClientName} : refusé, trop de tentatives", Remote(ctx), success: false);
                ctx.Response.Headers.RetryAfter = ((int)Math.Ceiling(wait.TotalSeconds)).ToString(CultureInfo.InvariantCulture);
                return Error(429, "trop de tentatives", $"trop d'échecs de connexion depuis cette adresse : réessayez dans {LoginThrottle.Describe(wait)}");
            }
            var user = await users.CheckPasswordAsync(req.Username ?? "", req.Password ?? "");
            if (user is null)
            {
                throttle.Failure(Remote(ctx), req.Username);
                await audit.LogAsync(req.Username ?? "?", "login", null, req.ClientName, Remote(ctx), success: false);
                await Task.Delay(400); // freine la force brute
                return Error(401, "identifiants refusés");
            }
            // Second facteur (ADR-0056). Pas de throttle.Success ici : le bon mot de passe ne remet pas a zero les echecs de code, sinon quiconque connait le mot de passe
            // essaierait des codes sans limite. Ni jeton ni session : seulement un jeton court pour la suite de cette connexion.
            var step = await totp.NextStepAsync(user);
            if (step != TotpStep.None)
            {
                string announced = ctx.Request.Headers["X-Radio-Contract"].FirstOrDefault() ?? ctx.Request.Query["contract"].FirstOrDefault() ?? "";
                if (!TotpService.ClientUnderstands(announced))
                {
                    await audit.LogAsync(user.Username, "login", null, $"{req.ClientName} : poste trop ancien pour la double authentification (contrat {announced})", Remote(ctx), success: false);
                    return Results.Json(new ApiErrorDto("version de client incompatible", $"ce compte demande un code à 6 chiffres, ce client (contrat {announced}) ne sait pas le saisir : mettez à jour le client", ContractVersion.Full), statusCode: 426);
                }
                return step == TotpStep.Verify
                    ? Results.Json(new ApiErrorDto("code requis", "saisissez le code à 6 chiffres de votre appli, ou un code de secours", ContractVersion.Full, ApiErrorCodes.TotpRequired, totp.IssueChallenge(user, step)), statusCode: 403)
                    : Results.Json(new ApiErrorDto("enrôlement requis", "reliez une appli de votre téléphone à ce compte avant d'entrer", ContractVersion.Full, ApiErrorCodes.TotpEnrollmentRequired, totp.IssueChallenge(user, step)), statusCode: 403);
            }
            throttle.Success(Remote(ctx), req.Username);
            return Results.Ok(await OpenSessionAsync(user, req.ClientName, ctx, users, tokens, audit, sessions, null, req.Remember == true, afterCode: false));
        }).Public("connexion par mot de passe");
        // Deuxieme etape de la connexion (contrat 1.20, ADR-0056) : le jeton court de /api/auth/login, jamais un jeton porteur ; ces routes n'ouvrent rien sans lui.
        app.MapPost("/api/auth/totp/verify", async (TotpVerifyRequest req, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, TotpService totp, SessionService sessions) =>
        {
            if (totp.ReadChallenge(req.Challenge, TotpStep.Verify) is not { } challenge || await totp.ResolveAsync(challenge) is not { } user) return ChallengeExpired();
            var result = await totp.VerifyAsync(user, req.Code, req.ClientName, Remote(ctx));
            if (!result.Ok) return TotpRefused(result, ctx, TotpGuide.CodeInvalid);
            return Results.Ok(await OpenSessionAsync(user, req.ClientName, ctx, users, tokens, audit, sessions, result.Outcome == TotpOutcome.AcceptedRecovery ? result.RecoveryCodesLeft : null,
                req.Remember == true, afterCode: true));
        }).Public("deuxième étape de la connexion : le jeton court fait foi");
        app.MapPost("/api/auth/totp/enroll", async (TotpEnrollRequest req, TotpService totp) =>
        {
            if (totp.ReadChallenge(req.Challenge, TotpStep.Enroll) is not { } challenge || await totp.ResolveAsync(challenge) is not { } user) return ChallengeExpired();
            try { return await totp.BeginEnrollmentAsync(user, challenge) is { } enrollment ? Results.Ok(enrollment) : ChallengeExpired(); }
            catch (TotpKeyUnavailableException) { return Results.Json(new ApiErrorDto("enrôlement impossible", TotpGuide.KeyUnavailable, null, ApiErrorCodes.TotpKeyUnavailable), statusCode: 503); }
        }).Public("deuxième étape de la connexion : le jeton court fait foi");
        app.MapPost("/api/auth/totp/enroll/confirm", async (TotpEnrollConfirmRequest req, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, TotpService totp, SessionService sessions) =>
        {
            if (totp.ReadChallenge(req.Challenge, TotpStep.Enroll) is not { } challenge || await totp.ResolveAsync(challenge) is not { } user) return ChallengeExpired();
            var result = await totp.ConfirmEnrollmentAsync(user, challenge, req.Code, req.ClientName, Remote(ctx));
            if (!result.Ok) return TotpRefused(result, ctx, TotpGuide.EnrollInvalid);
            return Results.Ok(new TotpEnrollConfirmResponse(await OpenSessionAsync(user, req.ClientName, ctx, users, tokens, audit, sessions, null, req.Remember == true, afterCode: true), result.RecoveryCodes!));
        }).Public("deuxième étape de la connexion : le jeton court fait foi");

        // Sessions des postes (contrat 1.23, complement ADR-0056 du 2026-11-07). Reprise « Rester connecté » au demarrage : le jeton de renouvellement, jamais le mot de passe, et le code du
        // telephone quand il est du. Aucune limitation sur un jeton inconnu : 256 bits ne se devinent pas, et un poste qui presente un jeton expire n'est pas une attaque.
        app.MapPost("/api/auth/resume", async (SessionResumeRequest req, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, TotpService totp, SessionService sessions) =>
        {
            var check = await sessions.CheckRenewalAsync(req.RenewalToken);
            var user = check.User;
            if (check.Outcome == ResumeOutcome.CodeRequired && user is not null && await totp.NextStepAsync(user) != TotpStep.Verify)
                check = check with { Outcome = ResumeOutcome.Ended, Why = "plus de téléphone relié au compte : mot de passe requis" };
            if (check.Outcome == ResumeOutcome.Ended || user is null || check.Session is not { } session)
            {
                await audit.LogAsync(user?.Username ?? "?", "resume", null, $"{req.ClientName} : refusé, {check.Why}", Remote(ctx), success: false);
                return SessionEnded(check.Why);
            }
            bool afterCode = false;
            int? recoveryLeft = null;
            if (check.Outcome == ResumeOutcome.CodeRequired)
            {
                if (string.IsNullOrWhiteSpace(req.Code))
                    return Results.Json(new ApiErrorDto("code requis", TotpGuide.ReverifyRefused, ContractVersion.Full, ApiErrorCodes.TotpSessionRequired), statusCode: 403);
                var result = await totp.VerifyAsync(user, req.Code, req.ClientName, Remote(ctx));
                if (!result.Ok) return TotpRefused(result, ctx, TotpGuide.CodeInvalid);
                afterCode = true;
                if (result.Outcome == TotpOutcome.AcceptedRecovery) recoveryLeft = result.RecoveryCodesLeft;
            }
            var resumed = await sessions.ResumedAsync(session.Id, req.ClientName, afterCode);
            await users.TouchLoginAsync(user);
            string token = tokens.Issue(user, out var exp, resumed.Id);
            await audit.LogAsync(user.Username, "resume", null, $"{req.ClientName} : session reprise sans mot de passe{(afterCode ? ", code du téléphone accepté" : "")}", Remote(ctx));
            return Results.Ok(new LoginResponse(token, exp, await users.DtoAsync(user), await StationsFor(user), ContractVersion.Full, c.ServerVersion, recoveryLeft, null,
                sessions.DueUtc(resumed), sessions.ReverifyMinutes));
        }).Public("reprise « Rester connecté » : le jeton de renouvellement fait foi, et le code du téléphone quand il est dû");
        // Code du telephone redemande sur une session ouverte : 6 chiffres ou code de secours, jamais le mot de passe. La session retrouve ses droits tout de suite dans ce processus.
        app.MapPost("/api/auth/totp/session", async (TotpSessionRequest req, ClaimsPrincipal principal, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, TotpService totp, SessionService sessions) =>
        {
            var user = await users.GetAsync(principal.UserId());
            if (user is null || !user.IsEnabled) return SessionEnded(user is null ? "compte supprimé" : "compte désactivé");
            if (totp.Required && await totp.NextStepAsync(user) != TotpStep.Verify)
                return Results.Json(new ApiErrorDto("plus de téléphone relié", TotpGuide.ReverifyNoPhone, null, ApiErrorCodes.TotpEnrollmentRequired), statusCode: 409);
            int? recoveryLeft = null;
            if (totp.Required)
            {
                var result = await totp.VerifyAsync(user, req.Code, "code redemandé", Remote(ctx));
                if (!result.Ok) return TotpRefused(result, ctx, TotpGuide.CodeInvalid);
                if (result.Outcome == TotpOutcome.AcceptedRecovery) recoveryLeft = result.RecoveryCodesLeft;
            }
            if (await sessions.RenewAsync(principal, user) is not { } session) return SessionEnded("session terminée");
            var renewed = await sessions.CodeAcceptedAsync(session.Id, null) ?? session;
            string token = tokens.Issue(user, out var exp, renewed.Id);
            await audit.LogAsync(user.Username, "session.totp", null, $"code du téléphone accepté, session prolongée jusqu'au prochain code ({renewed.ClientName ?? "poste"})", Remote(ctx));
            return Results.Ok(new LoginResponse(token, exp, await users.DtoAsync(user), await StationsFor(user), ContractVersion.Full, c.ServerVersion, recoveryLeft, null,
                sessions.DueUtc(renewed), sessions.ReverifyMinutes));
        }).SignedIn("donne le code du téléphone redemandé à sa propre session");
        // Se deconnecter : la session du jeton porteur, et celle du jeton de renouvellement presente (jeton porteur deja expire). Toujours 204 : rien a apprendre a qui essaierait.
        app.MapPost("/api/auth/logout", async (LogoutRequest? req, HttpContext ctx, AuditService audit, SessionService sessions) =>
        {
            var ended = new List<string>();
            string who = ctx.User.Identity?.IsAuthenticated == true ? ctx.User.UserName() : "?";
            if (ctx.User.Identity?.IsAuthenticated == true && ctx.User.FindFirstValue(SessionService.SessionClaim) is { Length: > 0 } sid && await sessions.EndAsync(sid)) ended.Add(sid);
            if (req?.RenewalToken is { Length: > 0 } renewal && await sessions.CheckRenewalAsync(renewal) is { Session: { EndedAtUtc: null } held } check && !ended.Contains(held.Id) && await sessions.EndAsync(held.Id))
            {
                ended.Add(held.Id);
                if (who == "?" && check.User is { } owner) who = owner.Username;
            }
            if (ended.Count > 0) await audit.LogAsync(who, "logout", null, "session terminée par le poste", Remote(ctx));
            return Results.NoContent();
        }).Public("met fin à sa propre session : celle du jeton porteur, ou celle du jeton de renouvellement présenté");

        static IResult SessionEnded(string why) => Results.Json(new ApiErrorDto("session terminée", $"{why} : reconnectez-vous avec votre mot de passe", null, ApiErrorCodes.SessionEnded), statusCode: 401);

        static IResult ChallengeExpired() => Results.Json(new ApiErrorDto("étape expirée", TotpGuide.ChallengeExpired, null, ApiErrorCodes.TotpChallengeExpired), statusCode: 401);

        static IResult TotpRefused(TotpResult result, HttpContext ctx, string invalidText)
        {
            switch (result.Outcome)
            {
                case TotpOutcome.Throttled:
                    ctx.Response.Headers.RetryAfter = ((int)Math.Ceiling(result.RetryAfter!.Value.TotalSeconds)).ToString(CultureInfo.InvariantCulture);
                    return Results.Json(new ApiErrorDto("trop de tentatives", $"trop d'échecs de connexion depuis cette adresse : réessayez dans {LoginThrottle.Describe(result.RetryAfter.Value)}"), statusCode: 429);
                case TotpOutcome.Replayed:
                    return Results.Json(new ApiErrorDto("code déjà utilisé", TotpGuide.CodeReplayed, null, ApiErrorCodes.TotpReplayed), statusCode: 401);
                case TotpOutcome.Unreadable:
                    return Results.Json(new ApiErrorDto("second facteur illisible", TotpGuide.Unreadable, null, ApiErrorCodes.TotpUnreadable), statusCode: 409);
                case TotpOutcome.Stale:
                    return ChallengeExpired();
                default:
                    return Results.Json(new ApiErrorDto("code refusé", invalidText, null, ApiErrorCodes.TotpInvalid), statusCode: 401);
            }
        }

        // Une connexion aboutie ouvre une session (contrat 1.23) : nommee dans le jeton, avec son jeton de renouvellement si le poste demande a rester connecte, et l'echeance du code.
        async Task<LoginResponse> OpenSessionAsync(UserRow user, string? clientName, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, SessionService sessions, int? recoveryCodesLeft,
            bool remember, bool afterCode)
        {
            await users.TouchLoginAsync(user);
            var (session, renewal) = await sessions.OpenAsync(user, clientName, afterCode, remember);
            string token = tokens.Issue(user, out var exp, session.Id);
            await audit.LogAsync(user.Username, "login", null, renewal is null ? clientName : $"{clientName} : rester connecté", Remote(ctx));
            return new LoginResponse(token, exp, await users.DtoAsync(user), await StationsFor(user), ContractVersion.Full, c.ServerVersion, recoveryCodesLeft, renewal,
                sessions.DueUtc(session), sessions.ReverifyMinutes);
        }

        // Renouvellement glissant (contrat 1.3) : un jeton encore valide contre un jeton neuf de meme duree, compte relu en base (droits
        // a jour). Un jeton expire n'arrive jamais ici (401 du schema Bearer) ; un compte supprime ou desactive est refuse.
        // Une ligne d'audit par renouvellement : quelques-unes par jour et par poste, jamais une par requete.
        // Contrat 1.23 : une session terminee est refusee ; une session dont le code du telephone est du se renouvelle quand meme, avec ses droits reduits aux lectures : l'antenne qu'elle tient
        // ne depend jamais du telephone, ni a 3 h du matin.
        app.MapPost("/api/auth/refresh", async (ClaimsPrincipal user, HttpContext ctx, UserService users, TokenService tokens, AuditService audit, SessionService sessions) =>
        {
            var row = await users.GetAsync(int.TryParse(user.FindFirstValue(ClaimTypes.NameIdentifier), out var id) ? id : 0);
            if (row is null || !row.IsEnabled)
            {
                await audit.LogAsync(user.UserName(), "refresh", null, row is null ? "compte supprimé" : "compte désactivé", Remote(ctx), success: false);
                return Error(401, "compte désactivé", "ce compte n'est plus actif : reconnectez-vous avec un compte autorisé");
            }
            if (await sessions.RenewAsync(user, row) is not { } session)
            {
                await audit.LogAsync(row.Username, "refresh", null, "session terminée", Remote(ctx), success: false);
                return SessionEnded("session terminée");
            }
            string token = tokens.Issue(row, out var exp, session.Id);
            await audit.LogAsync(row.Username, "refresh", null, $"jeton renouvelé jusqu'au {exp.ToString("yyyy-MM-dd HH:mm:ss", CultureInfo.InvariantCulture)} UTC", Remote(ctx));
            return Results.Ok(new LoginResponse(token, exp, await users.DtoAsync(row), await StationsFor(row), ContractVersion.Full, c.ServerVersion, null, null,
                sessions.DueUtc(session), sessions.ReverifyMinutes));
        }).SignedIn("renouvelle sa propre session, droits relus en base");
        app.MapGet("/api/auth/me", async (ClaimsPrincipal user, UserService users) =>
        {
            var row = await users.GetAsync(int.Parse(user.FindFirstValue(ClaimTypes.NameIdentifier) ?? "0"));
            return row is null ? Error(404, "compte inconnu") : Results.Ok(new { user = await users.DtoAsync(row), stations = await StationsFor(row) });
        }).SignedIn("son propre compte et ses droits");

        async Task<List<StationSummaryDto>> StationsFor(UserRow user)
        {
            // Une station existe pour ce compte s'il y a au moins un droit ; relu en base, c'est ce que voit le poste a sa connexion.
            var rights = await app.Services.GetRequiredService<UserService>().AccessOfAsync(user.Id);
            using var ctx = db();
            var list = await ctx.Stations.AsNoTracking().Where(s => s.IsEnabled).OrderBy(s => s.Code).ToListAsync();
            var result = new List<StationSummaryDto>();
            var visible = list.Where(s => rights.CanSeeStation(s.Code)).ToList();
            var urls = await AdminOperations.StreamUrlsAsync(c, ctx, visible.Select(s => s.Id).ToList());
            foreach (var s in visible)
            {
                // Contrat 1.15 (ADR-0049) : hebergement et adresse du flux.
                var h = c.Hosting.Describe(s.Code, s.IsEnabled);
                result.Add(new StationSummaryDto(s.Id, s.Code, s.Name, s.TimeZone, s.IsEnabled, await ctx.MediaItems.CountAsync(m => m.StationId == s.Id && !m.IsMissing),
                    h.Hosted, h.State, h.Reason, urls.GetValueOrDefault(s.Id)));
            }
            return result;
        }

        // ------------------------------------------------------------------ stations
        app.MapGet("/api/stations", async (ClaimsPrincipal user, UserService users) =>
        {
            var row = await users.GetAsync(int.Parse(user.FindFirstValue(ClaimTypes.NameIdentifier) ?? "0"));
            return row is null ? Error(404, "compte inconnu") : Results.Ok(await StationsFor(row));
        }).SignedIn("ses propres stations : celles où il a au moins un droit");

        // --- hebergement des stations (contrat 1.15, ADR-0049) : etat, creation, modification, nouvel essai, suppression ---
        var stationAdmin = new Radio.Server.Core.Administration.StationAdminService(db);
        app.MapGet("/api/hosting", async (ClaimsPrincipal user) =>
        {
            var rights = await access.ForAsync(user);
            var all = (await stationAdmin.ListAsync()).Where(s => rights.Can(Perm.StationsVoir, s.Code)).ToList();
            return Results.Ok(await HostingAsync(all));
        }).OnAnyStation(Perm.StationsVoir);
        app.MapPost("/api/stations", async (StationCreateRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            try
            {
                var (created, _) = await stationAdmin.CreateAsync(req.Code ?? "", req.Name, req.TimeZone, ct: ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "station.create", created.Id, $"{created.Code} « {created.Name} » ({created.TimeZone}) par l'API", Remote(ctx));
                // Plusieurs stations : la creation reveille le gestionnaire, la station demarre a chaud (« starting » le temps du demarrage).
                c.Hosting.Refresh();
                return Results.Json((await HostingAsync(new[] { created })).Stations[0], statusCode: 201);
            }
            catch (ArgumentException ex) { await audit.LogAsync(user.UserName(), "station.create", null, $"{req.Code} : {ex.Message}", Remote(ctx), false); return Error(400, "requête invalide", ex.Message); }
            catch (InvalidOperationException ex) { await audit.LogAsync(user.UserName(), "station.create", null, $"{req.Code} : {ex.Message}", Remote(ctx), false); return Error(409, "opération refusée", ex.Message); }
        }).OnServer(Perm.StationsCreer);
        app.MapPut("/api/stations/{code}", async (string code, StationUpdateRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            // Renommer et arreter sont deux droits : chaque champ envoye demande le sien.
            if ((req.Name is not null || req.TimeZone is not null) && !await access.AllowsAsync(user, Perm.StationsModifier, code)) return AccessGate.Refusal(Perm.StationsModifier, code);
            if (req.IsEnabled is not null && !await access.AllowsAsync(user, Perm.StationsActiver, code)) return AccessGate.Refusal(Perm.StationsActiver, code);
            var before = await stationAdmin.GetAsync(code, ctx.RequestAborted);
            if (before is null) return Error(404, "station inconnue", code);
            try
            {
                var after = await stationAdmin.PatchAsync(before.Code, req.Name, req.TimeZone, req.IsEnabled, ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "station.update", after.Id, $"{after.Code} : {AdminOperations.StationChangesText(before, after)} par l'API", Remote(ctx));
                c.Hosting.Refresh();
                return Results.Ok((await HostingAsync(new[] { after })).Stations[0]);
            }
            catch (ArgumentException ex) { return Error(400, "requête invalide", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "opération refusée", ex.Message); }
        }).OnStation(Perm.StationsModifier, Perm.StationsActiver);
        app.MapPost("/api/stations/{code}/retry", async (string code, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var info = await stationAdmin.GetAsync(code, ctx.RequestAborted);
            if (info is null) return Error(404, "station inconnue", code);
            try
            {
                var h = await c.Hosting.RetryAsync(info.Code, ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "station.retry", info.Id, $"{info.Code} : {StateLabel(h.State)}{(h.Reason is null ? "" : " — " + h.Reason)}", Remote(ctx), h.State != StationHostingStates.Error);
                return Results.Ok((await HostingAsync(new[] { info })).Stations[0]);
            }
            catch (InvalidOperationException ex) { await audit.LogAsync(user.UserName(), "station.retry", info.Id, ex.Message, Remote(ctx), false); return Error(409, "nouvel essai refusé", ex.Message); }
        }).OnStation(Perm.StationsActiver);
        // Suppression : confirmation obligatoire (?confirm=CODE, comme la saisie du code dans l'administration web) ; la station s'arrete d'abord.
        app.MapDelete("/api/stations/{code}", async (string code, string? confirm, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var info = await stationAdmin.GetAsync(code, ctx.RequestAborted);
            if (info is null) return Error(404, "station inconnue", code);
            if (!string.Equals(confirm?.Trim(), info.Code, StringComparison.Ordinal))
                return Error(400, "confirmation requise", $"ajoutez ?confirm={info.Code} (le code exact de la station) : la suppression efface toutes ses données en base");
            try
            {
                await using (await c.Hosting.SuspendAsync(info.Code, ctx.RequestAborted))
                    await stationAdmin.DeleteAsync(info.Code, ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "station.delete", null, $"{info.Code} « {info.Name} » ({info.MediaCount} élément(s) en médiathèque) par l'API", Remote(ctx));
                return Results.Ok(true);
            }
            catch (InvalidOperationException ex) { await audit.LogAsync(user.UserName(), "station.delete", info.Id, $"{info.Code} : {ex.Message}", Remote(ctx), false); return Error(409, "suppression refusée", ex.Message); }
        }).OnServer(Perm.StationsSupprimer);

        Task<HostingDto> HostingAsync(IReadOnlyList<Radio.Server.Core.Administration.StationInfo> stations) => AdminOperations.HostingAsync(c, stations);

        var st = app.MapGroup("/api/stations/{code}");

        // --- antenne (station tenue par ce processus) ---
        st.MapGet("/state", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            return Runtime(code) is { } r ? Results.Ok(r.Service.GetState()) : await NotHostedAsync(code);
        }).OnStation(Perm.AntenneVoir);
        // Battement : un poste qui tient l'antenne n'est jamais coupe par un changement de droits (ADR-0059). Sans le droit, seul le detenteur du bail en cours passe : verifie par son jeton, sur la base, jamais
        // pour un autre. Le battement note aussi qui tient l'antenne : ses lectures restent ouvertes (Perm.KeptWhileOnAir).
        st.MapPost("/heartbeat", async (string code, HeartbeatRequest req, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var hosted = Runtime(code);
            if (!await access.AllowsAsync(user, Perm.AntenneStudio, code) && !(hosted is not null && req.HoldsAir && req.LockToken is { } lease && await hosted.Service.Locks.IsHeldByAsync(s!.Id, req.ClientId, lease))) return AccessGate.Refusal(Perm.AntenneStudio, code);
            if (hosted is not { } r) return await NotHostedAsync(code);
            var answer = await r.Service.HeartbeatAsync(req);
            if (answer.LeaseRenewed) access.Holders.Note(code, user.UserName());
            return Results.Ok(answer);
        }).InHandler("antenne.studio, ou le bail d'antenne du poste : un poste à l'antenne n'est jamais coupé", Perm.AntenneStudio);
        st.MapPost("/control/request", async (string code, ControlRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var rights = await access.ForAsync(user);
            if (req.Force && !rights.Can(Perm.AntenneForcer, code)) { await audit.LogAsync(user.UserName(), "control.force", s!.Id, req.ClientName, Remote(ctx), false); return AccessGate.Refusal(Perm.AntenneForcer, code); }
            if (!req.Force && !rights.Can(Perm.AntenneStudio, code)) return AccessGate.Refusal(Perm.AntenneStudio, code);
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            var result = await r.Service.RequestClientControlAsync(req.ClientId, req.ClientName, req.Force);
            if (result.Granted) access.Holders.Note(code, user.UserName());
            await audit.LogAsync(user.UserName(), req.Force ? "control.force" : "control.request", s!.Id, $"{req.ClientName} ({req.ClientId}) : {(result.Granted ? "accordé" : "refusé : " + result.Message)}", Remote(ctx), result.Granted);
            return Results.Ok(result);
        }).OnStation(Perm.AntenneStudio, Perm.AntenneForcer);
        st.MapPost("/control/release", async (string code, ControlRelease req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var hosted = Runtime(code);
            // Rendre l'antenne reste toujours possible a qui la tient, droit retire ou non (ADR-0059).
            if (!await access.AllowsAsync(user, Perm.AntenneStudio, code) && !(hosted is not null && await hosted.Service.Locks.IsHeldByAsync(s!.Id, req.ClientId, req.Token))) return AccessGate.Refusal(Perm.AntenneStudio, code);
            if (hosted is not { } r) return await NotHostedAsync(code);
            bool ok = await r.Service.ReleaseClientControlAsync(req.ClientId, req.Token);
            if (ok) access.Holders.Forget(code);
            await audit.LogAsync(user.UserName(), "control.release", s!.Id, req.ClientId, Remote(ctx), ok);
            return Results.Ok(ok);
        }).InHandler("antenne.studio, ou le bail d'antenne du poste : rendre l'antenne reste toujours possible", Perm.AntenneStudio);
        st.MapPost("/asrun", async (string code, List<AsRunDto> items, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            return Runtime(code) is { } r ? Results.Ok(await r.Service.AcceptAsRunAsync(items)) : await NotHostedAsync(code);
        }).OnStation(Perm.AntenneStudio);
        st.MapPost("/incidents", async (string code, IncidentDto incident, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            r.Service.RaiseIncident(incident with { Source = "client:" + user.UserName() });
            return Results.NoContent();
        }).OnStation(Perm.AntenneStudio);
        st.MapPost("/air/commands", async (string code, AirCommandDto cmd, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            // Chaque commande a son droit (Perm.ForAirCommand) : une commande refusee n'arrete rien, l'antenne continue.
            string needed = Perm.ForAirCommand(cmd.Kind);
            if (!(await access.ForAsync(user)).Can(needed, code))
            {
                await audit.LogAsync(user.UserName(), "air." + cmd.Kind, s!.Id, System.Text.Json.JsonSerializer.Serialize(cmd), Remote(ctx), false);
                return AccessGate.Refusal(needed, code);
            }
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (cmd.Kind == "SetOverlay")
            {
                // Le fichier joue est celui du voice track en mediatheque de ce serveur, jamais un chemin envoye par le poste.
                if (cmd.Overlay is null) return Results.Ok(new AirCommandResultDto(false, "voix manquante", r.Service.GetState()));
                try { cmd = cmd with { Overlay = await voiceTracks.ResolveOverlayAsync(s!.Id, cmd.Overlay, ctx.RequestAborted) }; }
                catch (ArgumentException ex) { return Results.Ok(new AirCommandResultDto(false, ex.Message, r.Service.GetState())); }
            }
            // Edition de la playlist : les lignes sont lues avant le geste, l'audit les nomme (titre, nature, ecran et campagne d'un spot).
            var before = AirAudit.IsEdit(cmd.Kind) ? r.Service.Store.Playlist.Snapshot() : null;
            var result = await AirCommands.ApplyAsync(r, cmd, ctx.RequestAborted);
            // Un geste de transport refuse (AUTO, studio qui tient l'antenne) est toujours trace, PLAY NEXT et FADE compris ; acceptes, ces deux-la
            // ne le sont pas (trop frequents en ASSIST). Retrait, deplacement et insertion sont toujours traces ; « jouer ensuite » refuse ou recale, saut refuse.
            bool audited = cmd.Kind is "SetMode" or "Remove" or "Move" or "Insert" or "Stop" or "StopEntry" or "FadeEntry" or "Resume" or "PlayNow" or "Recycle" or "Pause" or "Unpause" or "ClearPlayed" or "ClearPending" or "LoadNextHour" or "LoadHour" or "RemoveHour" or "SetOverlay" or "ClearOverlay"
                || (!result.Accepted && (AutoTransportLock.IsTransport(cmd.Kind) || cmd.Kind is "MakeNext" or "SkipNext"))
                || (cmd.Kind == "MakeNext" && result.Message is not null); // « jouer ensuite » recale au bord d'un ecran
            if (audited)
            {
                string details = before is not null ? AirAudit.Describe(cmd, before, r.Service.Store.Playlist.Snapshot(), result) : System.Text.Json.JsonSerializer.Serialize(cmd);
                await audit.LogAsync(user.UserName(), "air." + cmd.Kind, s!.Id, details, Remote(ctx), result.Accepted);
            }
            return Results.Ok(result);
        }).InHandler("le droit dépend de la commande : Perm.ForAirCommand", Perm.AntennePiloter, Perm.AntennePlaylist, Perm.AntenneHeures);
        st.MapPost("/triggers/{kind}/{key}", async (string code, string kind, string key, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (!Enum.TryParse<TriggerKind>(kind, true, out var tk) || tk is not (TriggerKind.Rest or TriggerKind.Button or TriggerKind.Hotkey or TriggerKind.Gpio)) return Error(400, "déclencheur invalide", "Rest, Button, Hotkey ou Gpio");
            if (r.Actions is null) return Error(409, "moteur d'actions inactif");
            var results = await r.Actions.TriggerAsync(tk, key);
            await audit.LogAsync(user.UserName(), "trigger." + tk, s!.Id, key + " -> " + results.Count + " liste(s)", Remote(ctx));
            return Results.Ok(new { lists = results.Count, executed = results.Sum(x => x.Executed), errors = results.SelectMany(x => x.Errors).ToList() });
        }).OnStation(Perm.AntenneDeclencher);
        st.MapGet("/health", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            return Runtime(code) is { } r ? Results.Ok(r.Health?.Evaluate() ?? new HealthReportDto(HealthStatus.Ok, DateTime.UtcNow, Array.Empty<HealthCheckDto>(), TimeSpan.Zero)) : await NotHostedAsync(code);
        }).OnStation(Perm.AntenneVoir);
        st.MapGet("/encoders/status", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            return Runtime(code) is { } r ? Results.Ok(r.Encoders?.Statuses ?? (IReadOnlyList<EncoderStatusDto>)Array.Empty<EncoderStatusDto>()) : await NotHostedAsync(code);
        }).OnStation(Perm.AntenneVoir);
        st.MapGet("/silence", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            var d = r.Silence;
            return Results.Ok(d is null ? null : new SilenceStateDto(d.IsSilent, d.SilentSinceUtc, LevelsDto.Clamp(d.LevelDbfs), d.ThresholdDbfs, (int)d.Trigger.TotalSeconds, d.Episodes));
        }).OnStation(Perm.AntenneVoir);
        st.MapGet("/logger", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            return Runtime(code) is { } r ? Results.Ok(r.AudioLoggerStatus?.Invoke()) : await NotHostedAsync(code);
        }).OnStation(Perm.AntenneVoir);

        // --- piges : les heures enregistrees par le logger d'antenne (liste, telechargement avec plages HTTP, retention et qualite) ---
        // Reglages lus et ecrits par AdminOperations, comme l'administration web (ADR-0044).
        var serverSettings = new ServerSettingsStore(db);
        IResult NoAirchecks() => Error(404, "piges indisponibles", "aucun dossier de logger d'antenne n'est configuré sur ce serveur");
        Task<AircheckSettingsDto> AircheckSettingsAsync(StationRuntime r, AircheckCatalog cat) => AdminOperations.AircheckSettingsAsync(r, cat, serverSettings);
        st.MapGet("/airchecks", async (string code, DateOnly? from, DateOnly? to, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.Airchecks is not { } cat) return NoAirchecks();
            var toDay = to ?? cat.LocalDate(DateTime.UtcNow);
            var fromDay = from ?? toDay.AddDays(-AircheckConventions.MaxRetentionDays);
            if (fromDay > toDay) return Error(400, "période invalide", "from doit précéder to");
            return Results.Ok(cat.List(fromDay, toDay));
        }).OnStation(Perm.PigesVoir);
        st.MapGet("/airchecks/settings", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.Airchecks is not { } cat) return NoAirchecks();
            return Results.Ok(await AircheckSettingsAsync(r, cat));
        }).OnStation(Perm.PigesVoir);
        st.MapPut("/airchecks/settings", async (string code, AircheckSettingsUpdateDto body, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.Airchecks is not { } cat) return NoAirchecks();
            try
            {
                // BitrateKbps null : client anterieur, ou qualite laissee telle quelle.
                var (settings, changes) = await AdminOperations.UpdateAircheckSettingsAsync(r, cat, serverSettings, body.RetentionDays, body.BitrateKbps);
                await audit.LogAsync(user.UserName(), "airchecks.settings", s!.Id, changes, Remote(ctx));
                return Results.Ok(settings);
            }
            catch (OperationRefusedException ex) { return Error(400, ex.Title, ex.Message); }
        }).OnStation(Perm.PigesRegler);
        // Ecouter et telecharger sont deux droits (contrat 1.21) : ?ecoute=true lit la pige sans en faire un fichier ; sans parametre, c'est un telechargement, comme pour un poste plus ancien. Memes octets : le droit decide du geste offert et de ce qui est journalise, il ne protege
        // pas contre une capture.
        st.MapGet("/airchecks/{date}/{hour:int}", async (string code, DateOnly date, int hour, bool? ecoute, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            bool listening = ecoute == true;
            string needed = listening ? Perm.PigesEcouter : Perm.PigesTelecharger;
            if (!await access.AllowsAsync(user, needed, code)) return AccessGate.Refusal(needed, code);
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.Airchecks is not { } cat) return NoAirchecks();
            if (hour is < 0 or > 23) return Error(400, "heure invalide", "entre 0 et 23");
            string day = date.ToString("dd/MM/yyyy", CultureInfo.InvariantCulture);
            string path = cat.PathFor(date, hour);
            if (cat.IsCurrent(path)) return Error(409, "pige en cours d'enregistrement", $"l'heure {hour:00}h du {day} est encore à l'antenne : elle sera disponible à la prochaine heure ronde");
            // Une reprise ou un lecteur qui se deplace enchainent des requetes partielles : seul le debut d'un telechargement est audite.
            async Task AuditDownloadAsync(long bytes)
            {
                string? range = ctx.Request.Headers.Range.FirstOrDefault();
                if (range is null || range.StartsWith("bytes=0-", StringComparison.OrdinalIgnoreCase))
                    await audit.LogAsync(user.UserName(), listening ? "airchecks.listen" : "airchecks.download", s!.Id, $"{cat.DownloadName(date, hour)} ({bytes / (1024 * 1024)} Mo)", Remote(ctx));
            }
            // Ecoute : pas de nom de fichier, le navigateur ou le lecteur joue au lieu d'enregistrer.
            string? fileName = listening ? null : cat.DownloadName(date, hour);
            IResult NotFound() => Error(404, "pige introuvable", $"aucun enregistrement pour le {day} à {hour:00}h");
            if (!File.Exists(path))
            {
                // Heure seulement sur le stockage S3 (ADR-0057) : le serveur relaie le flux, le poste ne parle jamais au bucket et aucune adresse signee ne sort. Memes plages, meme nom, meme reponse qu'un fichier.
                if (cat.RemoteOnlySize(date, hour) is null || c.AircheckArchive is not { } archive) return NotFound();
                try
                {
                    if (await archive.OpenRemoteAsync(r.StationCode, date, hour, ctx.RequestAborted) is not { } remote) return NotFound();
                    await AuditDownloadAsync(remote.SizeBytes);
                    return Results.Stream(remote.Body, cat.ContentType, fileName, lastModified: remote.LastWriteUtc is { } written ? new DateTimeOffset(written) : null, enableRangeProcessing: true);
                }
                catch (Radio.Server.Core.Airchecks.AircheckStoreException ex) { return Error(503, "stockage des piges injoignable", $"l'heure {hour:00}h du {day} est sur le stockage S3, qui ne répond pas : {ex.Message}"); }
            }
            var info = new FileInfo(path);
            await AuditDownloadAsync(info.Length);
            return Results.File(path, cat.ContentType, fileName, lastModified: info.LastWriteTimeUtc, enableRangeProcessing: true);
        }).OnStation(Perm.PigesEcouter, Perm.PigesTelecharger);

        // --- mediatheque ---
        st.MapGet("/media/search", async (string code, string? q, string? kind, int? take, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            using var ctx = db();
            var list = await MediaSearch.RunAsync(ctx, new MediaSearchRequest(s!.Id, q, Enum.TryParse<ItemKind>(kind, true, out var k) ? k : null, Take: Math.Clamp(take ?? 50, 1, 500)));
            return Results.Ok(await MediaSearch.WithSecondaryAsync(ctx, list.Select(MediaSearch.ToDto).ToList()));
        }).OnStation(Perm.MediathequeVoir);
        // --- navigateur de mediatheque : arbre, pages, fiche, historique, mise a jour ---
        var library = new MediaLibraryService(db);
        st.MapGet("/media/tree", async (string code, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            return err ?? Results.Ok(await library.TreeAsync(s!.Id));
        }).OnStation(Perm.MediathequeVoir);
        st.MapGet("/categories", async (string code, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            using var ctx = db();
            var list = await ctx.Categories.AsNoTracking().Where(c => c.StationId == s!.Id).OrderBy(c => c.SortOrder).ThenBy(c => c.Name)
                .Select(c => new CategoryDto(c.Id, c.StationId, c.Code, c.Name, c.Kind, c.Color, c.ParentId, null)).ToListAsync();
            // Contrat 1.25 : ce qui empeche de supprimer chaque categorie (vide : elle peut partir), pour que le poste grise son bouton.
            var blockers = await new Radio.Server.Core.Administration.MediaAdminService(db).CategoryDeleteBlockersAsync(s!.Id);
            return Results.Ok(list.Select(c => c with { DeleteBlockers = blockers.TryGetValue(c.Id, out var r) ? r : Array.Empty<string>() }).ToList());
        }).OnStation(Perm.MediathequeVoir);
        // Contrat 1.25 : suppression d'une categorie vide et inutilisee, memes regles que l'administration web.
        st.MapDelete("/categories/{id:int}", async (string code, int id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var media = new Radio.Server.Core.Administration.MediaAdminService(db);
            var cat = (await media.CategoriesAsync(s!.Id, ctx.RequestAborted)).FirstOrDefault(c => c.Id == id);
            if (cat is null) return Error(404, "catégorie inconnue", $"n° {id} n'est pas une catégorie de {code}");
            IResult result;
            try
            {
                result = await media.DeleteCategoryAsync(s.Id, id, ctx.RequestAborted)
                    ? Results.Ok(new CategoryDto(cat.Id, s.Id, cat.Code, cat.Name, cat.Kind, cat.Color, cat.ParentId, Array.Empty<string>()))
                    : Error(404, "catégorie inconnue", $"n° {id} n'est pas une catégorie de {code}");
            }
            catch (InvalidOperationException ex)
            {
                result = Error(409, "opération refusée", ex.Message);
            }
            await audit.LogAsync(user.UserName(), "category.delete", s.Id, $"{cat.Code} « {cat.Name} » par l'API", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        // Contrat 1.14 : creation d'une categorie (memes regles que l'administration web et « radio-server category add »), auditee.
        st.MapPost("/categories", async (string code, CategoryCreateRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var result = await Try(async () =>
            {
                var c = await new Radio.Server.Core.Administration.MediaAdminService(db).CreateCategoryAsync(s!.Id, req.Code, req.Name, req.Kind, req.Color);
                return new CategoryDto(c.Id, s.Id, c.Code, c.Name, c.Kind, c.Color, c.ParentId);
            });
            await audit.LogAsync(user.UserName(), "category.create", s!.Id, $"{req.Code} « {req.Name ?? req.Code} » ({req.Kind}) par l'API", Remote(ctx), success: Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        // Contrat 1.14 (ADR-0048) : versions de synchronisation de la station, tous les domaines ; secours du poste quand le WebSocket est coupe.
        st.MapGet("/sync", async (string code, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            using var ctx = db();
            try
            {
                var versions = await SyncVersionStore.ReadAsync(ctx, s!.Id);
                return Results.Ok(new SyncVersionsDto(s.Id, s.Code, versions, Full: true, DateTime.UtcNow));
            }
            catch (Exception ex) when (ex is System.Data.Common.DbException or InvalidOperationException)
            {
                return Error(503, "versions de synchronisation indisponibles", "lancez « radio-server migrate » (table SyncVersions) : " + ex.Message);
            }
        }).OnStation();
        st.MapGet("/media/page", async (string code, string? q, string? kind, int? category, int? folder, string? filter, string? orderBy, bool? desc, int? skip, int? take, bool? secondary, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var query = new MediaQueryDto(q, Enum.TryParse<ItemKind>(kind, true, out var k) ? k : null, category, folder, filter, orderBy, desc ?? false, skip ?? 0, take ?? 200, IncludeSecondary: secondary ?? false);
            return Results.Ok(await library.PageAsync(s!.Id, query));
        }).OnStation(Perm.MediathequeVoir);
        // --- ajout depuis le poste, suppression definitive et fiches hors diffusion (ADR-0035 et son complement du 2026-11-07) ---
        var uploads = new MediaUploadService(db, new MediaScanner(db, c.Analyzer, log), log);
        st.MapPost("/media/upload", async (string code, int categoryId, string fileName, long? length, bool? keepFileTags, string? title, string? artist, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            // Corps = fichier brut ; la limite Kestrel par defaut (30 Mo) ne convient pas a un FLAC ou un WAV d'emission.
            var sizeFeature = ctx.Features.Get<Microsoft.AspNetCore.Http.Features.IHttpMaxRequestBodySizeFeature>();
            if (sizeFeature is { IsReadOnly: false }) sizeFeature.MaxRequestBodySize = 4L * 1024 * 1024 * 1024;
            var request = new MediaUploadRequest(categoryId, fileName, length ?? 0, keepFileTags ?? true, title, artist);
            var result = await Try(() => uploads.UploadAsync(s!.Id, request, ctx.Request.Body, user.UserName(), ctx.RequestAborted));
            if (result is Microsoft.AspNetCore.Http.HttpResults.Ok<MediaUploadResultDto> ok && ok.Value is { } dto)
                await audit.LogAsync(user.UserName(), "media.upload", s!.Id, $"#{dto.Item.Id} {dto.Item.Artist} – {dto.Item.Title} ({(dto.Created ? "créé" : "existant")}) {dto.StoredPath}{(dto.Warning is null ? "" : " : " + dto.Warning)}", Remote(ctx));
            else
                await audit.LogAsync(user.UserName(), "media.upload", s!.Id, $"{fileName} ({length ?? 0} octets) refusé", Remote(ctx), success: false);
            return result;
        }).DisableAntiforgery().OnStation(Perm.MediathequeAjouter);
        // Ancienne corbeille (ADR-0035), gardee telle quelle pour les postes de moins de 1.24 : la fiche passe hors diffusion, le fichier reste, c'est reversible.
        // Un poste plus ancien ne declenche donc jamais de suppression definitive ; un poste 1.24 supprime par POST S/media/delete.
        st.MapDelete("/media/{id:long}", async (string code, long id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var (item, itemErr) = await MediaFor(id, user, Perm.MediathequeSupprimer);
            if (itemErr is not null) return itemErr;
            if (item!.StationId != s!.Id) return Error(404, "élément inconnu", $"#{id} n'appartient pas à {code}");
            bool ok = await library.TrashAsync(id);
            await audit.LogAsync(user.UserName(), "media.trash", s.Id, $"#{id} {item.Artist} – {item.Title} : mis hors diffusion, fichier gardé (poste de contrat {ctx.Request.Headers["X-Radio-Contract"].FirstOrDefault() ?? "?"})", Remote(ctx), ok);
            return Results.Ok(ok);
        }).OnStation(Perm.MediathequeSupprimer);
        // Remettre en diffusion une fiche hors diffusion (ancienne corbeille, migration) : tous les postes.
        st.MapPost("/media/{id:long}/restore", async (string code, long id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var (item, itemErr) = await MediaFor(id, user, Perm.MediathequeSupprimer);
            if (itemErr is not null) return itemErr;
            if (item!.StationId != s!.Id) return Error(404, "élément inconnu", $"#{id} n'appartient pas à {code}");
            bool ok = await library.RestoreAsync(id);
            await audit.LogAsync(user.UserName(), "media.restore", s.Id, $"#{id} {item.Artist} – {item.Title} : remis en diffusion", Remote(ctx), ok);
            return Results.Ok(ok);
        }).OnStation(Perm.MediathequeSupprimer);
        // Suppression definitive (contrat 1.24, complement ADR-0035 du 2026-11-07) : apercu sans ecriture, puis la demande confirmee supprime fiches et fichiers.
        // L'audit (une ligne par element : artiste, titre, chemin, sort du fichier) est ecrit par le service, dans la meme transaction que la suppression.
        st.MapPost("/media/delete", async (string code, MediaDeleteRequest req, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var deletion = new MediaDeletionService(db, log, new[] { c.VoiceTrackRoot }, () => LivePlaylist(code));
            return await Try(() => deletion.DeleteAsync(s!.Id, req, user.UserName(), Remote(ctx), Remote(ctx), ctx.RequestAborted));
        }).OnStation(Perm.MediathequeSupprimer);
        IReadOnlyList<PlaylistEntry>? LivePlaylist(string code)
        {
            try { return Runtime(code)?.Service.Store.Playlist.Snapshot(); }
            catch (InvalidOperationException) { return null; } // playlist pas encore chargee : la base fait foi
        }
        // --- ranger sans toucher aux fichiers (contrat 1.19, complement ADR-0035) : un seul appel et une ligne d'audit, quel que soit le nombre d'elements ---
        st.MapPost("/media/move", async (string code, MediaMoveRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var result = await Try(() => library.MoveAsync(s!.Id, req));
            var done = (result as Microsoft.AspNetCore.Http.HttpResults.Ok<MediaMoveResultDto>)?.Value;
            if (done is { Applied: false }) return result; // question a poser : rien d'ecrit
            int asked = req.Ids?.Count ?? 0;
            string target = string.Join(", ", new[] { req.CategoryId is { } c ? $"catégorie n° {c}" : null, req.FolderId is { } f ? $"dossier n° {f}" : null, req.FromFolderId is { } o ? $"hors du dossier n° {o}" : null }.Where(x => x is not null));
            string outcome = done is null ? "refusé" : $"{done.Moved} déplacés, {done.Unchanged} déjà en place, {done.Ignored} inconnus";
            await audit.LogAsync(user.UserName(), "media.move", s!.Id, $"{asked} éléments vers {target} : {outcome} (#{string.Join(",", (req.Ids ?? Array.Empty<long>()).Take(20))}{(asked > 20 ? ",…" : "")})", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        st.MapPost("/media/move/undo", async (string code, MediaMoveUndoDto undo, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var result = await Try(() => library.UndoMoveAsync(s!.Id, undo));
            int count = undo.Categories.Sum(g => g.Ids.Count) + undo.FolderAdded.Count + undo.FolderRemoved.Count;
            await audit.LogAsync(user.UserName(), "media.move.undo", s!.Id, $"{count} classements remis", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        // Categories secondaires (contrat 1.33) : ajouter aussi a une categorie ou en retirer, sans deplacer ; une ligne d'audit par geste.
        st.MapPost("/media/categories", async (string code, MediaCategoryMembershipRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var result = await Try(() => library.SetSecondaryCategoryAsync(s!.Id, req));
            var done = (result as Microsoft.AspNetCore.Http.HttpResults.Ok<MediaCategoryMembershipResultDto>)?.Value;
            int asked = req.Ids?.Count ?? 0;
            string outcome = done is null ? "refusé" : $"{done.Changed} {(req.Remove ? "retirés" : "ajoutés")}, {done.Unchanged} inchangés, {done.Refused.Count} refusés, {done.Ignored} inconnus";
            await audit.LogAsync(user.UserName(), "media.categories", s!.Id,
                $"{asked} éléments {(req.Remove ? "retirés de" : "ajoutés aussi à")} la catégorie n° {req.CategoryId} : {outcome} (#{string.Join(",", (req.Ids ?? Array.Empty<long>()).Take(20))}{(asked > 20 ? ",…" : "")})", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        st.MapPost("/media/folders", async (string code, VirtualFolderCreateRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var result = await Try(() => new Radio.Server.Core.Administration.MediaAdminService(db).CreateFolderAsync(s!.Id, req.Name, req.ParentId));
            await audit.LogAsync(user.UserName(), "folder.create", s!.Id, $"« {req.Name} »", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        st.MapPost("/media/folders/{id:int}/move", async (string code, int id, VirtualFolderMoveRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            // Contrat 1.36 : changer le parent d'un dossier ; un dossier inconnu repond 404 ecrit (une route absente, elle, n'a pas de corps).
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            string? before = null;
            using (var read = db()) before = await read.VirtualFolders.AsNoTracking().Where(f => f.Id == id && f.StationId == s!.Id).Select(f => f.Path).FirstOrDefaultAsync();
            var result = await Try(() => new Radio.Server.Core.Administration.MediaAdminService(db).MoveFolderAsync(s!.Id, id, req.ParentId, req.Confirmed));
            var done = (result as Microsoft.AspNetCore.Http.HttpResults.Ok<VirtualFolderMoveResultDto>)?.Value;
            if (Succeeded(result) && done is null) result = Error(404, "dossier inconnu", $"Dossier n° {id} inconnu pour cette station.");
            // Une question posee n'ecrit rien : pas d'audit (comme l'apercu d'un rangement d'elements).
            if (done is { Applied: false }) return result;
            string where = req.ParentId is { } p ? $"dans le dossier n° {p}" : "à la racine";
            await audit.LogAsync(user.UserName(), "folder.move", s!.Id, $"dossier n° {id} {(before is null ? "" : $"« {before} » ")}{where}{(done?.Folder is { } moved ? $" : « {moved.Path} »" : "")}", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        st.MapDelete("/media/folders/{id:int}", async (string code, int id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var result = await Try(() => new Radio.Server.Core.Administration.MediaAdminService(db).DeleteFolderAsync(s!.Id, id));
            await audit.LogAsync(user.UserName(), "folder.delete", s!.Id, $"dossier n° {id}", Remote(ctx), Succeeded(result));
            return result;
        }).OnStation(Perm.MediathequeClasser);
        app.MapGet("/api/media/{id:long}", async (long id, ClaimsPrincipal user) =>
        {
            var (item, err) = await MediaFor(id, user, Perm.MediathequeVoir);
            if (err is not null) return err;
            using var ctx = db();
            return Results.Ok((await MediaSearch.WithSecondaryAsync(ctx, new[] { MediaSearch.ToDto(item!) }))[0]);
        }).OnAnyStation(Perm.MediathequeVoir);
        app.MapGet("/api/media/{id:long}/detail", async (long id, ClaimsPrincipal user) =>
        {
            var (_, err) = await MediaFor(id, user, Perm.MediathequeVoir);
            if (err is not null) return err;
            var detail = await library.DetailAsync(id);
            return detail is null ? Error(404, "élément inconnu") : Results.Ok(detail);
        }).OnAnyStation(Perm.MediathequeVoir);
        app.MapGet("/api/media/{id:long}/history", async (long id, int? take, ClaimsPrincipal user) =>
        {
            var (_, err) = await MediaFor(id, user, Perm.MediathequeVoir);
            if (err is not null) return err;
            var history = await library.HistoryAsync(id, take ?? 50);
            return history is null ? Error(404, "élément inconnu") : Results.Ok(history);
        }).OnAnyStation(Perm.MediathequeVoir);
        app.MapPut("/api/media/{id:long}", async (long id, MediaUpdateRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (item, err) = await MediaFor(id, user, Perm.MediathequeModifier);
            if (err is not null) return err;
            var result = await Try(() => library.UpdateAsync(id, req));
            await audit.LogAsync(user.UserName(), "media.update", item!.StationId, $"#{id} {req.Artist} – {req.Title}", Remote(ctx));
            return result;
        }).OnAnyStation(Perm.MediathequeModifier);
        app.MapGet("/api/media/{id:long}/file", async (long id, ClaimsPrincipal user) =>
        {
            var (item, err) = await MediaFor(id, user, Perm.MediathequeEcouter);
            if (err is not null) return err;
            if (!File.Exists(item!.FilePath)) return Error(404, "fichier absent sur le serveur", item.FilePath);
            string ext = Path.GetExtension(item.FilePath).ToLowerInvariant();
            string type = ext switch { ".mp3" => "audio/mpeg", ".flac" => "audio/flac", ".wav" => "audio/wav", ".ogg" or ".opus" => "audio/ogg", ".m4a" or ".aac" => "audio/mp4", _ => "application/octet-stream" };
            // Validateurs (taille + date) : le poste qui garde le fichier en cache revalide d'un 304, une reprise (Range + If-Range) ne melange
            // jamais deux versions d'un fichier remplace.
            var info = new FileInfo(item.FilePath);
            var etag = new Microsoft.Net.Http.Headers.EntityTagHeaderValue($"\"{info.Length:x}-{info.LastWriteTimeUtc.Ticks:x}\"");
            return Results.File(item.FilePath, type, Path.GetFileName(item.FilePath), lastModified: info.LastWriteTimeUtc, entityTag: etag, enableRangeProcessing: true);
        }).OnAnyStation(Perm.MediathequeEcouter);
        app.MapGet("/api/media/{id:long}/cues", async (long id, ClaimsPrincipal user) =>
        {
            var (_, err) = await MediaFor(id, user, Perm.MediathequeVoir);
            if (err is not null) return err;
            var dto = await cues.GetAsync(id);
            return dto is null ? Error(404, "élément inconnu") : Results.Ok(dto);
        }).OnAnyStation(Perm.MediathequeVoir);
        app.MapGet("/api/media/{id:long}/hook", async (long id, ClaimsPrincipal user) =>
        {
            var (_, err) = await MediaFor(id, user, Perm.MediathequeVoir);
            if (err is not null) return err;
            var dto = await cues.GetAsync(id);
            if (dto is null) return Error(404, "élément inconnu");
            var e = dto.Effective;
            return e.HookInMs is { } hi && e.HookOutMs is { } ho
                ? Results.Ok(new HookDto(dto.MediaItemId, hi, ho, e.HookFadeMs ?? 1500, dto.Manual.HookInMs is not null))
                : Error(404, "aucun hook", "ni manuel ni détecté pour cet élément");
        }).OnAnyStation(Perm.MediathequeVoir);
        app.MapPut("/api/media/{id:long}/cues", async (long id, ManualCuesDto manual, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (item, err) = await MediaFor(id, user, Perm.MediathequeMarqueurs);
            if (err is not null) return err;
            try
            {
                var dto = await cues.SaveAsync(id, manual);
                await audit.LogAsync(user.UserName(), "cues.save", item!.StationId, $"#{id} {item.Artist} - {item.Title}", Remote(ctx));
                return Results.Ok(dto);
            }
            catch (ArgumentException ex) { return Error(400, "marqueurs invalides", ex.Message); }
        }).OnAnyStation(Perm.MediathequeMarqueurs);

        // Un element n'est connu que par son numero : son droit se verifie ici, sur sa station, une fois lu.
        async Task<(MediaItem? Item, IResult? Error)> MediaFor(long id, ClaimsPrincipal user, string permission)
        {
            using var ctx = db();
            var item = await ctx.MediaItems.AsNoTracking().Include(m => m.Station).FirstOrDefaultAsync(m => m.Id == id);
            if (item is null) return (null, Error(404, "élément inconnu", id.ToString()));
            string station = item.Station?.Code ?? "";
            if (!await access.AllowsAsync(user, permission, station)) return (null, AccessGate.Refusal(permission, station));
            return (item, null);
        }

        // --- cartwall ---
        st.MapGet("/cartwall", async (string code, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            return err ?? Results.Content((await cartwall.GetAsync(s!.Id)).ToJson(), "application/json");
        }).OnStation(Perm.CartwallVoir);
        st.MapPut("/cartwall", async (string code, HttpRequest request, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            using var reader = new StreamReader(request.Body);
            try { await cartwall.SaveAsync(s!.Id, CartwallLayout.FromJson(await reader.ReadToEndAsync()), user.UserName()); return Results.NoContent(); }
            catch (Exception ex) when (ex is not OperationCanceledException) { return Error(400, "disposition invalide", ex.Message); }
        }).OnStation(Perm.CartwallModifier);

        // --- programmation : log ---
        st.MapGet("/log/hours", async (string code, DateTime from, DateTime to, bool? entries, int? list, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            return err ?? Results.Ok(await scheduling.GetHoursAsync(s!.Id, Utc(from), Utc(to), entries ?? true, list ?? 0));
        }).OnStation(Perm.ProgrammationVoir);
        // Une generation tourne deja pour la station : 409 avec un code stable (contrat 1.27), qui la fait et depuis quand.
        static IResult GenerationBusy(string detail) => Results.Json(new ApiErrorDto("génération en cours", detail, null, ApiErrorCodes.GenerationBusy), statusCode: 409);
        // Generation suivie (contrat 1.27, complement ADR-0011 du 2026-11-09) : la requete rend la main tout de suite (202 et l'etat), la
        // generation tourne en tache de fond, jamais liee a la requete ; le poste relit son etat. Meme demande, meme jeton : la meme generation (200).
        st.MapPost("/log/generate/jobs", async (string code, GenerationRequestDto req, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            GenerationStart start;
            try { start = await generations.StartAsync(s!, req with { FromUtc = Utc(req.FromUtc), ToUtc = Utc(req.ToUtc) }, user.UserName(), Remote(ctx), ctx.RequestAborted); }
            catch (ArgumentException ex) { return Error(400, "demande de génération invalide", ex.Message); } // plus de 62 jours, plage d'heures invalide
            if (start.Job is not { } job) return GenerationBusy(start.Refusal!);
            return start.Existing ? Results.Ok(job) : Results.Json(job, statusCode: StatusCodes.Status202Accepted);
        }).OnStation(Perm.ProgrammationGenerer);
        st.MapGet("/log/generate/jobs/current", async (string code, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            return generations.Current(s!.Id) is { } job ? Results.Ok(job) : Results.NoContent();
        }).OnStation(Perm.ProgrammationVoir);
        st.MapGet("/log/generate/jobs/{id}", async (string code, string id, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            return generations.Get(s!.Id, id) is { } job ? Results.Ok(job)
                : Error(404, "génération inconnue", "ce serveur ne connaît pas (ou plus) cette génération : il a sans doute redémarré depuis son lancement");
        }).OnStation(Perm.ProgrammationVoir);
        st.MapPost("/log/generate", async (string code, GenerationRequestDto req, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            // Toutes les listes (ecrans d'abord, puis la principale qui reserve leur place) quand le poste le demande, ou quand un poste plus
            // ancien demande la liste principale ; une seule generation a la fois par station (409 tout de suite si une generation tourne).
            // Contrat 1.27 : meme file que la generation suivie. Le poste attend la fin dans la requete comme avant, mais la generation n'en depend plus :
            // elle va au bout s'il coupe (delai du poste, mandataire, reseau) et l'audit log.generate est ecrit par elle.
            GenerationStart start;
            try { start = await generations.StartAsync(s!, req with { FromUtc = Utc(req.FromUtc), ToUtc = Utc(req.ToUtc), JobToken = null }, user.UserName(), Remote(ctx), ctx.RequestAborted); }
            catch (ArgumentException ex) { return Error(400, "demande de génération invalide", ex.Message); }
            if (start.Job is not { } job) return GenerationBusy(start.Refusal!);
            GenerationJobDto done;
            try { done = await generations.WaitAsync(job.Id, ctx.RequestAborted); }
            catch (OperationCanceledException) { return Results.Empty; } // le poste est parti : la generation continue
            return done.State == GenerationJobState.Succeeded ? Results.Ok(done.Report) : Error(500, "génération interrompue", done.Error);
        }).OnStation(Perm.ProgrammationGenerer);
        st.MapGet("/log/generate/preview", async (string code, DateTime from, DateTime to, int? list, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            return err ?? Results.Ok(await scheduling.PreviewAsync(s!.Id, Utc(from), Utc(to), list ?? 0));
        }).OnStation(Perm.ProgrammationVoir);
        st.MapPost("/log/hours/{hour}/regenerate", async (string code, DateTime hour, int? list, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            // Une generation suivie tient la station : refus tout de suite (contrat 1.27). Sinon le verrou s'attend 5 s, moins que le delai d'un poste.
            if (generations.BusyText(s!) is { } busy) return GenerationBusy(busy);
            try { return Results.Ok(await scheduling.RegenerateHourAsync(s!.Id, Utc(hour), null, list ?? 0, lockWait: GenerationJobs.StartLockWait)); }
            catch (GenerationBusyException ex) { return GenerationBusy(ex.Message); }
        }).OnStation(Perm.ProgrammationGenerer);
        // « Régénérer la suite » d'une heure chargee (contrat 1.26) : apercu sans ecriture, puis confirmation. Deux droits : generer (c'est un
        // tirage) et charger les heures (la suite entre dans la playlist d'antenne, comme « Charger une heure »). La playlist est celle de ce serveur : refus
        // ecrit quand un studio la tient (sa playlist est sur son poste). Une confirmation est toujours tracee, refus, conflit et annulation compris.
        st.MapPost("/log/hours/{hour}/regenerate-loaded", async (string code, DateTime hour, LoadedHourRegenerationRequest? req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var rights = await access.ForAsync(user);
            if (LoadedHourRegeneration.Permissions.FirstOrDefault(p => !rights.Can(p, code)) is { } missing) return AccessGate.Refusal(missing, code);
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            bool confirmed = req?.Confirmed == true;
            var hourUtc = GridResolver.FloorHour(Utc(hour));
            LoadedHourRegenerationDto? result = null;
            string? failure = null;
            try
            {
                // La confirmation tire sous le verrou de generation : une generation suivie le tient, refus tout de suite (contrat 1.27) plutot qu'apres 5 s.
                if (confirmed && generations.BusyText(s!) is { } busy)
                {
                    failure = busy;
                    return GenerationBusy(busy);
                }
                var lockNow = await r.Service.Locks.GetAsync(r.StationId, ctx.RequestAborted);
                if (lockNow.IsHeldAt(DateTime.UtcNow) && lockNow.HolderKind == LockHolderKind.Client)
                    result = LoadedHourRegenerationDto.Refused(hourUtc, LogLoader.StudioHoldsTheAir(lockNow.HolderName ?? "?"));
                else if (r.RegenerateLoadedHour is null)
                    result = LoadedHourRegenerationDto.Refused(hourUtc, "chargement automatique désactivé sur ce serveur (--no-autoload) : la playlist n'y vient pas du log");
                else
                    result = await r.RegenerateLoadedHour(hourUtc, confirmed, req?.PreviewToken, user.UserName(), Remote(ctx), ctx.RequestAborted);
                return Results.Ok(result);
            }
            catch (GenerationBusyException ex)
            {
                failure = ex.Message;
                return GenerationBusy(ex.Message);
            }
            catch (Exception ex)
            {
                failure = ex is OperationCanceledException ? "demande abandonnée par le poste avant le remplacement" : ex.Message;
                throw;
            }
            finally
            {
                // L'apercu n'ecrit rien et ne se trace pas ; une confirmation se trace toujours, meme si le poste a ferme entre-temps.
                if (confirmed)
                    await audit.LogAsync(user.UserName(), "log.regenerate-loaded", s!.Id, result is { Applied: true } done
                        ? $"{hourUtc:u} : suite de {done.FromUtc:HH:mm:ss} à {(done.UntilUtc is { } u ? u.ToString("HH:mm:ss", CultureInfo.InvariantCulture) : "la fin de l'heure")} UTC, {done.Added.Count} tirée(s), {done.Replaced.Count} remplacée(s), {done.Kept.Count} gardée(s)"
                        : $"{hourUtc:u} : {result?.Refusal ?? failure ?? "refusée"}", Remote(ctx), result?.Applied == true, CancellationToken.None);
            }
        }).InHandler("programmation.generer et antenne.heures sur la station : la suite tirée entre dans la playlist d'antenne", LoadedHourRegeneration.Permissions.ToArray());
        // « Recharger l'heure » (contrat 1.35, complement ADR-0011 du 2026-11-17) : apercu sans ecriture, puis confirmation. La playlist
        // d'antenne de l'heure est rapprochee de son log modifie depuis le chargement (droit antenne.heures, comme « Charger une heure ») ; refus ecrit quand un
        // studio tient l'antenne. Une confirmation est toujours tracee (log.reload), refus et coupure compris ; l'audit nomme les spots retires et leur campagne.
        st.MapPost("/log/hours/{hour}/reload", async (string code, DateTime hour, LoadedHourReloadRequest? req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            bool confirmed = req?.Confirmed == true;
            var hourUtc = GridResolver.FloorHour(Utc(hour));
            LoadedHourReloadDto? result = null;
            string? failure = null;
            IReadOnlyList<PlaylistEntry> before = Array.Empty<PlaylistEntry>();
            try
            {
                var lockNow = await r.Service.Locks.GetAsync(r.StationId, ctx.RequestAborted);
                if (lockNow.IsHeldAt(DateTime.UtcNow) && lockNow.HolderKind == LockHolderKind.Client)
                    result = LoadedHourReloadDto.Refused(hourUtc, $"l'antenne est tenue par le studio « {lockNow.HolderName ?? "?"} » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la recharger. Rendez l'antenne au serveur, puis rechargez.");
                else if (r.ReloadLoadedHour is null)
                    result = LoadedHourReloadDto.Refused(hourUtc, "chargement automatique désactivé sur ce serveur (--no-autoload) : la playlist n'y vient pas du log");
                else
                {
                    if (confirmed) before = LivePlaylist(code) ?? Array.Empty<PlaylistEntry>();
                    result = await r.ReloadLoadedHour(hourUtc, confirmed, req?.PreviewToken, req?.KeepManual ?? true, user.UserName(), Remote(ctx), ctx.RequestAborted);
                }
                return Results.Ok(result);
            }
            catch (Exception ex)
            {
                failure = ex is OperationCanceledException ? "demande abandonnée par le poste avant le rechargement" : ex.Message;
                throw;
            }
            finally
            {
                // L'apercu n'ecrit rien et ne se trace pas ; une confirmation se trace toujours, meme si le poste a ferme entre-temps.
                if (confirmed)
                {
                    string details;
                    if (result is { Applied: true } done)
                    {
                        var gone = done.Removed.Select(l => before.FirstOrDefault(e => e.Id == l.PlaylistEntryId) is { } e ? AirAudit.Line(e) : $"« {MediaDeleteRules.Label(l.Artist, l.Title)} »").ToList();
                        details = $"{hourUtc:u} : {done.Added.Count} entré(s), {done.Removed.Count} sorti(s), {done.Moved.Count} déplacé(s), {done.Retimed.Count} heure(s) imposée(s) changée(s), "
                            + $"{done.TooLate.Count} trop tardif(s), {done.Kept.Count} gardé(s)" + (gone.Count == 0 ? "" : " ; sortis : " + string.Join(", ", gone))
                            + (done.Message is { Length: > 0 } m ? $" ; {m}" : "");
                    }
                    else details = $"{hourUtc:u} : {result?.Refusal ?? failure ?? "refusé"}";
                    await audit.LogAsync(user.UserName(), "log.reload", s!.Id, details.Length > 4000 ? details[..4000] : details, Remote(ctx), result?.Applied == true, CancellationToken.None);
                }
            }
        }).OnStation(Perm.AntenneHeures);
        st.MapGet("/log/hours/{hour}/export", async (string code, DateTime hour, string? format, int? list, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try
            {
                string fmt = format ?? "xml";
                string body = await scheduling.ExportHourAsync(s!.Id, Utc(hour), fmt, list ?? 0);
                return Results.Text(body, fmt.Equals("m3u", StringComparison.OrdinalIgnoreCase) ? "audio/x-mpegurl" : "application/xml", Encoding.UTF8);
            }
            catch (ArgumentException ex) { return Error(404, "heure introuvable", ex.Message); }
        }).OnStation(Perm.ProgrammationVoir);
        st.MapPost("/log/hours/{hour}/import", async (string code, DateTime hour, int? list, HttpRequest request, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            using var reader = new StreamReader(request.Body);
            string content = await reader.ReadToEndAsync();
            try
            {
                var dto = await scheduling.ImportHourAsync(s!.Id, Utc(hour), content, list ?? 0, editedBy: user.UserName());
                await audit.LogAsync(user.UserName(), "log.import", s.Id, $"liste {list ?? 0} {hour:u} : {dto.Entries.Count} ligne(s)", Remote(ctx));
                return Results.Ok(dto);
            }
            catch (Exception ex) when (ex is ArgumentException or FormatException or System.Xml.XmlException) { return Error(400, "import refusé", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "heure verrouillée", ex.Message); }
        }).OnStation(Perm.ProgrammationLog);
        st.MapGet("/log/lists", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetListsAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/log/lists", async (string code, LogListDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => scheduling.SaveListAsync(dto with { StationId = s!.Id })); }).OnStation(Perm.ProgrammationLog);
        st.MapDelete("/log/lists/{id:int}", async (string code, int id, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => scheduling.DeleteListAsync(s!.Id, id)); }).OnStation(Perm.ProgrammationLog);
        // Log d'une heure deja chargee (contrat 1.35) : ces routes, et elles seules, le modifient ; une ligne deja passee ou a l'antenne
        // (etat lu dans la playlist de ce serveur) ne se modifie plus. La playlist d'antenne ne change pas : « Recharger l'heure » l'y applique.
        SchedulingService.LoadedHourEdit LoadedEdit(string code) => new(LivePlaylist(code), DateTime.UtcNow);
        // Audit des heures (ADR-0031) : chaque edition porte l'utilisateur et le poste (adresse) qui l'a faite.
        st.MapPost("/log/entries/{id:long}/replace", async (string code, long id, ReplaceRequest? req, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            return await Try(() => scheduling.ReplaceEntryAsync(s!.Id, id, req?.MediaItemId, editedBy: user.UserName(), editedFrom: Remote(ctx), loaded: LoadedEdit(code)));
        }).OnStation(Perm.ProgrammationLog);
        st.MapDelete("/log/entries/{id:long}", async (string code, long id, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            return await Try(() => scheduling.RemoveEntryAsync(s!.Id, id, editedBy: user.UserName(), editedFrom: Remote(ctx), loaded: LoadedEdit(code)));
        }).OnStation(Perm.ProgrammationLog);
        st.MapPost("/log/entries/{id:long}/move", async (string code, long id, MoveRequest req, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            return await Try(() => scheduling.MoveEntryAsync(s!.Id, id, req.Position, editedBy: user.UserName(), editedFrom: Remote(ctx), loaded: LoadedEdit(code)));
        }).OnStation(Perm.ProgrammationLog);
        st.MapPost("/log/hours/{hour}/entries", async (string code, DateTime hour, InsertRequest req, int? list, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            return await Try(() => scheduling.InsertEntryAsync(s!.Id, Utc(hour), req.Position, req.MediaItemId, list ?? 0, editedBy: user.UserName(), editedFrom: Remote(ctx), loaded: LoadedEdit(code)));
        }).OnStation(Perm.ProgrammationLog);
        // Heure libre (contrat 1.29, complement ADR-0011 du 2026-11-11) : une heure planifiee de la liste principale passe en entier,
        // l'heure suivante reprend calee sur l'heure a sa fin. 409 si elle est chargee ou passee. Audit log.hour.free, refus compris.
        st.MapPut("/log/hours/{hour}/free", async (string code, DateTime hour, FreeHourRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var hourUtc = GridResolver.FloorHour(Utc(hour));
            string what = req.IsFree ? "heure libre" : "heure ordinaire";
            try
            {
                var dto = await scheduling.SetHourFreeAsync(s!.Id, hourUtc, req.IsFree, DateTime.UtcNow, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "log.hour.free", s.Id, $"{hourUtc:u} : {what}", Remote(ctx), true, CancellationToken.None);
                return Results.Ok(dto);
            }
            catch (LoadedHourFreeException) when (Runtime(code) is { SetLoadedHourFree: { } loaded })
            {
                // Heure deja chargee (contrat 1.31) : la station qui tient la playlist applique la regle a ses lignes en attente, tant qu'elle n'a pas commence.
                var done = await loaded(hourUtc, req.IsFree, user.UserName(), Remote(ctx), ctx.RequestAborted);
                if (!done.Ok)
                {
                    await audit.LogAsync(user.UserName(), "log.hour.free", s!.Id, $"{hourUtc:u} (chargée) : {what} refusée : {done.Refusal}", Remote(ctx), false, CancellationToken.None);
                    string why = done.Refusal ?? "refusé";
                    return Error(409, "opération refusée", char.ToUpperInvariant(why[0]) + why[1..]);
                }
                await audit.LogAsync(user.UserName(), "log.hour.free", s!.Id, $"{hourUtc:u} (chargée) : {what}, {done.Retimed} heure(s) imposée(s) retirée(s) dans la playlist", Remote(ctx), true, CancellationToken.None);
                return Results.Ok(await scheduling.GetHourAsync(s.Id, hourUtc, LogListDto.MainId, CancellationToken.None));
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
            {
                await audit.LogAsync(user.UserName(), "log.hour.free", s!.Id, $"{hourUtc:u} : {what} refusée : {ex.Message}", Remote(ctx), false, CancellationToken.None);
                return ex is ArgumentException ? Error(400, "requête invalide", ex.Message) : Error(409, "opération refusée", ex.Message);
            }
        }).OnStation(Perm.ProgrammationLog);
        // Retirer un ecran d'une heure planifiee, libre ou non (contrat 1.29) : l'heure de l'ecran est videe dans sa liste, son evenement n'insere plus
        // rien et ses copies quittent l'heure principale (rendue a jour). 409 si l'heure principale est chargee ou l'ecran deja passe. Audit
        // log.screen.remove avec les spots retires.
        st.MapDelete("/log/hours/{hour}/screens/{id:int}", async (string code, DateTime hour, int id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var hourUtc = GridResolver.FloorHour(Utc(hour));
            try
            {
                var done = await scheduling.RemoveScreenFromHourAsync(s!.Id, hourUtc, id, DateTime.UtcNow, user.UserName(), Remote(ctx), ctx.RequestAborted);
                string lines = done.Removed.Count == 0 ? "déjà vide" : $"{done.Removed.Count} ligne(s) retirée(s) : {string.Join(", ", done.Removed.Select(r => $"« {r} »"))}";
                await audit.LogAsync(user.UserName(), "log.screen.remove", s.Id, $"{hourUtc:u} : écran « {done.ScreenName} » (liste {id}), {lines}", Remote(ctx), true, CancellationToken.None);
                return Results.Ok(done.Hour);
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
            {
                await audit.LogAsync(user.UserName(), "log.screen.remove", s!.Id, $"{hourUtc:u} : liste {id} refusé : {ex.Message}", Remote(ctx), false, CancellationToken.None);
                return ex is ArgumentException ? Error(400, "requête invalide", ex.Message) : Error(409, "opération refusée", ex.Message);
            }
        }).OnStation(Perm.ProgrammationLog);
        // Ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17) : retirer une ligne (un spot) d'un ecran integre
        // depuis l'heure principale (entryId = sa copie dans l'heure), ecran et heure ecrits d'un seul tenant. 404 avec corps si la copie n'y est plus
        // (relire l'heure), 409 si l'heure est chargee ou passee ou si l'ecran a change. Audit log.screen.line.remove avec le spot et sa campagne.
        st.MapDelete("/log/hours/{hour}/screens/{listId:int}/entries/{entryId:long}", async (string code, DateTime hour, int listId, long entryId, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var hourUtc = GridResolver.FloorHour(Utc(hour));
            try
            {
                var done = await scheduling.RemoveScreenLineFromHourAsync(s!.Id, hourUtc, listId, entryId, DateTime.UtcNow, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "log.screen.line.remove", s.Id,
                    $"{hourUtc:u} : « {done.Removed} »{(done.Campaign is null ? "" : $" (campagne « {done.Campaign} »)")} retiré de l'écran « {done.ScreenName} » (liste {listId})"
                    + (done.ScreenEmptied ? ", écran vide : retiré de l'heure" : ""), Remote(ctx), true, CancellationToken.None);
                return Results.Ok(done.Hour);
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or KeyNotFoundException)
            {
                await audit.LogAsync(user.UserName(), "log.screen.line.remove", s!.Id, $"{hourUtc:u} : liste {listId}, ligne {entryId} refusé : {ex.Message}", Remote(ctx), false, CancellationToken.None);
                return ex switch
                {
                    ArgumentException => Error(400, "requête invalide", ex.Message),
                    KeyNotFoundException => Error(404, "ligne introuvable", ex.Message),
                    _ => Error(409, "opération refusée", ex.Message),
                };
            }
        }).OnStation(Perm.ProgrammationLog);
        // Deplacer un ecran integre entier dans son heure, habillage compris (contrat 1.34) : son heure fixe reste au meme instant. 404 si l'ecran n'est plus
        // dans l'heure, 409 si l'heure est chargee, passee, ou a change depuis ExpectedVersion. Audit log.screen.move.
        st.MapPost("/log/hours/{hour}/screens/{listId:int}/move", async (string code, DateTime hour, int listId, ScreenMoveRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var hourUtc = GridResolver.FloorHour(Utc(hour));
            try
            {
                var dto = await scheduling.MoveScreenInHourAsync(s!.Id, hourUtc, listId, req.Position, req.ExpectedVersion, DateTime.UtcNow, user.UserName(), Remote(ctx), ctx.RequestAborted, req.Timing);
                var first = dto.Entries.FirstOrDefault(e => e.ScreenListId == listId);
                await audit.LogAsync(user.UserName(), "log.screen.move", s.Id,
                    $"{hourUtc:u} : écran « {first?.ScreenName} » (liste {listId}) déplacé en position {(first?.Position ?? -1) + 1}", Remote(ctx), true, CancellationToken.None);
                return Results.Ok(dto);
            }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or KeyNotFoundException)
            {
                await audit.LogAsync(user.UserName(), "log.screen.move", s!.Id, $"{hourUtc:u} : liste {listId} refusé : {ex.Message}", Remote(ctx), false, CancellationToken.None);
                return ex switch
                {
                    ArgumentException => Error(400, "requête invalide", ex.Message),
                    KeyNotFoundException => Error(404, "écran introuvable", ex.Message),
                    ScreenMoveCutException => Results.Json(new ApiErrorDto("choix demandé", ex.Message, Code: ApiErrorCodes.ScreenMoveCut), statusCode: 409),
                    _ => Error(409, "opération refusée", ex.Message),
                };
            }
        }).OnStation(Perm.ProgrammationLog);
        // Apercu du deplacement (contrat 1.34) : place finale, heure fixe, ligne heritiere, coupure ; rien n'est ecrit.
        st.MapPost("/log/hours/{hour}/screens/{listId:int}/move/preview", async (string code, DateTime hour, int listId, ScreenMoveRequest req, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try { return Results.Ok(await scheduling.PreviewScreenMoveAsync(s!.Id, GridResolver.FloorHour(Utc(hour)), listId, req.Position, DateTime.UtcNow)); }
            catch (ArgumentException ex) { return Error(400, "requête invalide", ex.Message); }
            catch (KeyNotFoundException ex) { return Error(404, "écran introuvable", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "opération refusée", ex.Message); }
        }).OnStation(Perm.ProgrammationLog);

        // Retrait groupe (contrat 1.32, complement ADR-0011 du 2026-11-17) : les lignes choisies, une ecriture par heure touchee,
        // chaque ligne jugee seule (LogBulkRemoval) ; 200 avec les retirees et les gardees (raison), 400 demande vide ou trop grande. Une ligne
        // d'audit log.entries.remove pour toute la demande.
        st.MapPost("/log/entries/remove", async (string code, LogEntriesRemovalRequest? req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try
            {
                var done = await scheduling.RemoveEntriesAsync(s!.Id, req?.EntryIds ?? Array.Empty<long>(), DateTime.UtcNow, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "log.entries.remove", s.Id, BulkRemovalAudit(done), Remote(ctx), done.Removed.Count > 0, CancellationToken.None);
                return Results.Ok(done);
            }
            catch (ArgumentException ex)
            {
                await audit.LogAsync(user.UserName(), "log.entries.remove", s!.Id, $"refusé : {ex.Message}", Remote(ctx), false, CancellationToken.None);
                return Error(400, "requête invalide", ex.Message);
            }
            catch (Exception ex)
            {
                // Le service classe les pannes heure par heure ; ici seulement une panne avant toute ecriture (lecture des lignes) ou une demande abandonnee.
                await audit.LogAsync(user.UserName(), "log.entries.remove", s!.Id, $"échec avant toute écriture : {ex.Message}", Remote(ctx), false, CancellationToken.None);
                throw;
            }
        }).OnStation(Perm.ProgrammationLog);

        // --- programmation : referentiel ---
        st.MapGet("/clocks", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetClocksAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        // Creneaux Condition (contrat 1.30) : le contrat annonce par le poste suit l'enregistrement ; en dessous de 1.30, une horloge qui en contient un n'est pas ecrasee (409).
        st.MapPut("/clocks", async (string code, ClockDto dto, ClaimsPrincipal user, HttpContext ctx) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            string announced = ctx.Request.Headers["X-Radio-Contract"].FirstOrDefault() ?? ctx.Request.Query["contract"].FirstOrDefault() ?? "";
            return await Try(() => scheduling.SaveClockAsync(dto with { StationId = s!.Id }, callerContract: announced));
        }).OnStation(Perm.ProgrammationHorloges);
        st.MapDelete("/clocks/{id:int}", async (string code, int id, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.DeleteClockAsync(s!.Id, id)); }).OnStation(Perm.ProgrammationHorloges);
        st.MapGet("/templates", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetTemplatesAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/templates", async (string code, MusicTemplateDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => scheduling.SaveTemplateAsync(dto with { StationId = s!.Id })); }).OnStation(Perm.ProgrammationHorloges);
        // Contrat 1.28 : suppression d'une sequence qui ne sert plus, memes droits que son enregistrement ; la regle et ses phrases
        // sont celles de SchedulingService.DeleteTemplateAsync (aussi rendues par GET S/templates : DeleteBlockers).
        st.MapDelete("/templates/{id:int}", async (string code, int id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var seq = (await scheduling.GetTemplatesAsync(s!.Id, ctx.RequestAborted)).FirstOrDefault(t => t.Id == id);
            if (seq is null) return Error(404, "séquence inconnue", $"n° {id} n'est pas une séquence de {code}");
            IResult result;
            bool alreadyGone = false;
            try
            {
                // Faux alors qu'elle venait d'etre lue : une autre demande l'a supprimee juste avant (double clic, deux postes).
                alreadyGone = !await scheduling.DeleteTemplateAsync(s.Id, id, ctx.RequestAborted);
                result = alreadyGone
                    ? Error(404, "séquence inconnue", $"La séquence {seq.Code} a déjà été supprimée.")
                    : Results.Ok(seq with { DeleteBlockers = Array.Empty<string>() });
            }
            catch (InvalidOperationException ex)
            {
                result = Error(409, "opération refusée", ex.Message);
            }
            // Le perdant d'un double clic n'est pas un echec : la sequence est partie, l'audit le dit.
            await audit.LogAsync(user.UserName(), "sequence.delete", s.Id, $"{seq.Code} « {seq.Name} » par l'API" + (alreadyGone ? " : déjà supprimée par une autre demande" : ""),
                Remote(ctx), alreadyGone || Succeeded(result));
            return result;
        }).OnStation(Perm.ProgrammationHorloges);
        st.MapGet("/grid", async (string code, int? list, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetGridAsync(s!.Id, list)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPost("/grid/copy-day", async (string code, CopyDayRequest req, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(async () => { await scheduling.CopyDayAsync(s!.Id, req.FromDay, req.ToDay, req.LogListId); return true; }); }).OnStation(Perm.ProgrammationGrille);
        st.MapPut("/grid", async (string code, List<GridAssignmentDto> cells, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(async () => { await scheduling.SetGridAsync(s!.Id, cells); return true; }); }).OnStation(Perm.ProgrammationGrille);
        st.MapGet("/grid/exceptions", async (string code, int? list, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetExceptionsAsync(s!.Id, null, list)); }).OnStation(Perm.ProgrammationVoir);
        st.MapDelete("/grid/exceptions/{id:int}", async (string code, int id, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.DeleteExceptionAsync(s!.Id, id)); }).OnStation(Perm.ProgrammationGrille);
        st.MapPost("/grid/exceptions", async (string code, GridExceptionDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => scheduling.AddExceptionAsync(s!.Id, dto)); }).OnStation(Perm.ProgrammationGrille);
        st.MapGet("/rules/categories", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetCategoryRulesAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/rules/categories", async (string code, CategoryRuleDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(async () => { await scheduling.SaveCategoryRuleAsync(dto); return Results.Ok(true); }); }).OnStation(Perm.ProgrammationRegles);
        st.MapGet("/campaigns", async (string code, bool? all, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetCampaignsAsync(s!.Id, all ?? false)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/campaigns", async (string code, AdCampaignDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => scheduling.SaveCampaignAsync(dto with { StationId = s!.Id })); }).OnStation(Perm.ProgrammationCampagnes);
        st.MapDelete("/campaigns/{id:int}", async (string code, int id, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.DeleteCampaignAsync(s!.Id, id)); }).OnStation(Perm.ProgrammationCampagnes);
        st.MapGet("/campaigns/{id:int}/report", async (string code, int id, DateTime from, DateTime to, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => scheduling.CampaignReportAsync(s!.Id, id, Utc(from), Utc(to))); }).OnStation(Perm.ProgrammationVoir);
        st.MapGet("/rules", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await scheduling.GetRulesAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/rules", async (string code, RotationRulesDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; await scheduling.SaveRulesAsync(s!.Id, dto); return Results.NoContent(); }).OnStation(Perm.ProgrammationRegles);

        // --- evenements et actions ---
        st.MapGet("/events", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await events.GetEventsAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/events", async (string code, EventDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => events.SaveEventAsync(dto with { StationId = s!.Id }, user.UserName())); }).OnStation(Perm.ProgrammationEvenements);
        st.MapDelete("/events/{name}", async (string code, string name, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await events.DeleteEventAsync(s!.Id, name)); }).OnStation(Perm.ProgrammationEvenements);
        st.MapGet("/bindings", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await events.GetBindingsAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/bindings", async (string code, TriggerBindingDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => events.SaveBindingAsync(dto with { StationId = s!.Id })); }).OnStation(Perm.ProgrammationEvenements);
        st.MapDelete("/bindings/{id:long}", async (string code, long id, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await events.DeleteBindingAsync(s!.Id, id)); }).OnStation(Perm.ProgrammationEvenements);
        st.MapGet("/actionlists", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await events.GetListsAsync(s!.Id)); }).OnStation(Perm.ProgrammationVoir);
        st.MapPut("/actionlists", async (string code, ActionListDto dto, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; return await Try(() => events.SaveListAsync(dto with { StationId = s!.Id })); }).OnStation(Perm.ProgrammationEvenements);
        st.MapDelete("/actionlists/{name}", async (string code, string name, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await events.DeleteListAsync(s!.Id, name)); }).OnStation(Perm.ProgrammationEvenements);
        st.MapGet("/events/export", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Content(await events.ExportXmlAsync(s!.Id), "application/xml"); }).OnStation(Perm.ProgrammationEvenements);
        st.MapPost("/events/import", async (string code, HttpRequest request, bool? replace, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            using var reader = new StreamReader(request.Body);
            string xml = await reader.ReadToEndAsync();
            var result = await Try(async () => { var (e, b, l) = await events.ImportXmlAsync(s!.Id, xml, replace ?? false); return new { events = e, bindings = b, lists = l }; });
            await audit.LogAsync(user.UserName(), "events.import", s!.Id, $"replace={replace ?? false}", Remote(ctx));
            return result;
        }).OnStation(Perm.ProgrammationEvenements);

        // --- encodeurs et now-playing ---
        // Mot de passe source en ecriture seule (contrat 1.7) : jamais renvoye ; un PUT avec un mot de passe vide garde celui enregistre.
        st.MapGet("/encoders", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok((await encoders.GetAsync(s!.Id)).Select(p => p with { Password = "" }).ToList()); }).OnStation(Perm.DiffusionVoir);
        st.MapPut("/encoders", async (string code, EncoderProfileDto dto, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (string.IsNullOrEmpty(dto.Password))
            {
                var previous = (await encoders.GetAsync(s!.Id)).FirstOrDefault(p => dto.Id > 0 ? p.Id == dto.Id : p.Name == dto.Name);
                if (previous is not null) dto = dto with { Password = previous.Password };
            }
            var r = await Try(async () => (await encoders.SaveAsync(dto with { StationId = s!.Id })) with { Password = "" });
            await audit.LogAsync(user.UserName(), "encoder.save", s!.Id, dto.Name, Remote(ctx), Succeeded(r));
            if (Succeeded(r) && Runtime(code) is { Encoders: { } runner }) await runner.ReloadAsync();
            return r;
        }).OnStation(Perm.DiffusionEncodeurs);
        st.MapDelete("/encoders/{name}", async (string code, string name, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await encoders.DeleteAsync(s!.Id, name)); }).OnStation(Perm.DiffusionEncodeurs);
        st.MapGet("/nowplaying", async (string code, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await encoders.GetNowPlayingAsync(s!.Id, s.Code)); }).OnStation(Perm.DiffusionVoir);
        st.MapPut("/nowplaying", async (string code, NowPlayingOptions options, ClaimsPrincipal user) => { var (s, err) = await Guard(code); if (err is not null) return err; await encoders.SaveNowPlayingAsync(s!.Id, options); return Results.NoContent(); }).OnStation(Perm.DiffusionEncodeurs);

        // --- sorties de diffusion (Icecast / SHOUTcast) vues du poste (ADR-0041, contrat 1.7) ---
        // Mot de passe en ecriture seule ; chaque changement s'applique tout de suite en ne redemarrant que la sortie concernee (jamais l'antenne).
        IReadOnlyList<EncoderStatusDto> OutputStatuses(string code) => Runtime(code)?.Encoders?.Statuses ?? (IReadOnlyList<EncoderStatusDto>)Array.Empty<EncoderStatusDto>();
        st.MapGet("/outputs", async (string code, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var statuses = OutputStatuses(code);
            return Results.Ok((await encoders.GetAsync(s!.Id)).Select(p => EncoderProfileService.ToOutput(p, statuses.FirstOrDefault(x => x.Name == p.Name))).ToList());
        }).OnStation(Perm.DiffusionSorties);
        st.MapPut("/outputs", async (string code, BroadcastOutputUpsertDto dto, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            EncoderProfileDto? before = dto.Id > 0 ? await encoders.GetByIdAsync(s!.Id, dto.Id) : null;
            EncoderProfileDto? saved = null;
            var r = await Try(async () => { saved = await encoders.SaveOutputAsync(s!.Id, dto); return true; });
            await audit.LogAsync(user.UserName(), "output.save", s!.Id, AdminOperations.OutputAuditText(dto, before is null), Remote(ctx), Succeeded(r));
            if (saved is null) return r;
            if (Runtime(code) is { Encoders: { } runner }) await runner.ReloadAsync();
            return Results.Ok(EncoderProfileService.ToOutput(saved, OutputStatuses(code).FirstOrDefault(x => x.Name == saved.Name)));
        }).OnStation(Perm.DiffusionSorties);
        st.MapDelete("/outputs/{id:long}", async (string code, long id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var removed = await encoders.DeleteByIdAsync(s!.Id, id);
            await audit.LogAsync(user.UserName(), "output.delete", s.Id, removed is null ? $"#{id} inconnue" : $"{removed.Name} ({removed.Host}:{removed.Port}{removed.Mount})", Remote(ctx), removed is not null);
            if (removed is null) return Error(404, "sortie introuvable", "actualisez la liste");
            if (Runtime(code) is { Encoders: { } runner }) await runner.ReloadAsync();
            return Results.Ok(true);
        }).OnStation(Perm.DiffusionSorties);
        st.MapPost("/outputs/test", async (string code, BroadcastOutputUpsertDto dto, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            // Une sortie qui diffuse deja occupe son point de montage : le serveur refuserait une seconde source, le test le dit sans essayer.
            var (result, details) = await AdminOperations.TestOutputAsync(encoders, s!.Id, dto, OutputStatuses(code), ctx.RequestAborted);
            await audit.LogAsync(user.UserName(), "output.test", s.Id, details, Remote(ctx), result.Success);
            return Results.Ok(result);
        }).OnStation(Perm.DiffusionSorties);

        // --- Stereo Tool integre (ADR-0041, contrat 1.7) ---
        StereoToolStatusDto NoStereoTool() => new(false, ProcessingState.Off, "DÉSACTIVÉ", "Traitement intégré indisponible sur ce serveur (encodeurs désactivés).", false, false, false, null, null, false,
            null, 0, null, 0, null, null, null, false, null, null, "Licence non enregistrée (Stereo Tool ajoute son annonce)");
        IResult NoProcessing() => Error(409, "traitement intégré indisponible", "ce serveur tourne sans encodeurs (--no-encoders) : rien à traiter");
        st.MapGet("/stereotool", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            return Results.Ok(r.StereoTool?.Status ?? NoStereoTool());
        }).OnStation(Perm.TraitementVoir);
        st.MapPost("/stereotool/bypass", async (string code, StereoToolBypassRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is not { } stt) return NoProcessing();
            await stt.SetBypassAsync(req.Bypass, ctx.RequestAborted);
            await audit.LogAsync(user.UserName(), "stereotool.bypass", s!.Id, AdminOperations.BypassAuditText(req.Bypass), Remote(ctx));
            return Results.Ok(stt.Status);
        }).OnStation(Perm.TraitementBypass);
        st.MapGet("/stereotool/sts", async (string code, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is not { } stt) return NoProcessing();
            if (stt.Store.Active() is not { } sts || stt.Store.ActiveFilePath is not { } path || !File.Exists(path)) return Error(404, "aucun preset", "aucun fichier STS n'a encore été envoyé au serveur");
            await audit.LogAsync(user.UserName(), "stereotool.sts.download", s!.Id, $"{sts.Name} ({sts.SizeBytes} octets)", Remote(ctx));
            return Results.File(path, "application/octet-stream", sts.Name);
        }).OnStation(Perm.TraitementRegler);
        st.MapGet("/stereotool/sts/history", async (string code, ClaimsPrincipal user) =>
        {
            var (_, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            return r.StereoTool is { } stt ? Results.Ok(stt.Store.History()) : NoProcessing();
        }).OnStation(Perm.TraitementRegler);
        st.MapPost("/stereotool/sts", async (string code, string? fileName, long? length, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is not { } stt) return NoProcessing();
            string name = StereoToolStore.SafeName(fileName);
            try
            {
                var result = await stt.UploadStsAsync(ctx.Request.Body, name, length ?? ctx.Request.ContentLength, user.UserName(), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "stereotool.sts.upload", s!.Id, AdminOperations.StsAuditText(result), Remote(ctx));
                return Results.Ok(result);
            }
            catch (ArgumentException ex)
            {
                await audit.LogAsync(user.UserName(), "stereotool.sts.upload", s!.Id, $"{name} : {ex.Message}", Remote(ctx), false);
                return Error(400, "preset refusé", ex.Message);
            }
        }).OnStation(Perm.TraitementRegler);
        st.MapPost("/stereotool/sts/activate", async (string code, string file, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is not { } stt) return NoProcessing();
            var res = await Try(() => stt.ActivateStsAsync(file, ctx.RequestAborted));
            await audit.LogAsync(user.UserName(), "stereotool.sts.activate", s!.Id, file, Remote(ctx), Succeeded(res));
            return res;
        }).OnStation(Perm.TraitementRegler);
        st.MapPut("/stereotool/licence", async (string code, StereoToolLicenceRequest req, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is not { } stt) return NoProcessing();
            if (StereoToolStore.LicenceError(req.Key) is { } invalid)
            {
                await audit.LogAsync(user.UserName(), "stereotool.licence", s!.Id, "clé refusée (forme)", Remote(ctx), false);
                return Error(400, "clé refusée", invalid);
            }
            await stt.SetLicenceAsync(req.Key, ctx.RequestAborted);
            // La cle n'apparait jamais : ni dans la reponse, ni dans l'audit, ni dans le journal (seulement sa fin).
            await audit.LogAsync(user.UserName(), "stereotool.licence", s!.Id, AdminOperations.LicenceAuditText(req.Key), Remote(ctx));
            return Results.Ok(stt.Status);
        }).OnStation(Perm.TraitementLicence);
        st.MapDelete("/stereotool/licence", async (string code, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is not { } stt) return NoProcessing();
            bool removed = await stt.ClearLicenceAsync(ctx.RequestAborted);
            await audit.LogAsync(user.UserName(), "stereotool.licence", s!.Id, removed ? "licence retirée" : "aucune licence à retirer", Remote(ctx));
            return Results.Ok(stt.Status);
        }).OnStation(Perm.TraitementLicence);
        st.MapPost("/stereotool/ui-ticket", async (string code, ClaimsPrincipal user, StereoToolUiProxy proxy) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (Runtime(code) is not { } r) return await NotHostedAsync(code);
            if (r.StereoTool is null && r.StereoToolUiPort is null) return NoProcessing();
            return Results.Ok(proxy.IssueTicket(user.UserName(), s!.Code, user.UserId()));
        }).OnStation(Perm.TraitementRegler);
        // Mandataire de l'interface web : hors du groupe authentifie (le navigateur integre n'a pas de jeton) ; ticket puis cookie, voir StereoToolUiProxy.
        app.Map("/api/stations/{code}/ui/stereotool/{**path}", async (string code, HttpContext ctx, StereoToolUiProxy proxy, AuditService audit) =>
        {
            if (Runtime(code) is not { } r) { ctx.Response.StatusCode = 404; return; }
            var st2 = await StationAsync(code);
            int? port = r.StereoToolUiPort is { } f ? f() : r.StereoTool?.UiPort;
            string state = r.StereoTool?.Status is { } status ? $"traitement : {status.StateLabel}" : "traitement intégré indisponible";
            // Le droit est relu a chaque requete : la fenetre deja ouverte se ferme en une minute au plus quand il est retire.
            await proxy.HandleAsync(ctx, code, port, state, (who, what) => audit.LogAsync(who, "stereotool.ui", st2?.Id, what, Remote(ctx)), log, async userId => (await access.ForAsync(userId, ctx.RequestAborted)).Can(Perm.TraitementRegler, code));
        }).OwnCredential("ticket à usage unique puis cookie de session propre à ce mandataire, droit relu à chaque requête");

        // --- voice tracks : upload multipart (meta = RegisterVoiceTrackRequest JSON, file = WAV) ---
        st.MapPost("/voicetracks", async (string code, HttpRequest request, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            if (!request.HasFormContentType) return Error(400, "multipart attendu", "champs meta (JSON) et file (WAV)");
            // Un WAV de voix de plusieurs minutes depasse les limites par defaut (30 Mo Kestrel, 128 Mo multipart) : 1 Go.
            const long VoiceTrackLimit = 1L * 1024 * 1024 * 1024;
            var sizeFeature = ctx.Features.Get<Microsoft.AspNetCore.Http.Features.IHttpMaxRequestBodySizeFeature>();
            if (sizeFeature is { IsReadOnly: false }) sizeFeature.MaxRequestBodySize = VoiceTrackLimit;
            var form = await request.ReadFormAsync(new Microsoft.AspNetCore.Http.Features.FormOptions { MultipartBodyLengthLimit = VoiceTrackLimit }, ctx.RequestAborted);
            var file = form.Files.GetFile("file");
            string? meta = form["meta"].FirstOrDefault();
            if (file is null || meta is null) return Error(400, "champs manquants", "meta et file");
            RegisterVoiceTrackRequest? req;
            try { req = System.Text.Json.JsonSerializer.Deserialize<RegisterVoiceTrackRequest>(meta, new System.Text.Json.JsonSerializerOptions(System.Text.Json.JsonSerializerDefaults.Web)); }
            catch (Exception ex) { return Error(400, "meta invalide", ex.Message); }
            if (req is null) return Error(400, "meta invalide");
            req = req with { StationId = s!.Id, RecordedBy = string.IsNullOrWhiteSpace(req.RecordedBy) ? user.DisplayName() : req.RecordedBy };
            // Gardes du direct (complement ADR-0008 du 2026-11-16) : une voix liee a une ligne de la playlist d'antenne n'est pas recalee, elle est
            // refusee (409) devant une ligne qui part, au milieu d'un ecran ou juste devant une heure fixe imminente. Pre-jugee avant
            // l'enregistrement du WAV, rejugee sous le verrou a la pose.
            var air = req.PlaylistEntryIdBefore is not null || req.PlaylistEntryIdAfter is not null ? Runtime(code) : null;
            if (air is not null && AirCommands.VoiceTrackRefusal(air, req.PlaylistEntryIdBefore, req.PlaylistEntryIdAfter) is { } early)
            {
                await audit.LogAsync(user.UserName(), "vt.register", s.Id, $"{req.Title} — refusé : {early}", Remote(ctx), success: false);
                return Error(409, "voice track non posé", early);
            }
            try
            {
                await using var stream = file.OpenReadStream();
                var placed = await voiceTracks.RegisterAndInsertAsync(req, stream, editedBy: user.UserName(), editedFrom: Remote(ctx));
                // Insertion dans la playlist en memoire quand le VT vise une ligne de la playlist de ce serveur : apres elle, ou avant elle (contrat 1.6).
                string? late = null;
                if (req.PlaylistEntryIdBefore is { } before && air is not null)
                    late = AirCommands.InsertAfter(air, before, placed.Track, req.PreviousCues, req.Duck);
                else if (req.PlaylistEntryIdAfter is { } after && air is not null)
                    late = AirCommands.InsertBefore(air, after, placed.Track, req.Duck);
                string what = $"#{placed.Track.MediaItemId} {placed.Track.Title} ({placed.Track.DurationMs} ms)" + (req.LogEntryIdSlot is { } slot ? $" · emplacement {slot}" : "");
                if (late is not null)
                {
                    // L'antenne a avance pendant l'envoi : la voix reste en mediatheque, rien n'est insere.
                    await audit.LogAsync(user.UserName(), "vt.register", s.Id, $"{what} — enregistré, pas posé : {late}", Remote(ctx), success: false);
                    return Error(409, "voice track non posé", $"{late} Il est enregistré dans la médiathèque.");
                }
                await audit.LogAsync(user.UserName(), "vt.register", s.Id, what, Remote(ctx));
                return Results.Ok(placed);
            }
            // Emplacement (contrat 1.13) : heure chargee ou commencee = 409, comme PUT .../voicetrack ; le reste comme avant (400).
            catch (InvalidOperationException ex) when (req.LogEntryIdSlot is not null) { return Error(409, "heure verrouillée", ex.Message); }
            catch (Exception ex) when (ex is ArgumentException or InvalidOperationException) { return Error(400, "voice track refusé", ex.Message); }
        }).DisableAntiforgery().OnStation(Perm.VoixEnregistrer);
        st.MapGet("/voicetracks", async (string code, int? days, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await voiceTracks.ListAsync(s!.Id, DateTime.UtcNow.AddDays(-(days ?? 7)), DateTime.UtcNow.AddDays(1))); }).OnStation(Perm.VoixVoir);
        // Voix posee pendant une ligne d'une heure planifiee (contrat 1.6, complement ADR-0014 du 2026-10-01). Meme droit que le voice
        // tracking qui insere deja dans une heure planifiee (POST /voicetracks) ; heure chargee : 409, la voix se pose alors dans la playlist.
        st.MapPut("/log/entries/{id:long}/overlay", async (string code, long id, VoiceOverlayDto overlay, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try
            {
                var hour = await voiceTracks.SetOverlayAsync(s!.Id, id, overlay, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "log.overlay", s.Id, $"ligne {id} : voice track #{overlay.MediaItemId} à +{overlay.OffsetMs} ms, {overlay.DuckDb:0} dB", Remote(ctx));
                return Results.Ok(hour);
            }
            catch (ArgumentException ex) { return Error(400, "voix refusée", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "heure verrouillée", ex.Message); }
        }).OnStation(Perm.VoixEnregistrer);
        st.MapDelete("/log/entries/{id:long}/overlay", async (string code, long id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try
            {
                var hour = await voiceTracks.SetOverlayAsync(s!.Id, id, null, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "log.overlay.remove", s.Id, $"ligne {id}", Remote(ctx));
                return Results.Ok(hour);
            }
            catch (ArgumentException ex) { return Error(400, "voix refusée", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "heure verrouillée", ex.Message); }
        }).OnStation(Perm.VoixEnregistrer);

        // Voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02). Remplir et vider un emplacement : voix.enregistrer, comme les voix libres ;
        // le reste de l'edition du log (remplacer, retirer, deplacer, inserer, generer) a ses propres droits.
        st.MapGet("/log/voicetracks", async (string code, string? date, int? days, string? from, string? to, ClaimsPrincipal user) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var today = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, GridResolver.FindTimeZone(s!.TimeZone)));
            static DateOnly? Day(string? v) => v is null ? null
                : DateOnly.TryParseExact(v, "yyyy-MM-dd", System.Globalization.CultureInfo.InvariantCulture, System.Globalization.DateTimeStyles.None, out var d) ? d
                : throw new FormatException($"Date « {v} » : format AAAA-MM-JJ attendu.");
            try
            {
                var first = Day(from) ?? Day(date) ?? today;
                int n = days ?? 1;
                if (to is null && (n < 1 || n > VoiceSlotRules.MaxDays)) return Error(400, "période invalide", $"days : 1 à {VoiceSlotRules.MaxDays}.");
                var last = Day(to) ?? first.AddDays(n - 1);
                return Results.Ok(await new VoiceTrackScheduleService(db).GetAsync(s.Id, first, last));
            }
            catch (Exception ex) when (ex is ArgumentException or FormatException) { return Error(400, "période invalide", ex.Message); }
        }).OnStation(Perm.VoixVoir);
        st.MapPut("/log/entries/{id:long}/voicetrack", async (string code, long id, VoiceSlotFillRequest body, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try
            {
                var hour = await voiceTracks.FillSlotAsync(s!.Id, id, body.MediaItemId, body.PreviousCues, body.Duck, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "vt.slot.fill", s.Id, $"emplacement {id} : voice track #{body.MediaItemId}", Remote(ctx));
                return Results.Ok(hour);
            }
            catch (ArgumentException ex) { return Error(400, "voix refusée", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "heure verrouillée", ex.Message); }
        }).OnStation(Perm.VoixEnregistrer);
        st.MapDelete("/log/entries/{id:long}/voicetrack", async (string code, long id, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            try
            {
                var hour = await voiceTracks.ClearSlotAsync(s!.Id, id, user.UserName(), Remote(ctx), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "vt.slot.clear", s.Id, $"emplacement {id}", Remote(ctx));
                return Results.Ok(hour);
            }
            catch (ArgumentException ex) { return Error(400, "voix refusée", ex.Message); }
            catch (InvalidOperationException ex) { return Error(409, "heure verrouillée", ex.Message); }
        }).OnStation(Perm.VoixEnregistrer);

        // --- rapports ---
        st.MapGet("/reports/summary", async (string code, DateTime from, DateTime to, ClaimsPrincipal user) => { var (s, err) = await Guard(code); return err ?? Results.Ok(await reports.SummaryAsync(s!.Id, Utc(from), Utc(to))); }).OnStation(Perm.RapportsVoir);
        st.MapGet("/reports/export", async (string code, DateTime from, DateTime to, string? format, ClaimsPrincipal user, HttpContext ctx, AuditService audit) =>
        {
            var (s, err) = await Guard(code);
            if (err is not null) return err;
            var f = Enum.TryParse<AsRunExportFormat>(format, true, out var pf) ? pf : AsRunExportFormat.Csv;
            string content = await reports.ExportAsync(s!.Id, Utc(from), Utc(to), f, s.Code);
            await audit.LogAsync(user.UserName(), "report.export", s.Id, $"{f} {from:u} -> {to:u}", Remote(ctx));
            var tz = GridResolver.FindTimeZone(s.TimeZone);
            return Results.File(new System.Text.UTF8Encoding(false).GetBytes(content), f == AsRunExportFormat.Xml ? "application/xml" : "text/csv; charset=utf-8",
                ReportService.FileNameFor(s.Code, f, TimeZoneInfo.ConvertTimeFromUtc(Utc(from), tz), TimeZoneInfo.ConvertTimeFromUtc(Utc(to), tz)));
        }).OnStation(Perm.RapportsExporter);

        // ------------------------------------------------------------------ administration
        var admin = app.MapGroup("/api");
        admin.MapGet("/users", async (UserService users) => Results.Ok(await users.ListAsync())).OnServer(Perm.ComptesVoir);
        // Comptes : l'acteur est transmis pour la garde (on n'accorde que ce qu'on detient) et les regles « jamais son propre compte » ; un refus est audite comme tel.
        // Le mot de passe n'apparait jamais dans l'audit ni dans le journal : seul le fait qu'il change est note. Avant, apres, qui : ADR-0059.
        admin.MapPut("/users", async (UserUpsertRequest req, ClaimsPrincipal user, HttpContext ctx, UserService users, AuditService audit) =>
        {
            try
            {
                var change = await users.ChangeAsync(req, user.UserName(), ctx.RequestAborted);
                await audit.LogAsync(user.UserName(), "user.upsert", null, change.Summary, Remote(ctx));
                return Results.Ok(change.User);
            }
            catch (AccountPermissionException ex) { await audit.LogAsync(user.UserName(), "user.upsert", null, AdminOperations.UserAuditText(req) + " : " + ex.Message, Remote(ctx), false); return AccessGate.Refusal(ex.Permission); }
            catch (EscalationException ex) { await audit.LogAsync(user.UserName(), "user.upsert", null, AdminOperations.UserAuditText(req) + " : " + ex.Message, Remote(ctx), false); return Error(403, "droit refusé", ex.Message); }
            catch (ArgumentException ex) { await audit.LogAsync(user.UserName(), "user.upsert", null, AdminOperations.UserAuditText(req) + " : " + ex.Message, Remote(ctx), false); return Error(400, "requête invalide", ex.Message); }
            catch (InvalidOperationException ex) { await audit.LogAsync(user.UserName(), "user.upsert", null, AdminOperations.UserAuditText(req) + " : " + ex.Message, Remote(ctx), false); return Error(409, "opération refusée", ex.Message); }
        }).OnServer(Perm.ComptesCreer, Perm.ComptesModifier, Perm.ComptesDroits, Perm.ComptesSecurite);
        admin.MapDelete("/users/{name}", async (string name, ClaimsPrincipal user, HttpContext ctx, UserService users, AuditService audit) =>
        {
            try
            {
                var r = await Try(() => users.DeleteAsync(name, user.UserName()));
                await audit.LogAsync(user.UserName(), "user.delete", null, name, Remote(ctx), Succeeded(r));
                return r;
            }
            catch (AccountPermissionException ex) { await audit.LogAsync(user.UserName(), "user.delete", null, $"{name} : {ex.Message}", Remote(ctx), false); return AccessGate.Refusal(ex.Permission); }
            catch (EscalationException ex) { await audit.LogAsync(user.UserName(), "user.delete", null, $"{name} : {ex.Message}", Remote(ctx), false); return Error(403, "droit refusé", ex.Message); }
        }).OnServer(Perm.ComptesSupprimer);
        admin.MapGet("/audit", async (DateTime? from, DateTime? to, string? user, int? take, AuditService audit) =>
            Results.Ok(await audit.QueryAsync(Utc(from ?? DateTime.UtcNow.AddDays(-7)), Utc(to ?? DateTime.UtcNow.AddDays(1)), user, take ?? 500))).OnServer(Perm.ServeurJournal);

        // ------------------------------------------------------------------ WebSocket
        app.Map("/ws/stations/{code}", async (string code, HttpContext ctx) =>
        {
            if (!ctx.WebSockets.IsWebSocketRequest) { ctx.Response.StatusCode = 400; return; }
            var auth = await ctx.AuthenticateAsync(TokenAuthenticationHandler.SchemeName);
            if (!auth.Succeeded || auth.Principal is null) { ctx.Response.StatusCode = 401; return; }
            // Refuse a l'ouverture avec le droit manquant, en clair ; ouvert, le droit est revu regulierement (WsHub) : les commandes passent par REST et ont le leur.
            var viewer = auth.Principal;
            if (!await access.AllowsAsync(viewer, Perm.AntenneVoir, code)) { await AccessGate.Refusal(Perm.AntenneVoir, code).ExecuteAsync(ctx); return; }
            // Station dont l'antenne ne tourne pas ici : 404 avec le code station_not_hosted (contrat 1.15), lisible meme sans WebSocket.
            if (hubs.Get(code) is not { } hub)
            {
                if (await StationAsync(code) is null) { await Error(404, "station inconnue", code).ExecuteAsync(ctx); return; }
                await (await NotHostedAsync(code)).ExecuteAsync(ctx);
                return;
            }
            // permessage-deflate (RFC 7692) quand le poste le propose : l'etat complet (playlist de l'heure, JSON tres repetitif) passe a une fraction de sa taille.
            // Pas de risque de type BREACH : aucun secret dans ce flux.
            using var socket = await ctx.WebSockets.AcceptWebSocketAsync(new WebSocketAcceptContext { DangerousEnableCompression = true });
            string viewerName = viewer.UserName();
            await hub.ServeAsync(socket, viewerName, ctx.RequestAborted, new WsAccessWatch(async watchCt =>
            {
                var rights = await access.ForAsync(viewer, watchCt);
                return new WsAccessState(access.Allows(rights, viewerName, Perm.AntenneVoir, code), rights.Fingerprint, new AccessChangedDto(rights.IsEnabled, rights.IsSuperAdmin, rights.Rules));
            }, options.AccessSweepValue));
        }).OwnCredential("jeton porteur lu dans ?access_token=, puis antenne.voir, revu tant que la connexion dure");
    }

    private static DateTime Utc(DateTime d) => d.Kind == DateTimeKind.Utc ? d : d.Kind == DateTimeKind.Local ? d.ToUniversalTime() : DateTime.SpecifyKind(d, DateTimeKind.Utc);

    /// <summary>
    /// Sante du processus : en mode une station, celle de la station (comme avant) ; avec plusieurs stations (ADR-0049), en panne seulement si
    /// toutes celles a l'antenne le sont (le gestionnaire redemarre seule une station en panne), degradee des qu'une ne va pas.
    /// </summary>
    internal static (HealthStatus Status, List<string> Failures) HostedHealth(Hosting.IStationHosting hosting)
    {
        var runtimes = hosting.Runtimes;
        if (hosting.Mode == "single")
        {
            var report = runtimes.FirstOrDefault()?.Health?.Evaluate();
            return (report?.Status ?? HealthStatus.Ok, report is null ? new() : report.Checks.Where(x => x.Status == HealthStatus.Failed).Select(x => x.Name + " : " + x.Message).ToList());
        }
        var reports = runtimes.Select(r => (r.StationCode, Report: r.Health?.Evaluate())).Where(x => x.Report is not null).ToList();
        var failures = reports.SelectMany(x => x.Report!.Checks.Where(c => c.Status == HealthStatus.Failed).Select(c => $"{x.StationCode} {c.Name} : {c.Message}")).ToList();
        if (reports.Count > 0 && reports.All(x => x.Report!.Status == HealthStatus.Failed)) return (HealthStatus.Failed, failures);
        return (reports.Any(x => x.Report!.Status != HealthStatus.Ok) ? HealthStatus.Degraded : HealthStatus.Ok, failures);
    }

    /// <summary>Etat d'hebergement en clair (contrat 1.15, <see cref="StationHostingStates"/>).</summary>
    internal static string StateLabel(string state) => state switch
    {
        StationHostingStates.OnAir => "à l'antenne",
        StationHostingStates.Starting => "démarrage en cours",
        StationHostingStates.Stopping => "arrêt en cours",
        StationHostingStates.Pending => "en attente",
        StationHostingStates.Error => "en erreur",
        _ => "arrêtée",
    };

    /// <summary>Vrai quand le resultat de <see cref="Try{T}"/> est un succes (pas de code d'erreur) : l'audit note le refus sinon.</summary>
    private static bool Succeeded(IResult r) => r is not IStatusCodeHttpResult { StatusCode: >= 400 };

    /// <summary>Execute une operation metier : ArgumentException -> 400, InvalidOperationException -> 409, le reste remonte (500 journalisee par Kestrel).</summary>
    private static async Task<IResult> Try<T>(Func<Task<T>> action)
    {
        try { return Results.Ok(await action()); }
        catch (ArgumentException ex) { return Error(400, "requête invalide", ex.Message); }
        catch (FormatException ex) { return Error(400, "format invalide", ex.Message); }
        catch (InvalidOperationException ex) { return Error(409, "opération refusée", ex.Message); }
    }

    public sealed record ControlRequest(string ClientId, string ClientName, bool Force);
    public sealed record ControlRelease(string ClientId, Guid Token);
    public sealed record CopyDayRequest(int FromDay, int ToDay, int LogListId = 0);
    public sealed record ReplaceRequest(long? MediaItemId);
    public sealed record MoveRequest(int Position);
    public sealed record InsertRequest(int Position, long MediaItemId);
}

/// <summary>
/// Commandes d'antenne appliquees a l'automation du serveur (telecommande). Refusees quand un studio tient l'antenne ; en AUTO, les gestes de
/// transport sont refuses (<see cref="AutoTransportLock"/>).
/// </summary>
internal static class AirCommands
{
    public static async Task<AirCommandResultDto> ApplyAsync(StationRuntime r, AirCommandDto cmd, CancellationToken ct)
    {
        var state = r.Service.GetState();
        // Verrou relu en base (l'arbitre ne le rafraichit qu'une fois par seconde) : un studio qui tient l'antenne garde la main.
        var lockNow = await r.Service.Locks.GetAsync(r.StationId, ct);
        if (lockNow.IsHeldAt(DateTime.UtcNow) && lockNow.HolderKind == LockHolderKind.Client && cmd.Kind is not ("MakeNext" or "Remove" or "Move" or "Insert" or "Recycle" or "SetCues" or "ClearPlayed" or "ClearPending" or "RemoveHour" or "SetOverlay" or "ClearOverlay"))
            return new AirCommandResultDto(false, $"L'antenne est tenue par le studio « {lockNow.HolderName} » : commandes d'antenne refusées depuis la télécommande.", state);
        var engine = r.Service.Engine;
        // Verrou de transport en AUTO (complement ADR-0008 du 2026-10) : l'automation tient l'antenne seule, aucun geste de transport d'un poste
        // (ancienne version comprise) ni d'un appel direct a l'API ne l'interrompt. La securite d'antenne, les heures fixes, le bouche-trou, la
        // reprise du serveur et les listes d'actions appellent le moteur directement : ils ne passent pas par ici.
        if (AutoTransportLock.Blocks(engine.Mode, cmd.Kind)) return new AirCommandResultDto(false, AutoTransportLock.Refusal, state);
        var playlist = r.Service.Store.Playlist;
        string? message = null;
        try
        {
            switch (cmd.Kind)
            {
                case "LoadNextHour":
                {
                    if (r.LoadNextHour is null) return new(false, "chargement automatique désactivé sur ce serveur (--no-autoload)", state);
                    var (ok, text) = await r.LoadNextHour(ct);
                    if (!ok) return new(false, text, state);
                    message = text;
                    break;
                }
                case "ClearPlayed":
                {
                    // Nettoyage de l'historique affiche : lignes jouees / sautees / en erreur ; jamais la ligne a l'antenne ni ce qui reste a venir.
                    int n = playlist.RemovePlayed();
                    message = n == 0 ? "aucun élément joué à retirer" : $"{n} élément(s) joué(s) retiré(s)";
                    break;
                }
                case "LoadHour":
                {
                    if (cmd.HourUtc is not { } hourUtc) return new(false, "heure manquante", state);
                    if (r.LoadHour is null) return new(false, "chargement automatique désactivé sur ce serveur (--no-autoload)", state);
                    var (ok, text) = await r.LoadHour(DateTime.SpecifyKind(hourUtc, DateTimeKind.Utc), cmd.AtCurrentTime == true, ct);
                    if (!ok) return new(false, text, state);
                    message = text;
                    break;
                }
                case "RemoveHour":
                {
                    // Une heure entiere quitte la playlist (contrat 1.17) : ses lignes a venir partent, la ligne a l'antenne va au bout. Geste explicite :
                    // l'heure reste marquee chargee, le chargement automatique ne la ramene pas ; « Charger une heure » la remet.
                    if (cmd.HourUtc is not { } removedHourUtc) return new(false, "heure manquante", state);
                    int n = playlist.RemovePending(e => e.LogHourUtc == DateTime.SpecifyKind(removedHourUtc, DateTimeKind.Utc));
                    if (n == 0) return new(false, "aucune ligne à venir pour cette heure", state);
                    message = $"{n} élément(s) de cette heure retiré(s) ; elle ne reviendra pas d'elle-même";
                    break;
                }
                case "ClearPending":
                {
                    // Vide tout ce qui reste a venir ; l'element en cours finit. En AUTO, l'anti-silence enchaine sur la categorie de secours.
                    // Les heures a venir retirees reviennent a leur heure (H:45) : vider ne perd jamais la programmation de la suite.
                    var hours = playlist.With(l => l.Where(e => e.IsPending && e.LogHourUtc is not null).Select(e => e.LogHourUtc!.Value).Distinct().ToList());
                    int n = playlist.ClearPending();
                    int released = r.ReleaseHours is null || hours.Count == 0 ? 0 : await r.ReleaseHours(hours, ct);
                    string back = released == 0 ? "" : $" ; {(released == 1 ? "l'heure suivante reviendra" : $"les {released} heures suivantes reviendront")} à leur heure";
                    message = n == 0 ? "la playlist ne contenait plus rien à venir"
                        : engine.Mode == PlayoutMode.Auto ? $"{n} élément(s) retiré(s) — playlist vide : la catégorie de secours prendra le relais{back}"
                        : $"{n} élément(s) retiré(s) — playlist vide{back}";
                    break;
                }
                case "PlayNext": engine.PlayNext(); break;
                case "Fade": engine.FadeCurrent(); break;
                case "Stop": engine.StopAll(); break;
                case "StopEntry":
                case "FadeEntry":
                {
                    // Bouton STOP / FADE d'un deck en telecommande : agit sur cette ligne seulement, et seulement si elle est a l'antenne.
                    long entryId = cmd.EntryId ?? -1;
                    if (!playlist.With(l => l.Any(e => e.Id == entryId && e.Status == EntryStatus.Playing))) return new(false, "cet élément n'est pas à l'antenne", state);
                    if (cmd.Kind == "StopEntry") engine.StopEntry(entryId); else engine.FadeEntry(entryId);
                    break;
                }
                case "Pause": engine.Pause(); break;
                case "Unpause": engine.ResumePaused(); break;
                case "SkipNext":
                {
                    // Sauter le suivant = le retirer de l'antenne : meme garde que le retrait (complement ADR-0008 du 2026-11-15).
                    var skipped = playlist.With(l => l.FirstOrDefault(e => e.IsPending)?.Id);
                    if (skipped is { } skippedId && PlaylistEditRules.Refusal(playlist.Snapshot(), skippedId, PlaylistEdit.Skip, engine.EditContext()) is { } skipRefusal)
                        return new(false, skipRefusal, state);
                    engine.SkipNext();
                    break;
                }
                case "Resume": engine.ResumeAtCurrentTime(); break;
                case "SetMode": if (cmd.Mode is null) return new(false, "mode manquant", state); engine.Mode = (PlayoutMode)cmd.Mode.Value; break;
                case "MakeNext":
                {
                    if (cmd.EntryId is not { } nextId) return new(false, PlaylistEditRules.Gone, state);
                    // Gardes du direct (complement ADR-0008 du 2026-11-15), jugees et appliquees sous le verrou de la playlist : rien ne passe
                    // devant une ligne qui part, ni au milieu d'un ecran.
                    var verdict = PlaylistEditRules.Apply(playlist, nextId, PlaylistEdit.MakeNext, engine.EditContext());
                    if (!verdict.Allowed) return new(false, verdict.Refusal, state);
                    if (verdict.Snapped is { } nextScreen) message = $"placé après l'écran « {nextScreen} » : un écran ne se coupe pas";
                    break;
                }
                case "PlayNow":
                    if (cmd.EntryId is null || !playlist.MakeNext(cmd.EntryId.Value)) return new(false, "élément introuvable ou déjà joué", state);
                    engine.PlayNext();
                    break;
                case "Recycle":
                {
                    // Copie remise en suivant = insertion d'un operateur au premier rang a venir : memes gardes et meme recalage que Insert
                    // (complement ADR-0008 du 2026-11-15), jamais devant le suivant qui part ni au milieu d'un ecran commence.
                    if (cmd.EntryId is not { } recycledId || playlist.RecycledCopyOf(recycledId) is not { } copy) return new(false, "seul un élément déjà joué peut être recyclé", state);
                    message = PlaylistEditRules.ApplyInsert(playlist, copy, 0, engine.EditContext()).Verdict.Moved;
                    break;
                }
                case "Remove":
                {
                    if (cmd.EntryId is not { } removedId) return new(false, PlaylistEditRules.Gone, state);
                    var verdict = PlaylistEditRules.Apply(playlist, removedId, PlaylistEdit.Remove, engine.EditContext());
                    if (!verdict.Allowed) return new(false, verdict.Refusal, state);
                    break;
                }
                case "Move":
                {
                    if (cmd.EntryId is not { } movedId || cmd.Index is not { } toIndex) return new(false, "déplacement refusé", state);
                    var verdict = PlaylistEditRules.Apply(playlist, movedId, PlaylistEdit.Move, engine.EditContext(), toIndex);
                    if (!verdict.Allowed) return new(false, verdict.Refusal == PlaylistEditRules.Gone ? "déplacement refusé" : verdict.Refusal, state);
                    if (verdict.Snapped is { } movedScreen) message = $"ramené au bord de l'écran « {movedScreen} » : un écran ne se coupe pas";
                    break;
                }
                case "Insert":
                {
                    // Insertion depuis un poste : a la main (passe apres l'heure fixe si elle n'a pas eu le temps de partir avant). Gardes du direct
                    // (complement ADR-0008 du 2026-11-15) : jamais devant une ligne qui part, ni au milieu d'un ecran, ni juste devant une heure fixe
                    // imminente ; l'index est recale apres, sous le verrou de la playlist, et le message le dit.
                    var inserted = await r.ActionHost.InsertByOperatorAsync(cmd.MediaItemId, cmd.FilePath, cmd.Index, (InsertPosition)(cmd.Position ?? 1), engine.EditContext, ct); // contexte lu juste avant l'insertion, apres la lecture en base
                    message = inserted.Moved;
                    break;
                }
                case "SetCues":
                    if (cmd.EntryId is null || cmd.Cues is null) return new(false, "ligne ou marqueurs manquants", state);
                    if (engine.UpdateCues(cmd.EntryId.Value, cmd.Cues, cmd.Cues.FadeOutMs) is { } refusal) return new(false, refusal, state);
                    break;
                case "SetOverlay":
                case "ClearOverlay":
                    // Voix posee pendant une ligne (contrat 1.6) : le fichier a ete resolu sur la mediatheque du serveur par l'appelant.
                    if (cmd.EntryId is null) return new(false, "ligne manquante", state);
                    if (cmd.Kind == "SetOverlay" && cmd.Overlay is null) return new(false, "voix manquante", state);
                    if (engine.UpdateOverlay(cmd.EntryId.Value, cmd.Kind == "SetOverlay" ? cmd.Overlay : null) is { } overlayRefusal) return new(false, overlayRefusal, state);
                    message = cmd.Kind == "SetOverlay" ? "voix posée" : "voix retirée";
                    break;
                default: return new(false, "commande inconnue : " + cmd.Kind, state);
            }
        }
        catch (Exception ex) when (ex is InvalidOperationException or ArgumentException) { return new(false, ex.Message, r.Service.GetState()); }
        return new AirCommandResultDto(true, message, r.Service.GetState());
    }

    private static PlaylistEntry VoiceTrackEntry(VoiceTrackDto vt, VoiceDuckDto? duck, long id = 0) => new()
    {
        Id = id,
        MediaItemId = vt.MediaItemId,
        Kind = ItemKind.Voicetrack,
        Title = vt.Title,
        Artist = "Voice track",
        FilePath = vt.FilePath,
        DurationMs = vt.DurationMs,
        Cues = vt.Cues,
        FadeOutMs = vt.Cues.FadeOutMs ?? 300,
        Note = "voice track",
        Origin = EntryOrigin.Manual,
        Duck = duck is null ? null : VoiceOverlayRules.Normalize(duck),
    };

    /// <summary>
    /// Voix « avant B » dans la playlist en memoire (contrat 1.6) : le VT est insere juste avant la ligne, encore en attente ; B part sous la voix a
    /// son segue, ses marqueurs ne changent pas. Ligne inconnue ou deja partie : le VT est seulement enregistre en mediatheque (rien n'est insere).
    /// Gardes du direct (complement ADR-0008 du 2026-11-16) : la voix est liee a B, elle n'est pas recalee ; jugee sous le verrou de la
    /// playlist, elle est refusee (raison rendue, rien d'insere) devant une ligne qui part, au milieu d'un ecran ou juste devant une heure fixe
    /// imminente. Null si posee (ou ligne inconnue).
    /// </summary>
    public static string? InsertBefore(StationRuntime r, long nextEntryId, VoiceTrackDto vt, VoiceDuckDto? duck)
    {
        string? refusal = null;
        var ctx = r.Service.Engine.EditContext(); // lu juste avant le verrou de la playlist, jamais sous lui
        r.Service.Store.Playlist.InsertAt(VoiceTrackEntry(vt, duck), list =>
        {
            int i = -1;
            for (int k = 0; k < list.Count; k++) if (list[k].Id == nextEntryId) { i = k; break; }
            if (i < 0 || !list[i].IsPending) return null;
            refusal = PlaylistEditRules.BoundInsertRefusal(list, i, ctx);
            return refusal is null ? i : null;
        });
        return refusal;
    }

    /// <summary>
    /// Pre-jugement d'une voix apres <paramref name="previousEntryId"/> ou avant <paramref name="nextEntryId"/>, avant l'enregistrement du WAV :
    /// raison du refus, null si elle peut etre posee (ou si la ligne visee est inconnue : la voix est alors seulement enregistree ou ajoutee).
    /// La pose rejuge sous le verrou.
    /// </summary>
    public static string? VoiceTrackRefusal(StationRuntime r, long? previousEntryId, long? nextEntryId)
    {
        var list = r.Service.Store.Playlist.Snapshot();
        long? target = previousEntryId ?? nextEntryId;
        int i = -1;
        for (int k = 0; k < list.Count; k++) if (list[k].Id == target) { i = k; break; }
        if (i < 0) return null;
        if (previousEntryId is null && !list[i].IsPending) return null; // avant une ligne deja partie : seulement enregistre, comme avant
        return PlaylistEditRules.BoundInsertRefusal(list, previousEntryId is not null ? i + 1 : i, r.Service.Engine.EditContext());
    }

    /// <summary>
    /// Insere un voice track enregistre juste apres une ligne de la playlist en memoire et revise les marqueurs du precedent (copie si encore en
    /// attente). Gardes du direct (complement ADR-0008 du 2026-11-16) : jugee sous le verrou, la voix est refusee (raison rendue, rien d'insere,
    /// marqueurs du precedent intacts) devant une ligne qui part, au milieu d'un ecran ou juste devant une heure fixe imminente.
    /// </summary>
    public static string? InsertAfter(StationRuntime r, long previousEntryId, VoiceTrackDto vt, CuePointsDto? previousCues, VoiceDuckDto? duck = null)
    {
        var playlist = r.Service.Store.Playlist;
        var entry = VoiceTrackEntry(vt, duck, playlist.NewId());
        var ctx = r.Service.Engine.EditContext();
        string? refusal = playlist.With(list =>
        {
            int i = list.FindIndex(e => e.Id == previousEntryId);
            if (i < 0)
            {
                if (PlaylistEditRules.BoundInsertRefusal(list, list.Count, ctx) is { } atEnd) return atEnd;
                list.Add(entry);
                return null;
            }
            if (PlaylistEditRules.BoundInsertRefusal(list, i + 1, ctx) is { } why) return why;
            var prev = list[i];
            if (previousCues is not null && prev.Status == EntryStatus.Queued)
            {
                var revised = prev.Clone();
                list[i] = new PlaylistEntry
                {
                    Id = prev.Id,
                    MediaItemId = prev.MediaItemId,
                    Kind = prev.Kind,
                    Title = prev.Title,
                    Artist = prev.Artist,
                    FilePath = prev.FilePath,
                    DurationMs = prev.DurationMs,
                    Cues = prev.Cues with { SegueMs = previousCues.SegueMs ?? prev.Cues.SegueMs, FadeOutMs = previousCues.FadeOutMs ?? prev.Cues.FadeOutMs, IntroEndMs = prev.Cues.IntroEndMs is { } ie && previousCues.SegueMs is { } sg && ie > sg ? sg : prev.Cues.IntroEndMs },
                    Timing = prev.Timing,
                    FixedTimeUtc = prev.FixedTimeUtc,
                    FadeOutMs = previousCues.FadeOutMs ?? revised.FadeOutMs,
                    Status = prev.Status,
                    ScheduledAtUtc = prev.ScheduledAtUtc,
                    Note = prev.Note,
                    Origin = prev.Origin,
                    LogHourUtc = prev.LogHourUtc,
                    Screen = prev.Screen,
                    Overlay = prev.Overlay,
                    Duck = prev.Duck,
                };
            }
            list.Insert(i + 1, entry);
            return null;
        });
        // Identifiant attribue avant le verrou (NewId) : la ligne est inseree une seule fois, jugement et pose sans rien entre les deux.
        if (refusal is null) playlist.Mutate(_ => { }); // version et evenement Changed, hors verrou
        return refusal;
    }
}

/// <summary>
/// Audit lisible des gestes d'edition de la playlist d'antenne (complement ADR-0008 du 2026-11-15) : la ligne est nommee (titre, artiste,
/// nature, numero de ligne) et, pour un spot, son ecran et sa campagne (« PUB · Campagne » porte par la note de la ligne) ; un deplacement
/// dit la ligne devant laquelle elle arrive ; un refus dit pourquoi.
/// </summary>
internal static class AirAudit
{
    private const string CampaignPrefix = "PUB · ";

    /// <summary>Commandes dont l'audit nomme les lignes (lues avant le geste).</summary>
    public static bool IsEdit(string kind) => kind is "Remove" or "Move" or "MakeNext" or "Insert" or "SkipNext" or "Recycle";

    public static string Describe(AirCommandDto cmd, IReadOnlyList<PlaylistEntry> before, IReadOnlyList<PlaylistEntry> after, AirCommandResultDto result)
    {
        var line = cmd.Kind == "SkipNext" ? before.FirstOrDefault(e => e.IsPending) : cmd.EntryId is { } id ? before.FirstOrDefault(e => e.Id == id) : null;
        string what = line is null ? (cmd.EntryId is { } unknown ? $"ligne n° {unknown} (introuvable)" : "aucune ligne") : Line(line);
        string text = cmd.Kind switch
        {
            "Remove" => "Retrait de " + what,
            "SkipNext" => "Saut du suivant : " + what,
            "MakeNext" => "Jouer ensuite : " + what + (result.Accepted && line is not null ? Where(after, line.Id) : ""),
            // Position demandee comptee a partir de 1 dans la playlist affichee (historique compris), la ligne retiree de sa place.
            "Move" => "Déplacement de " + what + (result.Accepted && line is not null ? Where(after, line.Id) : cmd.Index is { } i ? $", vers la position {i + 1}" : ""),
            "Insert" => Inserted(cmd, before, after),
            // La ligne recyclee est nommee ; la copie (nouvelle, meme fichier) dit ou elle est allee, et le message de la commande son recalage.
            "Recycle" => "Recyclage de " + what + (result.Accepted && line is not null ? RecycledWhere(line, before, after) : ""),
            _ => cmd.Kind,
        };
        if (!result.Accepted) return $"{text} — refusé : {result.Message}";
        return result.Message is { Length: > 0 } m ? $"{text} — {m}" : text;
    }

    /// <summary>« Titre » de Artiste (nature) · écran « … » · campagne « … » · ligne n° N.</summary>
    public static string Line(PlaylistEntry e)
    {
        var sb = new StringBuilder($"« {e.Title} »");
        if (!string.IsNullOrWhiteSpace(e.Artist)) sb.Append(" de ").Append(e.Artist);
        sb.Append(" (").Append(Kind(e.Kind)).Append(')');
        if (e.Screen is { Length: > 0 } screen) sb.Append(" · écran « ").Append(screen).Append(" »");
        if (e.Note is { } note && note.StartsWith(CampaignPrefix, StringComparison.Ordinal)) sb.Append(" · campagne « ").Append(note[CampaignPrefix.Length..].Trim()).Append(" »");
        sb.Append(" · ligne n° ").Append(e.Id.ToString(CultureInfo.InvariantCulture));
        return sb.ToString();
    }

    private static string Where(IReadOnlyList<PlaylistEntry> after, long id)
    {
        int i = -1;
        for (int k = 0; k < after.Count; k++) if (after[k].Id == id) { i = k; break; }
        if (i < 0) return "";
        var next = after.Skip(i + 1).FirstOrDefault(e => e.IsPending);
        return next is null ? ", en fin de playlist" : $", avant « {next.Title} »";
    }

    /// <summary>Place de la copie recyclee : la ligne nouvelle, en attente, du meme fichier et du meme titre que l'original.</summary>
    private static string RecycledWhere(PlaylistEntry original, IReadOnlyList<PlaylistEntry> before, IReadOnlyList<PlaylistEntry> after)
    {
        var known = before.Select(e => e.Id).ToHashSet();
        var copy = after.LastOrDefault(e => !known.Contains(e.Id) && e.IsPending && e.FilePath == original.FilePath && e.Title == original.Title);
        return copy is null ? "" : ", copie ligne n° " + copy.Id.ToString(CultureInfo.InvariantCulture) + Where(after, copy.Id);
    }

    /// <summary>
    /// Lignes ajoutees par cette insertion : nouvelles depuis la lecture, a la main, du meme element (ou du meme fichier). Une ligne ajoutee
    /// en meme temps par le moteur (bouche-trou, heure chargee) n'est pas comptee.
    /// </summary>
    private static string Inserted(AirCommandDto cmd, IReadOnlyList<PlaylistEntry> before, IReadOnlyList<PlaylistEntry> after)
    {
        var known = before.Select(e => e.Id).ToHashSet();
        var added = after.Where(e => !known.Contains(e.Id) && e.Origin == EntryOrigin.Manual
            && (cmd.MediaItemId is { } media ? e.MediaItemId == media : cmd.FilePath is { Length: > 0 } path && (e.FilePath == path || e.CommandText == path))).ToList();
        if (added.Count == 0)
            return "Insertion de " + (cmd.MediaItemId is { } m ? $"l'élément n° {m}" : cmd.FilePath is { Length: > 0 } f ? $"« {f} »" : "rien");
        string where = Where(after, added[^1].Id);
        return "Insertion de " + string.Join(", ", added.Select(Line)) + where;
    }

    private static string Kind(ItemKind k) => k switch
    {
        ItemKind.Music => "musique",
        ItemKind.Jingle => "jingle",
        ItemKind.Id => "identifiant",
        ItemKind.Sweeper => "virgule sonore",
        ItemKind.Ad => "spot",
        ItemKind.News => "info",
        ItemKind.Voicetrack => "voice track",
        ItemKind.Bed => "tapis",
        ItemKind.Hook => "extraits à venir",
        ItemKind.Stream => "flux",
        ItemKind.Command => "commande",
        _ => "autre",
    };
}
