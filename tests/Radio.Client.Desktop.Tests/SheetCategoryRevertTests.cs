using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Client.Presentation.Library;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// « Des fois, il annule la modification » : une categorie choisie dans la fiche pendant une relecture (echo de synchronisation,
/// y compris de notre propre enregistrement) ou pendant un enregistrement ne doit jamais etre tenue pour enregistree alors que le serveur ne l'a pas.
/// Sinon la fiche se croit propre et la relecture suivante remet en silence la categorie du serveur.
/// </summary>
public sealed class SheetCategoryRevertTests
{
    private static readonly CategoryDto A = new(1, 1, "CAT_A", "Catégorie A", ItemKind.Music, null, null);
    private static readonly CategoryDto B = new(2, 1, "CAT_B", "Catégorie B", ItemKind.Music, null, null);
    private static readonly CategoryDto C = new(3, 1, "CAT_C", "Catégorie C", ItemKind.Music, null, null);

    /// <summary>Le serveur : une fiche, ses categories ; la relecture et l'enregistrement peuvent etre retenus (porte) pour laisser l'operateur agir pendant.</summary>
    private sealed class GatedStore : IMediaStore
    {
        public MediaDetailDto Server { get; set; } = Detail(1);
        public TaskCompletionSource? DetailGate { get; set; }
        public TaskCompletionSource? HistoryGate { get; set; }
        public TaskCompletionSource? UpdateGate { get; set; }
        public TaskCompletionSource? SecondaryGate { get; set; }
        public List<MediaUpdateRequest> Updates { get; } = new();
        public bool HasSecondaryCategories => true;
        public bool CanMoveMedia => true;

        public static MediaDetailDto Detail(int categoryId) => new(
            42, 1, ItemKind.Music, categoryId, null, "Titre", "Artiste", null, null, 2020, null, null, null,
            null, null, null, null, null, null, null, null,
            true, false, null, null, 0, 0, null,
            "/srv/audio/42.mp3", 1_000, 180_000, 48_000, 2, 320, "mp3",
            -14, 6, -1, null, DateTime.UtcNow,
            new CuePointsDto(0, 180_000, null, null, 175_000, null, null, 0), DateTime.UtcNow.AddDays(-3), DateTime.UtcNow, null, 0, Array.Empty<string>(),
            SecondaryCategoryIds: Array.Empty<int>());

        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default) => throw new NotSupportedException();
        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default) => throw new NotSupportedException();

        public async Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default)
        {
            var read = Server; // la fiche telle que le serveur l'a quand la lecture part
            if (DetailGate is { } gate) await gate.Task;
            return read;
        }

        /// <summary>Categories que le serveur refuse en secondaire (refus nomme, comme une nature qui ne va pas).</summary>
        public HashSet<int> Refuse { get; } = new();

        public async Task<MediaCategoryMembershipResultDto> SetSecondaryCategoryAsync(MediaCategoryMembershipRequest r, CancellationToken ct = default)
        {
            if (SecondaryGate is { } gate) await gate.Task;
            if (Refuse.Contains(r.CategoryId))
                return new MediaCategoryMembershipResultDto(0, 0, 0, new[] { new MediaCategoryRefusalDto(42, "Artiste — Titre", MediaCategoryRules.RefusedKind) }, Array.Empty<long>());
            var ids = (Server.SecondaryCategoryIds ?? Array.Empty<int>()).Where(i => i != r.CategoryId).ToList();
            if (!r.Remove) ids.Add(r.CategoryId);
            Server = Server with { SecondaryCategoryIds = ids };
            return new MediaCategoryMembershipResultDto(1, 0, 0, Array.Empty<MediaCategoryRefusalDto>(), new[] { 42L });
        }
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(new[] { A, B, C });

        public async Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default)
        {
            if (HistoryGate is { } gate) await gate.Task;
            return null;
        }

        public async Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default)
        {
            Updates.Add(r);
            if (UpdateGate is { } gate) await gate.Task;
            Server = Server with { CategoryId = r.CategoryId };
            return Server;
        }
    }

    private static async Task<(GatedStore Store, MediaDetailViewModel Sheet)> OpenAsync()
    {
        var store = new GatedStore();
        var sheet = new MediaDetailViewModel(store, 42, canEdit: true);
        await sheet.LoadAsync();
        sheet.Category!.Id.Should().Be(1);
        sheet.IsDirty.Should().BeFalse();
        return (store, sheet);
    }

    [Fact]
    public async Task A_category_chosen_while_the_sheet_silently_reloads_stays_modified_and_is_not_overwritten()
    {
        var (store, sheet) = await OpenAsync();

        // Echo de synchronisation : la fiche, propre, se relit en silence ; l'historique tarde.
        store.HistoryGate = new TaskCompletionSource();
        var reload = sheet.OnExternalChangeAsync();
        // Pendant la relecture, l'operateur choisit une autre categorie (la liste reste modifiable).
        sheet.Category = sheet.Categories.Single(c => c.Id == 2);
        store.HistoryGate.SetResult();
        await reload;

        sheet.Category!.Id.Should().Be(2, "le choix de l'operateur n'est pas remplace par la relecture");
        sheet.IsDirty.Should().BeTrue("la categorie choisie n'est pas enregistree : la fiche doit le savoir");

        // L'echo suivant ne doit plus rien ecraser : la fiche modifiee montre le bandeau.
        store.HistoryGate = null;
        await sheet.OnExternalChangeAsync();
        sheet.Category!.Id.Should().Be(2, "une fiche modifiee n'est jamais relue en silence");
        sheet.HasExternalChange.Should().BeTrue();
    }

    [Fact]
    public async Task A_category_chosen_while_the_sheet_is_being_read_is_not_put_back_under_the_operators_eyes()
    {
        var (store, sheet) = await OpenAsync();

        // Echo de synchronisation : la lecture de la fiche elle-meme tarde ; l'operateur choisit B pendant ce temps.
        store.DetailGate = new TaskCompletionSource();
        var reload = sheet.OnExternalChangeAsync();
        sheet.Category = sheet.Categories.Single(c => c.Id == 2);
        store.DetailGate.SetResult();
        await reload;

        sheet.Category!.Id.Should().Be(2, "la liste ne repasse pas a l'ancienne categorie sous les yeux de l'operateur");
        sheet.IsDirty.Should().BeTrue();
        sheet.HasExternalChange.Should().BeTrue("la version du serveur n'a pas ete appliquee : le bandeau le dit");
    }

    [Fact]
    public async Task A_secondary_tag_added_while_the_sheet_silently_reloads_stays_on_the_sheet()
    {
        var (store, sheet) = await OpenAsync();
        var suggestion = sheet.CategorySuggestions.Single(s => s.Category.Id == 2);

        // L'ajout de l'etiquette B part ; avant sa reponse, un echo lance une relecture (qui lit la fiche sans B), retenue sur l'historique.
        store.SecondaryGate = new TaskCompletionSource();
        var add = sheet.AddSecondaryCommand.ExecuteAsync(suggestion);
        store.HistoryGate = new TaskCompletionSource();
        var reload = sheet.OnExternalChangeAsync();
        // Le serveur repond a l'ajout pendant la relecture, puis la relecture finit.
        store.SecondaryGate.SetResult();
        await add;
        store.HistoryGate.SetResult();
        await reload;

        sheet.SecondaryTags.Select(t => t.Id).Should().Contain(2, "le serveur a B : la relecture commencee avant l'ajout ne l'efface pas");
    }

    [Fact]
    public async Task A_box_checked_while_the_sheet_silently_reloads_stays_checked()
    {
        var (store, sheet) = await OpenAsync();
        var box = sheet.CategoryChecks.Single(c => c.Id == 2);

        // La case B est cochee (la vue l'a basculee) ; avant la reponse, un echo lance une relecture qui lit la fiche sans B.
        store.SecondaryGate = new TaskCompletionSource();
        box.IsChecked = true;
        var check = sheet.ToggleCategoryCheckCommand.ExecuteAsync(box);
        store.HistoryGate = new TaskCompletionSource();
        var reload = sheet.OnExternalChangeAsync();
        store.SecondaryGate.SetResult();
        await check;
        store.HistoryGate.SetResult();
        await reload;

        sheet.CategoryChecks.Single(c => c.Id == 2).IsChecked.Should().BeTrue("le serveur a B : la relecture commencee avant la case ne la decoche pas");
        sheet.SecondaryTags.Select(t => t.Id).Should().Equal(2);
    }

    [Fact]
    public async Task A_box_checked_during_a_silent_reload_waits_and_is_sent_when_the_reload_ends()
    {
        var (store, sheet) = await OpenAsync();

        // Echo de synchronisation (souvent celui du geste precedent) : la fiche se relit, l'historique tarde ; l'operateur coche B pendant ce temps.
        store.HistoryGate = new TaskCompletionSource();
        var reload = sheet.OnExternalChangeAsync();
        var box = sheet.CategoryChecks.Single(c => c.Id == 2);
        box.IsChecked = true;
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(box);

        box.IsChecked.Should().BeTrue("la case montre l'intention de l'operateur");
        sheet.Status.Should().Contain("« Catégorie B » cochée").And.Contain("dès que la fiche a fini");
        store.Server.SecondaryCategoryIds.Should().BeEmpty("rien ne part pendant la relecture");

        store.HistoryGate.SetResult();
        await reload;

        store.Server.SecondaryCategoryIds.Should().Equal(new[] { 2 }, "le geste part a la fin de la relecture, il n'est pas perdu");
        sheet.CategoryChecks.Single(c => c.Id == 2).IsChecked.Should().BeTrue();
        sheet.SecondaryTags.Select(t => t.Id).Should().Equal(2);
        sheet.Status.Should().Contain("Catégorie B");
    }

    [Fact]
    public async Task A_box_unchecked_during_a_save_waits_and_is_sent_when_the_save_ends()
    {
        var (store, sheet) = await OpenAsync();
        store.Server = store.Server with { SecondaryCategoryIds = new[] { 3 } };
        await sheet.LoadAsync();
        sheet.Comment = "Version radio";

        store.UpdateGate = new TaskCompletionSource();
        var save = sheet.SaveCommand.ExecuteAsync(null);
        var box = sheet.CategoryChecks.Single(c => c.Id == 3);
        box.IsChecked = false;
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(box);
        box.IsChecked.Should().BeFalse();
        sheet.Status.Should().Contain("« Catégorie C » décochée");
        store.UpdateGate.SetResult();
        await save;

        store.Server.SecondaryCategoryIds.Should().BeEmpty("le retrait part a la fin de l'enregistrement");
        sheet.CategoryChecks.Single(c => c.Id == 3).IsChecked.Should().BeFalse();
        sheet.IsDirty.Should().BeFalse();
    }

    [Fact]
    public async Task A_box_on_its_way_is_named_so_that_closing_the_sheet_says_its_answer_will_not_be_shown()
    {
        var (store, sheet) = await OpenAsync();
        var b = sheet.CategoryChecks.Single(c => c.Id == 2);
        sheet.SendingCheck.Should().BeNull();

        store.SecondaryGate = new TaskCompletionSource();
        b.IsChecked = true;
        var sent = sheet.ToggleCategoryCheckCommand.ExecuteAsync(b);
        sheet.HasPendingChecks.Should().BeFalse("la case est deja partie : la file est vide");
        sheet.SendingCheck.Should().Be("Catégorie B", "fermer la fiche doit pourtant le dire");
        MediaLibraryScreenViewModel.ClosingChecksDetail(sheet).Should().Contain("« Catégorie B » est en cours d'envoi").And.NotContain("attendent encore");

        store.SecondaryGate.SetResult();
        await sent;
        sheet.SendingCheck.Should().BeNull();
        MediaLibraryScreenViewModel.ClosingChecksDetail(sheet).Should().BeEmpty();
    }

    [Fact]
    public async Task A_second_box_ticked_while_the_first_is_on_its_way_is_sent_after_it()
    {
        var (store, sheet) = await OpenAsync();
        var b = sheet.CategoryChecks.Single(c => c.Id == 2);
        var c3 = sheet.CategoryChecks.Single(c => c.Id == 3);

        store.SecondaryGate = new TaskCompletionSource();
        b.IsChecked = true;
        var first = sheet.ToggleCategoryCheckCommand.ExecuteAsync(b);
        sheet.ToggleCategoryCheckCommand.CanExecute(c3).Should().BeTrue("la commande ne se desactive pas : la case garderait mal le focus");
        c3.IsChecked = true;
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(c3);
        c3.IsChecked.Should().BeTrue("la case montre l'intention, en attente");
        sheet.Status.Should().Contain("« Catégorie C » cochée").And.Contain("le geste en cours");
        store.SecondaryGate.SetResult();
        await first;

        store.Server.SecondaryCategoryIds.Should().Equal(2, 3);
        sheet.CategoryChecks.Where(c => c.IsCheckable).Select(c => c.IsChecked).Should().OnlyContain(x => x);
    }

    [Fact]
    public async Task Two_waiting_boxes_one_refused_the_success_of_the_other_does_not_hide_the_refusal()
    {
        var (store, sheet) = await OpenAsync();
        store.Refuse.Add(2);

        // Relecture en cours : l'operateur coche B puis C ; le serveur refusera B.
        store.HistoryGate = new TaskCompletionSource();
        var reload = sheet.OnExternalChangeAsync();
        foreach (int id in new[] { 2, 3 })
        {
            var box = sheet.CategoryChecks.Single(c => c.Id == id);
            box.IsChecked = true;
            await sheet.ToggleCategoryCheckCommand.ExecuteAsync(box);
        }
        store.HistoryGate.SetResult();
        await reload;

        store.Server.SecondaryCategoryIds.Should().Equal(new[] { 3 }, "C est ajoutee, B refusee");
        sheet.CategoryChecks.Single(c => c.Id == 2).IsChecked.Should().BeFalse("B revient a l'etat du serveur");
        sheet.CategoryChecks.Single(c => c.Id == 3).IsChecked.Should().BeTrue();
        sheet.Status.Should().Contain(MediaCategoryRules.RefusedKind, "le refus de B reste ecrit")
            .And.Contain("« Catégorie C »", "le succes de C aussi");
        sheet.Status.IndexOf(MediaCategoryRules.RefusedKind, StringComparison.Ordinal).Should().BeLessThan(sheet.Status.IndexOf("« Catégorie C »", StringComparison.Ordinal), "le refus d'abord");
        sheet.HasError.Should().BeTrue("un refus reste une erreur, meme suivi d'un succes");
    }

    [Fact]
    public async Task A_double_click_on_the_same_box_ends_on_the_last_click()
    {
        var (store, sheet) = await OpenAsync();
        var b = sheet.CategoryChecks.Single(c => c.Id == 2);

        store.SecondaryGate = new TaskCompletionSource();
        b.IsChecked = true;
        var first = sheet.ToggleCategoryCheckCommand.ExecuteAsync(b);
        b.IsChecked = false; // deuxieme clic, avant la reponse au premier
        await sheet.ToggleCategoryCheckCommand.ExecuteAsync(b);
        b.IsChecked.Should().BeFalse();
        sheet.Status.Should().Contain("« Catégorie B » décochée").And.Contain("le geste en cours");
        store.SecondaryGate.SetResult();
        await first;

        store.Server.SecondaryCategoryIds.Should().BeEmpty("le dernier clic l'emporte : l'ajout fait, le retrait suit");
        sheet.CategoryChecks.Single(c => c.Id == 2).IsChecked.Should().BeFalse();
        sheet.Status.Should().Contain("retiré de « Catégorie B »");
    }

    [Fact]
    public async Task A_category_chosen_while_saving_is_not_taken_as_saved()
    {
        var (store, sheet) = await OpenAsync();
        sheet.Category = sheet.Categories.Single(c => c.Id == 2);

        store.UpdateGate = new TaskCompletionSource();
        var save = sheet.SaveCommand.ExecuteAsync(null);
        // Pendant l'enregistrement de B, l'operateur passe a C.
        sheet.Category = sheet.Categories.Single(c => c.Id == 3);
        store.UpdateGate.SetResult();
        await save;

        store.Updates.Should().ContainSingle().Which.CategoryId.Should().Be(2, "c'est B qui est parti au serveur");
        sheet.Category!.Id.Should().Be(3);
        sheet.IsDirty.Should().BeTrue("C n'a pas ete enregistree : la fiche reste modifiee");

        // L'echo de notre propre enregistrement ne remet pas B en silence.
        await sheet.OnExternalChangeAsync();
        sheet.Category!.Id.Should().Be(3, "le choix non enregistre de l'operateur reste");
    }

    [Fact]
    public async Task A_clean_sheet_still_reloads_silently_and_an_explicit_reload_still_replaces_the_fields()
    {
        var (store, sheet) = await OpenAsync();

        // Change ailleurs, fiche propre : relue en silence.
        store.Server = GatedStore.Detail(3);
        await sheet.OnExternalChangeAsync();
        sheet.Category!.Id.Should().Be(3);
        sheet.IsDirty.Should().BeFalse();
        sheet.HasExternalChange.Should().BeFalse();

        // « Recharger » demande par l'operateur : la version du serveur remplace ses champs (pas de confirmation sans fenetre).
        sheet.Category = sheet.Categories.Single(c => c.Id == 1);
        sheet.IsDirty.Should().BeTrue();
        await sheet.ReloadCommand.ExecuteAsync(null);
        sheet.Category!.Id.Should().Be(3);
        sheet.IsDirty.Should().BeFalse();
    }
}
