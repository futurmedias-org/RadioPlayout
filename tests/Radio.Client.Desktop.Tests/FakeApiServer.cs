using System.Net;
using System.Text;
using System.Text.Json;
using Radio.Contracts;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Serveur simule : rend une reponse par requete (methode, chemin), note les requetes (en-tetes, corps). Aucun reseau.
/// </summary>
internal sealed class FakeApiServer : HttpMessageHandler
{
    public static readonly JsonSerializerOptions Json = new(JsonSerializerDefaults.Web);

    public sealed record Seen(HttpMethod Method, string PathAndQuery, string? Authorization, string? Contract, string? Body);

    public List<Seen> Requests { get; } = new();
    /// <summary>Reponse a une requete (null = 404 sans corps, comme une route inconnue d'un serveur anterieur).</summary>
    public Func<HttpMethod, string, string?, HttpResponseMessage?> Respond { get; set; } = (_, _, _) => null;
    /// <summary>Panne reseau simulee : chaque requete leve cette exception.</summary>
    public Exception? Fault { get; set; }
    /// <summary>Temps de reponse simule d'une route (chemin et requete) ; l'annulation du client l'interrompt, comme un vrai delai depasse.</summary>
    public Func<string, TimeSpan>? Latency { get; set; }

    protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken cancellationToken)
    {
        string? body = request.Content is null ? null : await request.Content.ReadAsStringAsync(cancellationToken);
        string path = request.RequestUri!.PathAndQuery;
        Requests.Add(new Seen(request.Method, path, request.Headers.Authorization?.ToString(),
            request.Headers.TryGetValues("X-Radio-Contract", out var c) ? c.FirstOrDefault() : null, body));
        if (Fault is not null) throw Fault;
        if (Latency?.Invoke(path) is { } wait && wait > TimeSpan.Zero) await Task.Delay(wait, cancellationToken);
        return Respond(request.Method, path, body) ?? new HttpResponseMessage(HttpStatusCode.NotFound);
    }

    public static HttpResponseMessage Ok<T>(T value, HttpStatusCode status = HttpStatusCode.OK)
        => new(status) { Content = new StringContent(JsonSerializer.Serialize(value, Json), Encoding.UTF8, "application/json") };

    public static HttpResponseMessage Error(HttpStatusCode status, string error, string? detail = null)
        => Ok(new ApiErrorDto(error, detail), status);

    /// <summary>Un serveur du contrat donne : version et connexion ; le reste par <paramref name="more"/>.</summary>
    public static FakeApiServer Modern(Func<HttpMethod, string, string?, HttpResponseMessage?>? more = null, string contract = "1.10")
    {
        var server = new FakeApiServer();
        server.Respond = (m, p, b) =>
        {
            if (p == "/api/version") return Ok(new ServerInfoDto("0.2.0", contract, DateTime.UtcNow, new[] { "RADIO" }));
            if (p == "/api/auth/login")
                return Ok(new LoginResponse("a.b.c", DateTime.UtcNow.AddHours(12), new UserDto(1, "julie", "Julie", UserRole.Admin, true, Array.Empty<string>(), null),
                    new[] { new StationSummaryDto(1, "RADIO", "Radio", "Europe/Paris", true, 10) }, contract, "0.2.0"));
            return more?.Invoke(m, p, b);
        };
        return server;
    }
}
