using System.IO;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>Éditeur de mix sans UI : magasin de marqueurs en memoire, ecoute bouchonnee, application enregistree.</summary>
public sealed class MixEditorViewModelTests
{
    private sealed class FakeCueStore : ICueStore
    {
        public readonly Dictionary<long, MediaCueDto> Items = new();
        public readonly List<(long Id, ManualCuesDto Manual)> Saved = new();
        public Task<MediaCueDto?> GetAsync(long id, CancellationToken ct = default) => Task.FromResult(Items.GetValueOrDefault(id));
        public Task<MediaCueDto> SaveAsync(long id, ManualCuesDto manual, CancellationToken ct = default)
        {
            Saved.Add((id, manual));
            var d = Items[id];
            var updated = d with { Manual = manual, Effective = CueRules.Effective(d.Auto, manual, d.DurationMs) };
            Items[id] = updated;
            return Task.FromResult(updated);
        }
    }

    private sealed class FakeMixAudition : IMixAudition
    {
        public MixAuditionRequest? Last;
        public int Stops;
        public bool IsAvailable => true;
        public bool IsPlaying { get; set; }
        public int? PreviousPositionMs { get; set; }
        public int? NextPositionMs { get; set; }
        public (float Left, float Right) Peak { get; set; }
        public void PlayTransition(MixAuditionRequest request) { Last = request; IsPlaying = true; }
        public void Stop() { IsPlaying = false; Stops++; }
    }

    private static readonly string FileA = Path.GetTempFileName();
    private static readonly string FileB = Path.GetTempFileName();

    private static MediaCueDto Media(long id, string path, int durationMs, CuePointsDto auto)
        => new(id, "Titre " + id, "Artiste", path, durationMs, auto, ManualCuesDto.Empty, CueRules.Effective(auto, ManualCuesDto.Empty, durationMs), -14, 2, new WaveformDto(durationMs, 20, new byte[durationMs / 20]));

    private static (MixEditorViewModel Vm, FakeCueStore Store, FakeMixAudition Audio, List<(long, CuePointsDto)> Applied, ManualUiClock Clock) Build(CuePointsDto? lineCuesPrev = null)
    {
        var store = new FakeCueStore();
        store.Items[10] = Media(10, FileA, 200_000, new CuePointsDto(500, 199_000, 8000, 190_000, 195_000, null, 3000, -1f));
        store.Items[11] = Media(11, FileB, 180_000, new CuePointsDto(200, 179_500, 6000, null, 175_000, null, null, 0f));
        var audio = new FakeMixAudition();
        var applied = new List<(long, CuePointsDto)>();
        var clock = new ManualUiClock();
        var vm = new MixEditorViewModel(store, audio, clock, (id, cues) => { applied.Add((id, cues)); return Task.FromResult<string?>(id == 999 ? "refus" : null); });
        return (vm, store, audio, applied, clock);
    }

    private static PlaylistItemViewModel Item(long id, long mediaId, ItemStatus status, CuePointsDto? cues = null)
        => new(id, ItemType.Music, "Artiste", "Titre " + mediaId, TimeSpan.FromSeconds(200), TimeSpan.Zero, TimeSpan.Zero, "Musique") { MediaItemId = mediaId, Status = status, Cues = cues };

    [Fact]
    public async Task Open_uses_line_cues_when_known_else_media_effective_and_frames_the_transition()
    {
        var (vm, _, _, _, _) = Build();
        var lineCues = new CuePointsDto(500, 199_000, 8000, 190_000, 192_000, null, 2000, -1f); // segue de ligne different du media
        await vm.OpenAsync(Item(1, 10, ItemStatus.Queued, lineCues), Item(2, 11, ItemStatus.Queued));
        vm.IsLoaded.Should().BeTrue();
        vm.SegueMs.Should().Be(192_000, "les marqueurs de ligne priment");
        vm.PrevFadeOutMs.Should().Be(2000);
        vm.NextCueInMs.Should().Be(200, "le suivant sans marqueurs de ligne : effectifs du media");
        vm.OverlapText.Should().Be("Chevauchement 7 s");
        vm.ViewStartMs.Should().Be(192_000 - 30_000);
        vm.ViewLengthMs.Should().Be(60_000);
        vm.IsDirty.Should().BeFalse();
        vm.ResetCommand.CanExecute(null).Should().BeTrue("les valeurs du media (segue 195 s) different de la ligne");
        vm.CanAudition.Should().BeTrue();
        vm.PrevPeaks.Should().HaveCount(10_000);
    }

    [Fact]
    public async Task Handles_move_by_drag_and_nudge_and_apply_writes_both_lines()
    {
        var (vm, _, _, applied, _) = Build();
        await vm.OpenAsync(Item(1, 10, ItemStatus.Queued), Item(2, 11, ItemStatus.Queued));
        vm.MoveHandleToCommand.Execute(new MixHandleMove(MixHandle.Segue, 193_000));
        vm.SegueMs.Should().Be(193_000);
        vm.SelectedHandle.Should().Be(MixHandle.Segue);
        vm.IsDirty.Should().BeTrue();
        vm.MoveHandle(MixHandle.PrevFadeEnd, 195_500);
        vm.PrevFadeOutMs.Should().Be(2500);
        vm.MoveHandle(MixHandle.NextFadeEnd, 194_200);
        vm.NextFadeInMs.Should().Be(1200);
        vm.MoveHandle(MixHandle.NextCueIn, 192_000);
        vm.NextCueInMs.Should().Be(1200, "tirer la forme d'onde du suivant d'1 s vers la gauche = cue-in 1 s plus tard");
        vm.SelectHandleCommand.Execute(MixHandle.PrevCueOut);
        vm.NudgeCommand.Execute(-1000);
        vm.PrevCueOutMs.Should().Be(198_000);
        vm.HasErrors.Should().BeFalse();

        vm.ApplyCommand.CanExecute(null).Should().BeTrue();
        await vm.ApplyCommand.ExecuteAsync(null);
        applied.Should().HaveCount(2);
        applied[0].Item1.Should().Be(1);
        applied[0].Item2.SegueMs.Should().Be(193_000);
        applied[0].Item2.CueOutMs.Should().Be(198_000);
        applied[0].Item2.FadeOutMs.Should().Be(2500);
        applied[1].Item1.Should().Be(2);
        applied[1].Item2.CueInMs.Should().Be(1200);
        applied[1].Item2.FadeInMs.Should().Be(1200);
        vm.IsDirty.Should().BeFalse("la transition appliquee devient la reference");
        vm.Status.Should().Contain("appliquée");
    }

    [Fact]
    public async Task Listening_plays_ten_seconds_before_the_segue_and_playheads_follow_the_timeline()
    {
        var (vm, _, audio, _, clock) = Build();
        await vm.OpenAsync(Item(1, 10, ItemStatus.Playing), Item(2, 11, ItemStatus.Queued));
        vm.PreviousIsOnAir.Should().BeTrue();
        vm.PlayTransitionCommand.Execute(null);
        audio.Last.Should().NotBeNull();
        audio.Last!.PreviousStartMs.Should().Be(185_000);
        audio.Last.PreviousSegueMs.Should().Be(195_000);
        audio.Last.PreviousCueOutMs.Should().Be(199_000);
        audio.Last.PreviousFadeOutMs.Should().Be(3000);
        audio.Last.NextCueInMs.Should().Be(200);
        audio.Last.PreviousGainDb.Should().Be(-1f);
        vm.IsPlaying.Should().BeTrue();

        audio.PreviousPositionMs = 196_000;
        audio.NextPositionMs = 1200; // 1 s apres le cue-in du suivant
        clock.Advance(TimeSpan.FromMilliseconds(100));
        vm.PrevPlayheadMs.Should().Be(196_000);
        vm.NextPlayheadMs.Should().Be(196_000, "meme instant sur l'axe : segue + (position - cue-in)");

        vm.SegueAtPlayheadCommand.Execute(null);
        vm.SegueMs.Should().Be(196_000, "DÉPART ICI pose le segue a la tete du precedent");

        audio.IsPlaying = false;
        clock.Advance(TimeSpan.FromMilliseconds(100));
        vm.IsPlaying.Should().BeFalse();
        vm.PrevPlayheadMs.Should().BeNull();
    }

    [Fact]
    public async Task Reset_returns_to_media_values_revert_to_the_line_and_apply_to_media_saves_manual_cues()
    {
        var (vm, store, _, applied, _) = Build();
        var lineCues = new CuePointsDto(500, 199_000, 8000, 190_000, 192_000, null, 2000, -1f);
        await vm.OpenAsync(Item(1, 10, ItemStatus.Queued, lineCues), Item(2, 11, ItemStatus.Queued));
        vm.ResetCommand.Execute(null);
        vm.SegueMs.Should().Be(195_000, "valeurs du titre");
        vm.PrevFadeOutMs.Should().Be(3000);
        vm.RevertCommand.Execute(null);
        vm.SegueMs.Should().Be(192_000, "valeurs de la ligne au chargement");
        vm.IsDirty.Should().BeFalse();

        vm.MoveHandle(MixHandle.Segue, 191_000);
        vm.MoveHandle(MixHandle.NextFadeEnd, 191_800);
        await vm.ApplyToMediaCommand.ExecuteAsync(null);
        store.Saved.Should().HaveCount(2);
        store.Saved[0].Id.Should().Be(10);
        store.Saved[0].Manual.SegueMs.Should().Be(191_000);
        store.Saved[0].Manual.CueOutMs.Should().Be(199_000);
        store.Saved[0].Manual.FadeOutMs.Should().Be(2000);
        store.Saved[1].Id.Should().Be(11);
        store.Saved[1].Manual.CueInMs.Should().Be(200);
        store.Saved[1].Manual.FadeInMs.Should().Be(800);
        applied.Should().HaveCount(2, "les lignes suivent aussi");
        vm.ResetCommand.CanExecute(null).Should().BeFalse("les titres portent maintenant ces valeurs");
        vm.Status.Should().Contain("titres");
    }

    [Fact]
    public async Task Refusal_from_the_air_controller_is_shown_and_keeps_the_edit_pending()
    {
        var (vm, _, _, _, _) = Build();
        await vm.OpenAsync(Item(999, 10, ItemStatus.Queued), Item(2, 11, ItemStatus.Queued));
        vm.MoveHandle(MixHandle.Segue, 193_000);
        await vm.ApplyCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("refus");
        vm.IsDirty.Should().BeTrue();
    }

    [Fact]
    public async Task Enter_applies_then_closes_saving_to_the_titles_is_confirmed_and_texts_use_the_glossary()
    {
        var (vm, store, _, applied, _) = Build();
        var dialogs = new StubDialogService { Answer = false };
        vm.Dialogs = dialogs;
        int closed = 0;
        vm.CloseRequested += () => closed++;
        await vm.OpenAsync(Item(1, 10, ItemStatus.Queued), Item(2, 11, ItemStatus.Queued));
        // Vocabulaire du glossaire et format unique du cue et du mix (regles T1, T2)
        vm.SegueText.Should().Be("3:15.00", "l'enchaînement du précédent, au centième");
        vm.SegueDetailText.Should().Be("le précédent joue encore 4 s");
        vm.PrevFadeText.Should().Be("3 s");
        vm.NextFadeText.Should().Be("aucun");
        vm.OverlapText.Should().Be("Chevauchement 4 s");
        vm.DescribeText.Should().Be("fondu de sortie 3 s · entrée sèche", "le résumé ne répète pas le chevauchement");
        vm.SelectedHandleText.Should().Be("Enchaînement");
        MixEditorViewModel.Say("Le départ du suivant doit être entre le cue-in et le cue-out du précédent.").Should().Be("L'enchaînement doit être entre le début et la fin du précédent.");

        // « Enregistrer dans les deux titres… » : une question, rien n'est écrit si l'opérateur renonce
        vm.MoveHandle(MixHandle.Segue, 194_000);
        await vm.ApplyToMediaCommand.ExecuteAsync(null);
        dialogs.Confirmations.Should().ContainSingle().Which.Verb.Should().Be("Enregistrer dans les deux titres");
        dialogs.Confirmations[0].Detail.Should().Contain("toutes leurs prochaines diffusions");
        store.Saved.Should().BeEmpty("refus de la confirmation : les titres ne changent pas");

        // Entrée : applique à cette transition (les deux lignes) puis demande la fermeture
        await vm.ApplyAndCloseCommand.ExecuteAsync(null);
        applied.Should().HaveCount(2);
        closed.Should().Be(1);
        vm.IsDirty.Should().BeFalse();
        await vm.ApplyAndCloseCommand.ExecuteAsync(null);
        closed.Should().Be(2, "rien à appliquer : Entrée ferme seulement");
        applied.Should().HaveCount(2);
    }

    /// <summary>
    /// Bug « le son du mix ne veut jamais s'arrêter, même en fermant la fenêtre » : l'éditeur se croyait à l'arrêt (relève entre les deux
    /// players), la commande Stop n'était alors plus exécutable, et la fermeture passait par elle. Toutes les sorties arrêtent désormais
    /// l'écoute sans condition.
    /// </summary>
    [Fact]
    public async Task Every_way_out_stops_the_audition_even_when_the_editor_believes_it_already_stopped()
    {
        var (vm, _, audio, _, clock) = Build();
        int closed = 0;
        vm.CloseRequested += () => closed++;
        await vm.OpenAsync(Item(1, 10, ItemStatus.Queued), Item(2, 11, ItemStatus.Queued));
        vm.PlayTransitionCommand.Execute(null);

        // L'auditionneur dit « fini » : l'editeur l'arrete aussi, l'ecran ne montre jamais « arrêté » pendant qu'un player joue.
        audio.IsPlaying = false;
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.IsPlaying.Should().BeFalse();
        audio.Stops.Should().Be(1, "la fin constatee au tic arrete l'auditionneur");
        vm.StopCommand.CanExecute(null).Should().BeFalse("la commande ne sert qu'en lecture : la fermeture ne doit pas en dependre");

        // Fermeture (croix, Échap, Fermer) : la fenetre appelle StopAudition, sans condition.
        vm.StopAudition();
        audio.Stops.Should().Be(2);
        // Entrée sans rien a appliquer : arret puis fermeture.
        await vm.ApplyAndCloseCommand.ExecuteAsync(null);
        audio.Stops.Should().Be(3);
        closed.Should().Be(1);

        // Fermeture de la fenetre (Closed) : arret, et l'editeur lache l'horloge (plus aucun tic ne lit l'auditionneur).
        vm.Dispose();
        audio.Stops.Should().Be(4);
        audio.IsPlaying = true;
        audio.PreviousPositionMs = 190_000;
        audio.Peak = (0.5f, 0.5f);
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.PrevPlayheadMs.Should().BeNull("editeur ferme : plus de tic");
        vm.Meter.IsSilent.Should().BeTrue();
        vm.Dispose();
        audio.Stops.Should().Be(4, "Dispose est idempotent");
    }

    [Fact]
    public async Task The_meter_reads_the_audition_peak_on_each_tick_and_falls_back_after_stop()
    {
        var (vm, _, audio, _, clock) = Build();
        await vm.OpenAsync(Item(1, 10, ItemStatus.Queued), Item(2, 11, ItemStatus.Queued));
        vm.Meter.IsSilent.Should().BeTrue("rien ne joue a l'ouverture");
        audio.Peak = (0.5f, 0.25f);
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.Meter.PeakLeftDb.Should().Be(AuditionMeterViewModel.FloorDb, "pas d'ecoute, pas de lecture du niveau");

        vm.PlayTransitionCommand.Execute(null);
        clock.Advance(TimeSpan.FromMilliseconds(40));
        vm.Meter.PeakLeftDb.Should().BeApproximately(-6.02, 0.01, "meme conversion que les decks : 20·log10(crete)");
        vm.Meter.PeakRightDb.Should().BeApproximately(-12.04, 0.01);
        vm.Meter.BarLeftDb.Should().BeApproximately(-6.02, 0.01, "montee immediate");

        audio.Peak = (0.1f, 0.1f); // -20 dBFS : les barres retombent a 24 dB/s, le trait (tenue, chute) est celui du controle
        clock.Advance(TimeSpan.FromMilliseconds(250));
        vm.Meter.PeakLeftDb.Should().BeApproximately(-20, 0.01);
        vm.Meter.BarLeftDb.Should().BeApproximately(-6.02 - 6, 0.01);

        vm.StopCommand.Execute(null);
        clock.Advance(TimeSpan.FromMilliseconds(500));
        vm.Meter.PeakLeftDb.Should().Be(AuditionMeterViewModel.FloorDb, "arret : plus de crete");
        vm.Meter.BarLeftDb.Should().BeApproximately(-6.02 - 6 - 12, 0.01, "les barres redescendent au lieu de s'eteindre d'un coup");
        clock.Advance(TimeSpan.FromSeconds(5));
        vm.Meter.IsSilent.Should().BeTrue();
    }
}
