using System.Collections.Concurrent;
using System.Net;
using System.Net.Sockets;
using System.Net.WebSockets;
using System.Text;
using System.Text.Json;
using Radio.Client.Core.Api;
using Radio.Contracts;

namespace Radio.Client.Tests;

/// <summary>
/// Serveur d'API simule sur un vrai port local (HttpListener sur localhost) pour l'hebergement des stations (contrat 1.15) : la liste des
/// stations porte l'etat de TEST ; les points d'entree d'antenne (etat, heartbeat, encodeurs, sante, Stereo Tool) et le WebSocket repondent
/// 404 « station_not_hosted » tant que l'antenne ne tourne pas, les donnees (categories) repondent toujours. Le WebSocket est un vrai : etat
/// pousse a l'ouverture, fermeture 1001 « station_not_hosted » quand la station s'arrete. Chaque requete est journalisee.
/// </summary>
internal sealed class HostingTestServer : IAsyncDisposable
{
    private readonly HttpListener _listener = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly List<WebSocket> _sockets = new();
    private readonly Task _loop;

    public HostingTestServer(string code = "TEST-1", string state = StationHostingStates.Stopped, string? reason = "station désactivée")
    {
        Code = code;
        State = state;
        Reason = reason;
        int port = FreePort();
        BaseAddress = new Uri($"http://localhost:{port}");
        _listener.Prefixes.Add($"http://localhost:{port}/");
        _listener.Start();
        _loop = Task.Run(LoopAsync);
    }

    public Uri BaseAddress { get; }
    public string Code { get; }
    /// <summary>Etat de l'antenne de la station (StationHostingStates) ; onAir = les points d'entree d'antenne repondent.</summary>
    public volatile string State;
    public volatile string? Reason;
    /// <summary>Faux : la station n'est pas dans GET /api/stations (desactivee) ; l'etat se lit alors par S/state.</summary>
    public volatile bool Listed = true;
    public bool IsOnAir => State == StationHostingStates.OnAir;
    public readonly ConcurrentQueue<(DateTime AtUtc, string Request, int Status)> Log = new();
    public int WebSocketAccepted;
    public int WebSocketRefused;

    public int Count(string requestEndsWith) => Log.Count(l => l.Request.EndsWith(requestEndsWith, StringComparison.Ordinal));
    public int CountSince(DateTime utc, string requestEndsWith) => Log.Count(l => l.AtUtc >= utc && l.Request.EndsWith(requestEndsWith, StringComparison.Ordinal));

    /// <summary>La station s'arrete (desactivee) : chaque WebSocket ouvert recoit la fermeture 1001 « station_not_hosted ».</summary>
    public async Task StopStationAsync(string reason = "station désactivée")
    {
        State = StationHostingStates.Stopped;
        Reason = reason;
        List<WebSocket> open;
        lock (_sockets) { open = _sockets.ToList(); _sockets.Clear(); }
        foreach (var ws in open)
        {
            using var limit = new CancellationTokenSource(TimeSpan.FromSeconds(3));
            try { await ws.CloseAsync(WebSocketCloseStatus.EndpointUnavailable, ApiErrorCodes.StationNotHosted, limit.Token); }
            catch (Exception) { ws.Abort(); }
        }
    }

    public StationSummaryDto Summary() => new(1, Code, "Radio Test", "Europe/Paris", true, 12, IsOnAir, State, IsOnAir ? null : Reason, IsOnAir ? "https://flux.exemple/test-1" : null);

    private static int FreePort()
    {
        var l = new TcpListener(IPAddress.Loopback, 0);
        l.Start();
        int port = ((IPEndPoint)l.LocalEndpoint).Port;
        l.Stop();
        return port;
    }

    private async Task LoopAsync()
    {
        while (!_cts.IsCancellationRequested)
        {
            HttpListenerContext ctx;
            try { ctx = await _listener.GetContextAsync(); }
            catch (Exception) { break; }
            _ = Task.Run(() => HandleAsync(ctx));
        }
    }

    private async Task HandleAsync(HttpListenerContext ctx)
    {
        string path = ctx.Request.Url!.AbsolutePath;
        string request = ctx.Request.HttpMethod + " " + path;
        int status = 200;
        try
        {
            if (path == $"/ws/stations/{Code}")
            {
                if (!IsOnAir || !ctx.Request.IsWebSocketRequest)
                {
                    Interlocked.Increment(ref WebSocketRefused);
                    status = 404;
                    Log.Enqueue((DateTime.UtcNow, request, status));
                    await WriteAsync(ctx, 404, NotHosted());
                    return;
                }
                Interlocked.Increment(ref WebSocketAccepted);
                Log.Enqueue((DateTime.UtcNow, request, 101));
                await ServeSocketAsync(ctx);
                return;
            }
            object? body;
            (status, body) = Route(ctx.Request.HttpMethod, path);
            Log.Enqueue((DateTime.UtcNow, request, status));
            await WriteAsync(ctx, status, body);
        }
        catch (Exception)
        {
            try { ctx.Response.Abort(); } catch (Exception) { }
        }
    }

    private (int, object?) Route(string method, string path)
    {
        string s = $"/api/stations/{Code}";
        if (path == "/api/version") return (200, new ServerInfoDto("test", ContractVersion.Full, DateTime.UtcNow, new[] { Code }));
        if (path == "/api/auth/login")
            return (200, new LoginResponse("jeton-essai", DateTime.UtcNow.AddHours(12), User(), Listed ? new[] { Summary() } : Array.Empty<StationSummaryDto>(), ContractVersion.Full, "test"));
        if (path == "/api/stations") return (200, Listed ? new[] { Summary() } : Array.Empty<StationSummaryDto>());
        // Donnees de la station : servies qu'elle tourne ou non.
        if (path == s + "/categories") return (200, Array.Empty<CategoryDto>());
        if (!path.StartsWith(s + "/", StringComparison.Ordinal)) return (404, new ApiErrorDto("inconnu", path));
        // Points d'entree d'antenne.
        if (!IsOnAir) return (404, NotHosted());
        string rest = path[s.Length..];
        return rest switch
        {
            "/state" => (200, StateDto()),
            "/heartbeat" => (200, new HeartbeatResponse(true, DateTime.UtcNow, AirLockDto.Free(1), false, null)),
            "/encoders/status" => (200, Array.Empty<EncoderStatusDto>()),
            "/health" => (200, new HealthReportDto(HealthStatus.Ok, DateTime.UtcNow, Array.Empty<HealthCheckDto>(), TimeSpan.FromMinutes(1))),
            _ => (404, new ApiErrorDto("inconnu", path)),
        };
    }

    private ApiErrorDto NotHosted() => new("station non tenue par ce serveur", $"{Code} : {Words()}{(Reason is null ? "" : " — " + Reason)}", ContractVersion.Full, ApiErrorCodes.StationNotHosted);

    private string Words() => State switch
    {
        StationHostingStates.Starting => "démarrage en cours",
        StationHostingStates.Pending => "en attente",
        StationHostingStates.Error => "en erreur",
        _ => "arrêtée",
    };

    private static UserDto User() => new(1, "julie", "Julie", UserRole.Host, true, Array.Empty<string>(), null);

    public StationStateDto StateDto()
    {
        var entry = new PlaylistEntryDto(1, 101, ItemKind.Music, "Titre d'essai", "Artiste", "/media/1.mp3", 180_000, new CuePointsDto(0, 180_000, null, null, 177_000, null, null, 0),
            0, null, 0, 2, null, DateTime.UtcNow.AddSeconds(-30), null, null);
        return new StationStateDto(1, Code, DateTime.UtcNow, AirLockDto.Free(1), 0, true, new[] { entry }, 1, 150_000, 30_000, 0, Array.Empty<string>());
    }

    private async Task ServeSocketAsync(HttpListenerContext ctx)
    {
        var wsCtx = await ctx.AcceptWebSocketAsync(subProtocol: null);
        var ws = wsCtx.WebSocket;
        lock (_sockets) _sockets.Add(ws);
        try
        {
            byte[] first = JsonSerializer.SerializeToUtf8Bytes(new WsMessageDto("state", DateTime.UtcNow, StateDto()), ApiClient.Json);
            await ws.SendAsync(first, WebSocketMessageType.Text, true, _cts.Token);
            var buffer = new byte[4096];
            while (ws.State == WebSocketState.Open)
            {
                var r = await ws.ReceiveAsync(buffer, _cts.Token);
                if (r.MessageType == WebSocketMessageType.Close) break;
            }
        }
        catch (Exception) { }
        finally
        {
            lock (_sockets) _sockets.Remove(ws);
        }
    }

    private static async Task WriteAsync(HttpListenerContext ctx, int status, object? body)
    {
        byte[] bytes = Encoding.UTF8.GetBytes(JsonSerializer.Serialize(body, body?.GetType() ?? typeof(object), ApiClient.Json));
        ctx.Response.StatusCode = status;
        ctx.Response.ContentType = "application/json; charset=utf-8";
        ctx.Response.ContentLength64 = bytes.Length;
        await ctx.Response.OutputStream.WriteAsync(bytes);
        ctx.Response.Close();
    }

    private int _disposed;

    public async ValueTask DisposeAsync()
    {
        if (Interlocked.Exchange(ref _disposed, 1) == 1) return;
        _cts.Cancel();
        List<WebSocket> open;
        lock (_sockets) { open = _sockets.ToList(); _sockets.Clear(); }
        foreach (var ws in open) ws.Abort();
        try { _listener.Stop(); _listener.Close(); } catch (Exception) { }
        try { await _loop; } catch (Exception) { }
        _cts.Dispose();
    }
}
