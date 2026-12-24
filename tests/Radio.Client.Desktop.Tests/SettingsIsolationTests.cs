using Avalonia.Headless.XUnit;
using FluentAssertions;
using Microsoft.Extensions.DependencyInjection;
using Radio.Client.Core;
using Radio.Client.Desktop.Composition;
using Radio.Client.Presentation.Services;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Dossier des reglages isole (essais, tests, smoke AOT) : « --settings-dir » ou RADIO_SETTINGS_DIR ; le poste n'ecrit alors rien dans le
/// profil de l'utilisateur, client.json compris.
/// </summary>
public sealed class SettingsIsolationTests
{
    [Fact]
    public void Settings_dir_option_is_read_in_both_forms()
    {
        ClientFolders.FromArguments(new[] { "--demo", "--settings-dir", @"D:\essai" }).Should().Be(@"D:\essai");
        ClientFolders.FromArguments(new[] { @"--settings-dir=""D:\essai 2""" }).Should().Be(@"D:\essai 2");
        ClientFolders.FromArguments(new[] { "--settings-dir", "--demo" }).Should().BeNull("une option sans valeur ne prend pas l'option suivante");
        ClientFolders.FromArguments(new[] { "--demo" }).Should().BeNull();
    }

    [Fact]
    public void Tests_run_with_a_redirected_settings_dir_and_every_default_path_follows_it()
    {
        // La suite elle-meme tourne isolee (SettingsIsolation) : jamais %LocalAppData%\RadioPlayout.
        ClientFolders.IsRedirected.Should().BeTrue();
        ClientFolders.SettingsDir.Should().NotStartWith(ClientFolders.Default);
        ClientConfig.DefaultPath.Should().StartWith(ClientFolders.SettingsDir);
        Radio.Client.Presentation.Services.MediaBrowserSettings.DefaultPath.Should().StartWith(ClientFolders.SettingsDir);
        Radio.Client.Presentation.Services.CueEditorSettings.DefaultPath.Should().StartWith(ClientFolders.SettingsDir);
        Radio.Client.Presentation.Services.AircheckSettings.DefaultPath.Should().StartWith(ClientFolders.SettingsDir);
        Radio.Automation.Remote.ConsoleMapping.DefaultPath.Should().StartWith(ClientFolders.SettingsDir);
        AppHostOptions.DefaultDataDir.Should().Be(ClientFolders.SettingsDir);
    }

    [AvaloniaFact]
    public void App_host_reads_and_writes_client_json_in_its_data_dir()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N"));
        try
        {
            using var services = AppHost.Build(new AppHostOptions(dir, SoftwareAudio: true, Clock: new ManualUiClock()));
            var config = services.GetRequiredService<ClientConfig>();
            config.StoragePath.Should().Be(Path.Combine(dir, "client.json"), "client.json vit dans le dossier du poste, pas dans le profil");
            config.Save();
            File.Exists(Path.Combine(dir, "client.json")).Should().BeTrue();
        }
        finally { try { Directory.Delete(dir, recursive: true); } catch (Exception) { } }
    }
}
