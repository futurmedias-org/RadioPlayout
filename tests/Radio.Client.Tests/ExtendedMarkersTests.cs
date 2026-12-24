using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Marqueurs etendus : liste ligne par ligne dans l'editeur de cue, et points d'intro successifs sur le deck.</summary>
public class ExtendedMarkersTests
{
    private sealed class FakeStore : ICueStore
    {
        public MediaCueDto Item;
        public ManualCuesDto? LastSaved;
        public FakeStore(MediaCueDto item) => Item = item;
        public Task<MediaCueDto?> GetAsync(long id, CancellationToken ct = default) => Task.FromResult<MediaCueDto?>(id == Item.MediaItemId ? Item : null);
        public Task<MediaCueDto> SaveAsync(long id, ManualCuesDto manual, CancellationToken ct = default)
        {
            var errors = CueRules.Validate(CueRules.Effective(Item.Auto, manual, Item.DurationMs), Item.DurationMs);
            if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));
            LastSaved = manual;
            Item = Item with { Manual = manual, Effective = CueRules.Effective(Item.Auto, manual, Item.DurationMs) };
            return Task.FromResult(Item);
        }
    }

    private sealed class FakeAudition : ICueAudition
    {
        public List<(int Start, int? End)> Plays = new();
        public bool IsAvailable => true;
        public bool IsPlaying { get; set; }
        public int PositionMs { get; set; }
        public (float Left, float Right) Peak { get; set; }
        public void Play(string path, int startMs, int? endMs, float gainDb) { Plays.Add((startMs, endMs)); IsPlaying = true; PositionMs = startMs; }
        public void Stop() => IsPlaying = false;
    }

    private static readonly string ExistingFile = System.IO.Path.GetTempFileName();

    private static MediaCueDto Item(CuePointsDto? auto = null)
    {
        auto ??= new CuePointsDto(120, 184_500, null, 179_000, 181_000, null, null, -3.5f, HookInMs: 60_000, HookOutMs: 70_000, HookFadeMs: 1500);
        return new MediaCueDto(42, "Houdini", "Dua Lipa", ExistingFile, 185_000, auto, ManualCuesDto.Empty, CueRules.Effective(auto, ManualCuesDto.Empty, 185_000), -14.5, 3.5,
            new WaveformDto(185_000, 20, new byte[9250]));
    }

    private static async Task<(CueEditorViewModel vm, FakeStore store, FakeAudition audio)> Create()
    {
        var store = new FakeStore(Item());
        var audio = new FakeAudition();
        var vm = new CueEditorViewModel(store, audio, new ManualUiClock());
        await vm.LoadAsync(42);
        return (vm, store, audio);
    }

    [Fact]
    public async Task Marker_rows_cover_every_marker_with_value_origin_and_colour_key()
    {
        var (vm, _, _) = await Create();
        vm.MarkerRows.Should().HaveCount(Enum.GetValues<CueMarker>().Length);
        vm.MarkerRows.Select(r => r.Marker).Should().BeEquivalentTo(Enum.GetValues<CueMarker>());
        var cueIn = vm.MarkerRows.Single(r => r.Marker == CueMarker.CueIn);
        cueIn.ValueText.Should().Be("0:00.12");
        cueIn.OriginText.Should().Be("auto");
        cueIn.IsSelected.Should().BeTrue("le cue-in est selectionne au chargement");
        cueIn.ColorKey.Should().Be("Brush.Ready");
        var hook = vm.MarkerRows.Single(r => r.Marker == CueMarker.HookIn);
        hook.HasValue.Should().BeTrue("hook detecte a l'analyse");
        hook.OriginText.Should().Be("auto");
        hook.ResetLabel.Should().Be("Auto");
        hook.CanReset.Should().BeFalse("deja a la valeur automatique");
        var anchor = vm.MarkerRows.Single(r => r.Marker == CueMarker.Anchor);
        anchor.HasValue.Should().BeFalse();
        anchor.ValueText.Should().Be("—");
        anchor.OriginText.Should().Be("non posé");
        anchor.ResetLabel.Should().Be("Effacer");
        vm.MarkerRows.All(r => !string.IsNullOrEmpty(r.Label) && !string.IsNullOrEmpty(r.Hint)).Should().BeTrue("couleur toujours doublee d'un libelle");
        vm.HookText.Should().Contain("1:00.00").And.Contain("10 s");
        vm.LoopText.Should().Be("pas de boucle");
    }

    [Fact]
    public async Task Row_buttons_set_nudge_reset_and_test_the_marker()
    {
        var (vm, store, audio) = await Create();
        var intro2 = vm.MarkerRows.Single(r => r.Marker == CueMarker.Intro2);
        vm.Seek(12_000);
        intro2.SetHereCommand.Execute(null);
        vm.SelectedMarker.Should().Be(CueMarker.Intro2);
        vm.Intro2Ms.Should().Be(12_000);
        intro2.IsManual.Should().BeTrue();
        intro2.OriginText.Should().Be("manuel");
        vm.IsDirty.Should().BeTrue();

        intro2.NudgeCommand.Execute(100);
        vm.Intro2Ms.Should().Be(12_100);
        intro2.NudgeCommand.Execute(-100);
        vm.Intro2Ms.Should().Be(12_000);

        // Intro 2 se pose apres la fin d'intro ; Intro 3 apres Intro 2.
        vm.MoveMarker(CueMarker.IntroEnd, 14_000);
        vm.MoveMarker(CueMarker.Intro2, 13_000);
        vm.Intro2Ms.Should().Be(14_000, "borne par la fin d'intro");
        vm.MoveMarker(CueMarker.Intro3, 10_000);
        vm.Intro3Ms.Should().Be(14_000, "borne par Intro 2");
        vm.HasErrors.Should().BeFalse();

        intro2.TestCommand.Execute(null);
        audio.Plays.Last().Should().Be((11_000, 16_000), "3 s avant, 2 s apres");
        vm.MarkerRows.Single(r => r.Marker == CueMarker.CueOut).TestCommand.Execute(null);
        audio.Plays.Last().Should().Be((179_500, 184_500), "5 s jusqu'au cue-out");

        vm.SaveCommand.CanExecute(null).Should().BeTrue();
        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved!.Intro2Ms.Should().Be(14_000);
        store.LastSaved.Intro3Ms.Should().Be(14_000);
        store.LastSaved.IntroEndMs.Should().Be(14_000);
        store.LastSaved.HookInMs.Should().BeNull("le hook n'a pas ete touche : il reste automatique");
        store.LastSaved.AnchorMs.Should().BeNull();

        intro2.ResetCommand.Execute(null);
        vm.Intro2Ms.Should().BeNull("pas de valeur automatique : EFFACER");
        intro2.HasValue.Should().BeFalse();
        vm.IsDirty.Should().BeTrue();
    }

    [Fact]
    public async Task Hook_and_loop_move_as_pairs_and_reset_together()
    {
        var (vm, store, audio) = await Create();
        vm.MoveMarker(CueMarker.HookIn, 100_000);
        vm.HookInMs.Should().Be(100_000);
        vm.HookOutMs.Should().Be(110_000, "la fin suit quand elle etait avant le debut");
        vm.IsManual(CueMarker.HookIn).Should().BeTrue();
        vm.IsManual(CueMarker.HookOut).Should().BeTrue();
        vm.MoveMarker(CueMarker.HookOut, 104_000);
        vm.HookOutMs.Should().Be(104_000);
        vm.PlayHookCommand.Execute(null);
        audio.Plays.Last().Should().Be((100_000, 104_000));
        vm.SetHookFadeCommand.Execute(500);
        vm.HookText.Should().Contain("4 s").And.MatchRegex("0[,.]5 s");

        vm.MoveMarker(CueMarker.LoopOut, 50_000);
        vm.LoopInMs.Should().Be(42_000, "un debut de boucle est cree 8 s avant");
        vm.LoopOutMs.Should().Be(50_000);
        vm.PlayLoopCommand.Execute(null);
        audio.Plays.Last().Should().Be((42_000, 50_000));

        vm.MoveMarker(CueMarker.Anchor, 130_000);
        vm.AnchorMs.Should().Be(130_000);
        vm.HasErrors.Should().BeFalse();
        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved!.HookInMs.Should().Be(100_000);
        store.LastSaved.HookOutMs.Should().Be(104_000);
        store.LastSaved.HookFadeMs.Should().Be(500);
        store.LastSaved.LoopInMs.Should().Be(42_000);
        store.LastSaved.LoopOutMs.Should().Be(50_000);
        store.LastSaved.AnchorMs.Should().Be(130_000);

        vm.MarkerRows.Single(r => r.Marker == CueMarker.HookOut).ResetCommand.Execute(null);
        vm.HookInMs.Should().Be(60_000, "retour au hook detecte, les deux bornes ensemble");
        vm.HookOutMs.Should().Be(70_000);
        vm.HookFadeMs.Should().Be(1500);
        vm.MarkerRows.Single(r => r.Marker == CueMarker.LoopIn).ResetCommand.Execute(null);
        vm.LoopInMs.Should().BeNull();
        vm.LoopOutMs.Should().BeNull();
        vm.LoopText.Should().Be("pas de boucle");
    }

    [Fact]
    public async Task Invalid_extended_markers_block_saving_with_a_readable_message()
    {
        var (vm, _, _) = await Create();
        vm.MoveMarker(CueMarker.Anchor, 130_000);
        vm.MoveMarker(CueMarker.CueOut, 120_000);
        vm.HasErrors.Should().BeTrue();
        vm.ErrorsText.Should().Contain("ancre");
        vm.SaveCommand.CanExecute(null).Should().BeFalse();
        vm.MarkerRows.Single(r => r.Marker == CueMarker.Anchor).ResetCommand.Execute(null);
        vm.HasErrors.Should().BeFalse();
    }

    private static DeckViewModel Deck()
    {
        var deck = new DeckViewModel("A", "F1", new DeckActions(_ => { }, _ => { }, _ => { }));
        deck.Item = new PlaylistItemViewModel(1, ItemType.Music, "Dua Lipa", "Houdini", TimeSpan.FromSeconds(185), TimeSpan.FromSeconds(8), TimeSpan.Zero, "Current");
        deck.State = DeckState.Playing;
        return deck;
    }

    private static MediaCueDto Cues(int? intro2, int? intro3)
    {
        var auto = new CuePointsDto(0, 185_000, 8000, 179_000, 181_000, null, null, 0, Intro2Ms: intro2, Intro3Ms: intro3);
        return new MediaCueDto(1, "Houdini", "Dua Lipa", "x", 185_000, auto, ManualCuesDto.Empty, auto, null, null, null);
    }

    [Fact]
    public void Deck_intro_countdown_moves_to_the_next_intro_point()
    {
        var deck = Deck();
        deck.SetCues(Cues(12_000, 16_000));
        deck.IntroPointsMs.Should().Equal(8000, 12_000, 16_000);
        deck.Position = TimeSpan.FromSeconds(2);
        deck.IsInIntro.Should().BeTrue();
        deck.IntroLabel.Should().Be("INTRO 1");
        deck.IntroSecondsText.Should().Be("6");
        deck.Position = TimeSpan.FromSeconds(9);
        deck.IsInIntro.Should().BeTrue("Intro 2 est encore devant");
        deck.IntroLabel.Should().Be("INTRO 2");
        deck.IntroSecondsText.Should().Be("3");
        deck.Position = TimeSpan.FromSeconds(13);
        deck.IntroLabel.Should().Be("INTRO 3");
        deck.IntroRemaining.Should().Be(TimeSpan.FromSeconds(3));
        deck.Position = TimeSpan.FromSeconds(17);
        deck.IsInIntro.Should().BeFalse("plus aucun point d'intro devant");
        deck.IntroSecondsText.Should().Be("");
    }

    [Fact]
    public void Deck_with_a_single_intro_keeps_the_plain_label_and_no_cues_falls_back_to_the_line()
    {
        var deck = Deck();
        deck.SetCues(Cues(null, null));
        deck.Position = TimeSpan.FromSeconds(3);
        deck.IntroLabel.Should().Be("INTRO");
        deck.IntroSecondsText.Should().Be("5");
        deck.SetCues(null);
        deck.IntroPointsMs.Should().BeEmpty();
        deck.IsInIntro.Should().BeTrue("l'intro de la ligne de playlist (8 s) sert de repli");
        deck.IntroSecondsText.Should().Be("5");
        deck.Position = TimeSpan.FromSeconds(9);
        deck.IsInIntro.Should().BeFalse();
    }
}
