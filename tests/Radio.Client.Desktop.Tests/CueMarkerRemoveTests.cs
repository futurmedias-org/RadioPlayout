using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Editeur de cue : « Supprimer » un marqueur (contrat 1.37). La fin d'intro, l'outro et l'enchainement peuvent disparaitre pour de
/// bon, meme quand l'analyse en propose un ; le retour a l'automatique est un geste a part. Face a un serveur de moins de 1.37, « Supprimer » n'est
/// pas offert et le poste dit pourquoi.
/// </summary>
public sealed class CueMarkerRemoveTests
{
    /// <summary>Magasin en memoire qui applique la regle d'effectivite du contrat, comme un serveur 1.37 (ou plus ancien : drapeaux ignores).</summary>
    private sealed class Store : ICueStore
    {
        private MediaCueDto _dto;
        private readonly bool _older;
        public ManualCuesDto? LastSaved { get; private set; }

        public Store(bool older = false, bool withIntro = true)
        {
            _older = older;
            var auto = new CuePointsDto(100, 184_000, withIntro ? 9000 : null, 175_000, 180_000, null, null, -2f);
            var manual = older ? ManualCuesDto.Empty : ManualCuesDto.Empty with { NoIntro = false, NoOutro = false, NoSegue = false };
            _dto = new MediaCueDto(7, "Titre", "Artiste", "", 185_000, auto, manual, CueRules.Effective(auto, manual, 185_000), -14, -2, null);
        }

        public string? NoneUnavailableReason => _older ? CueNoneRules.TooOld : null;

        public Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default) => Task.FromResult<MediaCueDto?>(_dto);

        public Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default)
        {
            LastSaved = manual;
            // Un serveur plus ancien ne connait pas les drapeaux : il les perd. Un serveur 1.37 garde l'etat enregistre pour un drapeau null.
            var stored = _older ? manual with { NoIntro = null, NoOutro = null, NoSegue = null } : manual with
            {
                NoIntro = CueNoneRules.Merge(manual.IntroEndMs, manual.NoIntro, _dto.Manual.NoIntro == true),
                NoOutro = CueNoneRules.Merge(manual.OutroStartMs, manual.NoOutro, _dto.Manual.NoOutro == true),
                NoSegue = CueNoneRules.Merge(manual.SegueMs, manual.NoSegue, _dto.Manual.NoSegue == true),
            };
            _dto = _dto with { Manual = stored, Effective = CueRules.Effective(_dto.Auto, stored, _dto.DurationMs) };
            return Task.FromResult(_dto);
        }
    }

    private static async Task<(CueEditorViewModel Vm, Store Store)> OpenAsync(bool older = false)
    {
        var store = new Store(older);
        var vm = new CueEditorViewModel(store, new NoAudition(), new ManualUiClock());
        await vm.LoadAsync(7);
        return (vm, store);
    }

    private static MarkerRowViewModel Row(CueEditorViewModel vm, CueMarker marker) => vm.MarkerRows.Single(r => r.Marker == marker);

    [Fact]
    public async Task Removing_the_outro_and_the_segue_keeps_them_absent_after_saving_and_auto_brings_them_back()
    {
        var (vm, store) = await OpenAsync();
        vm.OutroStartMs.Should().Be(175_000, "valeur de l'analyse");
        Row(vm, CueMarker.OutroStart).CanRemove.Should().BeTrue();

        Row(vm, CueMarker.OutroStart).RemoveCommand.Execute(null);
        vm.SelectMarkerCommand.Execute(CueMarker.Segue);
        vm.HandleKey("Delete").Should().BeTrue();

        vm.OutroStartMs.Should().BeNull("supprimé, même si l'analyse en propose un");
        vm.SegueMs.Should().BeNull();
        Row(vm, CueMarker.OutroStart).OriginText.Should().Be("supprimé");
        Row(vm, CueMarker.OutroStart).ResetLabel.Should().Be("Auto");
        Row(vm, CueMarker.Segue).CanRemove.Should().BeFalse("déjà supprimé");
        vm.AirLengthText.Should().Be(CueEditorViewModel.Fmt(184_000 - 100), "sans enchaînement, le titre passe jusqu'à sa fin");
        vm.Status.Should().Contain("Enchaînement supprimé");
        vm.FadeOutText.Should().Contain("sans fondu de sortie", "sans enchaînement, le moteur ne joue pas le fondu");
        Row(vm, CueMarker.OutroStart).RemoveHint.Should().Be("Outro supprimée : « Auto » la remet");

        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved!.NoOutro.Should().BeTrue();
        store.LastSaved.NoSegue.Should().BeTrue();
        store.LastSaved.NoIntro.Should().BeNull("intro non touchée : inchangée");
        store.LastSaved.OutroStartMs.Should().BeNull();

        await vm.LoadAsync(7);
        vm.OutroStartMs.Should().BeNull("relu tel qu'enregistré");
        Row(vm, CueMarker.Segue).IsNone.Should().BeTrue();

        vm.SelectMarkerCommand.Execute(CueMarker.OutroStart);
        vm.HandleKey("Shift+Delete").Should().BeTrue();
        vm.OutroStartMs.Should().Be(175_000, "« Revenir à l'automatique » retrouve l'analyse");
        Row(vm, CueMarker.OutroStart).OriginText.Should().Be("auto");
        vm.SelectMarkerCommand.Execute(CueMarker.Segue);
        vm.HandleKey("Shift+Back").Should().BeTrue("Maj+Retour arrière, comme Maj+Suppr");
        vm.SegueMs.Should().Be(180_000);
        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved!.NoOutro.Should().BeFalse();
        store.LastSaved.NoSegue.Should().BeFalse();
    }

    [Fact]
    public async Task Placing_the_marker_again_or_undoing_cancels_the_removal()
    {
        var (vm, store) = await OpenAsync();
        vm.RemoveMarker(CueMarker.IntroEnd);
        vm.IntroEndMs.Should().BeNull();
        vm.UndoCommand.Execute(null);
        vm.IntroEndMs.Should().Be(9000, "Ctrl+Z rend le marqueur");
        Row(vm, CueMarker.IntroEnd).IsNone.Should().BeFalse();

        vm.RemoveMarker(CueMarker.OutroStart);
        vm.Seek(170_000);
        vm.SetMarkerAtCursor(CueMarker.OutroStart);
        vm.OutroStartMs.Should().Be(170_000);
        Row(vm, CueMarker.OutroStart).OriginText.Should().Be("manuel");
        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved!.OutroStartMs.Should().Be(170_000);
        store.LastSaved.NoOutro.Should().NotBe(true, "la valeur posée remplace la suppression (le serveur efface le drapeau)");
    }

    [Fact]
    public async Task Start_and_end_are_never_removed_for_good()
    {
        var (vm, _) = await OpenAsync();
        Row(vm, CueMarker.CueIn).CanBeNone.Should().BeFalse();
        Row(vm, CueMarker.CueOut).CanBeNone.Should().BeFalse();
        Row(vm, CueMarker.CueIn).CanRemove.Should().BeFalse();
        vm.MoveMarker(CueMarker.CueIn, 2000);
        vm.SelectMarkerCommand.Execute(CueMarker.CueIn);
        vm.HandleKey("Delete");
        vm.CueInMs.Should().Be(100, "Suppr garde pour le début son retour à l'automatique");
    }

    [Fact]
    public async Task An_older_server_is_never_sent_the_flags_and_the_editor_says_why()
    {
        var (vm, store) = await OpenAsync(older: true);
        var outro = Row(vm, CueMarker.OutroStart);
        outro.CanBeNone.Should().BeTrue("le bouton reste visible, grisé");
        outro.CanRemove.Should().BeFalse();
        outro.RemoveHint.Should().Be(CueNoneRules.TooOld);

        vm.MoveMarker(CueMarker.OutroStart, 170_000);
        vm.SelectMarkerCommand.Execute(CueMarker.OutroStart);
        vm.HandleKey("Delete");
        vm.OutroStartMs.Should().Be(175_000, "l'ancien geste : retour à l'automatique");
        vm.Status.Should().Contain("retour à l'automatique").And.Contain("contrat 1.37");

        vm.MoveMarker(CueMarker.Segue, 179_000);
        await vm.SaveCommand.ExecuteAsync(null);
        store.LastSaved!.NoIntro.Should().BeNull();
        store.LastSaved.NoSegue.Should().NotBe(true, "jamais « aucun » vers un serveur qui l'ignorerait");
        store.LastSaved.NoOutro.Should().NotBe(true, "Suppr est revenu à l'automatique (faux, ignoré par ce serveur)");
    }

    [Fact]
    public async Task An_absent_marker_has_nothing_to_remove_and_the_bins_are_named()
    {
        var store = new Store(withIntro: false);
        var vm = new CueEditorViewModel(store, new NoAudition(), new ManualUiClock());
        await vm.LoadAsync(7);
        vm.IntroEndMs.Should().BeNull("ni l'analyse ni l'opérateur n'ont posé d'intro");
        Row(vm, CueMarker.IntroEnd).CanRemove.Should().BeFalse("rien à supprimer");
        Row(vm, CueMarker.IntroEnd).RemoveHint.Should().Be("Intro : aucun marqueur à supprimer");
        vm.SelectMarkerCommand.Execute(CueMarker.IntroEnd);
        vm.HandleKey("Delete").Should().BeTrue();
        vm.IsDirty.Should().BeFalse("Suppr sur un marqueur absent ne modifie rien");
        vm.Status.Should().Contain("aucun marqueur à supprimer");

        Row(vm, CueMarker.OutroStart).RemoveName.Should().Be("Supprimer le début d'outro");
        Row(vm, CueMarker.Segue).RemoveName.Should().Be("Supprimer l'enchaînement");
        CueEditorViewModel.RemovedText(CueMarker.IntroEnd).Should().Be("Intro supprimée");
        CueEditorViewModel.RemovedText(CueMarker.OutroStart).Should().Be("Outro supprimée");
    }

    [Fact]
    public async Task The_api_store_offers_removal_from_contract_1_37_only()
    {
        foreach (var (contract, offered) in new[] { ("1.35", false), ("1.36", false), ("1.37", true) })
        {
            var server = FakeApiServer.Modern(contract: contract);
            using var api = new Radio.Client.Core.Api.ApiClient(new Uri("http://serveur.test/"), handler: server);
            await api.LoginAsync("julie", "secret");
            ICueStore store = new Radio.Client.Core.Api.ApiCueStore(api);
            (store.NoneUnavailableReason is null).Should().Be(offered, contract);
        }
    }
}
