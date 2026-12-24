using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Audio.Decoding;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;
using PlayoutMode = Radio.Client.Presentation.ViewModels.PlayoutMode;

namespace Radio.Client.Tests;

/// <summary>
/// Verrou de transport en AUTO (complement ADR-0008 du 2026-10, demande de l'exploitant : « AUTO = on désactive PLAY NEXT, FADE et STOP, même
/// sur player A / B, mesure de sécurité »). Fenetre d'antenne sans UI : boutons et commandes desactives en AUTO, reactives en ASSIST / LIVE,
/// touches sans effet qui ecrivent la phrase du verrou, ce qui reste actif ; catalogue des touches.
/// </summary>
public sealed class AutoTransportLockViewModelTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private sealed class RecordingAir : IAirController
    {
        public List<string> Calls { get; } = new();
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult<string?>(null); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> StopEntryAsync(long entryId) => Note("StopEntry:" + entryId);
        public Task<string?> FadeEntryAsync(long entryId) => Note("FadeEntry:" + entryId);
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode:" + mode);
        public Task<string?> MakeNextAsync(long entryId) => Note("MakeNext:" + entryId);
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note("Move:" + entryId);
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow:" + entryId);
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle:" + entryId);
        public Task<string?> RemoveAsync(long entryId) => Note("Remove:" + entryId);
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note("Insert:" + mediaItemId);
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note("SetCues:" + entryId);
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain:" + entryId);
        public Task<string?> ClearPlayedAsync() => Note("ClearPlayed");
        public Task<string?> ClearPendingAsync() => Note("ClearPending");
        public Task<string?> LoadNextHourAsync() => Note("LoadNextHour");
    }

    private sealed class FakePfl : IPflPlayer
    {
        public bool IsAvailable => true;
        public bool IsPlaying { get; private set; }
        public Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default) { IsPlaying = true; return Task.FromResult(true); }
        public void Stop() => IsPlaying = false;
    }

    /// <summary>Antenne de demonstration (AUTO, ce poste tient l'antenne) reliee a un controleur qui enregistre.</summary>
    private static (MainViewModel Vm, RecordingAir Air, StubDialogService Dialogs, FakeCartwallEngine Carts) Create()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService { Answer = true };
        var carts = new FakeCartwallEngine();
        var cartwall = new CartwallViewModel(carts, new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        var air = new RecordingAir();
        vm.Air = air;
        vm.Pfl = new FakePfl();
        return (vm, air, dialogs, carts);
    }

    [Fact]
    public void Auto_disables_play_next_fade_stop_on_and_pause_with_the_lock_tooltip()
    {
        var (vm, _, _, _) = Create();
        vm.Mode.Should().Be(PlayoutMode.Auto);
        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        vm.IsTransportLocked.Should().BeTrue();
        vm.PlayNextCommand.CanExecute(null).Should().BeFalse();
        vm.FadeCurrentCommand.CanExecute(null).Should().BeFalse();
        vm.StopAllCommand.CanExecute(null).Should().BeFalse();
        vm.PlaySelectedNowCommand.CanExecute(null).Should().BeFalse("ON interrompt le titre en cours comme PLAY NEXT");
        vm.TogglePauseCommand.CanExecute(null).Should().BeFalse();
        (vm.PlayNextToolTip, vm.FadeToolTip, vm.StopToolTip, vm.PlayNowToolTip).Should().Be((TransportLock.Hint, TransportLock.Hint, TransportLock.Hint, TransportLock.Hint));
        TransportLock.Hint.Should().Be("Désactivé en AUTO (sécurité) : passez en ASSIST (Ctrl+2) ou LIVE (Ctrl+3)");
        vm.ShowTransportLockHint.Should().BeTrue("la ligne d'aide est ecrite sous les decks");
        vm.Decks.Should().OnlyContain(d => d.IsTransportLocked && d.TransportToolTip == TransportLock.Hint);
    }

    [Theory]
    [InlineData(PlayoutMode.Assist)]
    [InlineData(PlayoutMode.Live)]
    public void Assist_or_live_reenable_everything_at_once(PlayoutMode mode)
    {
        var (vm, _, _, _) = Create();
        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        var changed = new List<string>();
        vm.PlayNextCommand.CanExecuteChanged += (_, _) => changed.Add("PlayNext");
        vm.StopAllCommand.CanExecuteChanged += (_, _) => changed.Add("Stop");
        vm.Mode = mode; // le serveur confirme le changement de mode (Ctrl+2 / Ctrl+3) : la liaison le pose
        changed.Should().Contain(new[] { "PlayNext", "Stop" }, "les boutons se rallument sans attendre un autre evenement");
        vm.IsTransportLocked.Should().BeFalse();
        vm.PlayNextCommand.CanExecute(null).Should().BeTrue();
        vm.FadeCurrentCommand.CanExecute(null).Should().BeTrue();
        vm.StopAllCommand.CanExecute(null).Should().BeTrue();
        vm.PlaySelectedNowCommand.CanExecute(null).Should().BeTrue();
        vm.TogglePauseCommand.CanExecute(null).Should().BeTrue();
        vm.PlayNextToolTip.Should().Be("PLAY NEXT : lancer le suivant (Espace)");
        vm.StopToolTip.Should().Be("STOP : arrêt de l'antenne (F12)");
        vm.ShowTransportLockHint.Should().BeFalse();
        vm.Decks.Should().OnlyContain(d => !d.IsTransportLocked && d.TransportToolTip == null);
    }

    [Fact]
    public void In_auto_the_transport_keys_do_nothing_and_write_the_lock_in_the_last_information()
    {
        var (vm, air, dialogs, _) = Create();
        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        foreach (var key in new[] { vm.PlayNextKeyCommand, vm.FadeKeyCommand, vm.StopKeyCommand, vm.PlaySelectedNowKeyCommand })
        {
            vm.LastInfo = "";
            key.CanExecute(null).Should().BeTrue("la touche reste branchee pour dire pourquoi elle ne fait rien");
            key.Execute(null);
            vm.LastInfo.Should().Be(TransportLock.Hint);
        }
        air.Calls.Should().BeEmpty("Espace, F10, F12 et Ctrl+Entrée ne partent pas en AUTO");
        dialogs.Asked.Should().BeEmpty("jamais de boite de dialogue : la phrase s'ecrit dans la derniere information");

        // Un appel direct des commandes des boutons (sans passer par le bouton grise) est refuse de meme.
        vm.PlayNextCommand.Execute(null);
        vm.FadeCurrentCommand.Execute(null);
        vm.StopAllCommand.Execute(null);
        vm.PlaySelectedNowCommand.Execute(null);
        vm.TogglePauseCommand.Execute(null);
        air.Calls.Should().BeEmpty();
    }

    [Fact]
    public void Out_of_auto_the_transport_keys_do_what_the_buttons_do()
    {
        var (vm, air, _, _) = Create();
        vm.Mode = PlayoutMode.Assist; // comme le ferait la liaison apres Ctrl+2
        var queued = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        vm.SelectedItem = queued;
        vm.PlayNextKeyCommand.Execute(null);
        vm.FadeKeyCommand.Execute(null);
        vm.StopKeyCommand.Execute(null);
        vm.PlaySelectedNowKeyCommand.Execute(null);
        air.Calls.Should().Equal("PlayNext", "Fade", "Stop", "PlayNow:" + queued.Id);
        vm.LastInfo.Should().NotBe(TransportLock.Hint);
    }

    [Fact]
    public void Read_only_post_keeps_its_keys_silent_and_shows_no_lock_line()
    {
        var (vm, air, _, _) = Create();
        vm.HasControl = false;
        vm.ShowTransportLockHint.Should().BeFalse("en lecture seule, ce n'est pas le verrou AUTO qui empeche d'agir");
        vm.PlayNextKeyCommand.CanExecute(null).Should().BeFalse();
        vm.StopKeyCommand.CanExecute(null).Should().BeFalse();
        air.Calls.Should().BeEmpty();
    }

    [Fact]
    public void Shortcut_catalog_routes_transport_keys_through_the_lock_and_says_so()
    {
        var (vm, _, _, _) = Create();
        ShortcutCatalog.Bind(vm, "PlayNext")!.Value.Command.Should().BeSameAs(vm.PlayNextKeyCommand);
        ShortcutCatalog.Bind(vm, "Fade")!.Value.Command.Should().BeSameAs(vm.FadeKeyCommand);
        ShortcutCatalog.Bind(vm, "Stop")!.Value.Command.Should().BeSameAs(vm.StopKeyCommand);
        ShortcutCatalog.Bind(vm, "PlaySelectedNow")!.Value.Command.Should().BeSameAs(vm.PlaySelectedNowKeyCommand, "Ctrl+Entrée remappé suit la meme regle");
        foreach (var gesture in new[] { "Space", "F10", "F12", "Ctrl+Return" })
        {
            ShortcutCatalog.MeaningOf(gesture)!.Meaning.Should().Contain("sans effet en AUTO", $"le sens de {ShortcutCatalog.Display(gesture)} le dit");
            ShortcutCatalog.UsesIn(ShortcutScope.Antenna).Single(u => ShortcutCatalog.SameGesture(u.Gesture, gesture)).Action.Should().Contain("sans effet en AUTO");
        }
        ShortcutCatalog.MeaningOf("Ctrl+D2")!.Meaning.Should().Be("Mode ASSIST.", "les touches de mode ne changent pas");
    }
}

/// <summary>Studio local : le controleur du poste applique la meme regle que le serveur au moteur d'automation local.</summary>
public sealed class LocalAirControllerAutoLockTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(8000, 2);
    private readonly AudioEngine _audio;
    private readonly Radio.Audio.Mixing.MixBus _bus;
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-autolock-tests", Guid.NewGuid().ToString("N"));

    public LocalAirControllerAutoLockTests()
    {
        _audio = new AudioEngine(Fmt, new NullAudioBackend(), new NoDecoders(), new AudioEngineOptions(PlayerRingSeconds: 1));
        _bus = _audio.CreateBus("ON AIR");
        _audio.OpenOutput(_bus, new AudioOutputSettings(AudioApi.Null, null, Fmt, 10));
    }

    public void Dispose()
    {
        _audio.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    /// <summary>Playlist vide : aucun fichier n'est jamais ouvert.</summary>
    private sealed class NoDecoders : IAudioDecoderFactory
    {
        public bool Supports(string path) => false;
        public IAudioDecoder Open(string path, AudioFormat target) => throw new FileNotFoundException(path);
    }

    /// <summary>Serveur bouchonne : accorde l'antenne au studio, etat vide en AUTO.</summary>
    private sealed class GrantingLink : IStationLink
    {
        private static readonly AirLockDto Held = new(1, LockHolderKind.Client, "poste-test", "Studio test", DateTime.UtcNow.AddMinutes(5), false);
        public Task<StationStateDto> GetStateAsync(CancellationToken ct = default)
            => Task.FromResult(new StationStateDto(1, "RADIO1", DateTime.UtcNow, Held, 0, false, Array.Empty<PlaylistEntryDto>(), null, 0, 0, 0, Array.Empty<string>()));
        public Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest request, CancellationToken ct = default) => Task.FromResult(new HeartbeatResponse(true, DateTime.UtcNow, Held, true, null));
        public Task<LockResult> RequestControlAsync(string clientId, string clientName, bool force, CancellationToken ct = default) => Task.FromResult(new LockResult(true, Held, Guid.NewGuid(), null));
        public Task<bool> ReleaseControlAsync(string clientId, Guid token, CancellationToken ct = default) => Task.FromResult(true);
        public Task<int> PushAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default) => Task.FromResult(items.Count);
    }

    [Fact]
    public async Task Studio_local_refuses_transport_in_auto_and_accepts_it_in_assist_or_live()
    {
        await using var session = new ClientSession(new GrantingLink(), new ClientSessionOptions("poste-test", "Studio test", 1, Path.Combine(_dir, "cache"), Path.Combine(_dir, "asrun.jsonl")), _audio, _bus);
        (await session.TakeAirAsync()).Granted.Should().BeTrue();
        session.HoldsAir.Should().BeTrue();
        var engine = session.LocalEngine!;
        engine.Mode.Should().Be(Radio.Automation.PlayoutMode.Auto, "le studio reprend le mode du serveur");
        var air = new LocalAirController(session);

        var refusals = new[]
        {
            await air.PlayNextAsync(), await air.FadeAsync(), await air.StopAsync(), await air.StopEntryAsync(1), await air.FadeEntryAsync(1),
            await air.PauseAsync(), await air.UnpauseAsync(), await air.PlayNowAsync(1),
        };
        refusals.Should().OnlyContain(r => r == AutoTransportLock.Refusal, "meme regle que le serveur, meme phrase");
        engine.IsPaused.Should().BeFalse("la pause n'est pas partie");

        // Le reste agit en AUTO : changement de mode (Ctrl+2), nettoyage de la playlist.
        (await air.ClearPlayedAsync()).Should().BeNull();
        (await air.SetModeAsync(PlayoutMode.Assist)).Should().BeNull();
        engine.Mode.Should().Be(Radio.Automation.PlayoutMode.Assist);
        (await air.PlayNextAsync()).Should().BeNull("en ASSIST, PLAY NEXT part au moteur local");
        (await air.StopAsync()).Should().BeNull();
        (await air.PlayNowAsync(987)).Should().Be("Cet élément n'est plus en attente.", "hors AUTO, ON passe la garde et le moteur repond");
        engine.Mode = Radio.Automation.PlayoutMode.Live;
        (await air.FadeAsync()).Should().BeNull("LIVE aussi");
        engine.Mode = Radio.Automation.PlayoutMode.Auto;
        (await air.StopEntryAsync(1)).Should().Be(AutoTransportLock.Refusal);
    }
}

/// <summary>
/// Fumee de la fenetre d'antenne en AUTO (theme Studio Dark, 1600 x 900) : PLAY NEXT, FADE, STOP de la barre et le transport des deux decks
/// sont desactives au style neutre du socle (jamais un rouge eteint), avec la phrase du verrou en infobulle, la ligne d'aide sous les decks
/// et, apres Espace, la meme phrase dans la derniere information ; PFL reste actif. Rendu PNG dans RADIO_UX_AUDIT_DIR (sinon
/// %TEMP%\radio-ux-audit) : « antenne-auto-verrou-1600x900.png ». ASSIST rallume tout.
/// </summary>
[Collection("Test collection for Radio.Client.Tests.VoiceTrackViewModelTests")]
public sealed class AutoTransportLockSmokeTests
{
    private static string ShotPath()
    {
        string? env = Environment.GetEnvironmentVariable("RADIO_UX_AUDIT_DIR");
        string dir = string.IsNullOrWhiteSpace(env) ? Path.Combine(Path.GetTempPath(), "radio-ux-audit") : env;
        Directory.CreateDirectory(dir);
        return Path.Combine(dir, "antenne-auto-verrou-1600x900.png");
    }

    private sealed class SilentPfl : IPflPlayer
    {
        public bool IsAvailable => true;
        public bool IsPlaying => false;
        public Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default) => Task.FromResult(true);
        public void Stop() { }
    }
}
