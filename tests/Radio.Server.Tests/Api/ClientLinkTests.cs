using System.Net;
using System.Net.WebSockets;
using System.Text;
using FluentAssertions;
using Microsoft.AspNetCore.Builder;
using Microsoft.AspNetCore.Hosting;
using Microsoft.AspNetCore.Hosting.Server;
using Microsoft.AspNetCore.Hosting.Server.Features;
using Microsoft.AspNetCore.Http;
using Microsoft.Extensions.DependencyInjection;
using Microsoft.Extensions.Logging;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Lien poste -> serveur (ADR-0042) : message WebSocket fragmente au milieu d'un caractere accentue, compression proposee, recul de
/// reconnexion borne avec alea, heartbeat demarre meme si le serveur ne repond pas au premier contact.
/// </summary>
public sealed class ClientLinkTests
{
    [Fact]
    public async Task A_message_split_inside_an_accented_character_is_decoded_whole_and_deflate_is_offered()
    {
        const string text = "Écran pub — Élodie à l'antenne";
        string? extensions = null;
        var builder = WebApplication.CreateBuilder();
        builder.Logging.ClearProviders();
        builder.WebHost.ConfigureKestrel(k => k.Listen(IPAddress.Loopback, 0));
        await using var app = builder.Build();
        app.UseWebSockets();
        app.Map("/ws/stations/RADIO", async (HttpContext ctx) =>
        {
            extensions = ctx.Request.Headers["Sec-WebSocket-Extensions"].ToString();
            using var socket = await ctx.WebSockets.AcceptWebSocketAsync();
            // UTF-8 brut (le serialiseur par defaut echapperait les accents en É et le message serait tout ASCII).
            byte[] json = Encoding.UTF8.GetBytes("{\"type\":\"incident\",\"atUtc\":\"2026-10-21T10:00:00Z\",\"data\":{\"message\":\"" + text + "\"}}");
            // Coupe entre les deux octets du premier « É » (0xC3 0x89).
            int cut = Array.IndexOf(json, (byte)0xC3) + 1;
            if (cut <= 0) throw new InvalidOperationException("le message de test doit contenir un caractere sur deux octets");
            await socket.SendAsync(json.AsMemory(0, cut), WebSocketMessageType.Text, false, CancellationToken.None);
            await socket.SendAsync(json.AsMemory(cut), WebSocketMessageType.Text, true, CancellationToken.None);
            try { await socket.ReceiveAsync(new byte[16], ctx.RequestAborted); } catch (Exception) { }
        });
        await app.StartAsync();
        var address = new Uri(app.Services.GetRequiredService<IServer>().Features.Get<IServerAddressesFeature>()!.Addresses.First());

        using var api = new ApiClient(address);
        var link = new HttpStationLink(api, "RADIO");
        var received = new TaskCompletionSource<string>(TaskCreationOptions.RunContinuationsAsynchronously);
        link.EventReceived += (type, data) => { if (type == "incident") received.TrySetResult(data.GetProperty("message").GetString()!); };
        link.StartWebSocket();

        (await received.Task.WaitAsync(TimeSpan.FromSeconds(10))).Should().Be(text);
        extensions.Should().Contain("permessage-deflate");
        await link.DisposeAsync();
    }

    [Fact]
    public void Reconnect_delay_grows_to_ten_seconds_at_most_with_a_quarter_of_jitter()
    {
        var random = new Random(42);
        for (int failures = 0; failures < 12; failures++)
        {
            double nominal = Math.Min(10, Math.Pow(2, Math.Min(failures, 4)));
            for (int i = 0; i < 50; i++)
                HttpStationLink.ReconnectDelay(failures, random).TotalSeconds.Should().BeInRange(nominal * 0.75, nominal * 1.25);
        }
        var delays = Enumerable.Range(0, 20).Select(_ => HttpStationLink.ReconnectDelay(5, random)).Distinct().Count();
        delays.Should().BeGreaterThan(1, "deux postes ne retentent pas a la meme seconde");
    }

    [Fact]
    public async Task Heartbeat_starts_even_when_the_server_does_not_answer_the_first_state_request()
    {
        var link = new DownLink();
        string dir = Path.Combine(Path.GetTempPath(), "radio-client-link-" + Guid.NewGuid().ToString("N"));
        var session = new ClientSession(link, new ClientSessionOptions("poste", "Poste", 1, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.json"),
            HeartbeatInterval: TimeSpan.FromMilliseconds(20)));
        try
        {
            var start = () => session.StartAsync();
            await start.Should().ThrowAsync<IOException>("l'erreur du premier contact est rendue a l'appelant");
            var deadline = DateTime.UtcNow.AddSeconds(5);
            while (Volatile.Read(ref link.Heartbeats) < 3 && DateTime.UtcNow < deadline) await Task.Delay(20);
            link.Heartbeats.Should().BeGreaterThanOrEqualTo(3, "le heartbeat tourne et retrouvera le serveur a son retour");
            session.Link.Should().Be(LinkState.Degraded);
        }
        finally
        {
            await session.DisposeAsync();
            try { Directory.Delete(dir, true); } catch (Exception) { }
        }
    }

    /// <summary>Serveur en cours de redemarrage : rien ne repond.</summary>
    private sealed class DownLink : IStationLink
    {
        public int Heartbeats;
        public Task<StationStateDto> GetStateAsync(CancellationToken ct = default) => throw new IOException("serveur injoignable (simulation)");
        public Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest request, CancellationToken ct = default)
        {
            Interlocked.Increment(ref Heartbeats);
            throw new IOException("serveur injoignable (simulation)");
        }
        public Task<LockResult> RequestControlAsync(string clientId, string clientName, bool force, CancellationToken ct = default) => throw new IOException("serveur injoignable");
        public Task<bool> ReleaseControlAsync(string clientId, Guid token, CancellationToken ct = default) => throw new IOException("serveur injoignable");
        public Task<int> PushAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default) => throw new IOException("serveur injoignable");
    }
}
