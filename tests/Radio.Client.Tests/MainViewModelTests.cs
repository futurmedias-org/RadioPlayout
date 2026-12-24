using Radio.Contracts;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Presentation.Messaging;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Les ViewModels se testent sans UI : horloge manuelle, messenger dedie, dialogues bouchonnes, skins bouchonnes.</summary>
public class MainViewModelTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A", "B" };
        public string Current { get; private set; } = "A";
        public void Apply(string skin) => Current = skin;
    }

    private static (MainViewModel vm, ManualUiClock clock, StubDialogService dialogs, IMessenger messenger) Create()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var messenger = new WeakReferenceMessenger();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, messenger, dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        return (vm, clock, dialogs, messenger);
    }

    [Fact]
    public void Design_data_puts_an_item_on_air_and_preloads_the_next_one()
    {
        var (vm, _, _, _) = Create();
        vm.Current.Should().NotBeNull();
        vm.Decks.Should().Contain(d => d.IsOnAir);
        vm.Decks.Should().Contain(d => d.IsReady);
        vm.Next.Should().NotBeNull();
    }

    [Fact]
    public void Tick_advances_position_and_countdown()
    {
        var (vm, clock, _, _) = Create();
        var onAir = vm.Decks.First(d => d.IsOnAir);
        var before = onAir.Position;
        clock.Advance(TimeSpan.FromSeconds(1));
        onAir.Position.Should().BeCloseTo(before + TimeSpan.FromSeconds(1), TimeSpan.FromMilliseconds(1));
        vm.CountdownText.Should().NotBeNullOrEmpty();
    }

    [Fact]
    public void Countdown_alert_is_raised_in_the_last_ten_seconds_only()
    {
        var (vm, _, _, _) = Create();
        vm.Remaining = TimeSpan.FromSeconds(11);
        vm.IsCountdownAlert.Should().BeFalse();
        vm.Remaining = TimeSpan.FromSeconds(9.9);
        vm.IsCountdownAlert.Should().BeTrue();
        vm.CountdownText.Should().Be("9.9");
    }

    [Fact]
    public void Auto_mode_never_leaves_silence_when_an_item_ends()
    {
        var (vm, clock, _, _) = Create();
        vm.Mode = PlayoutMode.Auto;
        var onAir = vm.Decks.First(d => d.IsOnAir);
        var item = onAir.Item!;
        clock.Advance(item.Duration + TimeSpan.FromSeconds(1)); // depasse la fin
        vm.Decks.Should().Contain(d => d.IsOnAir, "en AUTO le suivant demarre tout seul");
        item.Status.Should().Be(ItemStatus.Played);
        item.PlayedAt.Should().NotBeNull();
    }

    [Fact]
    public void Read_only_client_cannot_trigger_anything_on_air()
    {
        var (vm, _, _, _) = Create();
        vm.HasControl = false;
        vm.PlayNextCommand.CanExecute(null).Should().BeFalse();
        vm.StopAllCommand.CanExecute(null).Should().BeFalse();
        vm.FadeCurrentCommand.CanExecute(null).Should().BeFalse();
        vm.TriggerCartCommand.CanExecute("1").Should().BeFalse();
        vm.SetModeCommand.CanExecute(PlayoutMode.Live).Should().BeFalse();
        vm.ControlLabel.Should().Contain("lecture seule");
    }

    [Fact]
    public void Played_or_playing_items_cannot_be_removed_or_moved()
    {
        var (vm, _, _, _) = Create();
        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Played);
        vm.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
        vm.PlaySelectedNextCommand.CanExecute(null).Should().BeFalse();
    }

    [Fact]
    public void Backtiming_is_monotonic_and_hard_times_are_pinned()
    {
        var (vm, _, _, _) = Create();
        vm.RecomputeBacktiming();
        var queued = vm.Playlist.Where(p => p.Status == ItemStatus.Queued).ToList();
        for (int i = 1; i < queued.Count; i++)
            queued[i].ScheduledAt.Should().BeOnOrAfter(queued[i - 1].ScheduledAt, "les heures projetees avancent avec la playlist (i={0})", i);
        var hard = vm.Playlist.First(p => p.Timing == ItemTiming.Hard);
        hard.ScheduledAt.Minute.Should().BeOneOf(15, 45);
        hard.ScheduledAt.Second.Should().Be(0);
    }

    [Fact]
    public void Alerts_arrive_through_the_messenger_and_are_deduplicated()
    {
        var (vm, _, _, messenger) = Create();
        messenger.Send(new AlertMessage(AlertKind.Silence, "SILENCE", true));
        messenger.Send(new AlertMessage(AlertKind.Silence, "SILENCE", true));
        vm.ActiveAlerts.Should().ContainSingle().Which.Should().Be("SILENCE");
        vm.HasAlerts.Should().BeTrue();
        messenger.Send(new AlertMessage(AlertKind.Silence, "SILENCE", false));
        vm.ActiveAlerts.Should().BeEmpty();
    }

    [Fact]
    public void Mode_change_request_is_honoured_only_with_control()
    {
        var (vm, _, _, messenger) = Create();
        messenger.Send(new ModeChangeRequest(PlayoutMode.Live));
        vm.Mode.Should().Be(PlayoutMode.Live);
        vm.HasControl = false;
        messenger.Send(new ModeChangeRequest(PlayoutMode.Auto));
        vm.Mode.Should().Be(PlayoutMode.Live);
    }

    [Theory]
    [InlineData(0, 0, "0:00")]
    [InlineData(3, 5, "3:05")]
    [InlineData(65, 9, "1:05:09")]
    public void Clock_label_formats_minutes_and_hours(int minutes, int seconds, string expected)
        => Labels.Clock(new TimeSpan(0, minutes, seconds)).Should().Be(expected, "format unique T2 : jamais « 03:05 »");

    [Fact]
    public void Offset_label_is_always_signed()
    {
        Labels.Clock(TimeSpan.FromSeconds(12), signed: true).Should().Be("+0:12");
        Labels.Clock(TimeSpan.FromSeconds(-90), signed: true).Should().Be("−1:30");
    }
}

/// <summary>Relie a un serveur, la fenetre ne simule plus rien : chaque commande part au controleur d'antenne et le refus s'affiche.</summary>
public class MainViewModelLinkedTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private sealed class RecordingAir : Radio.Client.Presentation.Services.IAirController
    {
        public List<string> Calls { get; } = new();
        public string? Refusal;
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult(Refusal); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> StopEntryAsync(long entryId) => Note("StopEntry:" + entryId);
        public Task<string?> FadeEntryAsync(long entryId) => Note("FadeEntry:" + entryId);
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
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain:" + entryId);
    }

    /// <summary>Antenne de demonstration reliee a un controleur qui enregistre ; ASSIST (en AUTO, le transport est verrouille : AutoTransportLockTests).</summary>
    private static (MainViewModel vm, RecordingAir air, ManualUiClock clock) Create()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService { Answer = true };
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        vm.Mode = PlayoutMode.Assist;
        var air = new RecordingAir();
        vm.Air = air;
        return (vm, air, clock);
    }

    [Fact]
    public void Air_commands_go_to_the_controller_and_do_not_touch_local_state()
    {
        var (vm, air, _) = Create();
        var current = vm.Current;
        var modeBefore = vm.Mode;
        vm.PlayNextCommand.Execute(null);
        vm.FadeCurrentCommand.Execute(null);
        vm.StopAllCommand.Execute(null);
        vm.SetModeCommand.Execute(PlayoutMode.Live);
        air.Calls.Should().Equal(new[] { "PlayNext", "Fade", "Stop", "SetMode:Live" });
        vm.Current.Should().BeSameAs(current, "l'etat local n'est modifie que par la liaison serveur");
        vm.Mode.Should().Be(modeBefore);
    }

    [Fact]
    public void Playlist_edits_go_to_the_controller_and_refusals_are_shown()
    {
        var (vm, air, _) = Create();
        var queued = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        int count = vm.Playlist.Count;
        vm.SelectedItem = queued;
        vm.PlaySelectedNextCommand.Execute(null);
        air.Refusal = "L'antenne est tenue par le studio « B »";
        vm.RemoveSelectedCommand.Execute(null);
        air.Calls.Should().Equal(new[] { "MakeNext:" + queued.Id, "Remove:" + queued.Id });
        vm.Playlist.Count.Should().Be(count, "la suppression n'est appliquee qu'a la reception de l'etat serveur");
        vm.LastInfo.Should().Contain("studio « B »");
    }

    [Fact]
    public void Ticks_do_not_segue_when_linked()
    {
        var (vm, air, clock) = Create();
        vm.Mode = PlayoutMode.Auto;
        vm.Remaining = TimeSpan.FromSeconds(1);
        clock.Advance(TimeSpan.FromSeconds(5));
        air.Calls.Should().BeEmpty("le segue automatique appartient au serveur");
        vm.Remaining.Should().Be(TimeSpan.Zero);
    }

    [Fact]
    public void Linked_deck_stop_and_fade_target_that_line_on_the_controller_and_simulate_nothing_locally()
    {
        var (vm, air, _) = Create();
        var onAir = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        var deckA = vm.Decks[0];
        deckA.Item = onAir;
        deckA.State = DeckState.Playing;
        deckA.StopCommand.Execute(null);
        var deckB = vm.Decks[1];
        var second = vm.Playlist.Last(p => p.Status == ItemStatus.Queued);
        deckB.Item = second;
        deckB.State = DeckState.Playing;
        deckB.FadeCommand.Execute(null);
        air.Calls.Should().Contain(new[] { "StopEntry:" + onAir.Id, "FadeEntry:" + second.Id });
        deckA.Item.Should().BeSameAs(onAir, "rien n'est simule localement : l'etat du deck revient du serveur");
        deckA.State.Should().Be(DeckState.Playing);
        deckB.State.Should().Be(DeckState.Playing);
    }
}
