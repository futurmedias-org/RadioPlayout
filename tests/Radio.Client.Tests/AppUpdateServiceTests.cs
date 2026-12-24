using System.IO;
using System.Net.Http;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Recording;
using Radio.Client.Core;
using Radio.Client.Core.Settings;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Service de mise a jour du poste (ADR-0037) sur un mecanisme bouchonne : verification au lancement, telechargement avec progression,
/// redemarrage propose seulement sur l'ecran de connexion, attente de la sortie quand une antenne est ouverte ou apres « Plus tard »,
/// hors installateur et flux en panne silencieux, adresse saisie dans Parametres.
/// </summary>
public class AppUpdateServiceTests
{
    private sealed class FakeChannel : IUpdateChannel
    {
        public bool IsInstalled { get; set; } = true;
        public string CurrentVersion { get; set; } = "0.2.0";
        public UpdateCandidate? Next { get; set; }
        public Exception? CheckError { get; set; }
        public List<string> Feeds { get; } = new();
        public int Downloads { get; private set; }
        public List<(string Version, bool Restart)> Applied { get; } = new();

        public Task<UpdateCandidate?> CheckAsync(string feedUrl, CancellationToken ct)
        {
            Feeds.Add(feedUrl);
            if (CheckError is not null) throw CheckError;
            return Task.FromResult(Next);
        }

        public async Task DownloadAsync(UpdateCandidate candidate, Action<int> progress, CancellationToken ct)
        {
            Downloads++;
            progress(43);
            await Task.Yield();
            progress(100);
        }

        public void ApplyAfterExit(UpdateCandidate candidate, bool restart) => Applied.Add((candidate.Version, restart));
    }

    private static (AppUpdateService Service, FakeChannel Channel, List<string> Log) Create(string? feed = "http://serveur:8080/updates/", Action<FakeChannel>? setup = null)
    {
        var channel = new FakeChannel();
        setup?.Invoke(channel);
        var log = new List<string>();
        var service = new AppUpdateService(channel, () => feed, log.Add, () => new DateTimeOffset(2026, 9, 24, 14, 5, 0, TimeSpan.FromHours(2)));
        return (service, channel, log);
    }

    private static UpdateCandidate Candidate(string version = "0.2.1") => new(version, "# Version " + version + "\n- Decks refaits\n- Voice tracking guide");

    [Fact]
    public async Task Startup_check_downloads_with_progress_and_offers_restart_on_the_connect_screen()
    {
        var (svc, ch, log) = Create(setup: c => c.Next = Candidate());
        var progress = new List<int>();
        svc.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(AppUpdateService.Progress)) progress.Add(svc.Progress); };

        await svc.CheckNowAsync();

        ch.Feeds.Should().Equal("http://serveur:8080/updates/");
        ch.Downloads.Should().Be(1);
        progress.Should().Contain(43).And.EndWith(100);
        svc.Stage.Should().Be(UpdateStage.Downloaded);
        svc.IsVisible.Should().BeTrue();
        svc.CanRestart.Should().BeTrue("aucune antenne ouverte, pas remise a plus tard");
        svc.Decision.Should().Be(UpdateAction.OfferRestart);
        svc.StatusLine.Should().Be("Mise à jour 0.2.0 → 0.2.1 téléchargée.");
        svc.HasReleaseNotes.Should().BeTrue();
        svc.ReleaseNotesPreview.Should().Be("Nouveautés : Version 0.2.1");
        svc.LastCheck.Should().NotBeNull();
        svc.SettingsLine.Should().Contain("Dernière vérification : 24/09 14:05").And.Contain("0.2.1 téléchargée");
        log.Should().Contain(l => l.Contains("0.2.0 → 0.2.1"));
        ch.Applied.Should().BeEmpty("rien n'est applique tant que l'operateur n'a pas choisi ou que le poste ne sort pas");
    }

    [Fact]
    public async Task Antenna_open_defers_to_exit_and_never_offers_a_restart()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        svc.SetAntennaOpen(true);

        await svc.CheckNowAsync();

        svc.IsDownloaded.Should().BeTrue("le telechargement est silencieux pendant l'antenne");
        svc.CanRestart.Should().BeFalse();
        svc.Decision.Should().Be(UpdateAction.ApplyAtExit);
        svc.StatusLine.Should().Contain("prochain lancement");
        ch.Applied.Should().BeEmpty();

        svc.OnExit();
        ch.Applied.Should().Equal(("0.2.1", false));
        svc.OnExit();
        ch.Applied.Should().HaveCount(1, "programmee une seule fois");
    }

    [Fact]
    public async Task Postponed_update_is_kept_and_applied_at_exit_without_restart()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        await svc.CheckNowAsync();
        svc.CanRestart.Should().BeTrue();

        svc.PostponeCommand.Execute(null);

        svc.Postponed.Should().BeTrue();
        svc.CanRestart.Should().BeFalse();
        svc.IsDownloaded.Should().BeTrue();
        svc.StatusLine.Should().Contain("prochain lancement");
        svc.OnExit();
        ch.Applied.Should().Equal(("0.2.1", false));
    }

    [Fact]
    public async Task Restart_now_schedules_the_update_with_a_restart_and_asks_the_application_to_exit()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        bool exitRequested = false;
        svc.ExitRequested += () => exitRequested = true;
        await svc.CheckNowAsync();

        svc.RestartNowCommand.Execute(null);

        exitRequested.Should().BeTrue();
        ch.Applied.Should().Equal(("0.2.1", true));
        svc.OnExit();
        ch.Applied.Should().HaveCount(1, "pas de seconde programmation a la sortie");
    }

    [Fact]
    public async Task Restart_is_refused_while_an_antenna_is_open()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        bool exitRequested = false;
        svc.ExitRequested += () => exitRequested = true;
        await svc.CheckNowAsync();
        svc.SetAntennaOpen(true);

        svc.RestartNowCommand.Execute(null);

        exitRequested.Should().BeFalse();
        ch.Applied.Should().BeEmpty();
    }

    [Fact]
    public async Task Not_installed_never_checks_and_says_so_in_settings_only()
    {
        var (svc, ch, _) = Create(setup: c => { c.IsInstalled = false; c.Next = Candidate(); });

        await svc.CheckNowAsync();

        ch.Feeds.Should().BeEmpty();
        svc.Decision.Should().Be(UpdateAction.ReportNotInstalled);
        svc.SettingsLine.Should().Contain("hors installateur");
        svc.CanCheck.Should().BeFalse();
        svc.IsVisible.Should().BeFalse();
        svc.OnExit();
        ch.Applied.Should().BeEmpty();
    }

    [Fact]
    public async Task No_feed_address_is_reported_in_settings_only()
    {
        var (svc, ch, _) = Create(feed: null, setup: c => c.Next = Candidate());

        await svc.CheckNowAsync();

        ch.Feeds.Should().BeEmpty();
        svc.Decision.Should().Be(UpdateAction.ReportNoFeed);
        svc.SettingsLine.Should().Contain("Aucune adresse");
        svc.IsVisible.Should().BeFalse();
    }

    [Fact]
    public async Task Feed_error_is_logged_and_shown_in_settings_but_never_on_the_connect_screen()
    {
        var (svc, ch, log) = Create(setup: c => c.CheckError = new HttpRequestException("connexion refusée"));

        await svc.CheckNowAsync();

        svc.Stage.Should().Be(UpdateStage.Failed);
        svc.Decision.Should().Be(UpdateAction.LogError);
        svc.IsVisible.Should().BeFalse("l'ecran de connexion ne montre jamais une panne du flux");
        svc.CanRestart.Should().BeFalse();
        svc.SettingsLine.Should().Contain("échec").And.Contain("connexion refusée");
        log.Should().ContainSingle(l => l.Contains("échec") && l.Contains("connexion refusée"));
        svc.CanCheck.Should().BeTrue("on peut reessayer a la main");

        ch.CheckError = null;
        await svc.CheckNowAsync();
        svc.Stage.Should().Be(UpdateStage.UpToDate);
        svc.LastError.Should().BeNull();
        svc.SettingsLine.Should().Contain("poste à jour (0.2.0)");
    }

    [Fact]
    public async Task Manual_check_uses_the_address_typed_in_settings_and_a_recheck_does_not_download_twice()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());

        await svc.CheckNowAsync("http://autre-serveur/flux/");
        ch.Feeds.Should().Equal("http://autre-serveur/flux/");
        ch.Downloads.Should().Be(1);

        await svc.CheckNowAsync();
        ch.Feeds.Should().Equal("http://autre-serveur/flux/", "http://serveur:8080/updates/");
        ch.Downloads.Should().Be(1, "meme version deja telechargee");
        svc.Stage.Should().Be(UpdateStage.Downloaded);

        ch.Next = Candidate("0.2.2");
        svc.PostponeCommand.Execute(null);
        await svc.CheckNowAsync();
        ch.Downloads.Should().Be(2, "une version plus recente est retelechargee");
        svc.AvailableVersion.Should().Be("0.2.2");
        svc.Postponed.Should().BeFalse("le report ne vaut que pour la version reportee");
        svc.OnExit();
        ch.Applied.Should().Equal(("0.2.2", false));
    }

    // ------------------------------------------------------------------ fenetre Parametres

    private sealed class EmptyCatalog : IAudioDeviceCatalog
    {
        public IReadOnlyList<AudioDeviceInfo> Outputs() => Array.Empty<AudioDeviceInfo>();
        public IReadOnlyList<AudioInputDeviceInfo> Inputs() => Array.Empty<AudioInputDeviceInfo>();
    }

    private sealed class NoOpApplier : ISettingsApplier
    {
        public bool IsAirHeld => false;
        public Task<SettingsApplyResult> ApplyAsync(ClientConfig previous, ClientConfig next, CancellationToken ct = default) => Task.FromResult(new SettingsApplyResult(true, Array.Empty<string>(), false));
        public Task<string?> TestBusAsync(BusKind bus, AudioBusConfig settings, CancellationToken ct = default) => Task.FromResult<string?>(null);
    }

    [Fact]
    public async Task Settings_window_edits_the_update_address_and_checks_on_the_typed_address()
    {
        var cfg = new ClientConfig { StoragePath = Path.Combine(Path.GetTempPath(), "radio-update-settings", Guid.NewGuid().ToString("N"), "client.json"), ServerUrl = "http://serveur:8080" };
        var (svc, ch, _) = Create(feed: cfg.EffectiveUpdateUrl, setup: c => c.Next = null);
        var vm = new SettingsViewModel(cfg, new EmptyCatalog(), new NoOpApplier(), new StubDialogService(), appVersion: "0.2.0", updates: svc);

        vm.UpdateUrl.Should().BeEmpty();
        vm.EffectiveUpdateUrlText.Should().Be("Flux utilisé : http://serveur:8080/updates/");
        vm.UpdateUrl = "http://cdn.example.org/flux";
        vm.EffectiveUpdateUrlText.Should().Be("Flux utilisé : http://cdn.example.org/flux/");
        vm.BuildDraft().UpdateUrl.Should().Be("http://cdn.example.org/flux");

        await vm.CheckUpdatesCommand.ExecuteAsync(null);
        ch.Feeds.Should().Equal("http://cdn.example.org/flux/");
        svc.SettingsLine.Should().Contain("poste à jour");

        await vm.SaveCommand.ExecuteAsync(null);
        cfg.UpdateUrl.Should().Be("http://cdn.example.org/flux");
        ClientConfig.Load(cfg.StoragePath).UpdateUrl.Should().Be("http://cdn.example.org/flux");

        vm.UpdateUrl = "";
        vm.BuildDraft().UpdateUrl.Should().BeNull("vide = deduit du serveur");
    }

    [Fact]
    public async Task Server_that_refuses_the_poste_makes_the_update_mandatory_and_the_poste_restarts_by_itself()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        int exits = 0;
        svc.ExitRequested += () => exits++;

        await svc.RequireUpdate("https://serveur:8443/updates/");

        ch.Feeds.Should().Equal("https://serveur:8443/updates/");
        ch.Applied.Should().Equal(("0.2.1", true));
        exits.Should().Be(1, "le poste ne peut plus servir tel quel : pas de bouton a attendre");
    }

    [Fact]
    public async Task Mandatory_update_never_restarts_an_open_antenna_and_waits_for_the_exit()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        int exits = 0;
        svc.ExitRequested += () => exits++;
        svc.SetAntennaOpen(true);

        await svc.RequireUpdate("https://serveur:8443/updates/");

        exits.Should().Be(0);
        ch.Applied.Should().BeEmpty();
        svc.Decision.Should().Be(UpdateAction.ApplyAtExit);
        svc.OnExit();
        ch.Applied.Should().Equal(("0.2.1", false));
    }

    [Fact]
    public async Task Mandatory_update_with_nothing_newer_on_the_server_does_not_restart()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = null);
        int exits = 0;
        svc.ExitRequested += () => exits++;

        await svc.RequireUpdate("https://serveur:8443/updates/");

        exits.Should().Be(0);
        ch.Applied.Should().BeEmpty();
        svc.Stage.Should().Be(UpdateStage.UpToDate);
    }

    [Fact]
    public async Task Mandatory_update_overrides_an_earlier_later()
    {
        var (svc, ch, _) = Create(setup: c => c.Next = Candidate());
        await svc.CheckNowAsync();
        svc.PostponeCommand.Execute(null);
        svc.Decision.Should().Be(UpdateAction.ApplyAtExit);
        int exits = 0;
        svc.ExitRequested += () => exits++;

        await svc.RequireUpdate("http://serveur:8080/updates/");

        ch.Downloads.Should().Be(1, "deja telechargee : rien a refaire");
        exits.Should().Be(1);
    }

    [Fact]
    public async Task Property_changes_go_through_the_interface_thread_when_the_view_needs_it()
    {
        var channel = new FakeChannel { Next = Candidate() };
        var posted = new List<Action>();
        var svc = new AppUpdateService(channel, () => "http://serveur:8080/updates/", notifyOn: posted.Add);
        var seen = new List<string?>();
        svc.PropertyChanged += (_, e) => seen.Add(e.PropertyName);

        await svc.CheckNowAsync();

        seen.Should().BeEmpty("rien avant le passage sur le fil d'interface");
        posted.Should().NotBeEmpty();
        foreach (var a in posted) a();
        seen.Should().Contain(nameof(AppUpdateService.Stage));
    }
}
