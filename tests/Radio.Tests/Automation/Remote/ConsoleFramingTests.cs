using FluentAssertions;
using Radio.Automation.Remote;
using Xunit;
using ConsoleKey = Radio.Automation.Remote.ConsoleKey;

namespace Radio.Tests.Automation.Remote;

/// <summary>Decoupage du flux de la console : messages DHD (FD + longueur, echappements, rejeu de la capture reelle), blocs de 16 alignes ou non, flux brut, hexadecimal.</summary>
public sealed class ConsoleFramingTests
{
    /// <summary>[len][0][id x4][data x8][0][0], comme le tunnel CAN des consoles DHD.</summary>
    internal static byte[] Block(byte len, uint id, params byte[] data)
    {
        var b = new byte[16];
        b[0] = len;
        b[2] = (byte)(id >> 24); b[3] = (byte)(id >> 16); b[4] = (byte)(id >> 8); b[5] = (byte)id;
        for (int i = 0; i < data.Length && i < 8; i++) b[6 + i] = data[i];
        return b;
    }

    private static byte[] Concat(params byte[][] parts) => parts.SelectMany(p => p).ToArray();

    [Fact]
    public void Aligned_stream_yields_one_frame_per_block_even_when_a_block_is_split_across_reads()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Blocks16);
        var b1 = Block(2, 0x110E0001, 0x01, 0x01);
        var b2 = Block(2, 0x110E0001, 0x01, 0x00);
        var first = Concat(b1, b2[..10]);
        reader.Push(first).Should().ContainSingle().Which.Should().Equal(b1);
        reader.Buffered.Should().Be(10);
        reader.Push(b2[10..]).Should().ContainSingle().Which.Should().Equal(b2);
        reader.Resyncs.Should().Be(0);
        reader.DiscardedBytes.Should().Be(0);
        ConsoleFrameReader.IsPlausibleBlock(b1).Should().BeTrue();
    }

    [Fact]
    public void Misaligned_start_is_resynchronised_by_sliding_one_byte_at_a_time()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Blocks16);
        var garbage = new byte[] { 0x11, 0x22, 0x33, 0x44, 0x55 };
        var b1 = Block(1, 0x110E0002, 0x01);
        var b2 = Block(1, 0x110E0002, 0x00);
        var b3 = Block(3, 0x110E0003, 0xAA, 0xBB, 0xCC);
        var frames = reader.Push(Concat(garbage, b1, b2, b3));
        frames.Should().HaveCount(3);
        frames[0].Should().Equal(b1);
        frames[1].Should().Equal(b2);
        frames[2].Should().Equal(b3);
        reader.Resyncs.Should().Be(1);
        reader.DiscardedBytes.Should().Be(5);
        reader.Buffered.Should().Be(0);
    }

    [Fact]
    public void A_block_without_markers_is_kept_once_the_following_blocks_confirm_the_alignment()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Blocks16);
        var b1 = Block(1, 0x110E0002, 0x01);
        var odd = Enumerable.Repeat((byte)0xFF, 16).ToArray(); // pas de marqueurs : octet 1 et 14-15 non nuls
        var b2 = Block(1, 0x110E0002, 0x00);
        var b3 = Block(0, 0x22000000);
        var frames = reader.Push(Concat(b1, odd, b2, b3));
        frames.Should().HaveCount(4, "un bloc sans marqueurs au milieu d'un flux aligne est livre tel quel");
        frames[1].Should().Equal(odd);
        reader.Resyncs.Should().Be(0);
    }

    [Fact]
    public void A_lone_block_without_markers_waits_for_a_decision_then_drain_delivers_it()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Blocks16);
        var b1 = Block(1, 0x110E0002, 0x01);
        var odd = Enumerable.Repeat((byte)0x5A, 16).ToArray();
        var b2 = Block(1, 0x110E0002, 0x00);
        reader.Push(Concat(b1, odd, b2)).Should().ContainSingle().Which.Should().Equal(b1);
        reader.Buffered.Should().Be(32, "trop peu d'octets pour trancher : rien n'est perdu");
        var drained = reader.Drain();
        drained.Should().HaveCount(2);
        drained[0].Should().Equal(odd);
        drained[1].Should().Equal(b2);
        reader.Buffered.Should().Be(0);
    }

    [Fact]
    public void Flush_delivers_complete_blocks_and_drops_the_partial_tail()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Blocks16);
        var b1 = Block(1, 0x110E0002, 0x01);
        reader.Push(Concat(b1, new byte[] { 1, 0, 0, 0, 0, 0, 0 })).Should().ContainSingle();
        reader.Flush().Should().BeEmpty();
        reader.Buffered.Should().Be(0);
        reader.DiscardedBytes.Should().Be(7);
    }

    [Fact]
    public void Raw_mode_delivers_each_read_as_a_frame_and_never_resynchronises()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Raw);
        reader.Push(new byte[] { 1, 2, 3 }).Should().ContainSingle().Which.Should().Equal(1, 2, 3);
        reader.Push(new byte[] { 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF, 0x00, 0x10 }).Should().ContainSingle().Which.Should().HaveCount(17);
        reader.Push(ReadOnlySpan<byte>.Empty).Should().BeEmpty();
        reader.Drain().Should().BeEmpty();
        reader.Resyncs.Should().Be(0);
        reader.Buffered.Should().Be(0);
    }

    [Fact]
    public void Hex_helpers_format_compact_and_parse_tolerantly()
    {
        var bytes = new byte[] { 0x0A, 0x00, 0x11, 0x0E };
        ConsoleHex.Format(bytes).Should().Be("0A 00 11 0E");
        ConsoleHex.Compact(bytes).Should().Be("0A00110E");
        ConsoleHex.Parse("0a-00:11 0e").Should().Equal(bytes);
        ConsoleHex.TryParse("0A0", out _).Should().BeFalse("nombre impair de caracteres");
        ConsoleHex.TryParse("0G", out _).Should().BeFalse();
        ConsoleHex.TryParse("", out _).Should().BeFalse();
        ConsoleHex.TryParse(null, out _).Should().BeFalse();
        new ConsoleFrame(DateTime.UtcNow, bytes, ConsoleFraming.Blocks16).Hex.Should().Be("0A 00 11 0E");
    }

    // ------------------------------------------------------------------ DHD : FD LEN charge utile echappee (protocole reel, capture du 2026-09-24)

    private static byte[] Hex(string s) => ConsoleHex.Parse(s);

    [Theory]
    [InlineData("FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6", "FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6")]
    [InlineData("FD 0E 50 00 80 D1 F8 0D 1F 80 BA 6B A6 80 BA 6B A6", "FD 0E 50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6")]
    [InlineData("FD 0E 50 00 80 CF F8 0C F8 0F 80 BA 6B A6 80 BA 6B A6", "FD 0E 50 00 80 CF FC FF 80 BA 6B A6 80 BA 6B A6")]
    [InlineData("FD 0E 50 00 80 CF 9C F8 09 80 BA 6B A6 80 BA 6B A6", "FD 0E 50 00 80 CF 9C F9 80 BA 6B A6 80 BA 6B A6")]
    [InlineData("FD 0E 50 00 80 CF 8C F8 08 80 BA 6B A6 80 BA 6B A6", "FD 0E 50 00 80 CF 8C F8 80 BA 6B A6 80 BA 6B A6")]
    [InlineData("FD 0E 50 00 80 CF 0C F0 80 BA 6B A6 80 BA 6B A6", "FD 0E 50 00 80 CF 0C F0 80 BA 6B A6 80 BA 6B A6")]
    [InlineData("FD 04 47 00 0F 01", "FD 04 47 00 0F 01")]
    [InlineData("FD 06 C9 02 60 28 00 0C", "FD 06 C9 02 60 28 00 0C")]
    [InlineData("FD 06 C9 10 60 20 00 0F", "FD 06 C9 10 60 20 00 0F")]
    public void Dhd_reader_delivers_the_unescaped_message_with_its_prefix(string wire, string expected)
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Dhd);
        var frames = reader.Push(Hex(wire));
        frames.Should().ContainSingle().Which.Should().Equal(Hex(expected));
        reader.Buffered.Should().Be(0);
        reader.Resyncs.Should().Be(0);
        reader.DiscardedBytes.Should().Be(0);
        ConsoleMessage.Parse(frames[0]).Should().NotBeOfType<ConsoleUnknown>();
    }

    [Fact]
    public void Dhd_reader_splits_two_messages_in_one_read_and_reassembles_one_message_pushed_byte_by_byte()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Dhd);
        var two = reader.Push(Hex("FD 04 47 00 0F 01 FD 06 C9 02 60 28 00 0C"));
        two.Should().HaveCount(2);
        two[0].Should().Equal(Hex("FD 04 47 00 0F 01"));
        two[1].Should().Equal(Hex("FD 06 C9 02 60 28 00 0C"));

        var wire = Hex("FD 0E 50 00 80 CF F8 0C F8 0F 80 BA 6B A6 80 BA 6B A6");
        var got = new List<byte[]>();
        for (int i = 0; i < wire.Length; i++)
        {
            got.AddRange(reader.Push(wire.AsSpan(i, 1)));
            if (i < wire.Length - 1) reader.Buffered.Should().Be(i + 1, "les octets du message en cours sont comptes");
        }
        got.Should().ContainSingle().Which.Should().Equal(Hex("FD 0E 50 00 80 CF FC FF 80 BA 6B A6 80 BA 6B A6"));
        reader.Buffered.Should().Be(0);
        reader.DiscardedBytes.Should().Be(0);

        // Un echappement en attente entre deux lectures.
        reader.Push(Hex("FD 06 C9 02 60 28 00 F8")).Should().BeEmpty();
        reader.Push(Hex("0D")).Should().ContainSingle().Which.Should().Equal(Hex("FD 06 C9 02 60 28 00 FD"));
    }

    [Fact]
    public void Dhd_reader_discards_noise_before_a_start_byte_and_aberrant_lengths_with_one_resync_per_hole()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Dhd);
        reader.Push(Hex("11 22 33 FD 04 47 00 05 01")).Should().ContainSingle().Which.Should().Equal(Hex("FD 04 47 00 05 01"));
        reader.Resyncs.Should().Be(1);
        reader.DiscardedBytes.Should().Be(3);

        // LEN = 0 et LEN > 64 : du bruit ; le FD suivant recale.
        reader.Push(Hex("FD 00 FD 7F AA BB FD 04 47 00 05 00")).Should().ContainSingle().Which.Should().Equal(Hex("FD 04 47 00 05 00"));
        reader.Resyncs.Should().Be(2, "un seul trou : FD 00, FD 7F, AA, BB");
        reader.DiscardedBytes.Should().Be(3 + 6);

        // Un message coupe par un nouveau FD est abandonne (ses octets sont jetes), le nouveau message est livre.
        reader.Push(Hex("FD 06 C9 02 60 FD 06 C9 03 60 28 00 0C")).Should().ContainSingle().Which.Should().Equal(Hex("FD 06 C9 03 60 28 00 0C"));
        reader.Resyncs.Should().Be(3);
        reader.DiscardedBytes.Should().Be(9 + 5);
        reader.Buffered.Should().Be(0);
    }

    [Fact]
    public void Dhd_reader_never_delivers_a_partial_message_drain_is_empty_and_flush_drops_it()
    {
        var reader = new ConsoleFrameReader(ConsoleFraming.Dhd);
        reader.Push(Hex("FD 06 C9 02 60")).Should().BeEmpty();
        reader.Buffered.Should().Be(5);
        reader.Drain().Should().BeEmpty("jamais de message partiel en DHD");
        reader.Buffered.Should().Be(5, "Drain ne jette rien : la suite peut arriver");
        reader.Push(Hex("28 00 0C")).Should().ContainSingle().Which.Should().Equal(Hex("FD 06 C9 02 60 28 00 0C"));

        reader.Push(Hex("FD 0E 50 00 80")).Should().BeEmpty();
        reader.Flush().Should().BeEmpty();
        reader.Buffered.Should().Be(0);
        reader.DiscardedBytes.Should().Be(5, "le partiel est jete a la fin de la connexion");
        reader.Reset();
        reader.Push(Hex("FD 04 47 00 05 01")).Should().ContainSingle();
    }

    /// <summary>Blocs de 16 octets coupes n'importe ou par l'ancien decoupage (seconde session de la capture) : recolles dans l'ordre, ils redonnent les messages.</summary>
    [Fact]
    public void Dhd_reader_recovers_every_message_from_the_misaligned_blocks_of_the_old_framing()
    {
        string[] blocks =
        {
            "80 CC EC CE FD 06 C8 02 03 44 00 12 FD 0E 50 00",
            "80 CC BC CB 80 BA 6B A6 80 CD 5C D5 FD 06 C8 02",
            "03 44 00 12 FD 0E 50 00 80 CE F8 0C EF 80 BA 6B",
            "A6 80 CD 5C D5 FD 06 C8 02 03 44 00 12 FD 0E 50",
            "00 80 CE F8 0C EF 80 BA 6B A6 80 CD 5C D5 FD 06",
            "C8 02 03 44 00 12 FD 0E 50 00 80 CE F8 0C EF 80",
            "BA 6B A6 80 CE 1C E1 FD 06 C8 02 03 44 00 12 FD",
            "0E 50 00 80 CE F8 0C EF 80 BA 6B A6 80 CE 1C E1",
            "FD 06 C8 02 03 44 00 12 FD 0E 50 00 80 CD BC DB",
            "80 BA 6B A6 80 CE 1C E1 FD 06 C8 02 03 44 00 12",
        };
        var reader = new ConsoleFrameReader(ConsoleFraming.Dhd);
        var messages = new List<ConsoleMessage>();
        foreach (var block in blocks)
            foreach (var frame in reader.Push(Hex(block)))
                messages.Add(ConsoleMessage.Parse(frame)!);
        reader.DiscardedBytes.Should().Be(4, "le premier bloc commence au milieu d'un message");
        reader.Resyncs.Should().Be(1);
        reader.Buffered.Should().Be(0);
        messages.Should().HaveCount(13);
        messages.OfType<ConsoleMeters>().Should().HaveCount(6);
        messages.OfType<ConsoleFaderValue>().Should().HaveCount(7).And.OnlyContain(v => v.Fader == 2 && v.Value == 0x344 && v.Extra == 0x12);
        messages.OfType<ConsoleMeters>().Select(m => m.Pairs[0]).Should().Contain((0xCEF, 0xCEF), "l'echappement F8 0C se leve en FC");
        messages.OfType<ConsoleMeters>().Select(m => m.Describe()).Should().Contain("Mesureurs : CEF/CEF · BA6/BA6 · CE1/CE1");
    }

    /// <summary>Fichier de capture du 2026-09-24 : copie a cote des tests (Content), sinon lu depuis le depot.</summary>
    internal static string CaptureFilePath()
    {
        const string name = "console-capture-20260924.log";
        string local = Path.Combine(AppContext.BaseDirectory, "Fixtures", name);
        if (File.Exists(local)) return local;
        var dir = new DirectoryInfo(AppContext.BaseDirectory);
        while (dir is not null && !File.Exists(Path.Combine(dir.FullName, "Directory.Build.props"))) dir = dir.Parent;
        return Path.Combine(dir?.FullName ?? AppContext.BaseDirectory, "tests", "Radio.Tests", "Fixtures", name);
    }

    /// <summary>Lignes « horodatage RX hex » du fichier de capture, dans l'ordre : une par lecture TCP.</summary>
    internal static IEnumerable<byte[]> CaptureReads()
    {
        foreach (var line in File.ReadLines(CaptureFilePath()))
        {
            var parts = line.Split(' ', 3, StringSplitOptions.RemoveEmptyEntries);
            if (parts.Length == 3 && parts[1] == "RX") yield return ConsoleHex.Parse(parts[2]);
        }
    }

    /// <summary>Rejeu de la capture entiere de la vraie console : chaque lecture TCP poussee dans l'ordre, tout se decode, rien n'est jete.</summary>
    [Fact]
    public void Dhd_reader_replays_the_whole_real_capture_without_loss()
    {
        File.Exists(CaptureFilePath()).Should().BeTrue($"la capture est attendue en {CaptureFilePath()}");
        var reader = new ConsoleFrameReader(ConsoleFraming.Dhd);
        int keys = 0, states = 0, meters = 0, values = 0, unknown = 0, reads = 0;
        var fader2 = new List<ushort>();
        foreach (var read in CaptureReads())
        {
            reads++;
            foreach (var frame in reader.Push(read))
            {
                switch (ConsoleMessage.Parse(frame))
                {
                    case ConsoleKey: keys++; break;
                    case ConsoleFaderState s:
                        states++;
                        if (s.Fader == 2) fader2.Add(s.State);
                        break;
                    case ConsoleMeters: meters++; break;
                    case ConsoleFaderValue: values++; break;
                    default: unknown++; break;
                }
            }
        }
        reads.Should().Be(10835);
        keys.Should().Be(229);
        states.Should().Be(134);
        meters.Should().Be(10472);
        values.Should().Be(0);
        unknown.Should().Be(0);
        reader.DiscardedBytes.Should().Be(0);
        reader.Resyncs.Should().Be(0);
        reader.Buffered.Should().Be(0);
        fader2.Should().Contain(new ushort[] { 0x6028, 0x0028, 0x2028 });
    }
}
