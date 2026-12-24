using System.Text.Json;
using FluentAssertions;
using Radio.Automation;
using Radio.Contracts;
using Xunit;

namespace Radio.Tests.Contracts;

/// <summary>
/// Marqueur « aucun » (contrat 1.37, complement ADR-0009 du 2026-12-01) : fin d'intro, debut d'outro et enchainement supprimes pour de bon,
/// lus par les memes regles au serveur, au poste et dans la demonstration ; compatibles avec un poste ou un serveur plus ancien.
/// </summary>
public sealed class CueNoneRulesTests
{
    private static readonly CuePointsDto Auto = new(1000, 180_000, 8000, 170_000, 175_000, 200, null, -2f);

    [Fact]
    public void None_hides_the_automatic_marker_and_a_manual_value_wins()
    {
        CueNoneRules.FirstContractMinor.Should().Be(37);
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(CueNoneRules.FirstContractMinor);

        var none = CueRules.Effective(Auto, ManualCuesDto.Empty with { NoIntro = true, NoOutro = true, NoSegue = true }, 181_000);
        none.IntroEndMs.Should().BeNull();
        none.OutroStartMs.Should().BeNull();
        none.SegueMs.Should().BeNull();
        none.CueInMs.Should().Be(1000, "le debut et la fin n'ont jamais « aucun »");
        none.CueOutMs.Should().Be(180_000);
        CueRules.Validate(none, 181_000).Should().BeEmpty("un titre sans intro, outro ni enchainement est coherent");

        var auto = CueRules.Effective(Auto, ManualCuesDto.Empty with { NoIntro = false, NoOutro = false, NoSegue = false }, 181_000);
        auto.OutroStartMs.Should().Be(170_000, "faux : valeur automatique");
        auto.SegueMs.Should().Be(175_000);
        CueRules.Effective(Auto, ManualCuesDto.Empty, 181_000).Should().Be(auto, "null (poste ou serveur plus ancien) : automatique, comme avant");

        CueRules.Effective(Auto, ManualCuesDto.Empty with { OutroStartMs = 160_000, NoOutro = true }, 181_000).OutroStartMs
            .Should().Be(160_000, "une valeur manuelle l'emporte sur « aucun »");
    }

    [Fact]
    public void Saving_merges_the_flag_with_what_is_stored()
    {
        CueNoneRules.Merge(manual: null, requested: true, stored: false).Should().BeTrue();
        CueNoneRules.Merge(null, false, stored: true).Should().BeFalse("faux : retour a l'automatique");
        CueNoneRules.Merge(null, null, stored: true).Should().BeTrue("un poste plus ancien n'envoie rien : « aucun » reste");
        CueNoneRules.Merge(null, null, stored: false).Should().BeFalse();
        CueNoneRules.Merge(5000, true, stored: true).Should().BeFalse("une valeur manuelle efface « aucun »");
        CueNoneRules.Merge(5000, null, stored: true).Should().BeFalse();
    }

    [Fact]
    public void Without_segue_the_engine_plays_to_the_cue_out_with_no_overlap()
    {
        var none = CueRules.Effective(Auto, ManualCuesDto.Empty with { NoSegue = true }, 181_000);
        AirTime.LineMs(ItemKind.Music, null, none, 181_000).Should().Be(180_000 - 1000, "sans enchainement, le suivant part a la fin");
        AirTime.LineMs(ItemKind.Music, null, CueRules.Effective(Auto, ManualCuesDto.Empty, 181_000), 181_000).Should().Be(175_000 - 1000);
        var mix = MixTransition.From(none, 181_000, 3000, Auto, 181_000);
        mix.PrevSegueMs.Should().Be(180_000, "l'editeur de mix part du meme point que le moteur : la fin");
        mix.OverlapMs.Should().Be(0);
    }

    [Fact]
    public void The_flags_are_optional_on_the_wire_in_both_directions()
    {
        var web = new JsonSerializerOptions(JsonSerializerDefaults.Web);
        // Requete d'un poste plus ancien : aucun drapeau, ils restent null (inchanges cote serveur).
        var older = JsonSerializer.Deserialize<ManualCuesDto>("""{"cueInMs":500,"cueOutMs":null,"introEndMs":null,"outroStartMs":null,"segueMs":null,"fadeInMs":null,"fadeOutMs":null,"gainOverrideDb":null}""", web)!;
        older.NoIntro.Should().BeNull();
        older.NoOutro.Should().BeNull();
        older.NoSegue.Should().BeNull();
        // Reponse d'un serveur 1.37 : les drapeaux sont des champs en plus, qu'un lecteur plus ancien ignore ; les valeurs effectives sont deja sans marqueur.
        string json = JsonSerializer.Serialize(ManualCuesDto.Empty with { NoOutro = true, NoIntro = false, NoSegue = false }, web);
        json.Should().Contain("\"noOutro\":true").And.Contain("\"outroStartMs\":null", "aucune valeur inventee dans le champ que lit un poste plus ancien");
    }
}
