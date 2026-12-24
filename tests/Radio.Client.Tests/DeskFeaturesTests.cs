using Radio.Contracts;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Apports inspires des regies du metier : resume de playlist, compte a rebours d'intro, ON, recycler, PFL.</summary>
public class DeskFeaturesTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private sealed class FakePfl : IPflPlayer
    {
        public bool IsAvailable { get; set; } = true;
        public bool IsPlaying { get; private set; }
        public bool Accept = true;
        public List<string> Played { get; } = new();
        public Task<bool> PlayAsync(PlaylistItemViewModel item, CancellationToken ct = default)
        {
            if (!Accept) return Task.FromResult(false);
            Played.Add(item.Title);
            IsPlaying = true;
            return Task.FromResult(true);
        }
        public void Stop() => IsPlaying = false;
    }

    private sealed class RecordingAir : IAirController
    {
        public List<string> Calls { get; } = new();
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
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain:" + entryId);
    }

    /// <summary>Antenne de demonstration (AUTO, comme la maquette) ; les tests de transport passent en ASSIST : en AUTO il est verrouille.</summary>
    private static (MainViewModel vm, ManualUiClock clock) Create(PlayoutMode mode = PlayoutMode.Auto)
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService { Answer = true };
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        vm.Mode = mode;
        return (vm, clock);
    }

    [Fact]
    public void Playlist_summary_counts_queued_items_and_projects_the_end_and_the_next_fixed_time()
    {
        var (vm, _) = Create();
        vm.RecomputeBacktiming();
        vm.QueuedCount.Should().Be(vm.Playlist.Count(p => p.Status is ItemStatus.Queued or ItemStatus.Missing));
        vm.PlaylistEndText.Should().MatchRegex(@"^\d\d:\d\d:\d\d$");
        var hard = vm.Playlist.First(p => p.Timing == ItemTiming.Hard);
        vm.NextFixedText.Should().Be(hard.ScheduledAt.ToString("HH:mm:ss"));
        vm.HasHourBalance.Should().BeTrue();
        // Le signe depend de l'heure du test (l'heure fixe de la maquette est le prochain quart d'heure) : on verifie la coherence, pas le signe.
        vm.HourBalanceText.Should().StartWith(vm.HourBalance!.Value < TimeSpan.Zero ? "−" : "+");
        vm.HourBalance.Value.Duration().Should().BeLessThan(TimeSpan.FromMinutes(30), "l'heure fixe de la maquette est dans le quart d'heure qui vient");
        vm.IsHourBalanceLarge.Should().Be(vm.HourBalance.Value.Duration() >= TimeSpan.FromSeconds(30));
    }

    [Fact]
    public void Intro_countdown_is_shown_on_the_deck_and_the_playing_row_only_during_the_intro()
    {
        var (vm, clock) = Create();
        // Le deck de demonstration tient un jingle sans intro : on y met un titre avec une vraie intro.
        var deck = vm.Decks.First(d => d.IsOnAir);
        var withIntro = vm.Playlist.First(p => p.Status == ItemStatus.Queued && p.Intro > TimeSpan.FromSeconds(5));
        if (deck.Item is not null) deck.Item.Status = ItemStatus.Played;
        withIntro.Status = ItemStatus.Playing;
        deck.Item = withIntro;
        deck.State = DeckState.Playing;
        deck.Position = TimeSpan.Zero;
        clock.Advance(TimeSpan.FromMilliseconds(40));
        deck.IsInIntro.Should().BeTrue();
        deck.IntroSecondsText.Should().Be(Math.Ceiling(deck.IntroRemaining.TotalSeconds).ToString("0"));
        deck.Item!.HasIntroCountdown.Should().BeTrue();
        deck.Item.IntroCountdownText.Should().StartWith("INTRO ");
        deck.Position = deck.Item.Intro + TimeSpan.FromSeconds(1);
        clock.Advance(TimeSpan.FromMilliseconds(40));
        deck.IsInIntro.Should().BeFalse();
        deck.IntroSecondsText.Should().BeEmpty();
        deck.Item.HasIntroCountdown.Should().BeFalse();
    }

    [Fact]
    public void Play_now_puts_the_selection_on_air_immediately_in_demo_mode()
    {
        var (vm, _) = Create(PlayoutMode.Assist);
        var target = vm.Playlist.Where(p => p.Status == ItemStatus.Queued).Skip(3).First();
        vm.SelectedItem = target;
        vm.PlaySelectedNowCommand.CanExecute(null).Should().BeTrue();
        vm.PlaySelectedNowCommand.Execute(null);
        vm.Current.Should().BeSameAs(target);
        target.Status.Should().Be(ItemStatus.Playing);
    }

    /// <summary>
    /// ON a le meme effet d'interruption que PLAY NEXT (le titre en cours part en fondu) : verrouille en AUTO comme lui (bouton, clic droit,
    /// Ctrl+Entrée) ; « Jouer ensuite », « Recycler » et PFL restent actifs (complement ADR-0008 du 2026-10).
    /// </summary>
    [Fact]
    public void Play_now_is_locked_in_auto_but_play_next_recycle_and_pfl_stay_active()
    {
        var (vm, _) = Create(PlayoutMode.Auto);
        var air = new RecordingAir();
        vm.Air = air;
        vm.Pfl = new FakePfl();
        var queued = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        var played = vm.Playlist.First(p => p.Status == ItemStatus.Played);
        vm.SelectedItem = queued;
        vm.PlaySelectedNowCommand.CanExecute(null).Should().BeFalse("ON coupe le titre en cours : verrouille en AUTO");
        vm.PlayNowToolTip.Should().Be(TransportLock.Hint);
        vm.PlaySelectedNowCommand.Execute(null);
        vm.PlaySelectedNowKeyCommand.CanExecute(null).Should().BeTrue("la touche reste branchee pour dire pourquoi elle ne fait rien");
        vm.PlaySelectedNowKeyCommand.Execute(null);
        air.Calls.Should().BeEmpty("rien ne part en AUTO, ni par le bouton ni par Ctrl+Entrée");
        vm.LastInfo.Should().Be(TransportLock.Hint);

        vm.PlaySelectedNextCommand.CanExecute(null).Should().BeTrue();
        vm.PlaySelectedNextCommand.Execute(null);
        vm.PflSelectedCommand.CanExecute(null).Should().BeTrue();
        vm.SelectedItem = played;
        vm.RecycleSelectedCommand.CanExecute(null).Should().BeTrue();
        vm.RecycleSelectedCommand.Execute(null);
        air.Calls.Should().Equal("MakeNext:" + queued.Id, "Recycle:" + played.Id);

        vm.Mode = PlayoutMode.Assist;
        vm.SelectedItem = queued;
        vm.PlaySelectedNowCommand.CanExecute(null).Should().BeTrue("ASSIST reactive ON aussitot");
        vm.PlayNowToolTip.Should().StartWith("ON : ");
        vm.PlaySelectedNowKeyCommand.Execute(null);
        air.Calls.Last().Should().Be("PlayNow:" + queued.Id, "Ctrl+Entrée fait ce que fait le bouton hors AUTO");
    }

    [Fact]
    public void Pfl_toggles_and_reports_unreadable_files()
    {
        var (vm, clock) = Create();
        vm.PflSelectedCommand.CanExecute(null).Should().BeFalse("pas de lecteur PFL");
        var pfl = new FakePfl();
        vm.Pfl = pfl;
        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        vm.PflSelectedCommand.Execute(null);
        pfl.Played.Should().ContainSingle();
        vm.IsPflPlaying.Should().BeTrue();
        vm.PflLabel.Should().StartWith("PFL : ");
        vm.PflSelectedCommand.Execute(null);
        vm.IsPflPlaying.Should().BeFalse();
        pfl.IsPlaying.Should().BeFalse();

        pfl.Accept = false;
        vm.PflSelectedCommand.Execute(null);
        vm.IsPflPlaying.Should().BeFalse();
        vm.LastInfo.Should().Contain("Pré-écoute impossible");

        // Fin naturelle de la pre-ecoute : l'etat suit au tick suivant.
        pfl.Accept = true;
        vm.PflSelectedCommand.Execute(null);
        vm.IsPflPlaying.Should().BeTrue();
        pfl.Stop();
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.IsPflPlaying.Should().BeFalse();
    }

    [Fact]
    public void Linked_play_now_and_recycle_go_to_the_controller()
    {
        var (vm, _) = Create(PlayoutMode.Assist);
        var air = new RecordingAir();
        vm.Air = air;
        var queued = vm.Playlist.First(p => p.Status == ItemStatus.Queued);
        var played = vm.Playlist.First(p => p.Status == ItemStatus.Played);
        vm.SelectedItem = queued;
        vm.PlaySelectedNowCommand.Execute(null);
        vm.SelectedItem = played;
        vm.RecycleSelectedCommand.Execute(null);
        air.Calls.Should().Equal(new[] { "PlayNow:" + queued.Id, "Recycle:" + played.Id });
        queued.Status.Should().Be(ItemStatus.Queued, "rien n'est simule localement");
    }

    [Fact]
    public void Date_is_written_in_full_under_the_clock()
    {
        var (vm, clock) = Create();
        clock.Advance(TimeSpan.FromMilliseconds(40), new DateTime(2026, 9, 21, 16, 46, 34));
        vm.DateText.Should().Be("lundi 21.09.2026");
        vm.ClockText.Should().Be("16:46:34");
    }

    // ------------------------------------------------------------------ deplacement a chaud d'une ligne en attente

}
