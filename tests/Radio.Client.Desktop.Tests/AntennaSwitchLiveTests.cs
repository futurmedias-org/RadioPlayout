using Avalonia.Headless.XUnit;
using Avalonia.Threading;
using FluentAssertions;
using Microsoft.Extensions.DependencyInjection;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Composition;
using Radio.Client.Presentation.Abstractions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Changer d'antenne contre un vrai radio-server, par la vraie racine de composition du poste (<see cref="AppHost"/>, <see cref="StationLauncher"/>, audio logiciel) : connexion, passage d'une
/// station a l'autre, prise et rendu de l'antenne plusieurs fois de suite, le serveur disant a chaque fois qui la tient. Jamais un serveur d'antenne : ignore sans RADIO_LIVE_SERVER.
/// <code>
/// radio-server migrate ; radio-server station add RADIO "Radio" ; radio-server station add ROCK "Radio Rock"
/// radio-server user add julie --role host --password "…" ; radio-server run --all --api-port 18091 --api-bind 127.0.0.1
/// RADIO_LIVE_SERVER=http://127.0.0.1:18091 RADIO_LIVE_HOST=julie RADIO_LIVE_HOST_PASSWORD=… RADIO_LIVE_STATION=RADIO RADIO_LIVE_OTHER_STATION=ROCK
/// </code>
/// </summary>
public sealed class AntennaSwitchLiveTests
{
    private static string Other => Environment.GetEnvironmentVariable("RADIO_LIVE_OTHER_STATION") is { Length: > 0 } v ? v : "ROCK";

    private sealed class Rig : IAsyncDisposable
    {
        private readonly string _dir;
        private readonly ManualUiClock _clock = new();
        private DateTime _now = DateTime.Now;
        public ServiceProvider Services { get; }
        public RootViewModel Root { get; }
        public ApiClient Watcher { get; }

        public Rig()
        {
            _dir = Path.Combine(Path.GetTempPath(), "radio-switch-" + Guid.NewGuid().ToString("N"));
            Directory.CreateDirectory(_dir);
            var config = new ClientConfig { StoragePath = Path.Combine(_dir, "client.json"), ClientName = "ESSAI", ServerUrl = LiveServer.Url! };
            Services = AppHost.Build(new AppHostOptions(_dir, SoftwareAudio: true, Clock: _clock, Config: config));
            Root = Services.GetRequiredService<RootViewModel>();
            Root.AirReleaseFade = TimeSpan.FromMilliseconds(100);
            Watcher = new ApiClient(new Uri(LiveServer.Url!), TimeSpan.FromSeconds(30));
        }

        public void Spin(int frames = 1)
        {
            for (int i = 0; i < frames; i++)
            {
                _now = _now.AddMilliseconds(40);
                _clock.Advance(TimeSpan.FromMilliseconds(40), _now);
                Dispatcher.UIThread.RunJobs();
            }
        }

        /// <summary>Attend en temps reel (reponses du serveur) en faisant tourner l'interface et en repondant aux confirmations.</summary>
        public void Until(Func<bool> done, string what, double seconds = 25)
        {
            var end = DateTime.UtcNow.AddSeconds(seconds);
            while (!done())
            {
                if (DateTime.UtcNow > end) throw new TimeoutException($"Rien apres {seconds} s : {what}");
                Spin();
                if (Services.GetRequiredService<DialogHostViewModel>().Current is { } dialog && dialog.IsConfirm) dialog.ConfirmCommand.Execute(null);
                Thread.Sleep(10);
            }
        }

        public void Finish(Task task, string what) => Until(() => task.IsCompleted, what);

        public AirLockDto Lock(string code)
        {
            var read = Watcher.GetAsync<StationStateDto>($"/api/stations/{code}/state");
            Until(() => read.IsCompleted, "etat de " + code);
            return read.Result.Lock;
        }

        public string LogText => File.Exists(Path.Combine(_dir, "ui-errors.log")) ? File.ReadAllText(Path.Combine(_dir, "ui-errors.log")) : "";

        public async ValueTask DisposeAsync()
        {
            if (Root.Shell is { } shell)
            {
                if (shell.Session.HoldsAir() && shell.Session.ReleaseAir is { } release) await release();
                await shell.Session.DisposeAsync();
            }
            await Services.DisposeAsync();
            Watcher.Dispose();
            try { Directory.Delete(_dir, true); } catch (Exception) { }
        }
    }

    [AvaloniaFact]
    public async Task Stations_and_modes_change_many_times_and_the_server_always_knows_who_holds_the_air()
    {
        if (LiveServer.Url is null) return;
        await using var rig = new Rig();
        var connect = rig.Root.Connect;
        connect.ServerUrl = LiveServer.Url;
        connect.Username = LiveServer.Host;
        connect.Password = LiveServer.HostPassword;
        rig.Finish(connect.LoginCommand.ExecuteAsync(null), "connexion");
        connect.HasError.Should().BeFalse(connect.Status);
        var watcherLogin = rig.Watcher.LoginAsync(LiveServer.Host, LiveServer.HostPassword, "essai-observation");
        rig.Until(() => watcherLogin.IsCompleted, "connexion de l'observateur");

        connect.SelectedStation = connect.Stations.Single(s => s.Code == LiveServer.Station);
        connect.ConnectCommand.Execute(null);
        rig.Until(() => rig.Root.Shell is not null, "ouverture de l'antenne");
        rig.Root.Shell!.Session.StationCode.Should().Be(LiveServer.Station);
        rig.Root.Shell.Antenna!.HasChoice.Should().BeTrue();

        // Une station puis l'autre, sept fois : chaque ouverture repart d'un client neuf et l'ancienne session est liberee.
        var first = rig.Root.Shell;
        for (int i = 0; i < 7; i++)
        {
            string target = i % 2 == 0 ? Other : LiveServer.Station;
            var before = rig.Root.Shell!;
            var station = connect.Stations.Single(s => s.Code == target);
            rig.Finish(before.Antenna!.OpenAsync(station), "passage sur " + target);
            rig.Root.Shell.Should().NotBeSameAs(before);
            rig.Root.Shell!.Session.StationCode.Should().Be(target);
            rig.Root.Shell.Session.HoldsAir().Should().BeFalse("changer de station ne prend jamais l'antenne");
            rig.Lock(target).HolderKind.Should().Be(LockHolderKind.Server, "le serveur garde l'antenne de " + target);
            rig.Spin(5);
        }
        rig.Root.Shell.Should().NotBeSameAs(first);
        rig.Root.Shell!.Session.StationCode.Should().Be(Other);

        // Prendre et rendre l'antenne, quatre fois : c'est ce qui remplissait le bus quand les players ne resservaient pas.
        for (int i = 0; i < 4; i++)
        {
            rig.Finish(rig.Root.Shell!.Antenna!.UseStudioCommand.ExecuteAsync(null), "prise d'antenne");
            rig.Until(() => rig.Root.Shell!.Session.HoldsAir(), "le poste tient l'antenne");
            rig.Until(() => rig.Lock(Other).HolderKind == LockHolderKind.Client, "le serveur voit le poste tenir l'antenne");
            rig.Until(() => rig.Root.Shell!.Antenna!.IsStudioLocal, "la barre le montre");

            rig.Finish(rig.Root.Shell!.Antenna!.UseRemoteCommand.ExecuteAsync(null), "rendu d'antenne");
            rig.Root.Shell!.Session.HoldsAir().Should().BeFalse();
            rig.Until(() => rig.Lock(Other).HolderKind == LockHolderKind.Server, "le serveur reprend l'antenne, sans attendre la fin du bail", seconds: 4);
        }

        // Quitter une antenne tenue : rendue au serveur, et l'autre station s'ouvre en telecommande.
        rig.Finish(rig.Root.Shell!.Antenna!.UseStudioCommand.ExecuteAsync(null), "prise d'antenne");
        rig.Until(() => rig.Root.Shell!.Session.HoldsAir(), "le poste tient l'antenne");
        var home = connect.Stations.Single(s => s.Code == LiveServer.Station);
        rig.Finish(rig.Root.Shell!.Antenna!.OpenAsync(home), "quitter une antenne tenue");
        rig.Root.Shell!.Session.StationCode.Should().Be(LiveServer.Station);
        rig.Until(() => rig.Lock(Other).HolderKind == LockHolderKind.Server, "l'antenne quittee revient au serveur", seconds: 4);
        rig.Root.Shell!.Session.HoldsAir().Should().BeFalse();

        var air = rig.Services.GetRequiredService<AudioHost>().AirBus("AIR", new AudioBusConfig());
        air.Players.Count.Should().BeLessThanOrEqualTo(3, "cinq prises d'antenne, toujours les memes places");
        rig.LogText.Should().NotContain("nombre maximal de players");
    }
}
