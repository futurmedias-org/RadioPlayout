using FluentAssertions;
using Radio.Automation.Remote;
using Xunit;

namespace Radio.Tests.Automation.Remote;

/// <summary>Fichier console.json : aller-retour, validation en francais, libelles, comparaison de liaison.</summary>
public sealed class ConsoleMappingTests
{
    /// <summary>Regles apprises par l'exemple (ancien mecanisme), decoupage en blocs de 16 garde tel quel par un fichier de version 2.</summary>
    private static ConsoleMapping Sample()
    {
        var m = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "192.168.1.50", Port = 2200, Framing = ConsoleFraming.Blocks16, CaptureEnabled = true };
        var learned = new ConsoleRule { Id = "aaaa0001", Label = "Fader 1 ouvert", Trigger = ConsoleTriggerKind.Learned, Action = ConsoleActionKind.DeckAPlay, Mode = ConsoleRuleMode.Tally, Release = ConsoleReleaseAction.Fade, Channel = 1 };
        learned.SetOn(new ConsoleSignature(ConsoleFramingTests.Block(2, 0x110E0001, 0x01, 0x01)));
        learned.SetOff(new ConsoleSignature(ConsoleFramingTests.Block(2, 0x110E0001, 0x01, 0x00)).Ignoring(7));
        m.Rules.Add(learned);
        m.Rules.Add(new ConsoleRule { Id = "aaaa0002", Label = "Jingle 3", Trigger = ConsoleTriggerKind.Learned, Action = ConsoleActionKind.Cartwall, CartIndex = 3, Mode = ConsoleRuleMode.Pulse });
        m.Rules.Add(new ConsoleRule { Id = "aaaa0003", Label = "Micro", Trigger = ConsoleTriggerKind.Learned, Action = ConsoleActionKind.ServerTrigger, ServerKey = "micro", IsEnabled = false, OnHex = "0100110F00070100000000000000" + "0000" });
        return m;
    }

    /// <summary>Regles a declencheur type (protocole decode) : fader a l'antenne, voie ON, touche identifiee, touche encore a ecouter.</summary>
    private static ConsoleMapping TypedSample()
    {
        var m = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "192.168.10.2" };
        m.Rules.Add(new ConsoleRule { Id = "bbbb0001", Label = "Fader 1 ouvert", Trigger = ConsoleTriggerKind.FaderOnAir, Action = ConsoleActionKind.DeckAPlay, Channel = 1 });
        m.Rules.Add(new ConsoleRule { Id = "bbbb0002", Label = "Fader 2 ON", Trigger = ConsoleTriggerKind.FaderOn, Action = ConsoleActionKind.DeckBPlay, Release = ConsoleReleaseAction.Fade, Channel = 2 });
        m.Rules.Add(new ConsoleRule { Id = "bbbb0003", Label = "Touche centrale", Trigger = ConsoleTriggerKind.Key, Action = ConsoleActionKind.PlayNext, KeyId = 0x0123 });
        m.Rules.Add(new ConsoleRule { Id = "bbbb0004", Label = "Touche à écouter", Trigger = ConsoleTriggerKind.Key, Action = ConsoleActionKind.Cartwall, CartIndex = 2, Mode = ConsoleRuleMode.Pulse });
        return m;
    }

    [Fact]
    public void Typed_rules_round_trip_through_json_and_give_typed_triggers()
    {
        var m = TypedSample();
        string json = m.ToJson();
        json.Should().Contain("\"version\": 2").And.Contain("\"framing\": \"Dhd\"").And.Contain("\"trigger\": \"FaderOnAir\"").And.Contain("\"trigger\": \"FaderOn\"").And.Contain("\"keyId\": 291");
        var back = ConsoleMapping.Parse(json);
        back.Version.Should().Be(2);
        back.Framing.Should().Be(ConsoleFraming.Dhd, "le decoupage DHD est le defaut");
        back.Rules.Select(r => r.Trigger).Should().Equal(ConsoleTriggerKind.FaderOnAir, ConsoleTriggerKind.FaderOn, ConsoleTriggerKind.Key, ConsoleTriggerKind.Key);
        back.Rules[0].IsLearned.Should().BeTrue("fader choisi");
        back.Rules[2].KeyId.Should().Be(0x0123);
        back.Rules[2].IsLearned.Should().BeTrue();
        back.Rules[3].IsLearned.Should().BeFalse("touche pas encore ecoutee");
        var triggers = back.Triggers().ToList();
        triggers.Should().HaveCount(3, "la touche a ecouter n'a pas de declencheur");
        triggers[0].Should().Be(ConsoleTrigger.ForFader("bbbb0001", 1, onAir: true, withRelease: true));
        triggers[0].HasRelease.Should().BeTrue("Deck A : PLAY en suivi");
        triggers[1].Kind.Should().Be(ConsoleTriggerKind.FaderOn);
        triggers[1].Fader.Should().Be(2);
        triggers[2].Should().Be(ConsoleTrigger.ForKey("bbbb0003", 0x0123, withRelease: false));
        triggers[2].HasRelease.Should().BeFalse("PLAY NEXT n'a pas de relachement");
        back.Validate().Should().ContainSingle().Which.Should().Contain("Touche à écouter").And.Contain("Écouter la touche");
        back.Clone().ToJson().Should().Be(json);
        new ConsoleRule().Trigger.Should().Be(ConsoleTriggerKind.FaderOnAir, "les nouvelles regles suivent le fader a l'antenne");
    }

    [Fact]
    public void Version_1_files_move_from_blocks16_to_dhd_and_keep_their_rules_as_learned_triggers()
    {
        const string v1 = """
        {
          "version": 1,
          "driver": "DhdRm2200d",
          "host": "192.168.10.2",
          "port": 2200,
          "framing": "Blocks16",
          "captureEnabled": true,
          "rules": [
            { "id": "aaaa0001", "label": "Fader 1 ouvert", "isEnabled": true, "onHex": "02 00 11 0E 00 01 01 01 00 00 00 00 00 00 00 00", "offHex": "02 00 11 0E 00 01 01 00 00 00 00 00 00 00 00 00", "action": "DeckAPlay", "mode": "Tally", "release": "Stop", "cartIndex": 1, "channel": 1 },
            { "id": "aaaa0002", "label": "Règle 2", "isEnabled": true, "action": "DeckBPlay", "mode": "Tally", "release": "Stop", "cartIndex": 1 }
          ]
        }
        """;
        var m = ConsoleMapping.Parse(v1);
        m.Version.Should().Be(2);
        m.Framing.Should().Be(ConsoleFraming.Dhd, "les blocs de 16 etaient une hypothese fausse");
        m.CaptureEnabled.Should().BeTrue();
        m.Rules.Should().OnlyContain(r => r.Trigger == ConsoleTriggerKind.Learned, "un fichier v1 ne connaissait que l'apprentissage par l'exemple");
        m.Rules[0].IsLearned.Should().BeTrue();
        m.Rules[1].IsLearned.Should().BeFalse();
        m.Triggers().Should().ContainSingle().Which.Kind.Should().Be(ConsoleTriggerKind.Learned);
        m.Validate().Should().BeEmpty();

        var rawV1 = ConsoleMapping.Parse(v1.Replace("\"Blocks16\"", "\"Raw\""));
        rawV1.Framing.Should().Be(ConsoleFraming.Raw, "un flux brut choisi expres est garde");

        var v2Blocks = ConsoleMapping.Parse(Sample().ToJson());
        v2Blocks.Framing.Should().Be(ConsoleFraming.Blocks16, "un fichier de version 2 garde son decoupage");
    }

    [Fact]
    public void Typed_validation_and_trigger_texts_are_written_in_french()
    {
        var m = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "192.168.10.2" };
        m.Rules.Add(new ConsoleRule { Id = "a", Label = "Sans fader", Trigger = ConsoleTriggerKind.FaderOnAir });
        m.Rules.Add(new ConsoleRule { Id = "b", Label = "Fader 17", Trigger = ConsoleTriggerKind.FaderOn, Channel = 17 });
        m.Rules.Add(new ConsoleRule { Id = "c", Label = "Sans touche", Trigger = ConsoleTriggerKind.Key });
        m.Rules.Add(new ConsoleRule { Id = "d", Label = "Touche trop grande", Trigger = ConsoleTriggerKind.Key, KeyId = 0x10000 });
        var errors = m.Validate();
        errors.Should().HaveCount(4);
        errors[0].Should().Be("Console : « Sans fader » : le déclencheur « Fader à l'antenne (ouvert et ON) » demande un numéro de fader entre 1 et 16 (bouton Écouter)");
        errors[1].Should().Contain("« Touche ON du fader »").And.Contain("entre 1 et 16");
        errors[2].Should().Be("Console : « Sans touche » : le déclencheur « Touche » demande l'identifiant de la touche (bouton Écouter la touche)");
        errors[3].Should().Contain("identifiant de touche entre 0x0000 et 0xFFFF");

        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.FaderOnAir, Channel = 2 }).Should().Be("Fader 2 à l'antenne");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.FaderOnAir }).Should().Be("– fader à choisir");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.FaderOn, Channel = 2 }).Should().Be("Fader 2 ON");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.FaderOn, Channel = 0 }).Should().Be("– fader à choisir");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.Key, KeyId = 0x000F }).Should().Be("Touche ON du fader 2");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.Key, KeyId = 0x0123 }).Should().Be("Touche 0x0123");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.Key }).Should().Be("– touche à écouter");
        ConsoleLabels.TriggerText(new ConsoleRule { Trigger = ConsoleTriggerKind.Key, OnHex = "FD044701230100" }).Should().Be("✓ appris", "une touche apprise par l'exemple reste possible");
        var legacy = Sample();
        ConsoleLabels.TriggerText(legacy.Rules[0]).Should().Be("✓ appris (2 états)");
        ConsoleLabels.TriggerText(legacy.Rules[1]).Should().Be("– à apprendre");
        ConsoleLabels.TriggerText(legacy.Rules[2]).Should().Be("✓ appris");
        ConsoleLabels.Trigger(ConsoleTriggerKind.FaderOnAir).Should().Be("Fader à l'antenne (ouvert et ON)");
        ConsoleLabels.Trigger(ConsoleTriggerKind.FaderOn).Should().Be("Touche ON du fader");
        ConsoleLabels.Trigger(ConsoleTriggerKind.Key).Should().Be("Touche (à écouter)");
        ConsoleLabels.Trigger(ConsoleTriggerKind.Learned).Should().Be("Trame apprise (ancien)");
        ConsoleLabels.Framing(ConsoleFraming.Dhd).Should().Be("DHD (FD + longueur, recommandé)");
        ConsoleLabels.Framing(ConsoleFraming.Blocks16).Should().Be("Blocs de 16 octets (ancien)");
        ConsoleLabels.KeyId(0x000F).Should().Be("0x000F");
    }

    [Fact]
    public void Json_round_trips_link_and_rules_with_readable_enums()
    {
        var m = Sample();
        string json = m.ToJson();
        json.Should().Contain("\"driver\": \"DhdRm2200d\"").And.Contain("\"action\": \"DeckAPlay\"").And.Contain("\"release\": \"Fade\"").And.Contain("\"onMaskHex\": null").And.Contain("\"offMaskHex\": \"FFFFFFFFFFFFFF00FFFFFFFFFFFFFFFF\"").And.Contain("\"trigger\": \"Learned\"");
        var back = ConsoleMapping.Parse(json);
        back.Driver.Should().Be(ConsoleDriver.DhdRm2200d);
        back.Host.Should().Be("192.168.1.50");
        back.CaptureEnabled.Should().BeTrue();
        back.Rules.Should().HaveCount(3);
        back.Rules[0].OnSignature.Should().Be(m.Rules[0].OnSignature);
        back.Rules[0].OffSignature.Should().Be(m.Rules[0].OffSignature);
        back.Rules[0].Channel.Should().Be(1);
        back.Rules[1].IsLearned.Should().BeFalse();
        back.Rules[2].IsEnabled.Should().BeFalse();
        back.IsConfigured.Should().BeTrue();
        back.Triggers().Should().ContainSingle("une seule regle est apprise et active").Which.Key.Should().Be("aaaa0001");
        back.Validate().Should().BeEmpty();
        back.Clone().ToJson().Should().Be(json);
    }

    [Fact]
    public void Validation_reports_each_problem_in_french()
    {
        var m = new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "", Port = 0 };
        m.Rules.Add(new ConsoleRule { Id = "x", Label = "Case", Action = ConsoleActionKind.Cartwall, CartIndex = 0 });
        m.Rules.Add(new ConsoleRule { Id = "x", Label = "Serveur", Action = ConsoleActionKind.ServerTrigger, ServerKey = " " });
        m.Rules.Add(new ConsoleRule { Id = "y", Label = "Trame", Trigger = ConsoleTriggerKind.Learned, OnHex = "0G", Channel = 99 });
        var errors = m.Validate();
        errors.Should().Contain(e => e.Contains("adresse IP de la console est obligatoire"));
        errors.Should().Contain(e => e.Contains("port entre 1 et 65535"));
        errors.Should().Contain(e => e.Contains("numéro de case du cartwall"));
        errors.Should().Contain(e => e.Contains("clé du déclencheur serveur"));
        errors.Should().Contain(e => e.Contains("en double"));
        errors.Should().Contain(e => e.Contains("trame d'activation illisible"));
        errors.Should().Contain(e => e.Contains("numéro de fader entre 1 et 64"));
        new ConsoleMapping { Driver = ConsoleDriver.DhdRm2200d, Host = "pas une adresse !" }.Validate().Should().ContainSingle().Which.Should().Contain("illisible");
        new ConsoleMapping().Validate().Should().BeEmpty("sans pilote, rien n'est exige");
    }

    [Fact]
    public void Load_of_a_missing_or_corrupt_file_gives_an_empty_mapping_and_save_round_trips()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-console-tests", Guid.NewGuid().ToString("N"));
        string path = Path.Combine(dir, "console.json");
        var empty = ConsoleMapping.Load(path);
        empty.IsConfigured.Should().BeFalse();
        empty.StoragePath.Should().Be(path);
        empty.Rules.Should().BeEmpty();

        var m = Sample();
        m.StoragePath = path;
        m.Save();
        File.Exists(path).Should().BeTrue();
        ConsoleMapping.Load(path).ToJson().Should().Be(m.ToJson());

        File.WriteAllText(path, "{ pas du json");
        ConsoleMapping.Load(path).IsConfigured.Should().BeFalse("fichier corrompu : configuration vide, jamais d'exception au lancement");
        Directory.Delete(dir, recursive: true);
    }

    [Fact]
    public void Same_link_compares_driver_host_port_and_framing_only()
    {
        var a = Sample();
        var b = a.Clone();
        a.SameLinkAs(b).Should().BeTrue();
        b.Rules.Clear();
        b.CaptureEnabled = false;
        a.SameLinkAs(b).Should().BeTrue("les regles et la capture ne touchent pas la liaison");
        b.Host = " 192.168.1.50 ";
        a.SameLinkAs(b).Should().BeTrue("espaces ignores");
        b.Port = 2201;
        a.SameLinkAs(b).Should().BeFalse();
        b.Port = 2200; b.Framing = ConsoleFraming.Raw;
        a.SameLinkAs(b).Should().BeFalse();
    }

    [Fact]
    public void Labels_describe_rules_in_plain_french()
    {
        var m = Sample();
        ConsoleLabels.Describe(m.Rules[0]).Should().Be("Deck A : PLAY (suivi, FADE à la fermeture)");
        ConsoleLabels.Describe(m.Rules[1]).Should().Be("Cartwall : case 3 (impulsion)");
        ConsoleLabels.Describe(m.Rules[2]).Should().Be("Déclencheur serveur « micro » (suivi)");
        ConsoleLabels.Describe(new ConsoleRule { Action = ConsoleActionKind.ModeLive }).Should().Be("Mode LIVE");
        ConsoleLabels.Describe(new ConsoleRule { Action = ConsoleActionKind.DeckBPfl, Mode = ConsoleRuleMode.Pulse }).Should().Be("Deck B : PFL (impulsion)");
        ConsoleLabels.Driver(ConsoleDriver.None).Should().Be("Aucune");
        ConsoleLabels.Framing(ConsoleFraming.Raw).Should().Contain("brut");
        ConsoleRule.UsesMode(ConsoleActionKind.PlayNext).Should().BeFalse();
        ConsoleRule.UsesRelease(ConsoleActionKind.DeckBPlay).Should().BeTrue();
        m.Rules[0].ToTrigger()!.Off.Should().NotBeNull();
        m.Rules[1].ToTrigger().Should().BeNull("non apprise");
        ConsoleRule.NewId().Should().HaveLength(8);
    }
}
