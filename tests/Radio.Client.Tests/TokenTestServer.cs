using System.Collections.Concurrent;
using System.Net;
using System.Net.Http;
using System.Text;
using System.Text.Json;
using Radio.Client.Core.Api;
using Radio.Contracts;

namespace Radio.Client.Tests;

/// <summary>Jetons au format JWT compact pour les tests : charge utile lisible (iat, exp), signature factice (le poste ne la verifie jamais).</summary>
internal static class TestJwt
{
    private static string B64(string json) => Convert.ToBase64String(Encoding.UTF8.GetBytes(json)).TrimEnd('=').Replace('+', '-').Replace('/', '_');

    public static string Make(DateTime issuedUtc, DateTime expiresUtc, int serial = 0)
        => B64("{\"alg\":\"HS256\",\"typ\":\"JWT\"}") + "." + B64($"{{\"sub\":\"1\",\"name\":\"julie\",\"iat\":{new DateTimeOffset(issuedUtc).ToUnixTimeSeconds()},\"exp\":{new DateTimeOffset(expiresUtc).ToUnixTimeSeconds()},\"n\":{serial}}}") + ".c2lnbmF0dXJl";
}

/// <summary>
/// Serveur d'API simule pour le renouvellement du jeton : connexion (mot de passe « secret »), POST /api/auth/refresh, et juste ce qu'il
/// faut de station (etat, heartbeat, encodeurs, sante) pour faire tourner la session et le sondage. Chaque requete est journalisee avec le
/// jeton porteur recu et le code rendu. Pannes pilotables : tout refuser (jeton expire cote serveur, compte desactive), statut ou
/// exception force sur le renouvellement, route toujours refusee.
/// </summary>
internal sealed class TokenTestServer : HttpMessageHandler
{
    private int _serial;
    public readonly ConcurrentQueue<(DateTime AtUtc, string Request, string? Bearer, HttpStatusCode Status)> Log = new();
    public readonly ConcurrentDictionary<string, bool> Valid = new();
    public Func<DateTime> Now = () => DateTime.UtcNow;
    public TimeSpan Lifetime = TimeSpan.FromHours(12);
    public UserRole Role = UserRole.Host;
    public string[] StationCodes = { "RADIO1" };
    /// <summary>Tout appel authentifie (renouvellement compris) est refuse en 401.</summary>
    public volatile bool RejectAll;
    /// <summary>Statut impose a POST /api/auth/refresh (404 : serveur 1.2 ; 503 : panne) ; null = normal.</summary>
    public HttpStatusCode? RefreshStatus;
    /// <summary>Exception levee a la place de POST /api/auth/refresh (reseau coupe) ; null = normal.</summary>
    public Exception? RefreshThrows;
    /// <summary>Route toujours refusee en 401, quel que soit le jeton.</summary>
    public string? AlwaysRefused;
    public string? LastIssued { get; private set; }

    public string Issue()
    {
        var now = Now();
        now = new DateTime(now.Ticks - now.Ticks % TimeSpan.TicksPerSecond, DateTimeKind.Utc);
        string token = TestJwt.Make(now, now + Lifetime, Interlocked.Increment(ref _serial));
        Valid[token] = true;
        LastIssued = token;
        return token;
    }

    public int Count(string requestEndsWith) => Log.Count(l => l.Request.EndsWith(requestEndsWith, StringComparison.Ordinal));
    public int Refused => Log.Count(l => l.Status == HttpStatusCode.Unauthorized);

    private UserDto User() => new(1, "julie", "Julie", Role, true, StationCodes, null);
    private IReadOnlyList<StationSummaryDto> Stations() => StationCodes.Select((c, i) => new StationSummaryDto(i + 1, c, "Ma Radio " + c, "Europe/Paris", true, 100)).ToList();
    private LoginResponse Login(string token) => new(token, TokenTimes.Read(token).ExpiresUtc!.Value, User(), Stations(), ContractVersion.Full, "test");

    private bool Authorized(string? bearer) => bearer is not null && !RejectAll && Valid.ContainsKey(bearer);

    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
    {
        string path = request.RequestUri!.AbsolutePath;
        string? bearer = request.Headers.Authorization?.Parameter;
        HttpResponseMessage response;
        try { response = await RouteAsync(request, path, bearer, ct); }
        catch (Exception)
        {
            // Panne simulee : journalisee avec le code 0, puis levee comme une vraie coupure.
            Log.Enqueue((DateTime.UtcNow, request.Method + " " + path, bearer, (HttpStatusCode)0));
            throw;
        }
        Log.Enqueue((DateTime.UtcNow, request.Method + " " + path, bearer, response.StatusCode));
        return response;
    }

    private async Task<HttpResponseMessage> RouteAsync(HttpRequestMessage request, string path, string? bearer, CancellationToken ct)
    {
        await Task.Yield();
        if (path == "/api/health") return Json(HttpStatusCode.OK, new ServerHealthDto("Ok", 60, "RADIO1", "OnAir"));
        if (path == "/api/version") return Json(HttpStatusCode.OK, new ServerInfoDto("test", ContractVersion.Full, DateTime.UtcNow, StationCodes));
        if (path == "/api/auth/login")
        {
            var body = JsonSerializer.Deserialize<LoginRequest>(await request.Content!.ReadAsStringAsync(ct), ApiClient.Json)!;
            return body.Password == "secret" ? Json(HttpStatusCode.OK, Login(Issue())) : Json(HttpStatusCode.Unauthorized, new ApiErrorDto("identifiants refusés"));
        }
        if (path == "/api/auth/refresh")
        {
            if (RefreshThrows is { } ex) throw ex;
            if (RefreshStatus is { } status) return Json(status, new ApiErrorDto("refus simulé"));
            if (!Authorized(bearer)) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("non authentifié", "jeton absent, invalide ou expiré"));
            return Json(HttpStatusCode.OK, Login(Issue()));
        }
        if (!Authorized(bearer) || path == AlwaysRefused) return Json(HttpStatusCode.Unauthorized, new ApiErrorDto("non authentifié", "jeton absent, invalide ou expiré"));
        if (path == "/api/auth/me") return Json(HttpStatusCode.OK, new { user = User(), stations = Stations() });
        if (path == "/api/stations") return Json(HttpStatusCode.OK, Stations());
        if (path == "/api/files/pige") return new HttpResponseMessage(HttpStatusCode.OK) { Content = new ByteArrayContent(new byte[] { 1, 2, 3, 4 }) };
        if (path.EndsWith("/state")) return Json(HttpStatusCode.OK, State());
        if (path.EndsWith("/heartbeat")) return Json(HttpStatusCode.OK, new HeartbeatResponse(true, DateTime.UtcNow, AirLockDto.Free(1), false, null));
        if (path.EndsWith("/encoders/status")) return Json(HttpStatusCode.OK, Array.Empty<EncoderStatusDto>());
        if (path.EndsWith("/health")) return Json(HttpStatusCode.OK, new HealthReportDto(HealthStatus.Ok, DateTime.UtcNow, Array.Empty<HealthCheckDto>(), TimeSpan.FromMinutes(1)));
        if (path.EndsWith("/upload"))
        {
            // Corps en flux : lu en entier, comme le ferait Kestrel.
            var bytes = await request.Content!.ReadAsByteArrayAsync(ct);
            return Json(HttpStatusCode.OK, bytes.Length);
        }
        return Json(HttpStatusCode.NotFound, new ApiErrorDto("inconnu", path));
    }

    private static StationStateDto State()
        => new(1, "RADIO1", DateTime.UtcNow, AirLockDto.Free(1), 0, true, Array.Empty<PlaylistEntryDto>(), null, 0, 0, 0, Array.Empty<string>());

    private static HttpResponseMessage Json(HttpStatusCode code, object body)
        => new(code) { Content = new StringContent(JsonSerializer.Serialize(body, ApiClient.Json), Encoding.UTF8, "application/json") };
}
