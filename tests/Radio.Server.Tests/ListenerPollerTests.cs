using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Core.Encoders;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Lecture des compteurs d'auditeurs des serveurs de flux (ADR-0031) : Icecast 2, SHOUTcast v2 et v1. Sans reseau.</summary>
public sealed class ListenerPollerTests
{
    [Fact]
    public void Icecast_status_json_gives_the_listeners_of_the_mount_object_or_array()
    {
        string single = """{"icestats":{"admin":"x","host":"h","source":{"listenurl":"http://h:8000/live","listeners":42,"server_name":"Ma radio"}}}""";
        ListenerPoller.ParseIcecast(single, "/live").Should().Be(42);
        ListenerPoller.ParseIcecast(single, "live").Should().Be(42, "avec ou sans barre oblique");
        ListenerPoller.ParseIcecast(single, "/autre").Should().Be(42, "une seule source : c'est la notre");

        string many = """{"icestats":{"source":[{"listenurl":"http://h:8000/live","listeners":42},{"listenurl":"http://h:8000/aac","listeners":7}]}}""";
        ListenerPoller.ParseIcecast(many, "/aac").Should().Be(7);
        ListenerPoller.ParseIcecast(many, "/live").Should().Be(42);
        ListenerPoller.ParseIcecast(many, "/inconnu").Should().BeNull("plusieurs sources, aucune ne correspond : inconnu, jamais un zero invente");
        ListenerPoller.ParseIcecast("""{"icestats":{"host":"h"}}""", "/live").Should().BeNull("aucune source connectee");
    }

    [Fact]
    public async Task A_relay_of_the_secours_is_not_counted_as_a_listener()
    {
        // Relais (ADR-0051) : ffmpeg ecoute le montage local ; ce n'est pas un auditeur de la radio. Sans sortie joignable, le total reste inconnu, jamais un zero invente.
        var listener = new System.Net.Sockets.TcpListener(System.Net.IPAddress.Loopback, 0);
        listener.Start();
        int port = ((System.Net.IPEndPoint)listener.LocalEndpoint).Port;
        using var cts = new CancellationTokenSource();
        _ = Task.Run(async () =>
        {
            while (!cts.IsCancellationRequested)
            {
                try
                {
                    using var c = await listener.AcceptTcpClientAsync(cts.Token);
                    var s = c.GetStream();
                    await s.ReadAsync(new byte[1024], cts.Token);
                    await s.WriteAsync(System.Text.Encoding.ASCII.GetBytes("HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n" + """{"icestats":{"source":{"listenurl":"http://h:8000/live","listeners":5,"stream_start":"x"}}}"""), cts.Token);
                }
                catch (Exception) { return; }
            }
        }, cts.Token);
        var local = new EncoderProfileDto(1, 1, "web", true, StreamServerKind.Icecast2, "127.0.0.1", port, "/live", "source", "", StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, null, null, EncoderSignalSource.Processed);
        await using var poller = new ListenerPoller(_ => Task.FromResult(new List<EncoderProfileDto> { local }), TimeSpan.FromMilliseconds(50), internalListeners: _ => Task.FromResult(2));
        poller.Start();
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (poller.Current is null && sw.Elapsed.TotalSeconds < 10) await Task.Delay(20);
        poller.Current.Should().Be(3);
        cts.Cancel();
        listener.Stop();
    }

    [Fact]
    public void Listeners_are_counted_on_the_public_mount_when_the_profile_only_feeds_an_input_mount()
    {
        // ADR-0040 : le serveur alimente /live-in en FLAC (seul auditeur : Stereo Tool), le public ecoute /live tenu par Stereo Tool.
        var input = new EncoderProfileDto(1, 1, "stereotool-in", true, StreamServerKind.Icecast2, "127.0.0.1", 8000, "/live-in", "source", "", StreamCodec.Flac, 128, 48000, 2, null, null, null, null, false, MetadataMode.Delayed, 8, null, null, "/live");
        ListenerPoller.PublicMount(input).Should().Be("/live");
        ListenerPoller.PublicMount(input with { MetadataMount = null }).Should().Be("/live-in");
        string json = """{"icestats":{"source":[{"listenurl":"http://h:8000/live-in","listeners":1},{"listenurl":"http://h:8000/live","listeners":57}]}}""";
        ListenerPoller.ParseIcecast(json, ListenerPoller.PublicMount(input)).Should().Be(57);
        ListenerPoller.ParseIcecast(json, input.Mount).Should().Be(1, "sans mount public, on compterait l'entree : un seul auditeur, Stereo Tool");
    }

    [Fact]
    public void Shoutcast_v2_json_and_v1_seven_html_are_read()
    {
        ListenerPoller.ParseShoutcast("""{"currentlisteners":13,"peaklisteners":40}""").Should().Be(13);
        ListenerPoller.ParseShoutcast("""{"streams":[{"id":1,"currentlisteners":5},{"id":2,"currentlisteners":8}]}""").Should().Be(13);
        ListenerPoller.ParseShoutcast("""{"version":"2.6"}""").Should().BeNull();
        ListenerPoller.ParseShoutcastV1("<HTML><body>27,1,45,100,20,128,Artiste - Titre</body></html>").Should().Be(27);
        ListenerPoller.ParseShoutcastV1("<html><body>garbage</body></html>").Should().BeNull();
    }

    [Fact]
    public async Task Unreachable_server_yields_null_and_the_poller_exposes_nothing()
    {
        var profile = new EncoderProfileDto(1, 1, "test", true, StreamServerKind.Icecast2, "127.0.0.1", 1, "/live", "source", "", StreamCodec.Mp3, 128, 48000, 2, null, null, null, null, false, MetadataMode.Delayed, 8, null, null);
        (await ListenerPoller.CountAsync(profile, CancellationToken.None)).Should().BeNull();
        await using var poller = new ListenerPoller(_ => Task.FromResult(new List<EncoderProfileDto>()), TimeSpan.FromMilliseconds(50));
        poller.Current.Should().BeNull("rien n'a encore ete releve");
        poller.Start();
        await Task.Delay(150);
        poller.Current.Should().BeNull("aucun encodeur : inconnu");
    }
}
