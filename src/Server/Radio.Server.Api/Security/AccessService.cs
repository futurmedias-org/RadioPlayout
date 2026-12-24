using System.Collections.Concurrent;
using System.Security.Claims;
using Microsoft.AspNetCore.Authentication;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Routing;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Api.Security;

/// <summary>
/// Le point de verification unique des droits (ADR-0059) : API, WebSocket, administration web et OIDC passent tous par ici. Les droits d'un compte sont relus en base au plus une fois par
/// <see cref="DefaultTtl"/>, par compte, sur un index : un poste qui bat une fois par seconde ne fait pas une requete par battement, et un droit retire s'applique aux sessions ouvertes en moins d'une minute.
/// Dans ce processus, un changement fait par <see cref="UserService"/> s'applique tout de suite. Base injoignable : la derniere lecture continue de valoir, l'antenne ne depend pas d'elle.
/// </summary>
public sealed class AccessService
{
    public static readonly TimeSpan DefaultTtl = TimeSpan.FromSeconds(30);
    private readonly Func<RadioDbContext> _db;
    private readonly TimeSpan _ttl;
    private readonly Func<DateTime> _now;
    private readonly ILogger _log;
    private readonly ConcurrentDictionary<int, Entry> _cache = new();

    /// <summary>Derniere ligne « session.code_due » ecrite par la barriere (<see cref="AccessGate"/>), par session : propre a ce serveur.</summary>
    internal ConcurrentDictionary<string, DateTime> CodeDueJournaled { get; } = new(StringComparer.Ordinal);
    internal DateTime Now => _now();

    private sealed record Entry(AccountAccess Access, DateTime ReadAtUtc);

    public AccessService(Func<RadioDbContext> db, TimeSpan? ttl = null, Func<DateTime>? now = null, ILogger? log = null)
    {
        _db = db;
        _ttl = ttl ?? DefaultTtl;
        _now = now ?? (() => DateTime.UtcNow);
        _log = log ?? NullLogger.Instance;
    }

    /// <summary>Postes qui tiennent l'antenne : ils gardent les lectures dont leur son depend (<see cref="Perm.KeptWhileOnAir"/>).</summary>
    public AirHolders Holders { get; } = new();

    /// <summary>
    /// Sessions des postes (contrat 1.23) : une session terminee n'a plus aucun droit, une session dont le code du telephone est du ne garde que ses lectures (<see cref="Perm.KeptWhileCodeDue"/>) ;
    /// l'antenne qu'elle tient continue par <see cref="Holders"/>. Null : aucune session suivie (tests, hotes embarques).
    /// </summary>
    public SessionService? Sessions { get; set; }

    /// <summary>Oublie les droits lus d'un compte : la prochaine demande les relit.</summary>
    public void Invalidate(int userId) => _cache.TryRemove(userId, out _);

    /// <summary>Droits d'un compte, au plus vieux de <see cref="DefaultTtl"/>. Compte supprime ou desactive : aucun droit, sans couper sa session.</summary>
    public async Task<AccountAccess> ForAsync(int userId, CancellationToken ct = default)
    {
        var now = _now();
        if (_cache.TryGetValue(userId, out var entry) && now - entry.ReadAtUtc < _ttl) return entry.Access;
        try
        {
            var access = await ReadAsync(userId, ct);
            _cache[userId] = new Entry(access, now);
            return access;
        }
        catch (Exception ex) when (entry is not null && ex is not OperationCanceledException)
        {
            // Base injoignable : les droits connus valent toujours, on retentera a la prochaine demande.
            _log.LogWarning("Droits du compte {User} non relus ({Error}) : la derniere lecture reste valable", userId, ex.GetType().Name);
            return entry.Access;
        }
    }

    /// <summary>
    /// Droits relus en base, maintenant, et gardes pour les suivantes : les pages de l'administration web, qu'un humain ouvre une a une ; ce qu'il vient d'accorder ou de retirer se voit tout de suite, y compris d'un autre processus.
    /// Base injoignable : la derniere lecture, comme <see cref="ForAsync(int, CancellationToken)"/>.
    /// </summary>
    public async Task<AccountAccess> FreshAsync(ClaimsPrincipal user, CancellationToken ct = default)
    {
        int id = user.UserId();
        try
        {
            var access = await ReadAsync(id, ct);
            _cache[id] = new Entry(access, _now());
            return access;
        }
        catch (Exception ex) when (_cache.TryGetValue(id, out var entry) && ex is not OperationCanceledException)
        {
            _log.LogWarning("Droits du compte {User} non relus ({Error}) : la derniere lecture reste valable", id, ex.GetType().Name);
            return entry.Access;
        }
    }

    /// <summary>Droits de ce principal (jeton de poste ou session web), bornes par l'etat de sa session de poste (contrat 1.23).</summary>
    public async Task<AccountAccess> ForAsync(ClaimsPrincipal user, CancellationToken ct = default)
    {
        if (user.UserId() is not (> 0 and var id)) return AccountAccess.None;
        var access = await ForAsync(id, ct);
        if (Sessions is not { } sessions) return access;
        return await sessions.StateAsync(user, ct) switch
        {
            SessionState.Ended => AccountAccess.None,
            SessionState.CodeDue => access.Within(Perm.KeptWhileCodeDue),
            _ => access,
        };
    }

    private async Task<AccountAccess> ReadAsync(int userId, CancellationToken ct)
    {
        using var db = _db();
        var user = await db.Users.FindAsync(new object[] { userId }, ct);
        if (user is null) return AccountAccess.None;
        // Compte cree ou change par une image plus ancienne (mise a jour glissante, retour arriere) : on le reprend de ses colonnes, sans attendre le prochain demarrage.
        if (!IamAccounts.IsCurrent(user))
        {
            await IamAccounts.MigrateOneAsync(_db, userId, _log, ct);
            await db.Entry(user).ReloadAsync(ct);
        }
        return IamAccounts.Access(user, await IamAccounts.RulesAsync(db, userId, ct));
    }

    /// <summary>
    /// La decision : le compte detient ce droit, ou tient l'antenne de cette station et le droit fait partie des lectures qui gardent son son (<see cref="Perm.KeptWhileOnAir"/>).
    /// </summary>
    public bool Allows(AccountAccess access, string userName, string permission, string? station)
        => access.Can(permission, station) || (station is not null && Perm.KeptWhileOnAir.Contains(permission) && Holders.IsHolder(station, userName));

    /// <summary>La meme decision, pour ce principal.</summary>
    public async Task<bool> AllowsAsync(ClaimsPrincipal user, string permission, string? station, CancellationToken ct = default)
        => Allows(await ForAsync(user, ct), user.UserName(), permission, station);
}

/// <summary>
/// Qui tient l'antenne de chaque station ici (en memoire, dans le processus qui fait tourner la station) : note a la prise et a chaque battement dont le bail se renouvelle, retire a la restitution. Une entree vaut
/// tant que les battements arrivent : passe <see cref="Lifetime"/> sans battement, ce n'est plus lui.
/// </summary>
public sealed class AirHolders
{
    public static readonly TimeSpan Lifetime = TimeSpan.FromSeconds(30);
    private readonly ConcurrentDictionary<string, (string User, DateTime SeenUtc)> _holders = new(StringComparer.OrdinalIgnoreCase);
    private readonly Func<DateTime> _now;

    public AirHolders(Func<DateTime>? now = null) => _now = now ?? (() => DateTime.UtcNow);

    public void Note(string station, string user) => _holders[station] = (user, _now());

    public void Forget(string station) => _holders.TryRemove(station, out _);

    public bool IsHolder(string station, string user)
        => _holders.TryGetValue(station, out var holder) && string.Equals(holder.User, user, StringComparison.OrdinalIgnoreCase) && _now() - holder.SeenUtc < Lifetime;

    /// <summary>Ce compte tient-il l'antenne d'une station, quelle qu'elle soit ?</summary>
    public bool HoldsAny(string user)
    {
        var now = _now();
        return _holders.Values.Any(h => string.Equals(h.User, user, StringComparison.OrdinalIgnoreCase) && now - h.SeenUtc < Lifetime);
    }
}

/// <summary>Sortes de decision d'une route : il n'y a pas de route sans decision (<see cref="AccessGate"/> refuse, un test echoue).</summary>
public enum RouteAccessKind
{
    /// <summary>Ouverte a tous, sans compte (sante, connexion, flux public).</summary>
    Public,
    /// <summary>Tout compte connecte : la route ne parle que de lui.</summary>
    SignedIn,
    /// <summary>Un de ces droits sur la station de la route ({code}) ; sans droit nomme : n'importe quel droit sur cette station.</summary>
    OnStation,
    /// <summary>Un de ces droits sur au moins une station : la station se lit dans le corps ou la base, le gestionnaire verifie ensuite sur elle (<see cref="RouteDecision.Why"/>).</summary>
    OnAnyStation,
    /// <summary>Un de ces droits de tout le serveur.</summary>
    OnServer,
    /// <summary>Compte connecte, puis la decision depend de la requete : le gestionnaire la prend, par <see cref="AccessService"/>, pour chaque requete (<see cref="RouteDecision.Why"/>).</summary>
    InHandler,
    /// <summary>La route a son propre justificatif, lu par le gestionnaire : WebSocket (jeton en parametre), mandataire Stereo Tool (ticket, cookie), authentification externe d'un ingress (cookie de session).</summary>
    OwnCredential,
}

/// <summary>La decision d'une route, posee sur sa declaration : ce que lit <see cref="AccessGate"/> et ce qu'enumerent les tests.</summary>
public sealed record RouteDecision(RouteAccessKind Kind, IReadOnlyList<string> Permissions, string? Why = null);

/// <summary>Pose la decision d'acces sur une route.</summary>
public static class RouteAccess
{
    public static T Public<T>(this T route, string why) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.Public, Array.Empty<string>(), why));
    public static T SignedIn<T>(this T route, string why) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.SignedIn, Array.Empty<string>(), why));
    public static T OnStation<T>(this T route, params string[] anyOf) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.OnStation, anyOf));
    public static T OnAnyStation<T>(this T route, params string[] anyOf) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.OnAnyStation, anyOf));
    public static T OnServer<T>(this T route, params string[] anyOf) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.OnServer, anyOf));
    public static T InHandler<T>(this T route, string why, params string[] permissions) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.InHandler, permissions, why));
    public static T OwnCredential<T>(this T route, string why, params string[] permissions) where T : IEndpointConventionBuilder => route.WithMetadata(new RouteDecision(RouteAccessKind.OwnCredential, permissions, why));
}

/// <summary>
/// Barriere de l'API : lit la decision de la route avant son gestionnaire, et refuse ce qui n'en a pas. Les pages de l'administration ont leur filtre (<see cref="Admin.PageAccessFilter"/>), appuye sur le meme service.
/// </summary>
public static class AccessGate
{
    /// <summary>
    /// Refus 403 lisible par un poste et par un humain : le droit manquant, en clair et par son code. Quand la session du poste attend le code du telephone (contrat 1.23), le refus le dit
    /// (<see cref="ApiErrorCodes.TotpSessionRequired"/>) : le droit n'est pas retire, il revient avec le code.
    /// </summary>
    public static IResult Refusal(string permission, string? station = null) => new RefusalResult(permission, station);

    /// <summary>Le refus d'une session qui attend le code du telephone (contrat 1.23).</summary>
    public static IResult CodeDueRefusal(string? permission)
        => Results.Json(new ApiErrorDto("code requis", TotpGuide.ReverifyRefused, null, ApiErrorCodes.TotpSessionRequired, null, permission), statusCode: StatusCodes.Status403Forbidden);

    private static IResult PermissionRefusal(string permission, string? station)
        => Results.Json(new ApiErrorDto("accès refusé", $"votre compte n'a pas le droit « {PermissionCatalog.LabelOf(permission)} »{(station is null ? "" : " sur " + station)}", null, ApiErrorCodes.PermissionDenied, null, permission), statusCode: StatusCodes.Status403Forbidden);

    /// <summary>
    /// Refus decide au moment de l'ecrire : la session de la requete dit s'il manque seulement le code du telephone (le compte detient le droit, la session attend le code) ou vraiment
    /// un droit.
    /// </summary>
    private sealed class RefusalResult(string permission, string? station) : IResult
    {
        public async Task ExecuteAsync(HttpContext httpContext)
        {
            var services = httpContext.RequestServices;
            bool codeDue = services.GetService<SessionService>() is { } sessions && await sessions.StateAsync(httpContext.User, httpContext.RequestAborted) == SessionState.CodeDue
                && services.GetService<AccessService>() is { } access && httpContext.User.UserId() is > 0 and var id
                && await access.ForAsync(id, httpContext.RequestAborted) is var full && (station is null ? full.CanAnywhere(permission) : full.Can(permission, station));
            if (codeDue) await JournalCodeDueAsync(httpContext, permission, station);
            await (codeDue ? CodeDueRefusal(permission) : PermissionRefusal(permission, station)).ExecuteAsync(httpContext);
        }
    }

    /// <summary>Une ligne « session.code_due » au plus par session (ou par compte sans session) et par periode.</summary>
    internal static readonly TimeSpan CodeDueJournalPeriod = TimeSpan.FromMinutes(5);

    /// <summary>
    /// Ecrit dans le journal qu'un geste a ete refuse parce que la session attend le code du telephone (contrat 1.23) : sans cette trace, un poste qui ne redemande pas le code
    /// (« plus aucune action ») ne laissait rien a lire cote serveur. Une ligne au plus par session toutes les 5 minutes, avec le premier geste refuse : un poste bloque
    /// qui insiste ne remplit pas le journal. Le journal ne doit jamais faire echouer le refus lui-meme.
    /// </summary>
    internal static async Task JournalCodeDueAsync(HttpContext ctx, string permission, string? station)
    {
        try
        {
            if (ctx.RequestServices.GetService<AuditService>() is not { } audit || ctx.RequestServices.GetService<AccessService>() is not { } access) return;
            string user = ctx.User.UserName();
            string key = ctx.User.FindFirstValue(SessionService.SessionClaim) is { Length: > 0 } sid ? "sid:" + sid : "user:" + user.ToLowerInvariant();
            var now = access.Now;
            var seen = access.CodeDueJournaled;
            bool due = true;
            seen.AddOrUpdate(key, now, (_, last) => { if (now - last < CodeDueJournalPeriod) { due = false; return last; } return now; });
            if (!due) return;
            if (seen.Count > 1000)
                foreach (var old in seen.Where(e => now - e.Value >= CodeDueJournalPeriod).Select(e => e.Key).ToList()) seen.TryRemove(old, out _);
            await audit.LogAsync(user, "session.code_due",
                null, $"geste refusé, code du téléphone attendu : « {PermissionCatalog.LabelOf(permission)} »{(station is null ? "" : " sur " + station)} ({ctx.Request.Method} {ctx.Request.Path})",
                ctx.Connection.RemoteIpAddress?.ToString(), success: false, ct: CancellationToken.None);
        }
        catch (Exception ex)
        {
            ctx.RequestServices.GetService<ILoggerFactory>()?.CreateLogger("Radio.Server.Api.AccessGate").LogWarning("Refus « code requis » non journalisé : {Error}", ex.Message);
        }
    }

    public static async Task InvokeAsync(HttpContext ctx, Func<Task> next)
    {
        var endpoint = ctx.GetEndpoint();
        if (endpoint is null) { await next(); return; }
        if (endpoint.Metadata.GetMetadata<RouteDecision>() is not { } decision)
        {
            // Une page a son propre filtre ; tout le reste sans decision est une route oubliee : refusee, et un test la signale avant la livraison.
            if (endpoint.Metadata.GetMetadata<Microsoft.AspNetCore.Mvc.RazorPages.PageActionDescriptor>() is not null) { await next(); return; }
            ctx.RequestServices.GetService<ILoggerFactory>()?.CreateLogger("Radio.Server.Api.AccessGate").LogError("Route sans decision d'acces, refusee : {Route}", endpoint.DisplayName);
            await Results.Json(new ApiErrorDto("accès refusé", "cette route n'a pas de décision d'accès"), statusCode: StatusCodes.Status403Forbidden).ExecuteAsync(ctx);
            return;
        }
        if (decision.Kind is RouteAccessKind.Public or RouteAccessKind.OwnCredential) { await next(); return; }
        if (ctx.User.Identity?.IsAuthenticated != true) { await ctx.ChallengeAsync(TokenAuthenticationHandler.SchemeName); return; }
        if (decision.Kind is RouteAccessKind.SignedIn or RouteAccessKind.InHandler) { await next(); return; }

        var service = ctx.RequestServices.GetRequiredService<AccessService>();
        var access = await service.ForAsync(ctx.User, ctx.RequestAborted);
        string? station = decision.Kind == RouteAccessKind.OnStation ? ctx.GetRouteValue("code") as string : null;
        if (Allows(decision, access, service.Holders, ctx.User.UserName(), station)) { await next(); return; }
        await Refusal(decision.Permissions.FirstOrDefault() ?? Perm.AntenneVoir, station).ExecuteAsync(ctx);
    }

    /// <summary>La decision d'une route, pour un compte, sur une station : ce qu'applique la barriere, et ce que le test d'equivalence compare aux anciens roles.</summary>
    internal static bool Allows(RouteDecision decision, AccountAccess access, AirHolders holders, string userName, string? station) => decision.Kind switch
    {
        RouteAccessKind.Public or RouteAccessKind.OwnCredential => true,
        RouteAccessKind.SignedIn or RouteAccessKind.InHandler => true,
        RouteAccessKind.OnStation when decision.Permissions.Count == 0 => station is not null && (access.CanSeeStation(station) || holders.IsHolder(station, userName)),
        RouteAccessKind.OnStation => station is not null && decision.Permissions.Any(p => access.Can(p, station) || (Perm.KeptWhileOnAir.Contains(p) && holders.IsHolder(station, userName))),
        RouteAccessKind.OnAnyStation => decision.Permissions.Any(access.CanAnywhere) || holders.HoldsAny(userName),
        RouteAccessKind.OnServer => decision.Permissions.Any(p => access.Can(p)),
        _ => false,
    };
}
