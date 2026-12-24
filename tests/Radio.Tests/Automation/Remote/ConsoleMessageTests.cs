using FluentAssertions;
using Radio.Automation.Remote;
using Xunit;
using ConsoleKey = Radio.Automation.Remote.ConsoleKey;

namespace Radio.Tests.Automation.Remote;

/// <summary>
/// Decodage des messages du RM2200D (capture du 2026-09-24) : mesureurs (paires 12 bits, echappements deja leves), touches (table des
/// touches ON des 16 faders et son inverse), etat de tranche (bits ON / a l'antenne), valeur de fader C8, type inconnu, phrases francaises.
/// </summary>
public sealed class ConsoleMessageTests
{
    private static byte[] Hex(string s) => ConsoleHex.Parse(s);

    [Fact]
    public void Meters_decode_three_left_right_pairs_of_twelve_bits_with_or_without_the_frame_prefix()
    {
        var withPrefix = ConsoleMessage.Parse(Hex("FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Subject;
        withPrefix.Pairs.Should().Equal((0xBDD, 0xBDD), (0xBA6, 0xBA6), (0xBA6, 0xBA6));
        withPrefix.Describe().Should().Be("Mesureurs : BDD/BDD · BA6/BA6 · BA6/BA6");
        var payloadOnly = ConsoleMessage.Parse(Hex("50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Subject;
        payloadOnly.Should().Be(withPrefix);
        // Charges utiles deja desechappees par le lecteur (exemples reels).
        ConsoleMessage.Parse(Hex("50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Which.Pairs[0].Should().Be((0xD1F, 0xD1F));
        ConsoleMessage.Parse(Hex("50 00 80 CF FC FF 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Which.Pairs[0].Should().Be((0xCFF, 0xCFF));
        ConsoleMessage.Parse(Hex("50 00 80 CF 9C F9 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Which.Pairs[0].Should().Be((0xCF9, 0xCF9));
        ConsoleMessage.Parse(Hex("50 00 80 CF 8C F8 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Which.Pairs[0].Should().Be((0xCF8, 0xCF8));
        ConsoleMessage.Parse(Hex("50 00 80 CF 0C F0 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Which.Pairs[0].Should().Be((0xCF0, 0xCF0));
        // Paires asymetriques : gauche = 12 bits hauts, droite = 12 bits bas.
        ConsoleMessage.Parse(Hex("50 00 80 12 34 56 80 BA 6B A6 80 BA 6B A6")).Should().BeOfType<ConsoleMeters>().Which.Pairs[0].Should().Be((0x123, 0x456));
        ConsoleMeters.Percent(0xBA6).Should().Be(0);
        ConsoleMeters.Percent(0xE00).Should().Be(100);
        ConsoleMeters.Percent(0x100).Should().Be(0, "borne basse");
        ConsoleMeters.Percent(0xFFF).Should().Be(100, "borne haute");
        ConsoleMeters.Percent((0xBA6 + 0xE00) / 2).Should().BeApproximately(50, 0.5);
    }

    [Fact]
    public void Key_messages_carry_a_16_bit_identifier_and_the_pressed_state()
    {
        var pressed = ConsoleMessage.Parse(Hex("FD 04 47 00 0F 01")).Should().BeOfType<ConsoleKey>().Subject;
        pressed.Id.Should().Be(0x000F);
        pressed.Pressed.Should().BeTrue();
        pressed.Fader.Should().Be(2);
        pressed.KeyOffset.Should().Be(5);
        pressed.IsOnKey.Should().BeTrue();
        pressed.Describe().Should().Be("Touche ON du fader 2 appuyée");
        var released = ConsoleMessage.Parse(Hex("FD 04 47 00 0F 00")).Should().BeOfType<ConsoleKey>().Subject;
        released.Pressed.Should().BeFalse();
        released.Describe().Should().Be("Touche ON du fader 2 relâchée");
        var other = ConsoleMessage.Parse(Hex("47 00 0D 01")).Should().BeOfType<ConsoleKey>().Subject;
        other.Fader.Should().Be(2);
        other.KeyOffset.Should().Be(3);
        other.IsOnKey.Should().BeFalse();
        other.Describe().Should().Be("Touche 3 du fader 2 appuyée");
        var central = ConsoleMessage.Parse(Hex("47 01 23 01")).Should().BeOfType<ConsoleKey>().Subject;
        central.Fader.Should().BeNull();
        central.KeyOffset.Should().BeNull();
        central.Describe().Should().Be("Touche 0x0123 appuyée");
    }

    [Fact]
    public void On_key_identifiers_follow_the_module_and_strip_formula_and_invert_back()
    {
        var expected = new Dictionary<int, ushort>
        {
            [1] = 0x0005,
            [2] = 0x000F,
            [3] = 0x0019,
            [4] = 0x0023,
            [5] = 0x012D,
            [6] = 0x0137,
            [7] = 0x0141,
            [8] = 0x014B,
            [9] = 0x0255,
            [10] = 0x025F,
            [11] = 0x0269,
            [12] = 0x0273,
            [13] = 0x037D,
            [14] = 0x0387,
            [15] = 0x0391,
            [16] = 0x039B,
        };
        foreach (var (fader, id) in expected)
        {
            ConsoleKey.OnKeyId(fader).Should().Be(id, $"fader {fader}");
            ConsoleKey.StripOf(id).Should().Be((fader, 5), $"identifiant 0x{id:X4}");
            for (int k = 0; k < 10; k++) ConsoleKey.StripOf((ushort)(id - 5 + k)).Should().Be((fader, k));
        }
        ConsoleKey.StripOf(0x0028).Should().BeNull("apres la 4e tranche du module 1 (0x0000..0x0027)");
        ConsoleKey.StripOf(0x0123).Should().BeNull("section centrale");
        ConsoleKey.StripOf(0x0128).Should().Be((5, 0), "debut du module 2 (296 = 0x128)");
        ConsoleKey.StripOf(0x03A0).Should().BeNull("au-dela des 16 faders");
        FluentActions.Invoking(() => ConsoleKey.OnKeyId(0)).Should().Throw<ArgumentOutOfRangeException>();
        FluentActions.Invoking(() => ConsoleKey.OnKeyId(17)).Should().Throw<ArgumentOutOfRangeException>();
    }

    [Fact]
    public void Fader_state_exposes_the_on_and_on_air_bits_and_describes_them()
    {
        var onAir = ConsoleMessage.Parse(Hex("FD 06 C9 02 60 28 00 0C")).Should().BeOfType<ConsoleFaderState>().Subject;
        onAir.Fader.Should().Be(2);
        onAir.State.Should().Be(0x6028);
        onAir.Flags.Should().Be(0x000C);
        onAir.IsOn.Should().BeTrue();
        onAir.IsOnAir.Should().BeTrue();
        onAir.Describe().Should().Be("Fader 2 : à l'antenne (ON, ouvert)");
        onAir.ShortStateText.Should().Be("à l'antenne");
        var closed = ConsoleMessage.Parse(Hex("FD 06 C9 02 20 28 00 0C")).Should().BeOfType<ConsoleFaderState>().Subject;
        closed.IsOn.Should().BeTrue();
        closed.IsOnAir.Should().BeFalse();
        closed.Describe().Should().Be("Fader 2 : ON, fermé");
        var off = ConsoleMessage.Parse(Hex("FD 06 C9 02 00 28 00 0C")).Should().BeOfType<ConsoleFaderState>().Subject;
        off.IsOn.Should().BeFalse();
        off.IsOnAir.Should().BeFalse();
        off.Describe().Should().Be("Fader 2 : OFF");
        var sixteen = ConsoleMessage.Parse(Hex("FD 06 C9 10 60 20 00 0F")).Should().BeOfType<ConsoleFaderState>().Subject;
        sixteen.Fader.Should().Be(16);
        sixteen.Flags.Should().Be(0x000F);
        sixteen.Describe().Should().Be("Fader 16 : à l'antenne (ON, ouvert)");
    }

    [Fact]
    public void Fader_value_and_unknown_types_are_kept_informative()
    {
        var value = ConsoleMessage.Parse(Hex("FD 06 C8 02 03 44 00 12")).Should().BeOfType<ConsoleFaderValue>().Subject;
        value.Fader.Should().Be(2);
        value.Value.Should().Be(0x344);
        value.Extra.Should().Be(0x12);
        value.Describe().Should().Be("Fader 2 : valeur 0x344 (message C8)");
        var unknown = ConsoleMessage.Parse(Hex("FD 03 7A 01 02")).Should().BeOfType<ConsoleUnknown>().Subject;
        unknown.Type.Should().Be(0x7A);
        unknown.Payload.Should().Equal(0x7A, 0x01, 0x02);
        unknown.Describe().Should().Be("Message 0x7A (3 octets) : 7A 01 02");
        ConsoleMessage.Parse(Hex("50 00 80 BD")).Should().BeOfType<ConsoleUnknown>("mesureurs tronques");
        ConsoleMessage.Parse(Hex("47 00 0F")).Should().BeOfType<ConsoleUnknown>("touche tronquee");
        ConsoleMessage.Parse(Hex("C9 00 60 28 00 0C")).Should().BeOfType<ConsoleUnknown>("fader 0 n'existe pas");
        ConsoleMessage.Parse(ReadOnlySpan<byte>.Empty).Should().BeNull();
        var block = ConsoleFramingTests.Block(2, 0x110E0001, 0x01, 0x01);
        ConsoleMessage.Parse(block).Should().BeOfType<ConsoleUnknown>("un bloc de 16 de l'ancien decoupage n'est pas un message DHD").Which.Payload.Should().Equal(block);
        // Le prefixe FD LEN n'est reconnu que si LEN correspond : sinon la trame est lue telle quelle.
        ConsoleMessage.Parse(Hex("FD 06 C9 02 60 28 00")).Should().BeOfType<ConsoleUnknown>().Which.Type.Should().Be(0xFD);
        ConsoleMessage.Parse(new ConsoleFrame(DateTime.UtcNow, Hex("FD 04 47 00 05 01"), ConsoleFraming.Dhd)).Should().BeOfType<ConsoleKey>().Which.Fader.Should().Be(1);
    }
}
