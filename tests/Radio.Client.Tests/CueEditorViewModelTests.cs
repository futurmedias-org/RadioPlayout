using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>L'editeur de cue se teste sans UI : magasin en memoire, pre-ecoute bouchonnee, horloge manuelle.</summary>
public class CueEditorViewModelTests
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
        public List<(string Path, int Start, int? End)> Plays = new();
        public bool IsAvailable => true;
        public bool IsPlaying { get; set; }
        public int PositionMs { get; set; }
        public (float Left, float Right) Peak { get; set; }
        public void Play(string path, int startMs, int? endMs, float gainDb) { Plays.Add((path, startMs, endMs)); IsPlaying = true; PositionMs = startMs; }
        public void Stop() => IsPlaying = false;
    }

    private static readonly string ExistingFile = System.IO.Path.GetTempFileName();

    private static MediaCueDto Item()
    {
        var auto = new CuePointsDto(120, 184_500, null, 179_000, 181_000, null, null, -3.5f);
        return new MediaCueDto(42, "Houdini", "Dua Lipa", ExistingFile, 185_000, auto, ManualCuesDto.Empty, CueRules.Effective(auto, ManualCuesDto.Empty, 185_000), -14.5, 3.5,
            new WaveformDto(185_000, 20, new byte[9250]));
    }

    private static async Task<(CueEditorViewModel vm, FakeStore store, FakeAudition audio, ManualUiClock clock)> Create()
    {
        var store = new FakeStore(Item());
        var audio = new FakeAudition();
        var clock = new ManualUiClock();
        var vm = new CueEditorViewModel(store, audio, clock);
        await vm.LoadAsync(42);
        return (vm, store, audio, clock);
    }

    [Fact]
    public async Task Load_exposes_effective_markers_waveform_and_origin_flags()
    {
        var (vm, _, _, _) = await Create();
        vm.Title.Should().Be("Houdini");
        vm.CueInMs.Should().Be(120);
        vm.CueOutMs.Should().Be(184_500);
        vm.SegueMs.Should().Be(181_000);
        vm.IntroEndMs.Should().BeNull();
        vm.Peaks.Should().HaveCount(9250);
        vm.CueInIsManual.Should().BeFalse();
        vm.IsDirty.Should().BeFalse();
        vm.SaveCommand.CanExecute(null).Should().BeFalse();
        vm.AirLengthText.Should().Be("3:00.88", "segue - cue-in = 180 880 ms");
        vm.CanAudition.Should().BeTrue();
    }

    [Fact]
    public async Task Moving_a_marker_makes_it_manual_dirty_and_keeps_order()
    {
        var (vm, _, _, _) = await Create();
        vm.MoveMarker(CueMarker.Segue, 170_000);
        vm.SegueMs.Should().Be(170_000);
        vm.SegueIsManual.Should().BeTrue();
        vm.IsDirty.Should().BeTrue();
        vm.HasErrors.Should().BeFalse();

        vm.MoveMarker(CueMarker.CueOut, 160_000);
        vm.CueOutMs.Should().Be(160_000);
        vm.SegueMs.Should().Be(160_000, "le segue ne peut pas depasser le cue-out : il est pousse");
        vm.OutroStartMs.Should().Be(160_000);

        vm.MoveMarker(CueMarker.CueIn, 170_000);
        vm.CueInMs.Should().Be(159_990, "le cue-in reste 10 ms avant le cue-out");

        vm.MoveMarker(CueMarker.IntroEnd, 1_000_000);
        vm.IntroEndMs.Should().Be(vm.SegueMs, "l'intro est bornee par le segue");
        vm.MoveMarker(CueMarker.IntroEnd, -50);
        vm.IntroEndMs.Should().Be(vm.CueInMs);
    }

    [Fact]
    public async Task Nudge_and_set_at_playhead_act_on_the_selected_marker()
    {
        var (vm, _, _, _) = await Create();
        vm.SelectMarkerCommand.Execute(CueMarker.CueIn);
        vm.NudgeCommand.Execute(100);
        vm.CueInMs.Should().Be(220);
        vm.NudgeCommand.Execute(-1000);
        vm.CueInMs.Should().Be(0, "borne a 0");
        vm.SelectMarkerCommand.Execute(CueMarker.Segue);
        vm.Seek(150_000);
        vm.SetAtPlayheadCommand.Execute(null);
        vm.SegueMs.Should().Be(150_000);
        vm.SegueIsManual.Should().BeTrue();
    }

    [Fact]
    public async Task Reset_returns_the_selected_marker_to_its_automatic_value()
    {
        var (vm, _, _, _) = await Create();
        vm.MoveMarker(CueMarker.Segue, 100_000);
        vm.SelectMarkerCommand.Execute(CueMarker.Segue);
        vm.ResetSelectedCommand.Execute(null);
        vm.SegueMs.Should().Be(181_000);
        vm.SegueIsManual.Should().BeFalse();
        vm.IsDirty.Should().BeTrue("l'annulation d'une surcharge est une modification a enregistrer");
    }

    [Fact]
    public async Task Save_sends_only_manual_overrides_and_revert_all_restores_the_loaded_state()
    {
        var (vm, store, _, _) = await Create();
        vm.MoveMarker(CueMarker.Segue, 170_000);
        vm.MoveMarker(CueMarker.CueIn, 0);
        vm.SetGainCommand.Execute(-2.0);
        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved.Should().NotBeNull();
        store.LastSaved!.SegueMs.Should().Be(170_000);
        store.LastSaved.CueInMs.Should().Be(0);
        store.LastSaved.CueOutMs.Should().BeNull("jamais touche : pas de surcharge");
        store.LastSaved.GainOverrideDb.Should().Be(-2.0);
        vm.IsDirty.Should().BeFalse();
        vm.Status.Should().Contain("enregistrés");

        vm.MoveMarker(CueMarker.CueOut, 100_000);
        vm.IsDirty.Should().BeTrue();
        vm.RevertAllCommand.Execute(null);
        vm.CueOutMs.Should().Be(184_500);
        vm.SegueMs.Should().Be(170_000, "la valeur enregistree est conservee");
        vm.IsDirty.Should().BeFalse();
    }

    [Fact]
    public async Task Invalid_state_blocks_save_and_shows_errors()
    {
        var (vm, store, _, _) = await Create();
        // Gain hors bornes via la commande : borne a +20 donc valide ; on force une erreur via un fondu absurde
        vm.SetFadeOutCommand.Execute(45_000);
        vm.HasErrors.Should().BeTrue();
        vm.ErrorsText.Should().Contain("fondu");
        vm.SaveCommand.CanExecute(null).Should().BeFalse();
        store.LastSaved.Should().BeNull();
    }

    [Fact]
    public async Task SetFadeOut_with_the_current_value_neither_pushes_undo_nor_dirties_but_renotifies()
    {
        var (vm, _, _, _) = await Create();
        int initial = vm.FadeOutMs ?? 0;

        // Un vrai changement : une entree d'annulation, ● affiche
        vm.SetFadeOutCommand.Execute(2000);
        vm.FadeOutMs.Should().Be(2000);
        vm.IsDirty.Should().BeTrue();
        vm.UndoCommand.CanExecute(null).Should().BeTrue();

        // Re-clic sur le segment deja actif : la liaison OneWay doit etre reaffirmee, rien d'autre ne bouge
        var raised = new List<string?>();
        vm.PropertyChanged += (_, e) => raised.Add(e.PropertyName);
        vm.SetFadeOutCommand.Execute(2000);
        raised.Should().Contain(nameof(CueEditorViewModel.FadeOutMs), "le ToggleButton s'est decoche tout seul : il faut le re-enfoncer");
        vm.FadeOutMs.Should().Be(2000);

        // Une seule annulation suffit a revenir a l'etat charge : le re-clic n'a pas empile d'entree vide
        vm.UndoCommand.Execute(null);
        (vm.FadeOutMs ?? 0).Should().Be(initial);
        vm.UndoCommand.CanExecute(null).Should().BeFalse();
        vm.IsDirty.Should().BeFalse();

        // Sur un etat propre, re-cliquer la valeur courante ne salit pas non plus
        raised.Clear();
        vm.SetFadeOutCommand.Execute(initial);
        raised.Should().Contain(nameof(CueEditorViewModel.FadeOutMs));
        vm.IsDirty.Should().BeFalse();
        vm.UndoCommand.CanExecute(null).Should().BeFalse();
    }

    [Fact]
    public async Task Audition_commands_play_the_right_ranges_and_the_playhead_follows()
    {
        var (vm, _, audio, clock) = await Create();
        vm.PlayIntroCommand.Execute(null);
        audio.Plays.Last().Should().Be((ExistingFile, 120, 184_500), "sans intro, on ecoute jusqu'au cue-out");
        vm.MoveMarker(CueMarker.IntroEnd, 12_000);
        vm.PlayIntroCommand.Execute(null);
        audio.Plays.Last().Should().Be((ExistingFile, 120, 12_000));
        vm.PlaySegueCommand.Execute(null);
        audio.Plays.Last().Should().Be((ExistingFile, 178_000, 184_500), "« ▶ Fin » : 3 s avant le segue jusqu'au cue-out");
        vm.PlayEndCommand.Execute(null);
        audio.Plays.Last().Start.Should().Be(179_500);

        audio.PositionMs = 180_000;
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.PlayheadMs.Should().Be(180_000);
        vm.IsPlaying.Should().BeTrue();
        audio.IsPlaying = false;
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.IsPlaying.Should().BeFalse();

        vm.TogglePlayCommand.Execute(null);
        audio.Plays.Last().Start.Should().Be(vm.PlayheadMs);
        vm.TogglePlayCommand.Execute(null);
        audio.IsPlaying.Should().BeFalse();
    }

    [Fact]
    public async Task Audition_is_refused_when_the_file_is_missing_on_this_workstation()
    {
        var store = new FakeStore(Item() with { FilePath = @"Z:\nexiste\pas.flac" });
        var audio = new FakeAudition();
        var vm = new CueEditorViewModel(store, audio, new ManualUiClock());
        await vm.LoadAsync(42);
        vm.CanAudition.Should().BeFalse();
        vm.TransportState.Should().Be(CueTransportState.Unavailable);
        vm.PlayFromPlayheadCommand.Execute(null);
        audio.Plays.Should().BeEmpty();
        vm.Status.Should().Contain("indisponible").And.Contain("fichier absent");
    }

    [Fact]
    public async Task Zoom_keeps_the_anchor_in_place_and_stays_inside_the_file()
    {
        var (vm, _, _, _) = await Create();
        vm.ViewLengthMs.Should().Be(185_000);
        vm.Zoom(2, 100_000);
        vm.ViewLengthMs.Should().Be(92_500);
        (vm.ViewStartMs + vm.ViewLengthMs).Should().BeLessThanOrEqualTo(185_000);
        vm.ViewStartMs.Should().BeInRange(50_000, 60_000);
        vm.Zoom(100, 0);
        vm.ViewLengthMs.Should().Be(2000, "zoom minimal 2 s");
        vm.ViewStartMs.Should().Be(0);
        vm.Scroll(-5000);
        vm.ViewStartMs.Should().Be(0);
        vm.ZoomAllCommand.Execute(null);
        vm.ViewLengthMs.Should().Be(185_000);
        vm.SelectMarkerCommand.Execute(CueMarker.Segue);
        vm.ZoomSelectedCommand.Execute(null);
        vm.ViewLengthMs.Should().Be(20_000);
        vm.ViewStartMs.Should().Be(165_000, "borne a la fin du fichier");
    }

    [Fact]
    public void Demo_store_round_trips_manual_cues()
    {
        var store = new DemoCueStore();
        var item = new PlaylistItemViewModel(7, ItemType.Music, "A", "B", TimeSpan.FromSeconds(200), TimeSpan.FromSeconds(10), TimeSpan.Zero, "Gold");
        store.Register(item);
        var dto = store.GetAsync(7).Result!;
        dto.Waveform!.Peaks.Length.Should().Be(10_000);
        var saved = store.SaveAsync(7, ManualCuesDto.Empty with { SegueMs = 190_000 }).Result;
        saved.Effective.SegueMs.Should().Be(190_000);
        var act = () => store.SaveAsync(7, ManualCuesDto.Empty with { CueInMs = 199_990, SegueMs = 100 });
        act.Should().ThrowAsync<ArgumentException>();
    }
}
