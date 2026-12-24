using System.Diagnostics;
using System.Net;
using System.Net.Sockets;
using System.Text;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Diagnostics;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>Encodeurs de flux contre des mini-serveurs Icecast / SHOUTcast en boucle locale : poignee de main, octets, reconnexion, metadonnees.</summary>
public sealed class StreamEncoderTests
{
    /// <summary>Ce texte s'affiche tel quel : etat de la sortie dans l'administration et au poste, incidents.</summary>
    [Fact]
    public async Task A_refused_connection_is_written_in_french_with_its_accents()
    {
        var free = new TcpListener(IPAddress.Loopback, 0);
        free.Start();
        int port = ((IPEndPoint)free.LocalEndpoint).Port;
        free.Stop();
        using var sink = new IcecastSink(new SinkOptions("127.0.0.1", port, "/radio", "source", "x", "audio/mpeg", 128, 48000, 2, null, null, null, null, false), TimeSpan.FromSeconds(3));
        var failure = await Assert.ThrowsAsync<IOException>(() => sink.ConnectAsync(CancellationToken.None));
        failure.Message.Should().StartWith($"connexion à 127.0.0.1:{port} : ");
    }

    private static readonly AudioFormat Fmt = new(48000, 2);
    private static readonly string? Ffmpeg = FfmpegDecoderFactory.Locate();

    private static EncoderProfileDto Profile(int port, string name = "test", StreamServerKind kind = StreamServerKind.Icecast2, StreamCodec codec = StreamCodec.Mp3, string password = "hackme",
        MetadataMode metadata = MetadataMode.Immediate, int delay = 0, string mount = "/live", string? metadataMount = null)
        => new(1, 1, name, true, kind, "127.0.0.1", port, mount, "source", password, codec, 96, 48000, 2, "Radio Test", "Flux de test", "Pop", "https://example.test", false, metadata, delay, null, null, metadataMount);

    private static StreamEncoderOptions Fast => new(ConnectTimeout: TimeSpan.FromSeconds(3), MaxBackoff: TimeSpan.FromSeconds(4));

    private static async Task<bool> WaitAsync(Func<bool> condition, double seconds)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed.TotalSeconds < seconds)
        {
            if (condition()) return true;
            await Task.Delay(50);
        }
        return condition();
    }

    private static int FreePortPair()
    {
        for (int i = 0; i < 50; i++)
        {
            var l = new TcpListener(IPAddress.Loopback, 0);
            l.Start();
            int p = ((IPEndPoint)l.LocalEndpoint).Port;
            l.Stop();
            try { var l2 = new TcpListener(IPAddress.Loopback, p + 1); l2.Start(); l2.Stop(); return p; } catch (SocketException) { }
        }
        throw new InvalidOperationException("pas de paire de ports libre");
    }

    [SkippableFact]
    public async Task Icecast_mp3_handshake_headers_and_bytes_flow()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer();
        server.Start();
        var statuses = new List<EncoderState>();
        await using var enc = new StreamEncoder(Profile(server.Port), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        enc.StatusChanged += s => statuses.Add(s.State);
        enc.Start();
        (await WaitAsync(() => server.BytesReceived > 24_000, 10)).Should().BeTrue($"octets recus : {server.BytesReceived}, statut : {enc.Status.State} {enc.Status.LastError}");
        var status = enc.Status;
        status.State.Should().Be(EncoderState.Streaming);
        status.BytesSent.Should().BeGreaterThan(0);
        status.ConnectedSinceUtc.Should().NotBeNull();
        status.Target.Should().Be($"icecast://127.0.0.1:{server.Port}/live");
        status.Format.Should().Be("MP3 96 kb/s");
        statuses.Should().ContainInOrder(EncoderState.Connecting, EncoderState.Streaming);
        server.SourceConnections.Should().Be(1);
        server.LastMount.Should().Be("/live");
        server.LastContentType.Should().Be("audio/mpeg");
        var req = server.Requests.First(r => r.Method == "SOURCE");
        req.Headers["ice-name"].Should().Be("Radio Test");
        req.Headers["ice-audio-info"].Should().Be("bitrate=96;channels=2;samplerate=48000");
        req.Headers["ice-public"].Should().Be("0");
        server.FirstBytes[0].Should().Be(0xFF, "trame MP3 (sync)");
        (server.FirstBytes[1] & 0xE0).Should().Be(0xE0);
        // Debit : ~12 ko/s a 96 kb/s ; en 2 s de plus on doit recevoir au moins 12 ko de plus.
        long before = server.BytesReceived;
        await Task.Delay(2000);
        (server.BytesReceived - before).Should().BeGreaterThan(12_000);
    }

    [SkippableFact]
    public async Task Wrong_password_retries_with_exponential_backoff_and_reports_401()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer(password: "bon");
        server.Start();
        await using var enc = new StreamEncoder(Profile(server.Port, password: "mauvais"), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        enc.Start();
        (await WaitAsync(() => enc.Status.State == EncoderState.Retrying, 5)).Should().BeTrue();
        enc.Status.LastError.Should().Contain("401");
        enc.Status.NextRetryUtc.Should().NotBeNull();
        await Task.Delay(3600);
        int attempts = server.Requests.Count(r => r.Method == "SOURCE");
        attempts.Should().BeInRange(2, 3, "recul 1 s puis 2 s : 3 tentatives au plus en 3,6 s");
        server.BytesReceived.Should().Be(0);
    }

    [SkippableFact]
    public async Task Stream_reconnects_after_the_server_drops_it()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer();
        server.Start();
        await using var enc = new StreamEncoder(Profile(server.Port), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        enc.Start();
        (await WaitAsync(() => server.BytesReceived > 5000, 10)).Should().BeTrue();
        server.DropSources();
        (await WaitAsync(() => server.SourceConnections == 2 && enc.Status.State == EncoderState.Streaming, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");
        enc.Status.Reconnects.Should().Be(1);
        long before = server.BytesReceived;
        (await WaitAsync(() => server.BytesReceived > before + 5000, 10)).Should().BeTrue("le flux repart");
    }

    [SkippableFact]
    public async Task Metadata_is_sent_immediately_or_after_the_configured_delay_with_utf8_intact()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer();
        server.Start();
        await using var delayed = new StreamEncoder(Profile(server.Port, "delayed", metadata: MetadataMode.Delayed, delay: 2), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        delayed.Start();
        (await WaitAsync(() => delayed.Status.State == EncoderState.Streaming, 10)).Should().BeTrue();
        delayed.SetMetadata("Angèle - Bruxelles je t'aime & co");
        await Task.Delay(700);
        server.Metadata.Should().BeEmpty("pas avant le delai");
        (await WaitAsync(() => server.Metadata.Count == 1, 5)).Should().BeTrue();
        server.Metadata.Single().Should().Be("Angèle - Bruxelles je t'aime & co");
        delayed.Status.LastMetadata.Should().Be("Angèle - Bruxelles je t'aime & co");
        var req = server.Requests.Last(r => r.Path.StartsWith("/admin/metadata"));
        req.Path.Should().Contain("mount=%2Flive").And.Contain("mode=updinfo").And.Contain("charset=UTF-8", "le titre part en UTF-8 : sans ce paramètre, Icecast le lit en Latin-1 et abîme les accents");
        req.Headers.Should().ContainKey("Authorization");

        // Un second titre pendant l'attente remplace le premier : un seul envoi.
        delayed.SetMetadata("Titre A");
        await Task.Delay(300);
        delayed.SetMetadata("Titre B");
        (await WaitAsync(() => server.Metadata.Count == 2, 5)).Should().BeTrue();
        await Task.Delay(2500);
        server.Metadata.Count.Should().Be(2);
        server.Metadata.Last().Should().Be("Titre B");

        await using var off = new StreamEncoder(Profile(server.Port, "off", metadata: MetadataMode.Off, mount: "/off"), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        off.Start();
        (await WaitAsync(() => off.Status.State == EncoderState.Streaming, 10)).Should().BeTrue();
        off.SetMetadata("Jamais envoye");
        await Task.Delay(800);
        server.Metadata.Should().NotContain("Jamais envoye");
    }

    [SkippableFact]
    public async Task Shoutcast_v1_handshake_icy_headers_and_admin_metadata()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        int basePort = FreePortPair();
        using var server = new MiniShoutcastServer(basePort);
        server.Start();
        await using var enc = new StreamEncoder(Profile(basePort, kind: StreamServerKind.Shoutcast, mount: ""), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        enc.Start();
        (await WaitAsync(() => server.BytesReceived > 10_000, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");
        server.LastIcyHeaders["icy-br"].Should().Be("96");
        server.LastIcyHeaders["icy-name"].Should().Be("Radio Test");
        server.LastIcyHeaders["content-type"].Should().Be("audio/mpeg");
        enc.SetMetadata("Stromae - Alors on danse");
        (await WaitAsync(() => server.Metadata.Count == 1, 5)).Should().BeTrue();
        server.Metadata.Single().Should().Be("Stromae - Alors on danse");

        await using var bad = new StreamEncoder(Profile(basePort, "bad", kind: StreamServerKind.Shoutcast, mount: "", password: "faux"), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        bad.Start();
        (await WaitAsync(() => bad.Status.State == EncoderState.Retrying, 5)).Should().BeTrue();
        bad.Status.LastError.Should().Contain("mot de passe");
    }

    [SkippableTheory]
    [InlineData(StreamCodec.Aac, "audio/aac")]
    [InlineData(StreamCodec.Opus, "audio/ogg")]
    [InlineData(StreamCodec.Flac, "audio/ogg")]
    public async Task Aac_opus_and_flac_encoders_produce_a_stream_with_the_right_content_type(StreamCodec codec, string contentType)
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer();
        server.Start();
        // FLAC (Ogg, ADR-0040) : sans mount public pour les titres, la validation exigerait --metadata off ; le flux seul est teste ici.
        await using var enc = new StreamEncoder(Profile(server.Port, codec: codec, metadata: codec == StreamCodec.Flac ? MetadataMode.Off : MetadataMode.Immediate), Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        enc.Start();
        (await WaitAsync(() => server.BytesReceived > 8000, 12)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError} ffmpeg: {FfmpegStreamEncoder.BuildArguments(Fmt, codec, 96)}");
        server.LastContentType.Should().Be(contentType);
        var req = server.Requests.First(r => r.Method == "SOURCE");
        if (codec == StreamCodec.Flac)
        {
            // Page Ogg d'en-tete : « OggS », paquet d'identification FLAC (« FLAC » puis le marqueur natif « fLaC ») ; aucun debit annonce.
            string head = Encoding.ASCII.GetString(server.FirstBytes);
            head.Should().StartWith("OggS").And.Contain("fLaC");
            req.Headers["ice-audio-info"].Should().Be("channels=2;samplerate=48000", "sans perte : pas de debit fixe a annoncer");
            enc.Status.Format.Should().Be("FLAC sans perte");
        }
        else
        {
            req.Headers["ice-audio-info"].Should().Be("bitrate=96;channels=2;samplerate=48000");
            if (codec == StreamCodec.Opus) Encoding.ASCII.GetString(server.FirstBytes, 0, 4).Should().Be("OggS");
            else server.FirstBytes[0].Should().Be(0xFF, "ADTS sync");
        }
    }

    [SkippableFact]
    public async Task Flac_input_stream_sends_titles_to_the_public_mount_held_by_stereo_tool()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer();
        server.Start();
        // Chaine ADR-0040 : le serveur pousse /live-in en FLAC, Stereo Tool tient /live ; les titres doivent viser /live (Icecast ignore updinfo sur un mount Ogg).
        var profile = Profile(server.Port, "stereotool-in", codec: StreamCodec.Flac, mount: "/live-in", metadataMount: "live");
        await using var enc = new StreamEncoder(profile, Ffmpeg!, new TonePcmSource(Fmt), options: Fast);
        enc.Start();
        (await WaitAsync(() => enc.Status.State == EncoderState.Streaming, 10)).Should().BeTrue($"statut {enc.Status.State} {enc.Status.LastError}");
        server.LastMount.Should().Be("/live-in");
        enc.SetMetadata("Clara Luciani - Respire encore");
        (await WaitAsync(() => server.Metadata.Count == 1, 5)).Should().BeTrue();
        server.Metadata.Single().Should().Be("Clara Luciani - Respire encore");
        var req = server.Requests.Last(r => r.Path.StartsWith("/admin/metadata"));
        req.Path.Should().Contain("mount=%2Flive&", "le mount public, barre oblique ajoutee").And.NotContain("live-in");
        enc.Status.Target.Should().Be($"icecast://127.0.0.1:{server.Port}/live-in", "la cible du flux reste le mount d'entree");
    }

    [SkippableFact]
    public async Task Manager_applies_profiles_and_pushes_now_playing_to_streams_and_files()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        using var server = new MiniIcecastServer();
        server.Start();
        string dir = Path.Combine(Path.GetTempPath(), "radio-np-" + Guid.NewGuid().ToString("N"));
        var np = new NowPlayingOptions(TitleFormat: "{artist} - {title}", DefaultDisplay: "RADIO", TextFile: Path.Combine(dir, "np.txt"), JsonFile: Path.Combine(dir, "np.json"), XmlFile: Path.Combine(dir, "np.xml"));
        await using var manager = new EncoderManager(1, "RADIO", Ffmpeg!, new TonePcmSource(Fmt), np);
        var p1 = Profile(server.Port, "principal");
        await manager.ApplyAsync(new[] { p1, Profile(server.Port, "off", mount: "/off") with { IsEnabled = false, Id = 2 } });
        manager.Statuses.Should().ContainSingle().Which.Name.Should().Be("principal");
        (await WaitAsync(() => manager.Statuses[0].State == EncoderState.Streaming, 10)).Should().BeTrue();

        await manager.SetNowPlayingAsync(ItemKind.Jingle, "", "Jingle RADIO", 8000, DateTime.UtcNow);
        manager.Current.Should().BeNull("un jingle ne change pas le titre");
        await manager.SetNowPlayingAsync(ItemKind.Music, "Daft Punk", "Get Lucky", 248_000, DateTime.UtcNow);
        manager.Current!.Display.Should().Be("Daft Punk - Get Lucky");
        (await WaitAsync(() => server.Metadata.Count == 1, 5)).Should().BeTrue();
        File.ReadAllText(np.TextFile!).Should().Be("Daft Punk - Get Lucky");
        File.ReadAllText(np.JsonFile!).Should().Contain("\"artist\": \"Daft Punk\"");
        File.ReadAllText(np.XmlFile!).Should().Contain("<title>Get Lucky</title>");
        await manager.SetNowPlayingAsync(ItemKind.Music, "Daft Punk", "Get Lucky", 248_000, DateTime.UtcNow);
        await Task.Delay(300);
        server.Metadata.Count.Should().Be(1, "meme titre : pas de renvoi");

        // Profil modifie (debit) : redemarrage ; profil desactive : arret.
        await manager.ApplyAsync(new[] { p1 with { BitrateKbps = 128 } });
        (await WaitAsync(() => server.SourceConnections == 2, 10)).Should().BeTrue();
        await manager.ApplyAsync(new[] { p1 with { BitrateKbps = 128, IsEnabled = false } });
        manager.Statuses.Should().BeEmpty();
        Directory.Delete(dir, true);
    }

    [Fact]
    public void A_command_never_changes_the_title_even_when_other_kinds_reset_it_or_when_every_kind_is_titled()
    {
        var reset = new NowPlayingOptions(DefaultDisplay: "Ma radio", ResetOnOtherKinds: true);
        NowPlayingFormatter.Display(reset, "RADIO", ItemKind.Jingle, "", "Jingle", 3000, DateTime.UtcNow).Should().Be("Ma radio", "une autre nature remet le texte par défaut");
        NowPlayingFormatter.Display(reset, "RADIO", ItemKind.Command, "", "Commande", 0, DateTime.UtcNow).Should().BeNull("une commande s'exécute pendant la chanson : le titre reste");
        var all = new NowPlayingOptions(Kinds: Enum.GetValues<ItemKind>());
        NowPlayingFormatter.Display(all, "RADIO", ItemKind.Command, "", "Commande", 0, DateTime.UtcNow).Should().BeNull();
        NowPlayingFormatter.Display(all, "RADIO", ItemKind.Other, "", "Émission", 0, DateTime.UtcNow).Should().Be("Émission");
    }

    [Fact]
    public void Formatter_arguments_and_command_splitting()
    {
        NowPlayingFormatter.Format("{artist} - {title}", "RADIO", ItemKind.Music, "Angèle", "Bruxelles", 200_000, DateTime.UtcNow).Should().Be("Angèle - Bruxelles");
        NowPlayingFormatter.Format("{artist} - {title}", "RADIO", ItemKind.Jingle, "", "Jingle", 8000, DateTime.UtcNow).Should().Be("Jingle");
        NowPlayingFormatter.Format("{station} · {title} ({duration})", "RADIO", ItemKind.Music, "A", "B", 185_000, DateTime.UtcNow).Should().Be("RADIO · B (3:05)");
        FfmpegStreamEncoder.BuildArguments(Fmt, StreamCodec.Mp3, 128).Should().Contain("-f f32le -ar 48000 -ac 2 -i pipe:0").And.Contain("libmp3lame -b:a 128k -f mp3").And.EndWith("pipe:1");
        FfmpegStreamEncoder.BuildArguments(Fmt, StreamCodec.Mp3, 128).Should().Contain("-probesize 32 -f f32le", "entree brute decrite, rien a sonder : sans cela le FFmpeg 5.1 de Debian retient 1 s de son avant sa premiere trame");
        FfmpegStreamEncoder.BuildArguments(Fmt, StreamCodec.Opus, 64).Should().Contain("libopus").And.Contain("-f ogg");
        FfmpegStreamEncoder.SplitCommand("\"C:\\Program Files\\Stereo Tool\\stereo_tool_cmd.exe\" -s settings.sts").Should().Be(("C:\\Program Files\\Stereo Tool\\stereo_tool_cmd.exe", "-s settings.sts"));
        FfmpegStreamEncoder.SplitCommand("/usr/local/bin/stereo_tool_cmd_64 -s /etc/radio/preset.sts").Should().Be(("/usr/local/bin/stereo_tool_cmd_64", "-s /etc/radio/preset.sts"));
        FfmpegStreamEncoder.ContentType(StreamCodec.Aac).Should().Be("audio/aac");
        // FLAC sans perte (ADR-0040) : pas de -b:a, Ogg, 24 bits ; description sans kb/s ; noms de codecs de la ligne de commande.
        string flac = FfmpegStreamEncoder.BuildArguments(Fmt, StreamCodec.Flac, 128);
        flac.Should().Contain("-c:a flac").And.Contain("-sample_fmt s32").And.Contain("-f ogg").And.NotContain("-b:a").And.EndWith("pipe:1");
        FfmpegStreamEncoder.ContentType(StreamCodec.Flac).Should().Be("audio/ogg");
        FfmpegStreamEncoder.Describe(StreamCodec.Flac, 128).Should().Be("FLAC sans perte");
        FfmpegStreamEncoder.Describe(StreamCodec.Mp3, 128).Should().Be("MP3 128 kb/s");
        FfmpegStreamEncoder.IsLossless(StreamCodec.Flac).Should().BeTrue();
        FfmpegStreamEncoder.IsLossless(StreamCodec.Opus).Should().BeFalse();
        FfmpegStreamEncoder.NominalBitrateKbps(StreamCodec.Flac, 128).Should().Be(2304, "pire cas 48 kHz stereo 24 bits pour dimensionner la file");
        FfmpegStreamEncoder.NominalBitrateKbps(StreamCodec.Aac, 128).Should().Be(128);
        StreamCodecs.Parse("flac").Should().Be(StreamCodec.Flac);
        StreamCodecs.Parse("FLAC").Should().Be(StreamCodec.Flac);
        StreamCodecs.Parse(" Opus ").Should().Be(StreamCodec.Opus);
        StreamCodecs.TryParse("3", out _).Should().BeFalse("un nombre n'est pas un nom de codec");
        StreamCodecs.TryParse("", out _).Should().BeFalse();
        var bad = () => StreamCodecs.Parse("wav");
        bad.Should().Throw<ArgumentException>().WithMessage("*wav*mp3, aac, opus ou flac*");
        var flacProfile = new EncoderProfileDto(1, 1, "x", true, StreamServerKind.Icecast2, "h", 8000, "/live-in", "source", "p", StreamCodec.Flac, 128, 48000, 2, null, null, null, null, false, MetadataMode.Off, 0, null, null, "/live");
        SinkOptions.From(flacProfile).Should().Match<SinkOptions>(o => o.BitrateKbps == 0 && o.ContentType == "audio/ogg" && o.MetadataMount == "/live");
        SinkOptions.From(flacProfile with { Codec = StreamCodec.Mp3, MetadataMount = " " }).Should().Match<SinkOptions>(o => o.BitrateKbps == 128 && o.MetadataMount == null);
    }
}
