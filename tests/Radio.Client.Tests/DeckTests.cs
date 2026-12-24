using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Decks : pause, niveaux, forme d'onde chargee a l'element, PFL de deck, fader en studio local seulement.</summary>
public class DeckTests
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
        public bool CanSetGain { get; set; }
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult<string?>(null); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode:" + mode);
        public Task<string?> MakeNextAsync(long entryId) => Note("MakeNext:" + entryId);
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note("Move:" + entryId + ":" + newIndex);
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow:" + entryId);
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle:" + entryId);
        public Task<string?> RemoveAsync(long entryId) => Note("Remove:" + entryId);
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note("Insert:" + mediaItemId);
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note($"SetCues:{entryId}:{cues.SegueMs}");
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note($"Gain:{entryId}:{gainDb:0.0}");
    }

    private sealed class FakePfl : IPflPlayer
    {
        public bool IsAvailable => true;
        public bool IsPlaying { get; private set; }
        public List<string> Played { get; } = new();
        public Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default) { Played.Add(item.Title); IsPlaying = true; return Task.FromResult(true); }
        public void Stop() => IsPlaying = false;
    }

    /// <summary>Antenne de demonstration ; ASSIST par defaut, ou le transport des decks agit (en AUTO il est verrouille).</summary>
    private static (MainViewModel vm, ManualUiClock clock) Create(PlayoutMode mode = PlayoutMode.Assist)
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        vm.Mode = mode;
        return (vm, clock);
    }

    [Fact]
    public void Demo_pause_freezes_the_counters_and_labels_the_deck()
    {
        var (vm, clock) = Create();
        var deck = vm.Decks.First(d => d.IsOnAir);
        vm.TogglePauseCommand.CanExecute(null).Should().BeTrue();
        vm.TogglePauseCommand.Execute(null);
        vm.IsPaused.Should().BeTrue();
        deck.IsPaused.Should().BeTrue();
        deck.StateLabel.Should().Be("PAUSE");
        deck.PauseLabel.Should().Be("REPRENDRE");
        var pos = deck.Position;
        var remaining = vm.Remaining;
        clock.Advance(TimeSpan.FromSeconds(2));
        deck.Position.Should().Be(pos);
        vm.Remaining.Should().Be(remaining);
        deck.PeakLeftDb.Should().Be(DeckViewModel.LevelFloorDb, "pas de signal en pause");
        vm.TogglePauseCommand.Execute(null);
        clock.Advance(TimeSpan.FromSeconds(1));
        deck.Position.Should().BeGreaterThan(pos);
        deck.PeakLeftDb.Should().BeGreaterThan(DeckViewModel.LevelFloorDb, "niveaux synthetiques de la demonstration");
    }

    [Fact]
    public void Linked_pause_goes_to_the_controller_and_the_state_comes_back_from_the_server()
    {
        var (vm, _) = Create();
        var air = new RecordingAir();
        vm.Air = air;
        vm.TogglePauseCommand.Execute(null);
        air.Calls.Should().Equal(new[] { "Pause" });
        vm.IsPaused.Should().BeFalse("seul le serveur confirme la pause");
        vm.IsPaused = true; // comme le ferait la liaison
        vm.Decks.First(d => d.IsOnAir).StateLabel.Should().Be("PAUSE");
        vm.TogglePauseCommand.Execute(null);
        air.Calls.Should().Equal(new[] { "Pause", "Unpause" });
        vm.IsPaused = false; // confirmation serveur de la reprise
        vm.Decks.First(d => d.IsOnAir).PauseCommand.Execute(null);
        air.Calls.Last().Should().Be("Pause");
    }

    [Fact]
    public void Levels_go_to_the_on_air_deck_only_and_are_clamped()
    {
        var (vm, _) = Create();
        vm.SetLevels(-3.2, -4.1, -12.5, -13.0);
        var onAir = vm.Decks.First(d => d.IsOnAir);
        onAir.PeakLeftDb.Should().Be(-3.2);
        onAir.RmsRightDb.Should().Be(-13.0);
        vm.Decks.Where(d => !d.IsOnAir).Should().OnlyContain(d => d.PeakLeftDb == DeckViewModel.LevelFloorDb);
        vm.SetLevels(double.NegativeInfinity, 12, double.NaN, -200);
        onAir.PeakLeftDb.Should().Be(DeckViewModel.LevelFloorDb);
        onAir.PeakRightDb.Should().Be(6);
        onAir.RmsLeftDb.Should().Be(DeckViewModel.LevelFloorDb);
        onAir.RmsRightDb.Should().Be(DeckViewModel.LevelFloorDb);
    }

    [Fact]
    public async Task Waveform_and_markers_are_loaded_when_a_deck_receives_an_item()
    {
        var (vm, _) = Create();
        var peaks = new byte[] { 10, 200, 30 };
        var loaded = new List<long>();
        vm.CueLoader = item =>
        {
            loaded.Add(item.Id);
            var cues = new CuePointsDto(500, 180_000, 12_500, 170_000, 176_000, null, 2000, 0);
            return Task.FromResult<MediaCueDto?>(new MediaCueDto(item.Id, item.Title, item.Artist, "/m.mp3", 181_000, cues, ManualCuesDto.Empty, cues, -12, 0, new WaveformDto(181_000, 20, peaks)));
        };
        // Deux decks : A a l'antenne, B pret ; on libere B pour lui donner un nouvel element
        var deck = vm.Decks.First(d => !d.IsOnAir);
        deck.Item = null; deck.State = DeckState.Empty;
        loaded.Clear();
        var item = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        deck.Item = item;
        await Task.Delay(30);
        loaded.Should().Contain(item.Id);
        deck.HasWaveform.Should().BeTrue();
        deck.WaveformPeaks.Should().BeSameAs(peaks);
        deck.CueInMs.Should().Be(500);
        deck.CueOutMs.Should().Be(180_000);
        deck.IntroEndMs.Should().Be(12_500);
        deck.SegueMs.Should().Be(176_000);
        deck.ViewLengthMs.Should().Be(179_500);
        deck.Position = TimeSpan.FromSeconds(10);
        deck.PlayheadMs.Should().Be(10_500, "tete de lecture = position d'antenne + cue-in");
        deck.Item = null;
        await Task.Delay(10);
        deck.HasWaveform.Should().BeFalse();
    }

    [Fact]
    public void Deck_pfl_plays_the_loaded_item_on_a_ready_deck_only()
    {
        var (vm, _) = Create();
        var pfl = new FakePfl();
        vm.Pfl = pfl;
        var ready = vm.Decks.First(d => d.IsReady);
        var onAir = vm.Decks.First(d => d.IsOnAir);
        onAir.PflCommand.CanExecute(null).Should().BeFalse("pas de PFL d'un element a l'antenne");
        ready.PflCommand.CanExecute(null).Should().BeTrue();
        ready.PflCommand.Execute(null);
        pfl.Played.Should().ContainSingle().Which.Should().Be(ready.Item!.Title);
        vm.IsPflPlaying.Should().BeTrue();
        ready.PflCommand.Execute(null);
        vm.IsPflPlaying.Should().BeFalse();
    }

    [Fact]
    public void Fader_is_shown_and_active_only_when_the_controller_can_set_gain()
    {
        var (vm, _) = Create();
        vm.Decks.Should().OnlyContain(d => !d.ShowFader, "en demonstration, pas de fader");
        var air = new RecordingAir { CanSetGain = true };
        vm.Air = air;
        vm.RefreshFaders();
        var deck = vm.Decks.First(d => d.HasItem);
        deck.ShowFader.Should().BeTrue();
        deck.GainDb = -6;
        air.Calls.Should().ContainSingle(c => c.StartsWith($"Gain:{deck.Item!.Id}:-6"));
        deck.GainText.Should().StartWith("-6").And.EndWith(" dB");
        deck.GainDb = -60;
        deck.GainText.Should().Be("−∞ dB");
        air.CanSetGain = false;
        vm.RefreshFaders();
        deck.ShowFader.Should().BeFalse();
    }

    // ------------------------------------------------------------------ exclusivite A/B

    [Fact]
    public void Only_one_deck_can_be_launched_at_a_time()
    {
        var (vm, _) = Create();
        var onAir = vm.Decks.First(d => d.IsOnAir);
        var ready = vm.Decks.First(d => d.IsReady);
        var changed = new List<string>();
        ready.PropertyChanged += (_, e) => changed.Add(e.PropertyName ?? "");
        ready.RemainingText.Should().StartWith("−", "le temps restant d'un deck pret est connu des le chargement (la carte affiche sa duree)");
        ready.IsBlocked.Should().BeTrue("le deck " + onAir.Name + " tient l'antenne");
        ready.BlockedText.Should().Contain(onAir.Name);
        ready.PlayCommand.CanExecute(null).Should().BeFalse();
        ready.PlayCommand.Execute(null);
        ready.IsOnAir.Should().BeFalse("PLAY est refuse tant que l'autre deck joue");
        vm.LastInfo.Should().Contain(onAir.Name);

        onAir.StopCommand.Execute(null);
        vm.Decks.Should().OnlyContain(d => !d.IsBlocked, "plus personne a l'antenne");
        changed.Should().Contain(nameof(DeckViewModel.HasBlockedText), "la vue doit etre prevenue quand le blocage tombe");
        changed.Clear();
        ready.PlayCommand.CanExecute(null).Should().BeTrue();
        ready.PlayCommand.Execute(null);
        ready.IsOnAir.Should().BeTrue();
        vm.Decks.Count(d => d.IsOnAir).Should().Be(1);
        vm.Decks.First(d => !ReferenceEquals(d, ready)).IsBlocked.Should().BeTrue("a son tour, l'autre deck attend");
        var other = vm.Decks.First(d => !ReferenceEquals(d, ready));
        other.IsReady.Should().BeTrue("le deck libere a recharge le suivant");
        other.HasBlockedText.Should().BeTrue("le texte d'attente suit l'etat PRET, pas seulement le blocage");
        other.RemainingText.Should().StartWith("−");
    }

    // ------------------------------------------------------------------ verrou de transport en AUTO (complement ADR-0008 du 2026-10)

    [Fact]
    public void Locked_deck_disables_play_pause_fade_and_stop_but_keeps_pfl()
    {
        var calls = new List<string>();
        var deck = new DeckViewModel("B", "Deck B", new DeckActions(_ => calls.Add("play"), _ => calls.Add("stop"), _ => calls.Add("fade"), _ => calls.Add("pause"), _ => calls.Add("pfl")))
        {
            Item = new PlaylistItemViewModel(1, ItemType.Music, "Angèle", "Bruxelles je t'aime", TimeSpan.FromSeconds(194), TimeSpan.FromSeconds(15), TimeSpan.FromSeconds(12), "Gold"),
            State = DeckState.Ready,
        };
        int playChanged = 0;
        deck.PlayCommand.CanExecuteChanged += (_, _) => playChanged++;
        deck.PlayCommand.CanExecute(null).Should().BeTrue();
        deck.TransportToolTip.Should().BeNull("pas d'infobulle de verrou hors AUTO");

        deck.IsTransportLocked = true;
        playChanged.Should().BeGreaterThan(0, "le bouton se grise des le passage en AUTO");
        deck.PlayCommand.CanExecute(null).Should().BeFalse();
        deck.PflCommand.CanExecute(null).Should().BeTrue("la pre-ecoute au casque n'interrompt rien");
        deck.TransportToolTip.Should().Be(TransportLock.Hint);
        deck.State = DeckState.Playing;
        deck.StopCommand.CanExecute(null).Should().BeFalse();
        deck.FadeCommand.CanExecute(null).Should().BeFalse();
        deck.PauseCommand.CanExecute(null).Should().BeFalse();

        deck.IsTransportLocked = false;
        deck.TransportToolTip.Should().BeNull();
        deck.StopCommand.CanExecute(null).Should().BeTrue();
        deck.FadeCommand.CanExecute(null).Should().BeTrue();
        deck.PauseCommand.CanExecute(null).Should().BeTrue();
        calls.Should().BeEmpty();
    }

    [Fact]
    public void Auto_locks_both_decks_and_assist_or_live_unlock_them_at_once()
    {
        var (vm, _) = Create(PlayoutMode.Auto);
        vm.Decks.Should().OnlyContain(d => d.IsTransportLocked, "les decks A et B suivent le mode");
        var onAir = vm.Decks.First(d => d.IsOnAir);
        onAir.StopCommand.CanExecute(null).Should().BeFalse();
        onAir.FadeCommand.CanExecute(null).Should().BeFalse();
        onAir.PauseCommand.CanExecute(null).Should().BeFalse();
        vm.TogglePauseCommand.CanExecute(null).Should().BeFalse();

        // Un appel direct (sans passer par le bouton grise) ne passe pas non plus : rien ne bouge, la phrase est ecrite.
        onAir.StopCommand.Execute(null);
        onAir.FadeCommand.Execute(null);
        onAir.PauseCommand.Execute(null);
        onAir.IsOnAir.Should().BeTrue();
        onAir.State.Should().Be(DeckState.Playing);
        vm.IsPaused.Should().BeFalse();
        vm.LastInfo.Should().Be(TransportLock.Hint);

        vm.SetModeCommand.Execute(PlayoutMode.Assist);
        vm.Decks.Should().OnlyContain(d => !d.IsTransportLocked);
        onAir.StopCommand.CanExecute(null).Should().BeTrue("ASSIST reactive tout aussitot");
        vm.TogglePauseCommand.CanExecute(null).Should().BeTrue();
        vm.SetModeCommand.Execute(PlayoutMode.Live);
        onAir.FadeCommand.CanExecute(null).Should().BeTrue("LIVE aussi");
        vm.SetModeCommand.Execute(PlayoutMode.Auto);
        onAir.FadeCommand.CanExecute(null).Should().BeFalse("retour en AUTO : verrouille de nouveau");
    }

    [Fact]
    public void Linked_auto_sends_no_deck_command_to_the_controller()
    {
        var (vm, _) = Create(PlayoutMode.Auto);
        var air = new RecordingAir();
        vm.Air = air;
        var onAir = vm.Decks.First(d => d.IsOnAir);
        onAir.StopCommand.Execute(null);
        onAir.FadeCommand.Execute(null);
        onAir.PauseCommand.Execute(null);
        vm.TogglePauseCommand.Execute(null);
        air.Calls.Should().BeEmpty("ni StopEntry, ni FadeEntry, ni Pause en AUTO");
        vm.Mode = PlayoutMode.Assist; // comme le ferait la liaison apres le changement de mode
        onAir.StopCommand.Execute(null);
        air.Calls.Should().Equal("Stop");
    }

    [Fact]
    public void The_simulated_automation_still_chains_in_auto_while_the_operator_transport_is_locked()
    {
        var (vm, clock) = Create(PlayoutMode.Auto);
        var onAir = vm.Decks.First(d => d.IsOnAir);
        var ready = vm.Decks.First(d => d.IsReady);
        clock.Advance(onAir.Remaining - TimeSpan.FromSeconds(2));
        ready.IsOnAir.Should().BeTrue("3 s avant la fin, l'AUTO enchaine tout seul : seul le geste de l'animateur est verrouille");
        onAir.State.Should().Be(DeckState.Fading);
    }
}
