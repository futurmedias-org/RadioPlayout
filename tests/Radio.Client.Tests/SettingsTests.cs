using System.IO;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Recording;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Configuration du poste v2 (migration, validation) et fenetre Parametres (brouillon, application, raccourcis).</summary>
public class SettingsTests
{
    private sealed class FakeCatalog : IAudioDeviceCatalog
    {
        public IReadOnlyList<AudioDeviceInfo> Outputs() => new[]
        {
            new AudioDeviceInfo("{wasapi-1}", "Haut-parleurs (Realtek)", AudioApi.WasapiShared, true),
            new AudioDeviceInfo("{wasapi-1}", "Haut-parleurs (Realtek)", AudioApi.WasapiExclusive, true),
            new AudioDeviceInfo("{wasapi-2}", "Casque USB", AudioApi.WasapiShared, false),
            new AudioDeviceInfo("asio:Focusrite USB", "Focusrite USB", AudioApi.Asio, false),
        };
        public IReadOnlyList<AudioInputDeviceInfo> Inputs() => new[] { new AudioInputDeviceInfo("{mic-1}", "Micro USB", AudioApi.WasapiShared, true, 1, 48000) };
    }

    private sealed class RecordingApplier : ISettingsApplier
    {
        public bool IsAirHeld { get; set; }
        public List<(ClientConfig Previous, ClientConfig Next)> Applied { get; } = new();
        public List<(BusKind, AudioBusConfig)> Tested { get; } = new();
        public bool RestartRequired;
        public Task<SettingsApplyResult> ApplyAsync(ClientConfig previous, ClientConfig next, CancellationToken ct = default)
        {
            Applied.Add((previous.Clone(), next.Clone()));
            return Task.FromResult(new SettingsApplyResult(true, new[] { "PFL : sortie rouverte" }, RestartRequired));
        }
        public Task<string?> TestBusAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default) { Tested.Add((bus, settings)); return Task.FromResult<string?>(null); }
    }

    private static string TempPath() => Path.Combine(Path.GetTempPath(), "radio-settings-tests", Guid.NewGuid().ToString("N"), "client.json");

    private static (SettingsViewModel vm, ClientConfig cfg, RecordingApplier applier) Create(Action<ClientConfig>? setup = null, bool airHeld = false)
    {
        var cfg = new ClientConfig { StoragePath = TempPath(), ServerUrl = "http://serveur:8080" };
        setup?.Invoke(cfg);
        var applier = new RecordingApplier { IsAirHeld = airHeld };
        var vm = new SettingsViewModel(cfg, new FakeCatalog(), applier, new StubDialogService { Answer = true }, ShortcutCatalog.IsValidGesture, "0.1.0");
        return (vm, cfg, applier);
    }

    // ------------------------------------------------------------------ configuration

    [Fact]
    public void A_version_1_file_is_migrated_and_legacy_fields_are_not_written_back()
    {
        const string v1 = """{"serverUrl":"http://s:8080","lastUser":"julie","audioDeviceId":"{wasapi-2}","audioApi":"WasapiExclusive","cacheBytes":2147483648}""";
        var cfg = ClientConfig.Parse(v1);
        cfg.ConfigVersion.Should().Be(2);
        cfg.Pfl.DeviceId.Should().Be("{wasapi-2}");
        cfg.Pfl.Api.Should().Be("WasapiExclusive");
        cfg.Cartwall.DeviceId.Should().Be("{wasapi-2}");
        cfg.Air.DeviceId.Should().BeNull("l'antenne reste sur le peripherique par defaut");
        cfg.AudioDeviceId.Should().BeNull();
        string json = cfg.ToJson();
        json.Should().NotContain("audioDeviceId").And.NotContain("audioApi").And.Contain("\"configVersion\": 2");
        ClientConfig.Parse(json).Pfl.Api.Should().Be("WasapiExclusive", "la relecture d'un v2 est stable");
    }

    [Fact]
    public void Validation_reports_each_problem_in_french()
    {
        var cfg = new ClientConfig { ServerUrl = "serveur:8080", Pfl = new AudioBusConfig { LatencyMs = 2 }, Air = new AudioBusConfig { DeviceId = "asio:X", Api = "WasapiShared" }, ServerPathPrefix = "/srv", CacheBytes = 10 };
        cfg.VoiceTracking.CompressorRatio = 50;
        var errors = cfg.Validate();
        errors.Should().Contain(e => e.Contains("Adresse du serveur"));
        errors.Should().Contain(e => e.Contains("Latence PFL"));
        errors.Should().Contain(e => e.Contains("ASIO"));
        errors.Should().Contain(e => e.Contains("Correspondance de chemins"));
        errors.Should().Contain(e => e.Contains("Cache local"));
        errors.Should().Contain(e => e.Contains("ratio"));
        new ClientConfig().Validate().Should().BeEmpty("les valeurs par defaut sont valides");
    }

    [Fact]
    public void Trusted_servers_round_trip_in_json_are_validated_and_can_be_forgotten()
    {
        string lower = string.Join(":", Enumerable.Range(0, 32).Select(i => (i * 7 % 256).ToString("x2")));
        string canonical = lower.ToUpperInvariant();
        var when = new DateTime(2026, 9, 25, 12, 0, 0, DateTimeKind.Utc);
        var cfg = new ClientConfig { ServerUrl = "https://serveur:8443" };
        cfg.Trust("Serveur", 8443, lower, when);
        cfg.IsServerEncrypted.Should().BeTrue();
        cfg.TrustedServerForCurrentUrl.Should().NotBeNull();

        string json = cfg.ToJson();
        json.Should().Contain("\"trustedServers\"").And.Contain("\"fingerprintSha256\"").And.Contain(canonical);
        var back = ClientConfig.Parse(json);
        var entry = back.TrustedServers.Should().ContainSingle().Subject;
        entry.Host.Should().Be("serveur");
        entry.Port.Should().Be(8443);
        entry.FingerprintSha256.Should().Be(canonical, "empreinte canonique, majuscules avec « : »");
        entry.FirstSeenUtc.Should().Be(when);
        back.FindTrustedServer("SERVEUR", 8443).Should().NotBeNull("hote insensible a la casse");
        back.FindTrustedServer("serveur", 8080).Should().BeNull("port different = autre serveur");
        back.Validate().Should().NotContain(e => e.Contains("Certificat"));

        back.ForgetTrustedServer("serveur", 8443).Should().BeTrue();
        back.ForgetTrustedServer("serveur", 8443).Should().BeFalse();
        back.TrustedServers.Should().BeEmpty();
        back.TrustedServerForCurrentUrl.Should().BeNull();

        ClientConfig.Parse("""{"serverUrl":"http://s:8080"}""").TrustedServers.Should().BeEmpty("un fichier anterieur n'a pas la liste");
        ClientConfig.IsFingerprint(canonical).Should().BeTrue();
        ClientConfig.IsFingerprint(lower).Should().BeFalse();
        ClientConfig.NormalizeFingerprint(lower.Replace(":", "")).Should().Be(canonical);
        var bad = new ClientConfig { TrustedServers = { new TrustedServerConfig { Host = "serveur", Port = 8443, FingerprintSha256 = "ZZ" } } };
        bad.Validate().Should().Contain(e => e.Contains("Certificat épinglé pour « serveur:8443 »"));
        var noHost = new ClientConfig { TrustedServers = { new TrustedServerConfig { Host = "", Port = 0, FingerprintSha256 = canonical } } };
        noHost.Validate().Should().Contain(e => e.Contains("hôte et port"));
    }

    [Fact]
    public void Settings_shows_the_pinned_certificate_and_forgets_it_immediately()
    {
        string fp = string.Join(":", Enumerable.Range(0, 32).Select(i => (255 - i).ToString("X2")));
        var when = new DateTime(2026, 9, 25, 8, 15, 0, DateTimeKind.Utc);
        var (vm, cfg, _) = Create(c => { c.ServerUrl = "https://serveur:8443"; c.Trust("serveur", 8443, fp, when); });
        vm.HasTrustedFingerprint.Should().BeTrue();
        vm.ServerCertificateText.Should().Be($"Certificat du serveur : empreinte SHA-256 {fp}, auto-signé, enregistré le {when.ToLocalTime():dd/MM/yyyy HH:mm}.");
        vm.EffectiveUpdateUrlText.Should().Be("Flux utilisé : https://serveur:8443/updates/");

        vm.ServerUrl = "http://serveur:8080";
        vm.HasTrustedFingerprint.Should().BeFalse();
        vm.ServerCertificateText.Should().StartWith("Connexion non chiffrée (http)");
        vm.ForgetFingerprintCommand.Execute(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("n'est pas en https");
        cfg.TrustedServers.Should().HaveCount(1, "rien n'a ete oublie");

        vm.ServerUrl = "https://serveur:8443";
        vm.ForgetFingerprintCommand.Execute(null);
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Status.Should().Be("Empreinte oubliée : le prochain contact avec serveur:8443 enregistrera le certificat présenté.");
        cfg.TrustedServers.Should().BeEmpty();
        File.Exists(cfg.StoragePath).Should().BeTrue("ecrit tout de suite, sans ENREGISTRER");
        ClientConfig.Load(cfg.StoragePath).TrustedServers.Should().BeEmpty();
        vm.HasTrustedFingerprint.Should().BeFalse();
        vm.ServerCertificateText.Should().StartWith("Certificat du serveur : aucune empreinte enregistrée");
        vm.ForgetFingerprintCommand.Execute(null);
        vm.Status.Should().Be("Aucune empreinte enregistrée pour serveur:8443.");
    }

    [Fact]
    public void Voice_tracking_config_maps_to_processor_settings()
    {
        var vt = new VoiceTrackingConfig { GateThresholdDbfs = -50, CompressorRatio = 2.5, LimiterEnabled = false };
        var p = vt.ToProcessorSettings();
        p.GateThresholdDbfs.Should().Be(-50);
        p.CompressorRatio.Should().Be(2.5);
        p.LimiterEnabled.Should().BeFalse();
        p.HighPassHz.Should().Be(80);
    }

    // ------------------------------------------------------------------ fenetre

    [Fact]
    public void Devices_are_listed_once_with_a_default_entry_and_missing_ones_are_flagged()
    {
        var (vm, _, _) = Create(c => c.Pfl.DeviceId = "{disparu-1234567890}");
        vm.OutputDevices[0].Id.Should().BeNull();
        vm.OutputDevices.Count(d => d.Id == "{wasapi-1}").Should().Be(1, "WASAPI partage et exclusif sont le meme peripherique");
        vm.OutputDevices.Should().Contain(d => d.Id == "asio:Focusrite USB" && d.Name.Contains("ASIO"));
        var missing = vm.OutputDevices.Single(d => d.Id == "{disparu-1234567890}");
        missing.Present.Should().BeFalse();
        missing.Label.Should().EndWith("(absent)");
        vm.Buses.Single(b => b.Kind == BusKind.Pfl).Device.Should().BeSameAs(missing, "le reglage actuel reste visible meme si le peripherique manque");
        vm.InputDevices.Should().HaveCount(2);
    }

    [WasapiFact]
    public void Choosing_an_asio_driver_switches_the_api_and_back()
    {
        var (vm, _, _) = Create();
        var pfl = vm.Buses.Single(b => b.Kind == BusKind.Pfl);
        pfl.Device = vm.OutputDevices.Single(d => d.Id == "asio:Focusrite USB");
        pfl.Api.Should().Be(AudioApi.Asio);
        pfl.Device = vm.OutputDevices.Single(d => d.Id == "{wasapi-2}");
        pfl.Api.Should().Be(AudioApi.WasapiShared);
    }

    [Fact]
    public async Task Save_validates_applies_persists_and_closes()
    {
        var (vm, cfg, applier) = Create();
        vm.Buses.Single(b => b.Kind == BusKind.Pfl).Device = vm.OutputDevices.Single(d => d.Id == "{wasapi-2}");
        vm.Buses.Single(b => b.Kind == BusKind.Pfl).LatencyMs = 30;
        vm.CacheMb = 512;
        vm.Shortcuts.Single(s => s.Definition.Key == "PlayNext").Gesture = "Ctrl+Space";
        bool saved = false;
        vm.Saved += () => saved = true;

        await vm.SaveCommand.ExecuteAsync(null);

        vm.HasError.Should().BeFalse(vm.Status);
        saved.Should().BeTrue();
        applier.Applied.Should().ContainSingle();
        applier.Applied[0].Next.Pfl.DeviceId.Should().Be("{wasapi-2}");
        applier.Applied[0].Next.Pfl.LatencyMs.Should().Be(30);
        applier.Applied[0].Previous.Pfl.DeviceId.Should().BeNull();
        cfg.Pfl.DeviceId.Should().Be("{wasapi-2}");
        cfg.CacheBytes.Should().Be(512L * 1024 * 1024);
        cfg.Shortcuts.Should().ContainKey("PlayNext").WhoseValue.Should().Be("Ctrl+Space");
        cfg.Shortcuts.Should().NotContainKey("Fade", "les valeurs par defaut ne sont pas ecrites");
        File.Exists(cfg.StoragePath).Should().BeTrue();
        ClientConfig.Load(cfg.StoragePath).Pfl.LatencyMs.Should().Be(30);
        vm.Status.Should().Contain("PFL : sortie rouverte");
    }

    [Fact]
    public async Task Invalid_draft_is_refused_before_anything_is_applied_or_written()
    {
        var (vm, cfg, applier) = Create();
        vm.Buses.Single(b => b.Kind == BusKind.Cartwall).LatencyMs = 1000;
        vm.Shortcuts.Single(s => s.Definition.Key == "Fade").Gesture = "Ctrl+Return"; // doublon avec ON
        vm.Shortcuts.Single(s => s.Definition.Key == "Stop").Gesture = "N'importe quoi";
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("Latence cartwall").And.Contain("partagent").And.Contain("illisible");
        applier.Applied.Should().BeEmpty();
        File.Exists(cfg.StoragePath).Should().BeFalse();
    }

    [Fact]
    public async Task Air_output_cannot_change_while_this_desk_holds_the_air()
    {
        var (vm, _, applier) = Create(airHeld: true);
        vm.IsAirLocked.Should().BeTrue();
        vm.Buses.Single(b => b.Kind == BusKind.Air).IsLocked.Should().BeTrue();
        vm.Buses.Single(b => b.Kind == BusKind.Air).Device = vm.OutputDevices.Single(d => d.Id == "{wasapi-2}");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("tient l'antenne");
        applier.Applied.Should().BeEmpty();
    }

    [Fact]
    public async Task Restart_required_keeps_the_window_open_and_says_so()
    {
        var (vm, _, applier) = Create();
        applier.RestartRequired = true;
        vm.Buses.Single(b => b.Kind == BusKind.Cartwall).Device = vm.OutputDevices.Single(d => d.Id == "{wasapi-2}");
        bool saved = false;
        vm.Saved += () => saved = true;
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse();
        saved.Should().BeFalse();
        vm.Status.Should().Contain("prochain lancement");
    }

    [Fact]
    public async Task Bus_test_goes_through_the_applier_with_the_on_screen_settings()
    {
        var (vm, _, applier) = Create();
        var pfl = vm.Buses.Single(b => b.Kind == BusKind.Pfl);
        pfl.LatencyMs = 40;
        await pfl.TestCommand.ExecuteAsync(null);
        applier.Tested.Should().ContainSingle().Which.Item2.LatencyMs.Should().Be(40);
        pfl.TestStatus.Should().StartWith("OK");
    }

    [Fact]
    public void Shortcuts_export_and_import_round_trip_and_reset()
    {
        var (vm, _, _) = Create();
        vm.Shortcuts.Single(s => s.Definition.Key == "Recycle").Gesture = "Ctrl+Shift+R";
        string json = vm.ExportShortcutsJson();
        vm.ResetShortcutsCommand.Execute(null);
        vm.Shortcuts.Single(s => s.Definition.Key == "Recycle").IsDefault.Should().BeTrue();
        vm.ImportShortcutsJson(json).Should().Be(ShortcutCatalog.All.Count);
        vm.Shortcuts.Single(s => s.Definition.Key == "Recycle").Gesture.Should().Be("Ctrl+Shift+R");
    }

    // ------------------------------------------------------------------ catalogue de raccourcis

    [Fact]
    public void Shortcut_catalog_resolves_overrides_validates_gestures_and_detects_conflicts()
    {
        var resolved = ShortcutCatalog.Resolve(new Dictionary<string, string> { ["PlayNext"] = "Ctrl+Space", ["Inconnu"] = "F5", ["Fade"] = " " });
        resolved["PlayNext"].Should().Be("Ctrl+Space");
        resolved["Fade"].Should().Be("F10", "un geste vide garde le defaut");
        resolved.Should().NotContainKey("Inconnu");
        ShortcutCatalog.IsValidGesture("Ctrl+Return").Should().BeTrue();
        ShortcutCatalog.IsValidGesture("F10").Should().BeTrue();
        ShortcutCatalog.IsValidGesture("Bidule").Should().BeFalse();
        ShortcutCatalog.IsValidGesture("").Should().BeFalse();
        ShortcutCatalog.Display("Ctrl+Return").Should().Be("Ctrl+Entrée");
        ShortcutCatalog.Display("Space").Should().Be("Espace");
        var conflicts = ShortcutCatalog.Conflicts(ShortcutCatalog.Resolve(new Dictionary<string, string> { ["Fade"] = "ctrl+return" }));
        conflicts.Should().ContainSingle().Which.Should().Contain("ON").And.Contain("FADE");
        ShortcutCatalog.Conflicts(ShortcutCatalog.Resolve(null)).Should().BeEmpty("les defauts ne se chevauchent pas");
    }

    // ------------------------------------------------------------------ carte son par player (ADR-0023)

    [Fact]
    public async Task Player_B_follows_player_A_by_default_and_can_get_its_own_output()
    {
        var (vm, cfg, applier) = Create();
        var b = vm.Buses.Single(x => x.Kind == BusKind.AirB);
        b.Device.Should().BeSameAs(SettingsViewModel.SameAsPlayerA, "sans carte dediee, le player B sort avec le player A");
        b.Devices[0].Should().BeSameAs(SettingsViewModel.SameAsPlayerA);
        b.Devices.Should().HaveCount(vm.OutputDevices.Count + 1);

        b.Device = vm.OutputDevices.Single(d => d.Id == "{wasapi-2}");
        b.LatencyMs = 15;
        await vm.SaveCommand.ExecuteAsync(null);
        applier.Applied.Should().ContainSingle();
        applier.Applied[0].Next.AirB.Should().NotBeNull();
        applier.Applied[0].Next.AirB!.DeviceId.Should().Be("{wasapi-2}");
        applier.Applied[0].Next.AirB!.LatencyMs.Should().Be(15);
        applier.Applied[0].Previous.AirB.Should().BeNull();
        var saved = ClientConfig.Load(cfg.StoragePath);
        saved.AirB!.DeviceId.Should().Be("{wasapi-2}");

        var (vm2, _, applier2) = Create(c => c.AirB = new AudioBusConfig { DeviceId = "{wasapi-2}", LatencyMs = 15 });
        vm2.Buses.Single(x => x.Kind == BusKind.AirB).Device.Id.Should().Be("{wasapi-2}", "la carte dediee est relue");
        vm2.Buses.Single(x => x.Kind == BusKind.AirB).Device = SettingsViewModel.SameAsPlayerA;
        await vm2.SaveCommand.ExecuteAsync(null);
        applier2.Applied[0].Next.AirB.Should().BeNull("« comme le player A » = plus de bus dedie");
    }

    // ------------------------------------------------------------------ refonte 2026-10 (lot E) : Poste / Station, vocabulaire, raccourcis

    [Fact]
    public void Navigation_splits_this_desk_from_the_station_and_about_leads_to_diagnostic()
    {
        var (vm, _, _) = Create();
        vm.SectionItems.Select(s => s.Label).Should().Equal("Serveur", "Audio", "Fichiers", "Voice tracking", "Raccourcis", "Console", "Diagnostic", "Comptes", "Administration");
        vm.SectionItems.Where(s => s.Space == SettingsViewModel.PosteSpace).Should().HaveCount(7);
        vm.SectionItems.Where(s => s.Space == SettingsViewModel.StationSpace).Select(s => s.Section).Should().Equal(SettingsSection.Accounts, SettingsSection.ServerAdmin);
        vm.SectionTitle.Should().Be("Serveur");
        vm.SectionSubtitle.Should().StartWith("Ce poste");
        vm.SelectedSection = SettingsSection.About;
        vm.SelectedSection.Should().Be(SettingsSection.Logging, "journal et version forment la section Diagnostic");
        vm.SectionTitle.Should().Be("Diagnostic");
        vm.SelectedSection = SettingsSection.Accounts;
        vm.IsStationSection.Should().BeTrue();
        vm.DismissText.Should().Be("Fermer");
        vm.SectionSubtitle.Should().StartWith("La station");
        vm.SectionBadge.Should().BeEmpty("les comptes se reglent dans l'administration web : la section y renvoie, sans mot de role");
        vm.FooterStatus.Should().StartWith("Les comptes s'enregistrent sur le serveur");
        vm.SelectedSection = SettingsSection.Audio;
        vm.DismissText.Should().Be("Annuler");
        foreach (var text in vm.SectionItems.Select(s => s.Label + " " + s.Hint).Append(vm.SectionSubtitle))
            Wording.FindBanned(text).Should().BeEmpty(text);
    }

    [WasapiFact]
    public void Audio_drivers_and_log_levels_are_written_in_french()
    {
        var (vm, _, _) = Create();
        BusSettingsViewModel.ApiOptions.Select(o => o.Label).Should().Equal("WASAPI partagé", "WASAPI exclusif", "ASIO");
        var pfl = vm.Buses.Single(b => b.Kind == BusKind.Pfl);
        pfl.SelectedApiOption.Label.Should().Be("WASAPI partagé");
        pfl.SelectedApiOption = BusSettingsViewModel.ApiOptions[1];
        pfl.Api.Should().Be(AudioApi.WasapiExclusive);
        pfl.ToConfig().Api.Should().Be("WasapiExclusive", "le fichier garde la valeur du code ; l'ecran ne l'ecrit jamais");
        vm.SelectedLogLevel.Label.Should().StartWith("Normal");
        vm.SelectedLogLevel = vm.LogLevelOptions.Single(o => o.Value == "Debug");
        vm.LogLevel.Should().Be("Debug");
        vm.Buses.Select(b => b.Label).Should().OnlyContain(l => l.Length > 0 && l != l.ToUpperInvariant(), "casse de phrase (regle T12)");
    }

    [Fact]
    public void Audio_drivers_follow_the_system_and_the_settings_value_is_read_for_it()
    {
        BusSettingsViewModel.ApiOptionsFor(macOS: false).Select(o => o.Label).Should().Equal("WASAPI partagé", "WASAPI exclusif", "ASIO");
        BusSettingsViewModel.ApiOptionsFor(macOS: true).Select(o => o.Label).Should().Equal(new[] { "Core Audio" }, "sous macOS, Core Audio seul");

        // macOS : toute valeur, l'ancien defaut « WasapiShared » compris, ouvre Core Audio.
        foreach (var value in new[] { "WasapiShared", "WasapiExclusive", "Asio", "CoreAudio", "Null", null })
            AudioApiPolicy.Resolve(value, macOS: true).Should().Be(AudioApi.CoreAudio, value ?? "(absent)");
        // Windows : la valeur telle quelle, « CoreAudio » (reglages venus d'un Mac) ou inconnue = WASAPI partage.
        AudioApiPolicy.Resolve("WasapiExclusive", macOS: false).Should().Be(AudioApi.WasapiExclusive);
        AudioApiPolicy.Resolve("asio", macOS: false).Should().Be(AudioApi.Asio);
        foreach (var value in new[] { "CoreAudio", "Null", "7", "Bidule", null })
            AudioApiPolicy.Resolve(value, macOS: false).Should().Be(AudioApi.WasapiShared, value ?? "(absent)");
        AudioApiPolicy.DefaultFor(macOS: true).Should().Be(AudioApi.CoreAudio);
        AudioApiPolicy.DefaultFor(macOS: false).Should().Be(AudioApi.WasapiShared);

        new ClientConfig { Pfl = new AudioBusConfig { Api = "CoreAudio" } }.Validate().Should().BeEmpty("Core Audio est une API valide");
        new ClientConfig { Pfl = new AudioBusConfig { Api = "7" } }.Validate().Should().ContainSingle(e => e.Contains("API audio PFL inconnue"));
        new ClientConfig().Pfl.Api.Should().Be("WasapiShared", "le defaut du fichier ne change pas : macOS le lit comme Core Audio");
    }

    [Fact]
    public void Cancel_asks_only_when_something_would_be_lost_and_escape_leaves_the_open_form_first()
    {
        var cfg = new ClientConfig { StoragePath = TempPath(), ServerUrl = "http://serveur:8080" };
        var dialogs = new StubDialogService { Answer = false };
        var vm = new SettingsViewModel(cfg, new FakeCatalog(), new RecordingApplier(), dialogs, ShortcutCatalog.IsValidGesture, "0.1.0");
        int cancelled = 0;
        vm.Cancelled += () => cancelled++;
        vm.IsDirty.Should().BeFalse("rien n'a change a l'ouverture");
        vm.CancelCommand.Execute(null);
        cancelled.Should().Be(1);
        dialogs.Confirmations.Should().BeEmpty("rien a perdre : pas de question");

        vm.CacheMb = 999;
        vm.IsDirty.Should().BeTrue();
        vm.EscapeCommand.Execute(null);
        cancelled.Should().Be(1, "l'operateur a choisi de continuer l'edition");
        var asked = dialogs.Confirmations.Should().ContainSingle().Subject;
        asked.Question.Should().Be("Abandonner les modifications de ce poste ?");
        asked.Verb.Should().Be("Abandonner les modifications");
        asked.Severity.Should().Be(ConfirmSeverity.Destructive);
        asked.SafeChoice.Should().Be("Continuer l'édition");
        dialogs.Answer = true;
        vm.CancelCommand.Execute(null);
        cancelled.Should().Be(2);
    }

    [Fact]
    public async Task Saving_makes_the_draft_clean_again_and_ctrl_s_saves_this_desk()
    {
        var (vm, _, applier) = Create();
        vm.CacheMb = 512;
        vm.IsDirty.Should().BeTrue();
        bool saved = false;
        vm.Saved += () => saved = true;
        await vm.SaveShortcutCommand.ExecuteAsync(null);
        saved.Should().BeTrue();
        applier.Applied.Should().ContainSingle();
        vm.IsDirty.Should().BeFalse("le brouillon enregistre devient la reference");
    }

    [Fact]
    public void Shortcut_rows_show_french_gestures_groups_and_conflicts()
    {
        var (vm, _, _) = Create();
        vm.ShortcutGroups.Select(g => g.Title).Should().Equal("Antenne", "Modes", "Ligne de la playlist", "Fenêtres et outils");
        vm.ShortcutGroups.Sum(g => g.Rows.Count).Should().Be(ShortcutCatalog.All.Count);
        var auto = vm.Shortcuts.Single(s => s.Definition.Key == "ModeAuto");
        auto.Display.Should().Be("Ctrl+1");
        auto.IsDefault.Should().BeTrue();
        auto.Gesture = "Ctrl+1"; // forme ecrite par la capture (KeyGestureConverter) : le meme geste que « Ctrl+D1 »
        auto.IsDefault.Should().BeTrue("la capture ne cree pas de surcharge pour le geste par defaut");

        var recycle = vm.Shortcuts.Single(s => s.Definition.Key == "Recycle");
        recycle.Gesture = "Ctrl+Return";
        recycle.IsBlocking.Should().BeTrue();
        recycle.Conflict.Should().Be("Même touche que « ON (jouer maintenant) » : choisissez-en une autre");
        vm.ShortcutConflictCount.Should().Be(2, "les deux lignes en double le disent");

        recycle.Gesture = "Ctrl+S";
        recycle.IsBlocking.Should().BeFalse();
        recycle.Conflict.Should().StartWith("Ailleurs dans le poste, Ctrl+S veut dire : Enregistrer", "avertissement : la touche a un autre sens (regle T6)");
        recycle.DefaultText.Should().Be("par défaut : Ctrl+R");
        recycle.RestoreDefaultCommand.Execute(null);
        recycle.Conflict.Should().BeEmpty();
        recycle.DefaultText.Should().BeEmpty();
        vm.ShortcutConflictCount.Should().Be(0);
    }
}
