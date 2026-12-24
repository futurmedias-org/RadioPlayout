using System.Net;
using System.Net.Sockets;
using FluentAssertions;
using Radio.Automation.Remote;
using Xunit;

namespace Radio.Tests.Automation.Remote;

/// <summary>
/// Pilote DHD RM2200D contre un TcpListener local : trames livrees et comptees, capture ecrite, reconnexion a recul exponentiel apres
/// une coupure, arret propre, ecoute UDP de decouverte, analyse de la specification de ligne de commande.
/// </summary>
public sealed class DhdRm2200dDeviceTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-console-tests", Guid.NewGuid().ToString("N"));

    public DhdRm2200dDeviceTests() => Directory.CreateDirectory(_dir);

    public void Dispose()
    {
        try { Directory.Delete(_dir, recursive: true); } catch (Exception) { }
    }

    /// <summary>Lit un fichier que le pilote garde peut-etre ouvert en ecriture (partage lecture / ecriture).</summary>
    private static string ReadShared(string path)
    {
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        using var reader = new StreamReader(fs);
        return reader.ReadToEnd();
    }

    private static async Task<bool> WaitUntilAsync(Func<bool> condition, TimeSpan? timeout = null)
    {
        var deadline = DateTime.UtcNow + (timeout ?? TimeSpan.FromSeconds(8));
        while (DateTime.UtcNow < deadline)
        {
            if (condition()) return true;
            await Task.Delay(20);
        }
        return condition();
    }

    private DhdRm2200dOptions Options(int port, ConsoleFraming framing = ConsoleFraming.Blocks16) => new()
    {
        Host = "127.0.0.1",
        Port = port,
        Framing = framing,
        EnableDiscovery = false,
        CaptureDirectory = _dir,
        CaptureEnabled = true,
        InitialBackoff = TimeSpan.FromMilliseconds(50),
        MaxBackoff = TimeSpan.FromMilliseconds(200),
        IdleDrain = TimeSpan.FromMilliseconds(50),
        ConnectTimeout = TimeSpan.FromSeconds(2),
    };

    private static TcpListener Listen(out int port)
    {
        var listener = new TcpListener(IPAddress.Loopback, 0);
        listener.Start();
        port = ((IPEndPoint)listener.LocalEndpoint).Port;
        return listener;
    }

    [Fact]
    public void Spec_parses_host_port_and_framing()
    {
        var o = DhdRm2200dDevice.ParseSpec("dhd:192.168.1.50");
        o.Host.Should().Be("192.168.1.50");
        o.Port.Should().Be(2200);
        o.Framing.Should().Be(ConsoleFraming.Dhd, "le protocole decode est le defaut");
        var raw = DhdRm2200dDevice.ParseSpec("192.168.1.50:2210:raw");
        raw.Port.Should().Be(2210);
        raw.Framing.Should().Be(ConsoleFraming.Raw);
        var blocks = DhdRm2200dDevice.ParseSpec("dhd:console-regie:blocks16");
        blocks.Host.Should().Be("console-regie");
        blocks.Framing.Should().Be(ConsoleFraming.Blocks16);
        DhdRm2200dDevice.ParseSpec("dhd:192.168.10.2:2200:dhd").Framing.Should().Be(ConsoleFraming.Dhd);
        new DhdRm2200dOptions().Framing.Should().Be(ConsoleFraming.Dhd);
        FluentActions.Invoking(() => DhdRm2200dDevice.ParseSpec("dhd:")).Should().Throw<ArgumentException>();
        FluentActions.Invoking(() => DhdRm2200dDevice.ParseSpec("dhd:1.2.3.4:xyz")).Should().Throw<ArgumentException>().WithMessage("*xyz*");
        using var device = DhdRm2200dDevice.FromSpec("dhd:10.0.0.9:2200");
        device.Name.Should().Be("dhd");
        device.Host.Should().Be("10.0.0.9");
        device.Status.State.Should().Be(ConsoleLinkState.Disconnected);
    }

    [Fact]
    public void Backoff_doubles_from_one_second_to_thirty_and_resets()
    {
        var b = new ReconnectBackoff(TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(30));
        Enumerable.Range(0, 7).Select(_ => b.Next().TotalSeconds).Should().Equal(1, 2, 4, 8, 16, 30, 30);
        b.Attempts.Should().Be(7);
        b.Reset();
        b.Next().TotalSeconds.Should().Be(1);
        b.Attempts.Should().Be(1);
    }

    [Fact]
    public async Task Frames_from_a_local_listener_are_delivered_counted_captured_and_turned_into_trigger_keys()
    {
        using var listener = Listen(out int port);
        var frames = new List<ConsoleFrame>();
        var keys = new List<string>();
        var statuses = new List<ConsoleLinkStatus>();
        using var device = new DhdRm2200dDevice(Options(port));
        device.FrameReceived += f => { lock (frames) frames.Add(f); };
        device.Triggered += k => { lock (keys) keys.Add(k); };
        device.StatusChanged += s => { lock (statuses) statuses.Add(s); };
        device.Start();

        using var client = await listener.AcceptTcpClientAsync().WaitAsync(TimeSpan.FromSeconds(5));
        (await WaitUntilAsync(() => device.Status.IsConnected)).Should().BeTrue();
        device.IsOpen.Should().BeTrue();
        var b1 = ConsoleFramingTests.Block(2, 0x110E0001, 0x01, 0x01);
        var b2 = ConsoleFramingTests.Block(2, 0x110E0001, 0x01, 0x00);
        var odd = Enumerable.Repeat((byte)0x77, 16).ToArray();
        var stream = client.GetStream();
        await stream.WriteAsync(b1.Concat(b2).ToArray());
        await stream.WriteAsync(odd); // bloc sans marqueurs, seul : livre apres le silence de 50 ms
        await stream.FlushAsync();

        (await WaitUntilAsync(() => { lock (frames) return frames.Count == 3; })).Should().BeTrue($"3 trames attendues, {frames.Count} recues");
        lock (frames)
        {
            frames[0].Bytes.Should().Equal(b1);
            frames[1].Bytes.Should().Equal(b2);
            frames[2].Bytes.Should().Equal(odd);
            frames.Should().OnlyContain(f => f.Framing == ConsoleFraming.Blocks16);
        }
        lock (keys) keys.Should().Equal("dhd:frame:" + ConsoleHex.Compact(b1), "dhd:frame:" + ConsoleHex.Compact(b2), "dhd:frame:" + ConsoleHex.Compact(odd));
        (await WaitUntilAsync(() => device.Status.FramesReceived == 3 && device.Status.BytesReceived == 48, TimeSpan.FromSeconds(2))).Should().BeTrue();
        var status = device.Status;
        status.LastFrameHex.Should().Be(ConsoleHex.Format(odd));
        status.ConnectedSinceUtc.Should().NotBeNull();
        status.LastError.Should().BeNull();
        lock (statuses) statuses.Select(s => s.State).Should().Contain(ConsoleLinkState.Connecting).And.Contain(ConsoleLinkState.Connected);

        device.Stop();
        device.Status.State.Should().Be(ConsoleLinkState.Disconnected);
        var capture = Directory.GetFiles(_dir, "capture-*.log").Should().ContainSingle().Subject;
        string text = ReadShared(capture);
        text.Should().Contain(" CONNECT 127.0.0.1:" + port);
        // Une ligne RX par lecture TCP : selon le systeme, les deux ecritures du test arrivent en une ou deux lectures (Linux les regroupe).
        string rx = string.Concat(text.Split('\n').Where(l => l.Contains(" RX ")).Select(l => l[(l.IndexOf(" RX ", StringComparison.Ordinal) + 4)..].Trim()));
        rx.Should().Be(ConsoleHex.Compact(b1.Concat(b2).Concat(odd).ToArray()), "tous les octets recus sont captures, dans l'ordre");
    }

    [Fact]
    public async Task Link_reconnects_with_backoff_after_the_console_closes_the_connection()
    {
        using var listener = Listen(out int port);
        var frames = new List<ConsoleFrame>();
        var statuses = new List<ConsoleLinkStatus>();
        var faults = new List<string>();
        using var device = new DhdRm2200dDevice(Options(port));
        device.FrameReceived += f => { lock (frames) frames.Add(f); };
        device.StatusChanged += s => { lock (statuses) statuses.Add(s); };
        device.Fault += m => { lock (faults) faults.Add(m); };
        device.Start();

        var first = await listener.AcceptTcpClientAsync().WaitAsync(TimeSpan.FromSeconds(5));
        var b1 = ConsoleFramingTests.Block(1, 0x110E0002, 0x01);
        await first.GetStream().WriteAsync(b1);
        (await WaitUntilAsync(() => { lock (frames) return frames.Count == 1; })).Should().BeTrue();
        first.Close(); // la console coupe

        (await WaitUntilAsync(() => device.Status.State != ConsoleLinkState.Connected || device.Status.Attempts >= 2)).Should().BeTrue();
        var second = await listener.AcceptTcpClientAsync().WaitAsync(TimeSpan.FromSeconds(5));
        (await WaitUntilAsync(() => device.Status.IsConnected && device.Status.Attempts >= 2)).Should().BeTrue();
        await second.GetStream().WriteAsync(b1);
        (await WaitUntilAsync(() => { lock (frames) return frames.Count == 2; })).Should().BeTrue("les trames reprennent apres la reconnexion");
        lock (statuses) statuses.Should().Contain(s => s.State == ConsoleLinkState.Disconnected && s.LastError != null && s.NextAttemptUtc != null, "la coupure est ecrite avec l'heure du prochain essai");
        lock (faults) faults.Should().ContainSingle("une seule alerte par coupure, pas une par tentative");
        device.Status.Attempts.Should().BeGreaterThanOrEqualTo(2);
        second.Close();
        device.Stop();
    }

    [Fact]
    public async Task Unreachable_console_keeps_retrying_and_stop_returns_promptly()
    {
        var listener = Listen(out int port);
        listener.Stop(); // port ferme : connexion refusee
        var statuses = new List<ConsoleLinkStatus>();
        using var device = new DhdRm2200dDevice(Options(port));
        device.StatusChanged += s => { lock (statuses) statuses.Add(s); };
        device.Start();
        (await WaitUntilAsync(() => device.Status.Attempts >= 3, TimeSpan.FromSeconds(5))).Should().BeTrue("recul 50 → 100 → 200 ms");
        device.Status.State.Should().NotBe(ConsoleLinkState.Connected);
        device.Status.LastError.Should().NotBeNullOrEmpty();
        var sw = System.Diagnostics.Stopwatch.StartNew();
        device.Stop();
        sw.Elapsed.Should().BeLessThan(TimeSpan.FromSeconds(3));
        device.Status.State.Should().Be(ConsoleLinkState.Disconnected);
        device.IsOpen.Should().BeFalse();
    }

    [Fact]
    public async Task Raw_framing_delivers_reads_as_frames()
    {
        using var listener = Listen(out int port);
        var frames = new List<ConsoleFrame>();
        using var device = new DhdRm2200dDevice(Options(port, ConsoleFraming.Raw));
        device.FrameReceived += f => { lock (frames) frames.Add(f); };
        device.Start();
        using var client = await listener.AcceptTcpClientAsync().WaitAsync(TimeSpan.FromSeconds(5));
        await client.GetStream().WriteAsync(new byte[] { 1, 2, 3, 4, 5 });
        (await WaitUntilAsync(() => { lock (frames) return frames.Count >= 1; })).Should().BeTrue();
        lock (frames)
        {
            frames.SelectMany(f => f.Bytes).Should().Equal(1, 2, 3, 4, 5);
            frames[0].Framing.Should().Be(ConsoleFraming.Raw);
        }
        device.Stop();
    }

    /// <summary>Octets reels de la console (echappements compris), coupes en deux ecritures au milieu d'un message : trames desechappees, declencheurs types.</summary>
    [Fact]
    public async Task Dhd_framing_unescapes_real_bytes_split_across_reads_and_raises_typed_triggers()
    {
        using var listener = Listen(out int port);
        var frames = new List<ConsoleFrame>();
        var keys = new List<string>();
        using var device = new DhdRm2200dDevice(Options(port, ConsoleFraming.Dhd));
        device.FrameReceived += f => { lock (frames) frames.Add(f); };
        device.Triggered += k => { lock (keys) keys.Add(k); };
        device.Start();
        using var client = await listener.AcceptTcpClientAsync().WaitAsync(TimeSpan.FromSeconds(5));
        (await WaitUntilAsync(() => device.Status.IsConnected)).Should().BeTrue();
        var stream = client.GetStream();
        // Touche ON du fader 2 appuyee, etat « ON, ferme », mesureurs avec un echappement (F8 0D → FD) coupes entre deux ecritures, fader a l'antenne,
        // touche relachee, fader 2 OFF, valeur C8 (informative).
        var first = ConsoleHex.Parse("FD 04 47 00 0F 01 FD 06 C9 02 20 28 00 0C FD 0E 50 00 80 D1 F8");
        var second = ConsoleHex.Parse("0D 1F 80 BA 6B A6 80 BA 6B A6 FD 06 C9 02 60 28 00 0C FD 04 47 00 0F 00 FD 06 C9 02 00 28 00 0C FD 06 C8 02 03 44 00 12");
        await stream.WriteAsync(first);
        await stream.FlushAsync();
        await Task.Delay(120); // plus long que l'IdleDrain des blocs de 16 : rien ne doit sortir d'un message DHD partiel
        lock (frames) frames.Should().HaveCount(2, "le message de mesureurs attend sa fin");
        await stream.WriteAsync(second);
        await stream.FlushAsync();
        (await WaitUntilAsync(() => { lock (frames) return frames.Count == 7; })).Should().BeTrue($"7 trames attendues, {frames.Count} recues");
        lock (frames)
        {
            frames.Select(f => f.Hex).Should().Equal(
                "FD 04 47 00 0F 01",
                "FD 06 C9 02 20 28 00 0C",
                "FD 0E 50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6",
                "FD 06 C9 02 60 28 00 0C",
                "FD 04 47 00 0F 00",
                "FD 06 C9 02 00 28 00 0C",
                "FD 06 C8 02 03 44 00 12");
            frames.Should().OnlyContain(f => f.Framing == ConsoleFraming.Dhd);
        }
        lock (keys)
        {
            keys.Where(k => !k.StartsWith("dhd:frame:", StringComparison.Ordinal)).Should().Equal(
                "dhd:key:000F:down", "dhd:onkey:2:down",
                "dhd:fader:2:close", "dhd:fader:2:on",
                "dhd:fader:2:open",
                "dhd:key:000F:up", "dhd:onkey:2:up",
                "dhd:fader:2:close", "dhd:fader:2:off");
            keys.Should().Contain("dhd:frame:FD0E500080D1FD1F80BA6BA680BA6BA6", "la trame brute desechappee reste un declencheur");
            keys.Count(k => k.StartsWith("dhd:frame:", StringComparison.Ordinal)).Should().Be(7);
        }
        (await WaitUntilAsync(() => device.Status.FramesReceived == 7, TimeSpan.FromSeconds(2))).Should().BeTrue();
        device.Status.Resyncs.Should().Be(0);
        device.Status.LastFrameHex.Should().Be("FD 06 C8 02 03 44 00 12");
        device.Stop();
        string capture = ReadShared(Directory.GetFiles(_dir, "capture-*.log").Single());
        capture.Should().Contain(" CONNECT 127.0.0.1:" + port + " Dhd").And.Contain(" RX " + ConsoleHex.Compact(first)).And.Contain(" RX " + ConsoleHex.Compact(second), "la capture garde les lectures brutes, echappements compris");
    }

    [Fact]
    public void Beacon_of_the_console_gives_its_address_and_mask()
    {
        DhdBeacon.TryParse("DEADBEEF0000032624010898C0A80A02FFFFFF000000000000000000C0A80A02", out var ip, out var mask).Should().BeTrue();
        ip.ToString().Should().Be("192.168.10.2");
        mask.ToString().Should().Be("255.255.255.0");
        DhdBeacon.TryParse("524D3232", out _, out _).Should().BeFalse();
        DhdBeacon.TryParse((string?)null, out _, out _).Should().BeFalse();
        DhdBeacon.TryParse(new byte[] { 0xDE, 0xAD, 0xBE, 0xEF, 1, 2 }, out _, out _).Should().BeFalse("trop court");
    }

    [Fact]
    public async Task Discovery_records_udp_sources_and_an_empty_host_only_listens()
    {
        int udpPort;
        using (var probe = new UdpClient(new IPEndPoint(IPAddress.Loopback, 0))) udpPort = ((IPEndPoint)probe.Client.LocalEndPoint!).Port;
        var options = new DhdRm2200dOptions { Host = "", EnableDiscovery = true, DiscoveryPort = udpPort, CaptureDirectory = _dir, CaptureEnabled = true };
        using var device = new DhdRm2200dDevice(options);
        device.Start();
        device.Status.LastError.Should().Contain("aucune adresse");
        await Task.Delay(100); // le temps que l'ecoute UDP se pose
        using var sender = new UdpClient();
        var payload = new byte[] { 0x52, 0x4D, 0x32, 0x32 };
        for (int i = 0; i < 3 && device.Discovered.Count == 0; i++)
        {
            await sender.SendAsync(payload, payload.Length, new IPEndPoint(IPAddress.Loopback, udpPort));
            await WaitUntilAsync(() => device.Discovered.Count > 0, TimeSpan.FromSeconds(1));
        }
        var found = device.Discovered.Should().ContainSingle().Subject;
        found.Address.Should().Be("127.0.0.1");
        found.Datagrams.Should().BeGreaterThanOrEqualTo(1);
        found.SampleHex.Should().Be("524D3232");
        device.Stop();
        ReadShared(Directory.GetFiles(_dir, "capture-*.log").Single()).Should().Contain(" UDP 127.0.0.1:");
    }

    [Fact]
    public void Capture_log_rolls_by_day_name_and_can_be_switched_off()
    {
        using var log = new ConsoleCaptureLog(_dir);
        log.Write("RX", "00");
        Directory.GetFiles(_dir).Should().BeEmpty("capture desactivee : rien n'est ecrit");
        log.Enabled = true;
        log.Write("RX", "0A00");
        log.Write("SYNC", "recalage");
        string file = Directory.GetFiles(_dir).Should().ContainSingle().Subject;
        Path.GetFileName(file).Should().Be(ConsoleCaptureLog.FileName(DateTimeOffset.Now.ToString("yyyyMMdd"), 1));
        log.CurrentFile.Should().Be(file);
        var lines = ReadShared(file).Split(new[] { "\r\n", "\n" }, StringSplitOptions.RemoveEmptyEntries);
        lines.Should().HaveCount(3, "l'en-tete « capture activee » puis les deux lignes ecrites");
        lines[0].Should().Contain("INFO capture activee");
        lines[1].Should().MatchRegex(@"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}[+-]\d{2}:\d{2} RX 0A00$");
        ConsoleCaptureLog.FileName("20260924", 2).Should().Be("capture-20260924-2.log");
        log.Enabled = false;
        log.CurrentFile.Should().BeNull();
    }

    [Fact]
    public void Enabling_the_capture_creates_the_file_at_once_with_a_header_line()
    {
        using var log = new ConsoleCaptureLog(_dir);
        log.CurrentFile.Should().BeNull();
        log.Enabled = true;
        string file = log.CurrentFile.Should().NotBeNull("le fichier existe des que la case est cochee, sans attendre une trame").And.Subject!;
        File.Exists(file).Should().BeTrue();
        ReadShared(file).Should().Contain("INFO capture activee");
        log.Enabled = true;
        ReadShared(file).Split(new[] { "\r\n", "\n" }, StringSplitOptions.RemoveEmptyEntries).Should().HaveCount(1, "re-cocher une capture deja active n'ecrit rien de plus");
        log.Enabled = false;
        log.CurrentFile.Should().BeNull();
    }
}
