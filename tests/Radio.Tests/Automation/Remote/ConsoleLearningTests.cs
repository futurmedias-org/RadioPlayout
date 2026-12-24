using FluentAssertions;
using Radio.Automation.Remote;
using Xunit;
using ConsoleKey = Radio.Automation.Remote.ConsoleKey;

namespace Radio.Tests.Automation.Remote;

/// <summary>Signatures masquees, reconnaissance (fronts, anti-rebond, flux brut, declencheurs types du protocole decode), apprentissage par l'exemple, numerotation des faders.</summary>
public sealed class ConsoleLearningTests
{
    private static readonly DateTime T0 = new(2026, 9, 24, 10, 0, 0, DateTimeKind.Utc);
    private static byte[] Block(byte len, uint id, params byte[] data) => ConsoleFramingTests.Block(len, id, data);
    private static ConsoleFrame Frame(byte[] bytes, DateTime? utc = null, ConsoleFraming framing = ConsoleFraming.Blocks16) => new(utc ?? T0, bytes, framing);

    // Trames de reference : fader 1 ouvert / ferme, fader 2 ouvert, battement, mesureur (charge variable), touche.
    private static readonly byte[] Fader1On = Block(2, 0x110E0001, 0x01, 0x01);
    private static readonly byte[] Fader1Off = Block(2, 0x110E0001, 0x01, 0x00);
    private static readonly byte[] Fader2On = Block(2, 0x110E0001, 0x02, 0x01);
    private static readonly byte[] KeepAlive = Block(0, 0x00000001);
    private static byte[] Meter(byte level) => Block(4, 0x22000010, 0x00, level, 0x00, level);
    private static readonly byte[] Button = Block(1, 0x110F0007, 0x01);

    [Fact]
    public void Signature_matches_exactly_or_on_masked_bytes_and_parses_back()
    {
        var exact = new ConsoleSignature(Fader1On);
        exact.Matches(Fader1On).Should().BeTrue();
        exact.Matches(Fader2On).Should().BeFalse();
        exact.Matches(Fader1On[..15]).Should().BeFalse("longueur differente");
        exact.IsExact.Should().BeTrue();
        exact.Hex.Should().StartWith("02 00 11 0E 00 01 01 01");

        var anyChannel = exact.Ignoring(6);
        anyChannel.Matches(Fader2On).Should().BeTrue("l'octet 6 est indifferent");
        anyChannel.Matches(Fader1Off).Should().BeFalse();
        anyChannel.IsExact.Should().BeFalse();

        var parsed = ConsoleSignature.Parse(anyChannel.CompactHex, anyChannel.MaskHex);
        parsed.Should().Be(anyChannel);
        parsed.GetHashCode().Should().Be(anyChannel.GetHashCode());
        ConsoleSignature.TryParse("0102", "FF", out _).Should().BeFalse("masque de longueur differente");
        ConsoleSignature.TryParse("", null, out _).Should().BeFalse();
        new ConsoleSignature(new byte[] { 0xDE, 0xAD }).IndexIn(new byte[] { 1, 0xDE, 0xAD, 2 }).Should().Be(1);
        new ConsoleSignature(new byte[] { 0xDE, 0xAD }).IndexIn(new byte[] { 1, 0xDE, 0xAD, 2 }, 2).Should().Be(-1);
    }

    [Fact]
    public void Matcher_emits_one_edge_per_transition_and_ignores_bounces_under_50_ms()
    {
        var matcher = new ConsoleMatcher(new[] { new ConsoleTrigger("f1", new ConsoleSignature(Fader1On), new ConsoleSignature(Fader1Off)) });
        matcher.Feed(Fader1On, T0).Should().ContainSingle().Which.Should().Be(new ConsoleEdge("f1", true, T0));
        matcher.Feed(Fader1On, T0.AddSeconds(1)).Should().BeEmpty("etat deja connu : la console repete, ce n'est pas un front");
        matcher.Feed(KeepAlive, T0.AddSeconds(1.5)).Should().BeEmpty();
        matcher.Feed(Fader1Off, T0.AddSeconds(2)).Should().ContainSingle().Which.IsOn.Should().BeFalse();
        matcher.Feed(Fader1On, T0.AddSeconds(2.01)).Should().BeEmpty("rebond a 10 ms de la transition precedente");
        matcher.Feed(Fader1Off, T0.AddSeconds(2.5)).Should().BeEmpty("etat deja connu");
        matcher.Feed(Fader1On, T0.AddSeconds(3)).Should().ContainSingle().Which.Edge.Should().Be("up");
    }

    [Fact]
    public void Matcher_pulse_trigger_fires_on_every_press_after_the_debounce_window()
    {
        var matcher = new ConsoleMatcher(new[] { new ConsoleTrigger("btn", new ConsoleSignature(Button)) });
        matcher.Feed(Button, T0).Should().ContainSingle();
        matcher.Feed(Button, T0.AddMilliseconds(20)).Should().BeEmpty();
        matcher.Feed(Button, T0.AddMilliseconds(100)).Should().ContainSingle().Which.IsOn.Should().BeTrue();
        matcher.Feed(Fader1Off, T0.AddMilliseconds(200)).Should().BeEmpty("pas de signature de relachement : jamais de front descendant");
    }

    [Fact]
    public void Matcher_reloads_triggers_and_forgets_removed_states()
    {
        var matcher = new ConsoleMatcher(new[] { new ConsoleTrigger("f1", new ConsoleSignature(Fader1On), new ConsoleSignature(Fader1Off)) });
        matcher.Feed(Fader1On, T0).Should().ContainSingle();
        matcher.SetTriggers(new[] { new ConsoleTrigger("f2", new ConsoleSignature(Fader2On)) });
        matcher.Feed(Fader1On, T0.AddSeconds(1)).Should().BeEmpty("le declencheur f1 n'existe plus");
        matcher.Feed(Fader2On, T0.AddSeconds(1)).Should().ContainSingle().Which.Key.Should().Be("f2");
        matcher.Triggers.Should().HaveCount(1);
    }

    [Fact]
    public void Matcher_raw_mode_finds_patterns_across_reads_and_orders_hits_by_position()
    {
        var a = new ConsoleSignature(new byte[] { 0xDE, 0xAD, 0xBE, 0xEF });
        var b = new ConsoleSignature(new byte[] { 0xCA, 0xFE });
        var matcher = new ConsoleMatcher(new[] { new ConsoleTrigger("a", a), new ConsoleTrigger("b", b) }, ConsoleFraming.Raw);
        matcher.Feed(new byte[] { 0x01, 0x02, 0xDE, 0xAD }, T0).Should().BeEmpty("motif incomplet");
        matcher.Feed(new byte[] { 0xBE, 0xEF, 0x03 }, T0.AddMilliseconds(100)).Should().ContainSingle().Which.Key.Should().Be("a");
        matcher.Feed(new byte[] { 0x00 }, T0.AddMilliseconds(200)).Should().BeEmpty("une occurrence deja vue ne compte pas deux fois");
        var both = matcher.Feed(new byte[] { 0xCA, 0xFE, 0x00, 0xDE, 0xAD, 0xBE, 0xEF }, T0.AddSeconds(1));
        both.Select(e => e.Key).Should().Equal("b", "a");
    }

    [Fact]
    public void Learn_session_filters_baseline_noise_and_learns_a_toggle_in_two_steps()
    {
        var session = new LearnSession();
        session.Start(T0);
        session.Phase.Should().Be(LearnPhase.Baseline);
        session.BaselineEndsUtc.Should().Be(T0.AddSeconds(2));
        foreach (var f in new[] { KeepAlive, Meter(10), KeepAlive, Meter(12), Meter(11) }) session.Feed(Frame(f)).Should().BeFalse();
        session.BaselineFrames.Should().Be(5);

        session.BeginGesture(T0.AddSeconds(2));
        session.Feed(Frame(KeepAlive)).Should().BeFalse("trame identique au bruit");
        session.Feed(Frame(Meter(42))).Should().BeFalse("famille a charge variable vue pendant l'ecoute");
        session.Feed(Frame(Fader1On, T0.AddSeconds(2.3))).Should().BeTrue();
        session.Feed(Frame(Fader1On, T0.AddSeconds(2.4))).Should().BeFalse("deja candidate");
        session.Feed(Frame(Button, T0.AddSeconds(2.5))).Should().BeTrue("une seconde trame nouvelle (LED, afficheur) est aussi candidate");
        session.FirstCandidateUtc.Should().Be(T0.AddSeconds(2.3));
        session.Candidates.Should().HaveCount(2);

        var on = session.NextStep();
        on.Select(s => s.CompactHex).Should().Equal(ConsoleHex.Compact(Fader1On), ConsoleHex.Compact(Button));
        session.Candidates.Should().BeEmpty();
        session.Step.Should().Be(2);

        // Fermeture : l'etat « ouvert » repete n'est plus une nouveaute, la trame de fermeture l'est.
        session.BeginGesture(T0.AddSeconds(5));
        session.Feed(Frame(Fader1On)).Should().BeFalse();
        session.Feed(Frame(Fader1Off, T0.AddSeconds(5.2))).Should().BeTrue();
        session.NextStep().Should().ContainSingle().Which.Matches(Fader1Off).Should().BeTrue();
    }

    [Fact]
    public void Seed_baseline_keeps_repeated_beats_and_continuous_meters_but_not_isolated_gestures()
    {
        var session = new LearnSession();
        var recent = new List<ConsoleFrame>();
        for (int i = 0; i < 3; i++) recent.Add(Frame(KeepAlive));
        for (int i = 0; i < 2; i++) recent.Add(Frame(Fader1On)); // le fader a ete manipule deux fois dans la minute
        for (int i = 0; i < 12; i++) recent.Add(Frame(Meter((byte)(i % 4)))); // mesureur nourri en continu, quatre charges
        for (int i = 0; i < 3; i++) recent.Add(Frame(Block(1, 0x110F0007, (byte)i))); // trois touches d'une meme famille
        session.SeedBaseline(recent);
        session.IsNoise(KeepAlive).Should().BeTrue();
        session.IsNoise(Fader1On).Should().BeFalse("deux passages seulement : un geste, pas un battement");
        session.IsNoise(Meter(99)).Should().BeTrue("famille de mesureur");
        session.IsNoise(Block(1, 0x110F0007, 9)).Should().BeFalse("trois touches ne font pas un mesureur");
        session.NoiseCount.Should().BeGreaterThan(0);
    }

    // ------------------------------------------------------------------ declencheurs types (protocole decode)

    private static byte[] Dhd(string hex) => ConsoleHex.Parse(hex);
    private static byte[] State(int fader, ushort state) => new byte[] { 0xFD, 0x06, 0xC9, (byte)fader, (byte)(state >> 8), (byte)state, 0x00, 0x0C };
    private static byte[] Key(ushort id, bool pressed) => new byte[] { 0xFD, 0x04, 0x47, (byte)(id >> 8), (byte)id, pressed ? (byte)1 : (byte)0 };
    private static readonly byte[] Meters = Dhd("FD 0E 50 00 80 BD DB DD 80 BA 6B A6 80 BA 6B A6");

    [Fact]
    public void Typed_fader_on_air_trigger_fires_on_rising_and_falling_edges_of_the_on_air_bit()
    {
        var matcher = new ConsoleMatcher(new[] { ConsoleTrigger.ForFader("f2", 2, onAir: true) });
        matcher.Feed(Meters, T0).Should().BeEmpty("les mesureurs ne declenchent jamais");
        matcher.Feed(State(3, 0x6028), T0).Should().BeEmpty("un autre fader");
        matcher.Feed(State(2, 0x6028), T0.AddSeconds(1)).Should().ContainSingle().Which.Should().Be(new ConsoleEdge("f2", true, T0.AddSeconds(1)));
        matcher.Feed(State(2, 0x6028), T0.AddSeconds(2)).Should().BeEmpty("le meme message ne declenche pas deux fois");
        matcher.Feed(State(2, 0x2028), T0.AddSeconds(3)).Should().ContainSingle().Which.Edge.Should().Be("down", "fader referme, voie encore ON");
        matcher.Feed(State(2, 0x0028), T0.AddSeconds(4)).Should().BeEmpty("OFF apres ferme : deja relache");
        matcher.Feed(State(2, 0x6028), T0.AddSeconds(5)).Should().ContainSingle().Which.IsOn.Should().BeTrue();
        matcher.Feed(State(2, 0x0028), T0.AddSeconds(6)).Should().ContainSingle().Which.IsOn.Should().BeFalse("OFF direct depuis l'antenne");
        matcher.Feed(Dhd("FD 06 C8 02 03 44 00 12"), T0.AddSeconds(7)).Should().BeEmpty("la valeur C8 est informative");
    }

    [Fact]
    public void Typed_trigger_with_unknown_state_releases_on_a_closed_message_and_debounces()
    {
        var matcher = new ConsoleMatcher(new[] { ConsoleTrigger.ForFader("f1", 1, onAir: true) });
        matcher.Feed(State(1, 0x2028), T0).Should().ContainSingle().Which.IsOn.Should().BeFalse("etat inconnu → ferme : un STOP inoffensif");
        matcher.Feed(State(1, 0x6028), T0.AddSeconds(0.02)).Should().BeEmpty("rebond a 20 ms de la transition precedente");
        matcher.Feed(State(1, 0x0028), T0.AddSeconds(1)).Should().BeEmpty("deja ferme");
        matcher.Feed(State(1, 0x6028), T0.AddSeconds(2)).Should().ContainSingle().Which.IsOn.Should().BeTrue();
        matcher.Feed(State(1, 0x0028), T0.AddSeconds(2.01)).Should().BeEmpty("rebond");
        matcher.Feed(State(1, 0x0028), T0.AddSeconds(3)).Should().ContainSingle().Which.IsOn.Should().BeFalse();
    }

    [Fact]
    public void Typed_fader_on_trigger_follows_the_on_bit_and_pulse_triggers_only_fire_on_activation()
    {
        var on = ConsoleTrigger.ForFader("on2", 2, onAir: false);
        var pulse = ConsoleTrigger.ForFader("pulse2", 2, onAir: true, withRelease: false);
        var matcher = new ConsoleMatcher(new[] { on, pulse });
        matcher.Feed(State(2, 0x2028), T0).Should().ContainSingle().Which.Should().Be(new ConsoleEdge("on2", true, T0), "ON allume, fader ferme : l'impulsion ne fait rien d'un etat ferme");
        var both = matcher.Feed(State(2, 0x6028), T0.AddSeconds(1));
        both.Should().ContainSingle().Which.Key.Should().Be("pulse2", "ON deja connu ; le fader s'ouvre");
        matcher.Feed(State(2, 0x2028), T0.AddSeconds(2)).Should().BeEmpty("fermeture : pas de relachement pour une impulsion, ON inchange");
        matcher.Feed(State(2, 0x0028), T0.AddSeconds(3)).Should().ContainSingle().Which.Should().Be(new ConsoleEdge("on2", false, T0.AddSeconds(3)));
        matcher.Feed(State(2, 0x6028), T0.AddSeconds(4)).Select(e => e.Key).Should().BeEquivalentTo(new[] { "on2", "pulse2" });
    }

    [Fact]
    public void Typed_key_trigger_fires_on_press_and_release_and_learned_rules_keep_working_alongside()
    {
        var key = ConsoleTrigger.ForKey("k", 0x0123);
        var learned = new ConsoleTrigger("old", new ConsoleSignature(Fader1On), new ConsoleSignature(Fader1Off));
        var matcher = new ConsoleMatcher(new[] { key, learned });
        matcher.Feed(Key(0x0123, true), T0).Should().ContainSingle().Which.Should().Be(new ConsoleEdge("k", true, T0));
        matcher.Feed(Key(0x0123, true), T0.AddSeconds(1)).Should().BeEmpty("appui repete sans relachement");
        matcher.Feed(Key(0x0124, false), T0.AddSeconds(1.5)).Should().BeEmpty("une autre touche");
        matcher.Feed(Key(0x0123, false), T0.AddSeconds(2)).Should().ContainSingle().Which.Edge.Should().Be("down");
        matcher.Feed(Fader1On, T0.AddSeconds(3)).Should().ContainSingle().Which.Key.Should().Be("old", "les regles apprises continuent de fonctionner");
        matcher.Feed(Fader1Off, T0.AddSeconds(4)).Should().ContainSingle().Which.Should().Be(new ConsoleEdge("old", false, T0.AddSeconds(4)));

        var pulseKey = new ConsoleMatcher(new[] { ConsoleTrigger.ForKey("p", ConsoleKey.OnKeyId(2), withRelease: false) });
        pulseKey.Feed(Key(0x000F, true), T0).Should().ContainSingle();
        pulseKey.Feed(Key(0x000F, false), T0.AddSeconds(1)).Should().BeEmpty("impulsion : le relachement ne compte pas");
        pulseKey.Feed(Key(0x000F, true), T0.AddSeconds(2)).Should().ContainSingle("chaque appui agit");
        key.HasRelease.Should().BeTrue();
        key.IsTyped.Should().BeTrue();
        learned.HasRelease.Should().BeTrue();
        new ConsoleTrigger("btn", new ConsoleSignature(Button)).HasRelease.Should().BeFalse();
    }

    [Fact]
    public void Learn_session_in_dhd_mode_treats_meters_and_fader_values_as_noise_even_at_new_levels()
    {
        var session = new LearnSession(ConsoleFraming.Dhd);
        session.Start(T0);
        session.Feed(Frame(Meters, framing: ConsoleFraming.Dhd));
        session.BeginGesture(T0.AddSeconds(2));
        session.Feed(Frame(Dhd("FD 0E 50 00 80 D1 FD 1F 80 BA 6B A6 80 BA 6B A6"), T0.AddSeconds(2.1), ConsoleFraming.Dhd)).Should().BeFalse("mesureurs a un niveau jamais vu : du bruit quand meme");
        session.Feed(Frame(Dhd("FD 06 C8 02 03 44 00 12"), T0.AddSeconds(2.2), ConsoleFraming.Dhd)).Should().BeFalse("valeur de fader : informative");
        session.Feed(Frame(Key(0x0123, true), T0.AddSeconds(2.3), ConsoleFraming.Dhd)).Should().BeTrue("une touche de la section centrale s'apprend encore par l'exemple");
        session.NextStep().Should().ContainSingle().Which.Hex.Should().Be("FD 04 47 01 23 01");
    }

    [Fact]
    public void Channel_inference_from_faders_1_and_2_proposes_faders_3_to_16()
    {
        var first = new ConsoleSignature(Fader1On);
        var second = new ConsoleSignature(Fader2On);
        var field = ChannelInference.Detect(first, second);
        field.Should().NotBeNull();
        field!.ByteIndex.Should().Be(6);
        field.Step.Should().Be(1);
        field.BaseValue.Should().Be(1);
        var proposals = ChannelInference.ProposeAll(first, field, 3, 16);
        proposals.Should().HaveCount(14);
        proposals[0].Channel.Should().Be(3);
        proposals[0].Signature.Bytes[6].Should().Be(3);
        proposals[^1].Channel.Should().Be(16);
        proposals[^1].Signature.Bytes[6].Should().Be(16);
        proposals.Should().OnlyContain(p => p.Signature.Bytes[7] == 1 && p.Signature.Length == 16);

        ChannelInference.Detect(first, new ConsoleSignature(Fader1Off)).Should().NotBeNull("un seul octet differe aussi, meme si ce n'est pas la voie : l'operateur juge");
        ChannelInference.Detect(first, new ConsoleSignature(Block(2, 0x110E0001, 0x02, 0x00))).Should().BeNull("deux octets different");
        ChannelInference.Detect(first, first).Should().BeNull("aucune difference");
        ChannelInference.Detect(first, new ConsoleSignature(new byte[] { 1, 2 })).Should().BeNull("longueurs differentes");

        var high = new ConsoleSignature(Block(1, 0x110E0001, 0xF0));
        var next = new ConsoleSignature(Block(1, 0x110E0001, 0xF4));
        var wide = ChannelInference.Detect(high, next)!;
        wide.Step.Should().Be(4);
        ChannelInference.ProposeAll(high, wide, 3, 16).Should().HaveCount(2, "au-dela de 255 la numerotation s'arrete (voies 3 et 4 seulement : 248, 252)");
    }
}
