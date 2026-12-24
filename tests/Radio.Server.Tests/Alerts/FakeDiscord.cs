using System.Collections.Concurrent;
using System.Net;
using System.Text;
using System.Text.Json;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Hosting.Server;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Radio.Server.Core.Alerts;

namespace Radio.Server.Tests.Alerts;

/// <summary>
/// Faux Discord pour les tests d'alertes : un vrai serveur HTTP sur la boucle locale, scripte requete par requete. Aucune adresse de vrai Discord n'est jamais
/// appelee : la validation des adresses reste celle de la production, c'est le client HTTP injecte (<see cref="Client"/>) qui reecrit l'hote vers ce serveur.
/// Le gestionnaire sous-jacent est celui de la production (<see cref="DiscordWebhookClient.CreateHandler"/>) : pas de redirection suivie.
/// </summary>
internal sealed class FakeDiscord : IAsyncDisposable
{
    public sealed record Received(string Path, string OriginalHost, string Body, DateTime AtUtc)
    {
        public JsonElement Json => JsonDocument.Parse(Body).RootElement;
        public IEnumerable<JsonElement> Embeds => Json.GetProperty("embeds").EnumerateArray();
        public IEnumerable<string> Titles => Embeds.Select(e => e.GetProperty("title").GetString()!);
    }

    /// <summary>Exemples : le jeton ne doit jamais sortir ailleurs que vers ce serveur.</summary>
    public const string Token = "jeton-secret_DE-TEST-0123456789";
    public static string Url(string id = "112233445566778899", string host = "discord.com") => $"https://{host}/api/webhooks/{id}/{Token}";

    private readonly WebApplication _app;
    private readonly ConcurrentQueue<Received> _received = new();
    private readonly ConcurrentDictionary<string, string> _hosts = new();
    private int _count;

    private FakeDiscord(WebApplication app) => _app = app;

    public int Port { get; private set; }
    /// <summary>Reponse a la requete n (a partir de 1) ; par defaut 204 comme Discord.</summary>
    public Func<int, HttpContext, CancellationToken, Task>? Respond { get; set; }
    public IReadOnlyList<Received> Requests => _received.ToList();

    public static async Task<FakeDiscord> StartAsync()
    {
        var builder = WebApplication.CreateBuilder();
        builder.Logging.ClearProviders();
        builder.WebHost.ConfigureKestrel(k => k.Listen(IPAddress.Loopback, 0));
        var app = builder.Build();
        var fake = new FakeDiscord(app);
        app.Run(fake.HandleAsync);
        await app.StartAsync();
        fake.Port = new Uri(app.Services.GetRequiredService<IServer>().Features.Get<IServerAddressesFeature>()!.Addresses.First()).Port;
        return fake;
    }

    private async Task HandleAsync(HttpContext ctx)
    {
        using var reader = new StreamReader(ctx.Request.Body, Encoding.UTF8);
        string body = await reader.ReadToEndAsync();
        int n = Interlocked.Increment(ref _count);
        _received.Enqueue(new Received(ctx.Request.Path + ctx.Request.QueryString, ctx.Request.Headers["X-Original-Host"].ToString(), body, DateTime.UtcNow));
        if (Respond is { } respond) await respond(n, ctx, ctx.RequestAborted);
        else ctx.Response.StatusCode = StatusCodes.Status204NoContent;
    }

    public DiscordWebhookClient Client(TimeSpan? timeout = null)
        => new(new RedirectToFake(Port) { InnerHandler = DiscordWebhookClient.CreateHandler() }, timeout ?? TimeSpan.FromSeconds(1));

    public static Task Status(HttpContext ctx, int status) { ctx.Response.StatusCode = status; return Task.CompletedTask; }

    public async ValueTask DisposeAsync() => await _app.StopAsync(CancellationToken.None).ContinueWith(_ => _app.DisposeAsync().AsTask()).Unwrap();

    private sealed class RedirectToFake : DelegatingHandler
    {
        private readonly int _port;
        public RedirectToFake(int port) => _port = port;

        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            string host = request.RequestUri!.Host;
            request.Headers.TryAddWithoutValidation("X-Original-Host", host);
            request.RequestUri = new UriBuilder(request.RequestUri) { Scheme = "http", Host = "127.0.0.1", Port = _port }.Uri;
            return base.SendAsync(request, ct);
        }
    }
}

/// <summary>Journal des tests : tout ce qui est ecrit, pour verifier ce qui y figure et surtout ce qui n'y figure pas.</summary>
internal sealed class CapturedLog : ILoggerProvider, ILogger
{
    private readonly ConcurrentQueue<string> _lines = new();

    public IReadOnlyList<string> Lines => _lines.ToList();
    public string All => string.Join("\n", _lines);

    public ILoggerFactory Factory() => LoggerFactory.Create(b => b.AddProvider(this).SetMinimumLevel(LogLevel.Trace));

    public ILogger CreateLogger(string categoryName) => this;
    public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
    public bool IsEnabled(LogLevel logLevel) => true;

    public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
    {
        var values = state is IEnumerable<KeyValuePair<string, object?>> pairs ? string.Join(" ", pairs.Select(p => $"{p.Key}={p.Value}")) : "";
        _lines.Enqueue($"{logLevel} {formatter(state, exception)} | {values} | {exception}");
    }

    public void Dispose() { }
}
