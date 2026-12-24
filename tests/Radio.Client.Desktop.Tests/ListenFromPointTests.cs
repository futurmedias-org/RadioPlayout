using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using FluentAssertions;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Ecouter exactement depuis le point. L'ecoute « autour » d'un marqueur part quelques secondes avant (P : 3 s, 5 s pour la fin ;
/// mix : 10 s) ; Maj+P part du point lui-meme, dans l'editeur de cue (le marqueur choisi) et dans l'editeur de mix (l'enchainement : le
/// suivant demarre aussitot). Ecoutes bouchonnees : on verifie ce qui est demande a l'auditionneur, pas ce qu'on entend.
/// </summary>
public sealed class ListenFromPointTests
{
    private sealed class FakeCueStore : ICueStore
    {
        public readonly Dictionary<long, MediaCueDto> Items = new();
        public Task<MediaCueDto?> GetAsync(long id, CancellationToken ct = default) => Task.FromResult(Items.GetValueOrDefault(id));
        public Task<MediaCueDto> SaveAsync(long id, ManualCuesDto manual, CancellationToken ct = default) => Task.FromResult(Items[id]);
    }

    private sealed class FakeCueAudition : ICueAudition
    {
        public readonly List<(int Start, int? End)> Plays = new();
        public bool IsAvailable => true;
        public bool IsPlaying { get; set; }
        public int PositionMs { get; set; }
        public (float Left, float Right) Peak { get; set; }
        public void Play(string path, int startMs, int? endMs, float gainDb) { Plays.Add((startMs, endMs)); IsPlaying = true; PositionMs = startMs; }
        public void Stop() => IsPlaying = false;
    }

    private sealed class FakeMixAudition : IMixAudition
    {
        public readonly List<MixAuditionRequest> Requests = new();
        public bool IsAvailable => true;
        public bool IsPlaying { get; set; }
        public int? PreviousPositionMs { get; set; }
        public int? NextPositionMs { get; set; }
        public (float Left, float Right) Peak { get; set; }
        public void PlayTransition(MixAuditionRequest request) { Requests.Add(request); IsPlaying = true; }
        public void Stop() => IsPlaying = false;
    }

    private static readonly string FileA = Path.GetTempFileName();
    private static readonly string FileB = Path.GetTempFileName();

    private static MediaCueDto Media(long id, string path, int durationMs, CuePointsDto auto)
        => new(id, "Titre " + id, "Artiste", path, durationMs, auto, ManualCuesDto.Empty, CueRules.Effective(auto, ManualCuesDto.Empty, durationMs), -14, 2,
            new WaveformDto(durationMs, 20, new byte[durationMs / 20]));

    private static async Task<(CueEditorViewModel Vm, FakeCueAudition Audio)> OpenCue()
    {
        var store = new FakeCueStore();
        store.Items[42] = Media(42, FileA, 185_000, new CuePointsDto(120, 184_500, 20_000, 179_000, 181_000, null, null, -3.5f));
        var audio = new FakeCueAudition();
        var vm = new CueEditorViewModel(store, audio, new ManualUiClock());
        await vm.LoadAsync(42);
        return (vm, audio);
    }

    [Fact]
    public async Task Cue_editor_shift_p_plays_exactly_from_the_chosen_marker_while_p_keeps_its_lead()
    {
        var (vm, audio) = await OpenCue();
        vm.SelectMarkerCommand.Execute(CueMarker.Segue);

        vm.HandleKey("P").Should().BeTrue();
        audio.Plays[^1].Start.Should().Be(181_000 - 3000, "P garde l'extrait d'antenne, 3 s avant l'enchainement");

        vm.HandleKey("Shift+P").Should().BeTrue("Maj+P ecoute depuis le marqueur choisi");
        audio.Plays[^1].Start.Should().Be(181_000, "exactement depuis le point, sans avance");
        vm.PlayheadMs.Should().Be(181_000);

        vm.SelectMarkerCommand.Execute(CueMarker.CueOut);
        vm.PlayFromSelectedCommand.Execute(null);
        audio.Plays[^1].Start.Should().Be(184_500, "la fin aussi, sans les 5 s d'avance de P");
    }

    [Fact]
    public async Task Cue_editor_play_from_an_unset_marker_says_so_instead_of_playing_the_start()
    {
        var (vm, audio) = await OpenCue();
        vm.SelectMarkerCommand.Execute(CueMarker.Anchor);
        vm.PlayFromSelectedCommand.Execute(null);
        audio.Plays.Should().BeEmpty("un marqueur non pose n'a pas de point d'ou partir");
        vm.Status.Should().Be("Marqueur non posé");
    }

    private static PlaylistItemViewModel Item(long id, long mediaId)
        => new(id, ItemType.Music, "Artiste", "Titre " + mediaId, TimeSpan.FromSeconds(200), TimeSpan.Zero, TimeSpan.Zero, "Musique") { MediaItemId = mediaId, Status = ItemStatus.Queued };

    [Fact]
    public async Task Mix_editor_listens_from_the_mix_point_itself_and_keeps_the_ten_second_lead_on_p()
    {
        var store = new FakeCueStore();
        store.Items[10] = Media(10, FileA, 200_000, new CuePointsDto(500, 199_000, 8000, 190_000, 195_000, null, 3000, -1f));
        store.Items[11] = Media(11, FileB, 180_000, new CuePointsDto(200, 179_500, 6000, null, 175_000, 1500, null, 0f));
        var audio = new FakeMixAudition();
        using var vm = new MixEditorViewModel(store, audio, new ManualUiClock(), (_, _) => Task.FromResult<string?>(null));
        await vm.OpenAsync(Item(1, 10), Item(2, 11));

        vm.PlayTransitionCommand.Execute(null);
        audio.Requests[^1].PreviousStartMs.Should().Be(185_000, "l'ecoute de la transition garde ses 10 s d'avance");

        vm.PlayFromSegueCommand.Execute(null);
        var r = audio.Requests[^1];
        r.PreviousStartMs.Should().Be(195_000, "le precedent repart exactement a l'enchainement");
        r.PreviousSegueMs.Should().Be(195_000, "le suivant est arme sur ce point : il demarre aussitot");
        r.PreviousFadeOutMs.Should().Be(3000, "le fondu de sortie du precedent s'entend comme a l'antenne");
        r.NextCueInMs.Should().Be(200);
        r.NextFadeInMs.Should().Be(1500);
        vm.IsPlaying.Should().BeTrue();
    }

    [Fact]
    public void Shift_p_is_listed_in_both_editors_without_contradiction()
    {
        ShortcutCatalog.UsesIn(ShortcutScope.CueEditor).Should().Contain(u => u.Gesture == "Shift+P");
        ShortcutCatalog.UsesIn(ShortcutScope.MixEditor).Should().Contain(u => u.Gesture == "Shift+P");
        ShortcutCatalog.Contradictions().Should().BeEmpty("une touche, un sens (regle T6)");
        EditorKeys.Gesture(new KeyChord("P", Radio.Client.Presentation.Shortcuts.KeyModifiers.Shift)).Should().Be("Shift+P");
    }

    [AvaloniaFact]
    public async Task Both_editors_show_a_listen_from_the_point_button_and_route_shift_p()
    {
        await using var post = new DemoPost(1600, 900);
        post.Main.SelectedItem = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Duration > TimeSpan.FromSeconds(60));
        post.Main.OpenCueEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(5);
        var cue = post.Shell.CueEditor.Editor!;
        post.Find<Button>("PlayFromSelected")!.Command.Should().BeSameAs(cue.PlayFromSelectedCommand, "le bouton « ▶ Depuis le marqueur » de l'editeur de cue");
        cue.SelectMarkerCommand.Execute(CueMarker.Segue);
        post.Window.KeyPress(Key.P, RawInputModifiers.Shift, PhysicalKey.None, null);
        post.Tick();
        cue.PlayheadMs.Should().Be(cue.SegueMs!.Value, "Maj+P place l'ecoute exactement sur le marqueur choisi");
        cue.StopAudition();

        post.Main.OpenMixEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(3);
        var mix = post.Shell.MixEditor.Editor!;
        post.Find<Button>("PlayFromSegue")!.Command.Should().BeSameAs(mix.PlayFromSegueCommand, "le bouton « ▶ Depuis l'enchaînement » de l'editeur de mix");
    }
}
