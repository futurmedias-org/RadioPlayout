using System.Collections.Concurrent;
using System.Net;
using System.Net.WebSockets;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.Logging;
using Radio.Contracts;

namespace Radio.Server.Api;

/// <summary>
/// Mandataire authentifie de l'interface web de Stereo Tool (ADR-0041). stereo_tool_cmd ouvre son interface (-w) sur toutes les interfaces
/// sans mot de passe : le port doit rester ferme au reseau (pare-feu, NetworkPolicy du chart Helm) et le poste y accede par
/// l'API, sous <c>/api/stations/{code}/ui/stereotool/</c>, en HTTP et en WebSocket. Le chemin finit par « stereotool » : le script de
/// l'interface (index.html de stereo_tool_cmd 11.05) prend tout ce qui precede le premier « stereotool » de l'adresse, plus « stereotool/ »,
/// comme prefixe de ses fichiers et de son WebSocket ; sous « …/stereotool/ui/ » il visait « …/stereotool/js/… » (404, interface figee sur
/// « Connection Lost », vu au staging le 03/10).
/// <para>Authentification d'un navigateur integre (WebView2) qui ne sait pas poser un jeton porteur : le poste demande un ticket a usage
/// unique (POST S/stereotool/ui-ticket, administrateur, 60 s), ouvre l'URL avec <c>?ticket=</c> ; le mandataire l'echange contre un cookie de
/// session HttpOnly, Secure (en https), SameSite=Strict, limite au chemin de la station, puis redirige sans le ticket. Sessions en memoire
/// (perdues au redemarrage du serveur : on rouvre la fenetre), 8 h glissantes.</para>
/// <para>Pages HTML : balise base, liens absolus du site (« /x ») reecrits sous le prefixe, et un petit script qui fait de meme pour WebSocket,
/// fetch, XMLHttpRequest et EventSource (une interface ecrite pour etre servie a la racine marche sous un prefixe).</para>
/// </summary>
public sealed class StereoToolUiProxy : IDisposable
{
    public static readonly TimeSpan TicketLifetime = TimeSpan.FromSeconds(60);
    public static readonly TimeSpan SessionLifetime = TimeSpan.FromHours(8);
    private const long MaxRewriteBytes = 4 * 1024 * 1024;
    private static readonly string[] HopByHop = { "Connection", "Keep-Alive", "Proxy-Connection", "Proxy-Authenticate", "Proxy-Authorization", "TE", "Trailer", "Transfer-Encoding", "Upgrade" };
    private readonly ConcurrentDictionary<string, Grant> _tickets = new(StringComparer.Ordinal);
    private readonly ConcurrentDictionary<string, Grant> _sessions = new(StringComparer.Ordinal);
    private readonly HttpClient _http = new(new SocketsHttpHandler
    {
        AllowAutoRedirect = false,
        UseCookies = false,
        AutomaticDecompression = DecompressionMethods.None,
        ConnectTimeout = TimeSpan.FromSeconds(3),
        UseProxy = false,
    })
    { Timeout = Timeout.InfiniteTimeSpan };

    private sealed record Grant(string User, string Station, DateTime ExpiresUtc, int? UserId = null);

    public static string Prefix(string code) => $"/api/stations/{code}/ui/stereotool/";
    public static string CookieName(string code) => "radio_st_" + code.ToUpperInvariant();

    /// <summary>Vrai pour un chemin du mandataire : exempte de l'en-tete de contrat (un navigateur ne l'envoie pas).</summary>
    public static bool IsProxyPath(PathString path)
    {
        var parts = (path.Value ?? "").Split('/', StringSplitOptions.RemoveEmptyEntries);
        return parts.Length >= 5 && parts[0] == "api" && parts[1] == "stations" && parts[3] == "ui" && parts[4] == "stereotool";
    }

    /// <summary>Ticket a usage unique pour ouvrir l'interface (l'appelant a deja verifie le droit sur la station).</summary>
    public StereoToolUiTicketDto IssueTicket(string user, string stationCode, int? userId = null)
    {
        Purge();
        string ticket = Token();
        var expires = DateTime.UtcNow + TicketLifetime;
        _tickets[ticket] = new Grant(user, stationCode.ToUpperInvariant(), expires, userId);
        return new StereoToolUiTicketDto(Prefix(stationCode) + "?ticket=" + ticket, expires);
    }

    private static string Token() => Convert.ToBase64String(RandomNumberGenerator.GetBytes(32)).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    private void Purge()
    {
        var now = DateTime.UtcNow;
        foreach (var (k, g) in _tickets) if (g.ExpiresUtc < now) _tickets.TryRemove(k, out _);
        foreach (var (k, g) in _sessions) if (g.ExpiresUtc < now) _sessions.TryRemove(k, out _);
    }

    /// <summary>
    /// Une requete sous le prefixe : echange de ticket, controle du cookie, puis relais vers 127.0.0.1:<paramref name="upstreamPort"/>.
    /// <paramref name="audit"/> : action auditee (ouverture de l'interface).
    /// </summary>
    public async Task HandleAsync(HttpContext ctx, string code, int? upstreamPort, string stateText, Func<string, string, Task> audit, ILogger log, Func<int, Task<bool>>? stillAllowed = null)
    {
        string station = code.ToUpperInvariant();
        string prefix = Prefix(code);
        var req = ctx.Request;
        bool secureEnough = req.IsHttps || (ctx.Connection.RemoteIpAddress is { } ip && IPAddress.IsLoopback(ip));
        if (!secureEnough)
        {
            await Page(ctx, 403, "Connexion chiffrée requise", "L'interface de Stereo Tool ne s'ouvre que par la connexion chiffrée (https) de l'API.");
            return;
        }
        if (req.Query.TryGetValue("ticket", out var ticketValues))
        {
            string ticket = ticketValues.ToString();
            if (!_tickets.TryRemove(ticket, out var grant) || grant.ExpiresUtc < DateTime.UtcNow || grant.Station != station)
            {
                await Page(ctx, 401, "Lien expiré", "Ce lien d'ouverture de Stereo Tool a déjà servi ou a expiré : rouvrez la fenêtre Stereo Tool depuis le poste.");
                return;
            }
            string session = Token();
            _sessions[session] = grant with { ExpiresUtc = DateTime.UtcNow + SessionLifetime };
            ctx.Response.Cookies.Append(CookieName(code), session, new CookieOptions
            {
                HttpOnly = true,
                Secure = req.IsHttps,
                SameSite = SameSiteMode.Strict,
                Path = prefix.TrimEnd('/'),
                IsEssential = true,
            });
            await audit(grant.User, "ouverture de l'interface web de Stereo Tool");
            var rest = req.Query.Where(q => q.Key != "ticket").Select(q => Uri.EscapeDataString(q.Key) + "=" + Uri.EscapeDataString(q.Value.ToString())).ToList();
            ctx.Response.StatusCode = 302;
            ctx.Response.Headers.Location = req.PathBase + req.Path + (rest.Count > 0 ? "?" + string.Join('&', rest) : "");
            ctx.Response.Headers.CacheControl = "no-store";
            return;
        }
        if (!req.Cookies.TryGetValue(CookieName(code), out var sessionId) || !_sessions.TryGetValue(sessionId, out var s) || s.ExpiresUtc < DateTime.UtcNow || s.Station != station)
        {
            await Page(ctx, 401, "Session expirée", "La session de l'interface Stereo Tool a expiré : rouvrez la fenêtre Stereo Tool depuis le poste.");
            return;
        }
        // Droit relu a chaque requete (cache de quelques secondes) : une fenetre deja ouverte ne survit pas a son retrait (ADR-0059).
        if (s.UserId is { } holderId && stillAllowed is not null && !await stillAllowed(holderId))
        {
            _sessions.TryRemove(sessionId, out _);
            await Page(ctx, 403, "Accès retiré", "Votre compte n'a plus le droit de régler le traitement de cette station.");
            return;
        }
        _sessions[sessionId] = s with { ExpiresUtc = DateTime.UtcNow + SessionLifetime };
        if (upstreamPort is not int port)
        {
            await Page(ctx, 503, "Stereo Tool ne tourne pas", $"L'interface web n'est pas disponible pour l'instant ({stateText}). Elle revient d'elle-même quand Stereo Tool tourne.");
            return;
        }
        string path = req.Path.Value ?? "/";
        int at = path.IndexOf("/ui/stereotool", StringComparison.Ordinal);
        string tail = at >= 0 ? path[(at + "/ui/stereotool".Length)..] : "/";
        if (tail.Length == 0) tail = "/";
        string upstreamPathAndQuery = tail + req.QueryString.Value;
        try
        {
            if (ctx.WebSockets.IsWebSocketRequest) await BridgeWebSocketAsync(ctx, port, upstreamPathAndQuery);
            else await ForwardHttpAsync(ctx, port, upstreamPathAndQuery, prefix, code);
        }
        catch (Exception ex) when (ex is HttpRequestException or WebSocketException or IOException)
        {
            log.LogWarning("Interface Stereo Tool : {Error}", ex.Message);
            if (!ctx.Response.HasStarted) await Page(ctx, 502, "Stereo Tool ne répond pas", "L'interface web de Stereo Tool ne répond pas : réessayez dans quelques secondes.");
        }
    }

    private async Task ForwardHttpAsync(HttpContext ctx, int port, string pathAndQuery, string prefix, string code)
    {
        var req = ctx.Request;
        using var message = new HttpRequestMessage(new HttpMethod(req.Method), $"http://127.0.0.1:{port}{pathAndQuery}");
        if (req.ContentLength > 0 || req.Headers.ContainsKey("Transfer-Encoding")) message.Content = new StreamContent(req.Body);
        foreach (var (name, values) in req.Headers)
        {
            if (HopByHop.Contains(name, StringComparer.OrdinalIgnoreCase) || name.Equals("Host", StringComparison.OrdinalIgnoreCase) || name.Equals("Cookie", StringComparison.OrdinalIgnoreCase)
                || name.Equals("Authorization", StringComparison.OrdinalIgnoreCase) || name.Equals("Accept-Encoding", StringComparison.OrdinalIgnoreCase) || name.StartsWith("X-Radio", StringComparison.OrdinalIgnoreCase))
                continue;
            // Referer et Origin ramenes a l'adresse de Stereo Tool : avec un Referer « …/ui/stereotool/… » (celui du navigateur), Stereo Tool
            // sert sa page d'accueil a la place du fichier demande ; ses scripts recevaient du HTML et l'interface restait figee sur ses gabarits.
            if (name.Equals("Referer", StringComparison.OrdinalIgnoreCase))
            {
                if (UpstreamReferer(values.ToString(), port, prefix) is { } referer) message.Headers.TryAddWithoutValidation("Referer", referer);
                continue;
            }
            if (name.Equals("Origin", StringComparison.OrdinalIgnoreCase)) { message.Headers.TryAddWithoutValidation("Origin", $"http://127.0.0.1:{port}"); continue; }
            if (!message.Headers.TryAddWithoutValidation(name, values.ToArray())) message.Content?.Headers.TryAddWithoutValidation(name, values.ToArray());
        }
        // Les cookies de l'interface elle-meme passent ; le cookie de session du mandataire, jamais.
        var cookies = req.Cookies.Where(c => c.Key != CookieName(code)).Select(c => c.Key + "=" + c.Value).ToList();
        if (cookies.Count > 0) message.Headers.TryAddWithoutValidation("Cookie", string.Join("; ", cookies));
        message.Headers.Host = $"127.0.0.1:{port}";
        using var response = await _http.SendAsync(message, HttpCompletionOption.ResponseHeadersRead, ctx.RequestAborted);
        ctx.Response.StatusCode = (int)response.StatusCode;
        foreach (var (name, values) in response.Headers.Concat(response.Content.Headers))
        {
            if (HopByHop.Contains(name, StringComparer.OrdinalIgnoreCase) || name.Equals("Content-Length", StringComparison.OrdinalIgnoreCase)) continue;
            if (name.Equals("Location", StringComparison.OrdinalIgnoreCase)) { ctx.Response.Headers.Location = RewriteLocation(values.First(), port, prefix); continue; }
            if (name.Equals("Set-Cookie", StringComparison.OrdinalIgnoreCase)) { ctx.Response.Headers.Append("Set-Cookie", values.Select(v => Regex.Replace(v, @"(?i)path=/(?=;|$)", "path=" + prefix.TrimEnd('/'))).ToArray()); continue; }
            ctx.Response.Headers[name] = values.ToArray();
        }
        string? type = response.Content.Headers.ContentType?.MediaType;
        if (type is "text/html" && (response.Content.Headers.ContentLength ?? 0) <= MaxRewriteBytes)
        {
            string html = await response.Content.ReadAsStringAsync(ctx.RequestAborted);
            var bytes = Encoding.UTF8.GetBytes(RewriteHtml(html, prefix, port));
            ctx.Response.ContentLength = bytes.Length;
            ctx.Response.Headers.ContentType = "text/html; charset=utf-8";
            await ctx.Response.Body.WriteAsync(bytes, ctx.RequestAborted);
            return;
        }
        if (response.Content.Headers.ContentLength is long len) ctx.Response.ContentLength = len;
        await using var body = await response.Content.ReadAsStreamAsync(ctx.RequestAborted);
        await body.CopyToAsync(ctx.Response.Body, ctx.RequestAborted);
    }

    /// <summary>
    /// Referer du navigateur sous le prefixe (« https://serveur/api/stations/X/ui/stereotool/js/a.js ») ramene a l'adresse de Stereo Tool
    /// (« http://127.0.0.1:port/js/a.js ») ; hors du prefixe ou illisible : null, l'en-tete n'est pas transmis.
    /// </summary>
    public static string? UpstreamReferer(string referer, int port, string prefix)
    {
        if (!Uri.TryCreate(referer, UriKind.Absolute, out var uri)) return null;
        string path = uri.AbsolutePath;
        string root = prefix.TrimEnd('/');
        if (path.Equals(root, StringComparison.OrdinalIgnoreCase)) return $"http://127.0.0.1:{port}/";
        if (!path.StartsWith(prefix, StringComparison.OrdinalIgnoreCase)) return null;
        return $"http://127.0.0.1:{port}/{path[prefix.Length..]}{uri.Query}";
    }

    private static string RewriteLocation(string location, int port, string prefix)
    {
        foreach (var origin in new[] { $"http://127.0.0.1:{port}/", $"http://localhost:{port}/" })
            if (location.StartsWith(origin, StringComparison.OrdinalIgnoreCase)) return prefix + location[origin.Length..];
        if (location.StartsWith('/') && !location.StartsWith("//", StringComparison.Ordinal) && !location.StartsWith(prefix, StringComparison.Ordinal)) return prefix + location[1..];
        return location;
    }

    /// <summary>Balise base, liens absolus du site sous le prefixe, script de reecriture des URL construites en JavaScript.</summary>
    public static string RewriteHtml(string html, string prefix, int port)
    {
        string p = prefix;
        html = Regex.Replace(html, $@"https?://(127\.0\.0\.1|localhost):{port}/", p, RegexOptions.IgnoreCase);
        html = Regex.Replace(html, @"(\s(?:src|href|action|data-src)\s*=\s*)([""'])/(?!/)", m =>
        {
            string after = html.Substring(m.Index + m.Length, Math.Min(p.Length - 1, html.Length - m.Index - m.Length));
            return ("/" + after).StartsWith(p, StringComparison.Ordinal) ? m.Value : m.Groups[1].Value + m.Groups[2].Value + p;
        }, RegexOptions.IgnoreCase);
        string inject = $"<base href=\"{p}\"><script>{Shim.Replace("__PREFIX__", p)}</script>";
        var head = Regex.Match(html, @"<head(\s[^>]*)?>", RegexOptions.IgnoreCase);
        return head.Success ? html.Insert(head.Index + head.Length, inject) : inject + html;
    }

    /// <summary>Reecrit, cote navigateur, les URL du site construites en JavaScript (WebSocket, fetch, XMLHttpRequest, EventSource).</summary>
    private const string Shim = "(function(){var P='__PREFIX__';function fix(u){try{if(typeof u!=='string'){if(u&&u.url)return u;return u;}"
        + "var a=new URL(u,location.href);var same=a.hostname===location.hostname||a.hostname==='127.0.0.1'||a.hostname==='localhost';"
        + "if(!same)return u;if(a.pathname.indexOf(P)!==0)a.pathname=P+a.pathname.replace(/^\\//,'');a.host=location.host;"
        + "if(location.protocol==='https:'){if(a.protocol==='ws:')a.protocol='wss:';if(a.protocol==='http:')a.protocol='https:';}return a.toString();}catch(e){return u;}}"
        + "var W=window.WebSocket;if(W){var N=function(u,p){return p===undefined?new W(fix(u)):new W(fix(u),p);};N.prototype=W.prototype;"
        + "N.CONNECTING=0;N.OPEN=1;N.CLOSING=2;N.CLOSED=3;window.WebSocket=N;}"
        + "var F=window.fetch;if(F){window.fetch=function(i,o){return F.call(this,typeof i==='string'?fix(i):i,o);};}"
        + "var X=XMLHttpRequest.prototype.open;XMLHttpRequest.prototype.open=function(m,u){arguments[1]=fix(u);return X.apply(this,arguments);};"
        + "var E=window.EventSource;if(E){window.EventSource=function(u,o){return new E(fix(u),o);};}})();";

    private static async Task BridgeWebSocketAsync(HttpContext ctx, int port, string pathAndQuery)
    {
        using var upstream = new ClientWebSocket();
        foreach (var protocol in ctx.WebSockets.WebSocketRequestedProtocols) upstream.Options.AddSubProtocol(protocol);
        upstream.Options.SetRequestHeader("Origin", $"http://127.0.0.1:{port}");
        upstream.Options.KeepAliveInterval = TimeSpan.FromSeconds(20);
        await upstream.ConnectAsync(new Uri($"ws://127.0.0.1:{port}{pathAndQuery}"), ctx.RequestAborted);
        using var downstream = await ctx.WebSockets.AcceptWebSocketAsync(upstream.SubProtocol);
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ctx.RequestAborted);
        var a = PumpAsync(downstream, upstream, cts.Token);
        var b = PumpAsync(upstream, downstream, cts.Token);
        // Un cote ferme : on laisse l'autre relayer la fermeture (poignee de main complete), puis on coupe.
        await Task.WhenAny(a, b);
        await Task.WhenAny(Task.WhenAll(a, b), Task.Delay(2000));
        cts.Cancel();
        try { await Task.WhenAll(a, b); } catch (Exception) { }
        if (downstream.State is WebSocketState.Open or WebSocketState.CloseReceived)
        {
            try { await downstream.CloseOutputAsync(WebSocketCloseStatus.NormalClosure, null, CancellationToken.None); } catch (Exception) { }
        }
    }

    private static async Task PumpAsync(WebSocket from, WebSocket to, CancellationToken ct)
    {
        var buffer = new byte[64 * 1024];
        try
        {
            while (!ct.IsCancellationRequested && from.State is WebSocketState.Open or WebSocketState.CloseSent)
            {
                var r = await from.ReceiveAsync(buffer, ct);
                if (r.MessageType == WebSocketMessageType.Close)
                {
                    if (to.State is WebSocketState.Open or WebSocketState.CloseReceived) await to.CloseOutputAsync(r.CloseStatus ?? WebSocketCloseStatus.NormalClosure, r.CloseStatusDescription, CancellationToken.None);
                    break;
                }
                await to.SendAsync(buffer.AsMemory(0, r.Count), r.MessageType, r.EndOfMessage, ct);
            }
        }
        catch (Exception) when (ct.IsCancellationRequested || from.State is not WebSocketState.Open || to.State is not WebSocketState.Open) { }
    }

    private static Task Page(HttpContext ctx, int status, string title, string text)
    {
        ctx.Response.StatusCode = status;
        ctx.Response.ContentType = "text/html; charset=utf-8";
        ctx.Response.Headers.CacheControl = "no-store";
        string html = $"<!doctype html><html lang=\"fr\"><head><meta charset=\"utf-8\"><title>{WebUtility.HtmlEncode(title)}</title>"
            + "<style>body{font-family:Segoe UI,sans-serif;background:#1b1d21;color:#e8e8e8;padding:48px}h1{font-size:22px}p{font-size:15px;max-width:640px}</style></head>"
            + $"<body><h1>{WebUtility.HtmlEncode(title)}</h1><p>{WebUtility.HtmlEncode(text)}</p></body></html>";
        return ctx.Response.WriteAsync(html);
    }

    public void Dispose() => _http.Dispose();
}
