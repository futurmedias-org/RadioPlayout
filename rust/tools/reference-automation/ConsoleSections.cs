using System.Globalization;
using Radio.Automation.Remote;
using ConsoleKey = Radio.Automation.Remote.ConsoleKey;
using static Common;

internal static class ConsoleSections
{
    /// <summary>Un message plausible du RM2200D (charge utile seule).</summary>
    private static byte[] Payload(Rng r)
    {
        switch (r.Below(7))
        {
            case 0: return [0x47, (byte)r.Below(4), (byte)r.Below(256), (byte)r.Below(2)];
            case 1:
            case 2:
            {
                byte fader = (byte)r.Below(6), state = (byte)(r.Below(8) << 4);
                return [0xC9, fader, state, (byte)r.Below(256), 0, (byte)r.Below(256)];
            }
            case 3:
            {
                byte fader = (byte)r.Below(18);
                return [0xC8, fader, (byte)r.Below(256), (byte)r.Below(256), (byte)r.Below(256), 0xFF];
            }
            case 4:
            {
                var b = new byte[14];
                for (int i = 0; i < 14; i++) b[i] = (byte)r.Below(256);
                (b[0], b[1], b[2], b[6], b[10]) = (0x50, 0, 0x80, 0x80, 0x80);
                return b;
            }
            default: return Bytes(r, r.Range(1, 9));
        }
    }

    private static byte[] Bytes(Rng r, int n)
    {
        var b = new byte[n];
        for (int i = 0; i < n; i++) b[i] = (byte)(r.One(3) ? r.Pick(0, 0xFD, 0xF8, 0xFF, 0x47) : r.Below(256));
        return b;
    }

    private static List<byte> Wire(Rng r, byte[] payload)
    {
        var wire = new List<byte> { 0xFD, (byte)payload.Length };
        foreach (byte b in payload) if (b >= 0xF8) { wire.Add(0xF8); wire.Add((byte)(b & 0x0F)); } else wire.Add(b);
        return wire;
    }

    private static byte[] Block(Rng r)
    {
        var b = Bytes(r, 16);
        (b[0], b[1], b[14], b[15]) = ((byte)r.Below(9), 0, 0, 0);
        return b;
    }

    public static void Framing(Lines o)
    {
        var r = new Rng(41);
        for (int i = 0; i < 150; i++)
        {
            var framing = (ConsoleFraming)r.Below(3);
            var stream = new List<byte>();
            int messages = r.Range(1, 12);
            for (int k = 0; k < messages; k++)
            {
                if (r.One(4)) stream.AddRange(Bytes(r, r.Range(1, 20)));
                stream.AddRange(framing == ConsoleFraming.Blocks16 && !r.One(5) ? Block(r) : Wire(r, Payload(r)).ToArray());
            }
            var reader = new ConsoleFrameReader(framing);
            int at = 0;
            while (at < stream.Count)
            {
                int n = Math.Min(stream.Count - at, r.Range(0, 40));
                Frames(o, "+", reader, reader.Push(stream.GetRange(at, n).ToArray()));
                at += n;
                if (r.One(6)) Frames(o, "drain", reader, reader.Drain());
            }
            if (r.One(4)) reader.Reset();
            Frames(o, "fin", reader, reader.Flush());
        }
        foreach (var hex in new[] { "0A 00", "0a-00:11,FF", "", " ", "0", "0G", "é0", "0A0", "\t0A\n", null })
            o.Raw($"hexa {Lines.Esc(hex)} {(ConsoleHex.TryParse(hex, out var b) ? ConsoleHex.Format(b) : "non")}");
        for (int id = 0; id < 1200; id += 1)
            if (ConsoleKey.StripOf((ushort)id) is { } s) o.Raw($"touche {id} {s.Fader} {s.Offset} {new ConsoleKey((ushort)id, true).Describe()}");
        for (int f = 1; f <= 16; f++) o.Raw($"ON {f} {ConsoleKey.OnKeyId(f)}");
        for (int v = 0; v < 0x1000; v += 97) o.Raw($"mesure {v} {ConsoleMeters.Percent(v).ToString("0.0000", CultureInfo.InvariantCulture)}");
        for (int i = 0; i < 60; i++)
        {
            var datagram = Bytes(r, r.Range(16, 30));
            if (!r.One(4)) ConsoleHex.Parse("DEADBEEF").CopyTo(datagram, 0);
            o.Raw($"annonce {ConsoleHex.Compact(datagram)} {(DhdBeacon.TryParse(datagram, out var ip, out var mask) ? $"{ip} {mask}" : "non")}");
        }
        foreach (var (first, max) in new[] { (1000, 30_000), (0, 5), (300, 100), (7, 1000) })
        {
            var backoff = new ReconnectBackoff(TimeSpan.FromMilliseconds(first), TimeSpan.FromMilliseconds(max));
            o.Raw($"recul {string.Join(' ', Enumerable.Range(0, 9).Select(_ => backoff.Next().Ticks))} {backoff.Attempts}");
        }
        foreach (var spec in new[] { "dhd:192.168.1.50", "DHD:console:2300:raw", "10.0.0.1", "10.0.0.1:blocks16:7", "dhd", "", "a:99999", "a:0", " a : 5 : DHD ", "a:x", "a:+5", "a::6" })
        {
            string res;
            try { var p = DhdRm2200dDevice.ParseSpec(spec); res = $"{p.Host} {p.Port} {(int)p.Framing}"; }
            catch (ArgumentException ex) { res = ex.Message; }
            o.Raw($"adresse {spec} -> {res}");
        }
        foreach (var spec in new[] { "COM3:9600:pupitre", "/dev/ttyUSB0:115200:regie", "/dev/ttyUSB0", "COM4", "COM4:x", "COM4::", "" }) o.Raw($"serie {spec} -> {SerialGpioDevice.FromSpec(spec).Name}");
        foreach (var line in new[] { "IN1=1", "IN1:down", "IN 3", "", "  ", "ON", "#x", "in2=0 ", "IN2=down", "a=b=c", "PIN:12:1", "Touche 5", "1", "IN1=UP", "\0é" })
            o.Raw($"broche {Lines.Esc(line)} -> {Lines.Esc(SerialGpioDevice.Parse("g", line))}");
    }

    private static void Frames(Lines o, string what, ConsoleFrameReader reader, IReadOnlyList<byte[]> frames)
        => o.Raw($"{what} {reader.Resyncs} {reader.DiscardedBytes} {reader.Buffered} {string.Join(' ', frames.Select(f => ConsoleHex.Compact(f)))} {string.Join(" / ", frames.Select(f => ConsoleMessage.Parse(f)?.Describe() ?? "-"))}");

    public static ConsoleRule Rule(Rng r, string id)
    {
        string? Hex() => r.Pick(null, "0A00", "0A 01", "ZZ", "", "FD0447000501");
        var trigger = (ConsoleTriggerKind)r.Below(4);
        string label = r.Pick("", "Fader 1", "Météo");
        bool enabled = !r.One(5);
        string? on = Hex(), onMask = r.One(4) ? r.Pick("FFFF", "FF00", "FF") : null, off = Hex(), offMask = r.One(4) ? r.Pick("FFFF", "0F") : null;
        var action = (ConsoleActionKind)r.Below(12);
        var mode = (ConsoleRuleMode)r.Below(2);
        var release = (ConsoleReleaseAction)r.Below(2);
        int cart = r.Range(-1, 100);
        string? key = r.Pick(null, "", "direct");
        int? channel = r.One(4) ? null : r.Range(0, 66);
        if (r.One(2)) channel = r.Range(1, 16);
        int? keyId = r.One(3) ? null : r.Pick(5, 15, 301, 40, 0x1234, -1, 0x12345);
        return new ConsoleRule
        {
            Id = id, Trigger = trigger, Label = label, IsEnabled = enabled, OnHex = on, OnMaskHex = onMask, OffHex = off, OffMaskHex = offMask, Action = action, Mode = mode, Release = release,
            CartIndex = cart, ServerKey = key, Channel = channel, KeyId = keyId,
        };
    }

    private static ConsoleSignature Signature(Rng r, List<byte[]> seen)
    {
        var bytes = r.Pick(seen.ToArray());
        int from = r.One(3) ? r.Below(bytes.Length) : 0;
        var s = new ConsoleSignature(bytes[from..]);
        return r.One(3) ? s.Ignoring(r.Below(s.Length)) : s;
    }

    private static byte[] Frame(Rng r)
    {
        var payload = Payload(r);
        return [0xFD, (byte)payload.Length, .. payload];
    }

    public static void Matcher(Lines o)
    {
        var r = new Rng(42);
        for (int i = 0; i < 60; i++)
        {
            var framing = r.One(3) ? ConsoleFraming.Raw : ConsoleFraming.Dhd;
            var seen = Enumerable.Range(0, 6).Select(_ => Frame(r)).ToList();
            var triggers = new List<ConsoleTrigger>();
            int count = r.Range(1, 5);
            for (int k = 0; k < count; k++)
            {
                string key = "t" + r.Below(6);
                switch (r.Below(4))
                {
                    case 0: triggers.Add(ConsoleTrigger.ForFader(key, r.Below(6), r.One(2), r.One(2))); break;
                    case 1: triggers.Add(ConsoleTrigger.ForKey(key, r.Below(1024), r.One(2))); break;
                    default:
                        var on = Signature(r, seen);
                        triggers.Add(new ConsoleTrigger(key, on, r.One(2) ? Signature(r, seen) : null));
                        break;
                }
            }
            var matcher = new ConsoleMatcher(triggers, framing);
            var now = T0;
            for (int k = 0; k < 40; k++)
            {
                now = now.Ms(r.Pick(0, 10, 49, 50, 51, 300, -20));
                var bytes = r.One(4) ? Frame(r) : r.Pick(seen.ToArray());
                if (framing == ConsoleFraming.Raw && r.One(3)) bytes = bytes[..r.Range(1, bytes.Length)];
                if (r.One(30)) matcher.Reset();
                if (r.One(30)) matcher.SetTriggers(triggers.Skip(1));
                o.Raw($"{ConsoleHex.Compact(bytes)} {string.Join(' ', matcher.Feed(bytes, now).Select(e => $"{e.Key}:{e.Edge}:{T(e.Utc)}"))}");
            }
        }
    }

    public static void Learning(Lines o)
    {
        var r = new Rng(43);
        for (int i = 0; i < 60; i++)
        {
            var framing = (ConsoleFraming)r.Below(3);
            var session = new LearnSession(framing);
            var pool = Enumerable.Range(0, 10).Select(_ => Frame(r)).ToArray();
            var now = T0;
            ConsoleFrame Next(int among)
            {
                now = now.Ms(r.Range(1, 80));
                return new ConsoleFrame(now, r.One(12) ? Frame(r) : pool[r.Below(among)], framing);
            }
            if (r.One(2))
            {
                var recent = Enumerable.Range(0, 30).Select(_ => Next(5)).ToList();
                session.SeedBaseline(recent, r.Range(0, 5));
            }
            session.Start(now);
            int quiet = r.Below(20);
            for (int k = 0; k < quiet; k++) session.Feed(Next(4));
            for (int step = 0; step < 2; step++)
            {
                session.BeginGesture(now);
                var kept = string.Concat(Enumerable.Range(0, 15).Select(_ => session.Feed(Next(10)) ? '1' : '0'));
                string first = T(session.FirstCandidateUtc);
                var found = session.NextStep();
                o.Raw($"{(int)session.Phase} {kept} {first} {session.NoiseCount} {session.BaselineFrames} {session.LastStepFrames} {session.Step} {T(session.BaselineEndsUtc)} {string.Join(' ', found)}");
            }
            session.Finish();
            var a = new ConsoleSignature(pool[0]);
            var b = r.One(3) ? new ConsoleSignature(pool[1]) : a.WithByte(r.Below(a.Length), (byte)r.Below(256));
            if (r.One(4)) b = b.Ignoring(r.Below(b.Length));
            var field = ChannelInference.Detect(a, b);
            o.Raw(field is null ? "-" : $"{field.ByteIndex} {field.Step} {field.BaseValue} {string.Join(' ', ChannelInference.ProposeAll(a, field).Select(x => $"{x.Channel}={x.Signature.CompactHex}"))}");
        }
    }

    public static void Mapping(Lines o)
    {
        var r = new Rng(44);
        for (int i = 0; i < 200; i++)
        {
            var m = new ConsoleMapping { Driver = (ConsoleDriver)r.Below(2), Host = r.Pick("192.168.1.50", "", "console lan"), Port = r.Range(-5, 66_000) };
            int n = r.Below(4);
            for (int k = 0; k < n; k++) m.Rules.Add(Rule(r, "r" + r.Below(3)));
            o.Raw(string.Join(" / ", m.Validate()));
            foreach (var x in m.Rules)
            {
                var t = x.ToTrigger();
                o.Raw($"  {ConsoleLabels.TriggerText(x)} | {ConsoleLabels.Describe(x)} | {(x.IsLearned ? 1 : 0)}{(x.HasRelease ? 1 : 0)}{(x.ReleaseMatters ? 1 : 0)} | "
                    + (t is null ? "-" : $"{(int)t.Kind} {N(t.Fader)} {N(t.KeyId)} {(t.WithRelease ? 1 : 0)} {t.On?.ToString() ?? "-"} {t.Off?.ToString() ?? "-"}"));
            }
            o.Raw("  " + string.Join(' ', m.Triggers().Select(t => t.Key)));
        }
        const string alphabet = "ab1290.-_:[]%é /xF";
        string[] hosts = ["localhost", "console.lan", "192.168.1.50", "192.168.1.500", "1.2.3", "1.2", "1", "0x10.1", "::1", "[::1]", "fe80::1%eth0", "a_b", "-a", "a-", "a..b", ".a", "a.", "été.fr", "a b", "a/b", "a:80",
            "1:2:3:4:5:6:7:8", "1:2:3:4:5:6:7", "::ffff:1.2.3.4", "::ffff:1.2.3.400", new string('a', 63), new string('a', 64), string.Join('.', Enumerable.Repeat(new string('a', 60), 5)), "%", "a%b", "日本"];
        foreach (var host in hosts.Concat(Enumerable.Range(0, 1500).Select(_ => new string(Enumerable.Range(0, r.Range(1, 9)).Select(_ => alphabet[r.Below(alphabet.Length)]).ToArray()))))
        {
            var errors = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = host }.Validate();
            o.Raw($"hote\t{host}\t{(errors.Count == 0 ? "ok" : errors[0].Contains("illisible") ? "non" : "vide")}");
        }
    }
}
