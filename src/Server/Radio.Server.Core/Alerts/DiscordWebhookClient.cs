using System.Diagnostics;
using System.Globalization;
using System.Net;
using System.Text;
using System.Text.Json;

namespace Radio.Server.Core.Alerts;

public enum DiscordSendOutcome
{
    Sent,
    /// <summary>429 : ne rien renvoyer avant <see cref="DiscordSendResult.RetryAfter"/>.</summary>
    RateLimited,
    /// <summary>Refus definitif (webhook supprime, jeton faux, message refuse, redirection) : reessayer ne servirait a rien.</summary>
    Rejected,
    /// <summary>Panne passagere (reseau, delai, 5xx) : reessayer plus tard.</summary>
    Failed,
}

/// <summary>Resultat d'un essai. <paramref name="Reason"/> est ecrit ici en francais, sans jamais l'adresse du webhook ni le corps de la reponse.</summary>
public sealed record DiscordSendResult(DiscordSendOutcome Outcome, string Reason, int? Status = null, TimeSpan? RetryAfter = null, TimeSpan? QuietFor = null, long ElapsedMs = 0)
{
    public bool Success => Outcome == DiscordSendOutcome.Sent;
}

/// <summary>
/// Un essai d'envoi vers un webhook Discord (ADR-0053) : delai court, aucune redirection suivie, aucune exception sauf l'annulation demandee par
/// l'appelant. Le client HTTP est injectable : c'est le seul moyen, en test, de joindre autre chose que Discord.
/// </summary>
public sealed class DiscordWebhookClient : IDisposable
{
    public static readonly TimeSpan DefaultTimeout = TimeSpan.FromSeconds(5);
    private static readonly TimeSpan DefaultRetryAfter = TimeSpan.FromSeconds(5);
    private static readonly Lazy<DiscordWebhookClient> SharedClient = new(() => new DiscordWebhookClient());

    private readonly HttpClient _http;
    private readonly TimeSpan _timeout;

    public DiscordWebhookClient(HttpMessageHandler? handler = null, TimeSpan? timeout = null)
    {
        _http = new HttpClient(handler ?? CreateHandler(), disposeHandler: true) { Timeout = Timeout.InfiniteTimeSpan };
        _http.DefaultRequestHeaders.UserAgent.ParseAdd("RadioPlayout/1.0");
        _timeout = timeout ?? DefaultTimeout;
    }

    /// <summary>Client du processus (une seule reserve de connexions).</summary>
    public static DiscordWebhookClient Shared => SharedClient.Value;

    /// <summary>Gestionnaire de production : pas de redirection (elle menerait hors des hotes valides), pas de cookies, connexion bornee.</summary>
    public static SocketsHttpHandler CreateHandler() => new()
    {
        AllowAutoRedirect = false,
        UseCookies = false,
        ConnectTimeout = TimeSpan.FromSeconds(3),
        PooledConnectionLifetime = TimeSpan.FromMinutes(10),
        MaxConnectionsPerServer = 4,
    };

    public async Task<DiscordSendResult> SendAsync(DiscordWebhookUrl url, string json, CancellationToken ct = default)
    {
        var watch = Stopwatch.StartNew();
        using var timeout = CancellationTokenSource.CreateLinkedTokenSource(ct);
        timeout.CancelAfter(_timeout);
        try
        {
            using var request = new HttpRequestMessage(HttpMethod.Post, url.Uri) { Content = new StringContent(json, Encoding.UTF8, "application/json") };
            using var response = await _http.SendAsync(request, HttpCompletionOption.ResponseHeadersRead, timeout.Token);
            return await ReadAsync(response, watch, timeout.Token);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (OperationCanceledException) { return new(DiscordSendOutcome.Failed, $"Discord n'a pas répondu en {_timeout.TotalSeconds:0} s", ElapsedMs: watch.ElapsedMilliseconds); }
        catch (HttpRequestException ex)
        {
            string why = ex.HttpRequestError switch
            {
                HttpRequestError.NameResolutionError => "nom de Discord introuvable (DNS du serveur)",
                HttpRequestError.ConnectionError => "connexion à Discord impossible (sortie réseau du serveur ?)",
                HttpRequestError.SecureConnectionError => "connexion chiffrée à Discord impossible",
                _ => "échange avec Discord interrompu",
            };
            return new(DiscordSendOutcome.Failed, why, ElapsedMs: watch.ElapsedMilliseconds);
        }
        catch (Exception ex) { return new(DiscordSendOutcome.Failed, "envoi impossible (" + ex.GetType().Name + ")", ElapsedMs: watch.ElapsedMilliseconds); }
    }

    private static async Task<DiscordSendResult> ReadAsync(HttpResponseMessage response, Stopwatch watch, CancellationToken ct)
    {
        int status = (int)response.StatusCode;
        long elapsed = watch.ElapsedMilliseconds;
        if (response.IsSuccessStatusCode)
        {
            // Fin du quota annoncee par Discord : attendre plutot que provoquer un 429.
            bool exhausted = Header(response, "X-RateLimit-Remaining") == "0";
            return new(DiscordSendOutcome.Sent, "message envoyé", status, QuietFor: exhausted ? Seconds(Header(response, "X-RateLimit-Reset-After")) : null, ElapsedMs: elapsed);
        }
        if (response.StatusCode == HttpStatusCode.TooManyRequests)
        {
            var wait = await RetryAfterAsync(response, ct);
            return new(DiscordSendOutcome.RateLimited, $"Discord limite les envois : nouvel essai possible dans {Math.Ceiling(wait.TotalSeconds):0} s", status, RetryAfter: wait, ElapsedMs: elapsed);
        }
        return status switch
        {
            >= 300 and < 400 => new(DiscordSendOutcome.Rejected, "redirection refusée : ce n'est pas la réponse attendue de Discord", status, ElapsedMs: elapsed),
            401 or 403 => new(DiscordSendOutcome.Rejected, $"Discord refuse ce webhook ({status}) : jeton faux ou révoqué", status, ElapsedMs: elapsed),
            404 => new(DiscordSendOutcome.Rejected, "webhook introuvable (404) : supprimé côté Discord ?", status, ElapsedMs: elapsed),
            >= 400 and < 500 => new(DiscordSendOutcome.Rejected, $"Discord refuse le message ({status})", status, ElapsedMs: elapsed),
            _ => new(DiscordSendOutcome.Failed, $"Discord répond {status}", status, ElapsedMs: elapsed),
        };
    }

    /// <summary>Attente demandee par un 429 : en-tete Retry-After (secondes, decimales acceptees, ou date), sinon <c>retry_after</c> du corps, sinon 5 s.</summary>
    private static async Task<TimeSpan> RetryAfterAsync(HttpResponseMessage response, CancellationToken ct)
    {
        if (Seconds(Header(response, "Retry-After")) is { } header) return header;
        if (response.Headers.RetryAfter?.Date is { } date) return date > DateTimeOffset.UtcNow ? date - DateTimeOffset.UtcNow : TimeSpan.Zero;
        try
        {
            using var body = await response.Content.ReadAsStreamAsync(ct);
            var buffer = new byte[4096];
            int read = await body.ReadAtLeastAsync(buffer, buffer.Length, throwOnEndOfStream: false, ct);
            using var doc = JsonDocument.Parse(buffer.AsMemory(0, read));
            if (doc.RootElement.TryGetProperty("retry_after", out var value) && value.TryGetDouble(out double s) && s >= 0) return TimeSpan.FromSeconds(s);
        }
        catch (JsonException) { }
        catch (IOException) { }
        return DefaultRetryAfter;
    }

    private static string? Header(HttpResponseMessage response, string name)
        => response.Headers.TryGetValues(name, out var values) ? values.FirstOrDefault()?.Trim() : null;

    private static TimeSpan? Seconds(string? text)
        => double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out double s) && s >= 0 && s <= 86_400 ? TimeSpan.FromSeconds(s) : null;

    public void Dispose() => _http.Dispose();
}
