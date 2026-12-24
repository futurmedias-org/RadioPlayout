using System.IO;
using Radio.Audio;
using Radio.Audio.Recording;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Tests;

/// <summary>Parametres du poste pour les tests, sans materiel ni fichier du poste reel.</summary>
internal static class SettingsTestBed
{
    private sealed class EmptyCatalog : IAudioDeviceCatalog
    {
        public IReadOnlyList<AudioDeviceInfo> Outputs() => Array.Empty<AudioDeviceInfo>();
        public IReadOnlyList<AudioInputDeviceInfo> Inputs() => Array.Empty<AudioInputDeviceInfo>();
    }

    private sealed class NullApplier : ISettingsApplier
    {
        public bool IsAirHeld => false;
        public Task<SettingsApplyResult> ApplyAsync(ClientConfig previous, ClientConfig next, CancellationToken ct = default) => Task.FromResult(SettingsApplyResult.Success());
        public Task<string?> TestBusAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default) => Task.FromResult<string?>(null);
    }


    internal static SettingsViewModel Settings(ServerAdminLink? serverAdmin = null, UserDto? account = null)
    {
        var cfg = new ClientConfig { StoragePath = Path.Combine(Path.GetTempPath(), "radio-settings-tests", Guid.NewGuid().ToString("N"), "client.json"), ServerUrl = "http://serveur:8080" };
        return new SettingsViewModel(cfg, new EmptyCatalog(), new NullApplier(), new StubDialogService(), ShortcutCatalog.IsValidGesture, "0.2.0", account: account, serverAdmin: serverAdmin);
    }
}
