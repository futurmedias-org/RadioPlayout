using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Paramètres › Sorties audio, canaux d'un peripherique multicanal (matrice virtuelle, Dante, VBAN) : paires proposees d'apres les canaux du
/// peripherique, reglage relu et ecrit, retour a 1-2 sur un peripherique qui n'a pas la paire, fichier de reglages.
/// </summary>
public class ChannelSelectionTests
{
    private static readonly IReadOnlyList<DeviceOption> Devices = new[]
    {
        new DeviceOption(null, "Périphérique par défaut du système", true, 2),
        new DeviceOption("{matrix}", "VAIO3 · 8 canaux", true, 8),
        new DeviceOption("asio:Dante", "Dante Virtual Soundcard (ASIO)", true, 0),
    };

    private static BusSettingsViewModel Bus(AudioBusConfig source) => new(BusKind.Cartwall, "Cartwall", "", source, Devices, _ => Task.CompletedTask);

    [Fact]
    public void Pairs_follow_the_channels_of_the_device()
    {
        ChannelOption.For(2).Select(o => o.Label).Should().Equal("1-2");
        ChannelOption.For(8).Select(o => o.Label).Should().Equal("1-2", "2-3", "3-4", "4-5", "5-6", "6-7", "7-8");
        ChannelOption.For(0).Should().HaveCount(63, "pilote ASIO non ouvert : jusqu'a 64 canaux, verifies a l'ouverture").And.Contain(o => o.Label == "63-64");
    }

    [Fact]
    public void A_saved_pair_is_shown_then_written_back()
    {
        var vm = Bus(new AudioBusConfig { DeviceId = "{matrix}", ChannelOffset = 2 });
        vm.SelectedChannelOption!.Label.Should().Be("3-4");
        vm.SelectedChannelOption = vm.ChannelOptions.Single(o => o.Label == "7-8");
        vm.ToConfig().ChannelOffset.Should().Be(6);
        vm.ToConfig().DeviceId.Should().Be("{matrix}");
    }

    [Fact]
    public void A_device_without_the_pair_falls_back_to_one_and_two()
    {
        var vm = Bus(new AudioBusConfig { DeviceId = "{matrix}", ChannelOffset = 4 });
        vm.Device = Devices[0];
        vm.ChannelOptions.Select(o => o.Label).Should().Equal("1-2");
        vm.ToConfig().ChannelOffset.Should().Be(0);
        vm.Device = Devices[2];
        vm.ChannelOptions.Should().HaveCount(63);
    }

    [Fact]
    public void A_pair_out_of_the_device_is_kept_and_said()
    {
        var vm = Bus(new AudioBusConfig { DeviceId = null, ChannelOffset = 4 });
        vm.SelectedChannelOption!.Label.Should().Be("5-6 (hors du périphérique)");
        vm.ToConfig().ChannelOffset.Should().Be(4, "un reglage ne se perd pas a la relecture");
    }

    [Fact]
    public void The_pair_is_part_of_the_bus_settings_and_of_the_file()
    {
        var a = new AudioBusConfig { DeviceId = "{matrix}", ChannelOffset = 2 };
        a.Clone().ChannelOffset.Should().Be(2);
        a.SameAs(new AudioBusConfig { DeviceId = "{matrix}" }).Should().BeFalse("changer de canaux rouvre la sortie");
        var cfg = new ClientConfig();
        cfg.Migrate();
        cfg.Air.ChannelOffset = 6;
        cfg.Cartwall.ChannelOffset = 2;
        var read = ClientConfig.Parse(cfg.ToJson());
        read.Air.ChannelOffset.Should().Be(6);
        read.Cartwall.ChannelOffset.Should().Be(2);
        read.Pfl.ChannelOffset.Should().Be(0);
    }
}
