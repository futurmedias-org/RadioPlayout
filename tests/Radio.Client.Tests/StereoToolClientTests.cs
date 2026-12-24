using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Traitement Stereo Tool integre vu du poste (ADR-0041), en lecture seule depuis le poste 0.3.4 : puce TECHNIQUE de la fenetre d'antenne
/// (TRAITÉ dans le detail ; BYPASS, SECOURS BRUT, DÉMARRAGE en ambre) et puces des sorties (« icecast BLOQUÉ », LOGGER COUPÉ), rendu de la
/// bande d'etat enregistre en PNG. Les reglages (bypass, preset, licence, interface, sorties) sont dans l'administration web du serveur.
/// </summary>
[Collection("Test collection for Radio.Client.Tests.VoiceTrackViewModelTests")]
public sealed class StereoToolClientTests
{
    /// <summary>Dossier des rendus : RADIO_STEREOTOOL_SHOTS, sinon un dossier temporaire.</summary>
    private static string ShotsDirectory()
    {
        string? env = Environment.GetEnvironmentVariable("RADIO_STEREOTOOL_SHOTS");
        return string.IsNullOrWhiteSpace(env) ? Path.Combine(Path.GetTempPath(), "radio-ui-shots", "stereotool") : env;
    }

    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    [Fact]
    public void Technique_chip_turns_amber_for_bypass_failsafe_and_starting_and_the_detail_names_the_processing()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1));
        vm.IsTechnicalOk.Should().BeTrue();
        vm.TechnicalDetail.Should().NotContain("Stereo Tool", "sans traitement integre, rien n'est ecrit");
        vm.ProcessingState = ProcessingState.Processed;
        vm.IsTechnicalOk.Should().BeTrue();
        vm.ServerChipText.Should().StartWith("TECHNIQUE OK");
        vm.TechnicalDetail.Should().Contain("Traitement Stereo Tool : traité");
        foreach (var (state, label) in new[] { (ProcessingState.Bypass, "TRAITEMENT : BYPASS"), (ProcessingState.Failsafe, "TRAITEMENT : SECOURS BRUT"), (ProcessingState.Starting, "TRAITEMENT : DÉMARRAGE") })
        {
            vm.ProcessingState = state;
            vm.ProcessingDetail = "Stereo Tool ne répond plus";
            vm.IsProcessingAlert.Should().BeTrue(label);
            vm.ProcessingLabel.Should().Be(label);
            vm.IsTechnicalOk.Should().BeFalse(label + " : la puce TECHNIQUE OK disparait, la panne est ecrite");
            vm.TechnicalDetail.Should().Contain("Traitement Stereo Tool : ").And.Contain("Stereo Tool ne répond plus");
        }
    }

}
