using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Plus de corbeille (contrat 1.24, complement ADR-0035 du 2026-11-07), en conditions reelles headless : Suppr demande en rouge avec les mots du serveur et
/// supprime pour de bon, un refus du serveur se lit sans question, plus aucun filtre « Corbeille », les anciennes fiches a la corbeille apparaissent sous
/// « Hors diffusion » tant qu'il en reste (remettre en diffusion, supprimer), la fiche supprime et se ferme.
/// </summary>
public sealed class LibraryDeleteTests
{
    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static void PressDelete(DemoPost post)
    {
        post.Find<DataGrid>("Grid")!.Focus();
        post.Tick();
        post.Window.KeyPress(Key.Delete, RawInputModifiers.None, PhysicalKey.Delete, null);
        post.Tick(5);
    }

    [AvaloniaFact]
    public async Task Delete_asks_in_red_with_the_server_words_and_the_row_is_gone_for_good()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var store = (DemoMediaStore)post.Session.Media;
        lib.Browser.QuickFilters.Should().NotContain(f => f.Label == "Corbeille", "plus de corbeille");
        lib.Browser.QuickFilters.Single(f => f.Key == "trash").IsAvailable.Should().BeFalse("aucune fiche hors diffusion : pas de pastille");
        post.Window.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text)
            .Should().NotContain(new[] { "Corbeille", "Mettre à la corbeille…", "Restaurer" });

        var row = lib.Browser.Items.First(r => r.Artist == "Dua Lipa");
        lib.Browser.SelectedItem = row;
        PressDelete(post);
        post.Dialogs.IsOpen.Should().BeTrue("une suppression definitive se confirme");
        var d = post.Dialogs.Current!;
        d.Question.Should().Be("Supprimer « Dua Lipa — Houdini » ?");
        d.Verb.Should().Be("Supprimer définitivement");
        d.IsDestructive.Should().BeTrue("rien ne pourra etre annule : verbe en rouge, focus sur « Annuler »");
        d.SafeChoice.Should().Be("Annuler");
        d.Detail.Should().Contain("la fiche et son fichier audio disparaissent du serveur, rien ne pourra être annulé");
        new FileInfo(post.Shot2("mediatheque-supprimer-1600x900")).Length.Should().BeGreaterThan(30_000);
        d.ConfirmCommand.Execute(null);
        post.Tick(10);
        post.Dialogs.IsOpen.Should().BeFalse();
        lib.Browser.Items.Should().NotContain(r => r.Id == row.Id);
        lib.Browser.Status.Should().Be("« Dua Lipa — Houdini » supprimé");
        (await store.DetailAsync(row.Id)).Should().BeNull("fiche supprimee pour de bon");

        // Ctrl+Z ne ramene rien : une suppression ne se defait pas.
        post.Window.KeyPress(Key.Z, RawInputModifiers.Control, PhysicalKey.Z, "z");
        post.Tick(10);
        lib.Browser.Items.Should().NotContain(r => r.Id == row.Id);

        // Un element que le serveur refuse : la raison, sans question.
        var onAir = lib.Browser.Items.First(r => r.Artist == "The Weeknd");
        store.DeleteRefusals[onAir.Id] = "est à l'antenne : attendez la fin de sa diffusion";
        lib.Browser.SelectedItem = onAir;
        PressDelete(post);
        post.Dialogs.IsOpen.Should().BeFalse();
        lib.Browser.HasError.Should().BeTrue();
        lib.Browser.Status.Should().Contain("« The Weeknd — Blinding Lights » est à l'antenne");
        lib.Browser.Items.Should().Contain(r => r.Id == onAir.Id);
    }

    [AvaloniaFact]
    public async Task Old_trashed_items_show_under_hors_diffusion_until_they_are_restored_or_deleted()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var store = (DemoMediaStore)post.Session.Media;
        // Deux fiches mises a la corbeille avant le contrat 1.24 : la migration n'y touche pas, elles sont hors diffusion.
        var old = lib.Browser.Items.Where(r => r.Artist is "Stromae" or "Daft Punk").ToList();
        old.Should().HaveCount(2);
        foreach (var r in old) (await store.DisableAsync(r.Id)).Should().BeTrue();
        post.Wait(lib.Browser.ReloadSilentlyAsync());
        post.Tick(5);
        var chip = lib.Browser.QuickFilters.Single(f => f.Key == "trash");
        chip.Label.Should().Be("Hors diffusion");
        chip.IsAvailable.Should().BeTrue("il en reste : la pastille se montre");
        chip.Count.Should().Be(2);

        lib.Browser.ToggleQuickFilterCommand.Execute(chip);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(3);
        lib.Browser.IsDisabledView.Should().BeTrue();
        lib.Browser.Items.Should().HaveCount(2).And.OnlyContain(r => r.IsDisabled);
        lib.Browser.SelectedItem = lib.Browser.Items.Single(r => r.Artist == "Stromae");
        post.Tick(3);
        lib.SelectedStateText.Should().Be("HORS DIFFUSION");
        post.Window.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Should().Contain("Remettre en diffusion");
        new FileInfo(post.Shot2("mediatheque-hors-diffusion-1600x900")).Length.Should().BeGreaterThan(30_000);

        post.Wait(lib.Browser.RestoreCommand.ExecuteAsync(null));
        post.Tick(5);
        lib.Browser.Status.Should().Be("« Stromae — Alors on danse » remis en diffusion");
        (await store.DetailAsync(old.Single(r => r.Artist == "Stromae").Id))!.IsEnabled.Should().BeTrue();
        lib.Browser.Items.Should().ContainSingle();

        lib.Browser.SelectedItem = lib.Browser.Items.Single();
        PressDelete(post);
        post.Dialogs.Current!.Question.Should().Be("Supprimer « Daft Punk — Get Lucky » ?");
        post.Dialogs.Current.IsDestructive.Should().BeTrue();
        post.Dialogs.Current.ConfirmCommand.Execute(null);
        post.Tick(10);
        lib.Browser.Items.Should().BeEmpty();
        lib.ShowEmpty.Should().BeTrue();
        lib.EmptyTitle.Should().Be("Plus aucune fiche hors diffusion");
        chip.Count.Should().Be(0);

        lib.Browser.ToggleQuickFilterCommand.Execute(chip);
        post.Tick(5);
        chip.IsAvailable.Should().BeFalse("plus rien hors diffusion : la pastille disparait");
        lib.Browser.Items.Should().Contain(r => r.Artist == "Stromae").And.NotContain(r => r.Artist == "Daft Punk");
    }

    [AvaloniaFact]
    public async Task The_sheet_deletes_for_good_and_closes()
    {
        await using var post = new DemoPost(1600, 900);
        var lib = Open(post);
        var row = lib.Browser.Items.First(r => r.Artist == "Angèle");
        lib.Browser.SelectedItem = row;
        post.Find<DataGrid>("Grid")!.Focus();
        post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(3);
        lib.IsSheetOpen.Should().BeTrue();
        var button = post.Window.GetVisualDescendants().OfType<Button>().Single(b => b.IsEffectivelyVisible && Equals(b.Content, "Supprimer…"));
        button.Classes.Should().Contain("destructive");
        button.Command.Should().BeSameAs(lib.Sheet!.DeleteItemCommand);
        post.Window.GetVisualDescendants().OfType<Button>().Should().NotContain(b => b.IsEffectivelyVisible && Equals(b.Content, "Remettre en diffusion"), "fiche diffusable");

        var deleting = lib.Sheet.DeleteItemCommand.ExecuteAsync(null);
        post.Tick(5);
        post.Dialogs.Current!.Question.Should().Be("Supprimer « Angèle — Bruxelles je t'aime » ?");
        post.Dialogs.Current.ConfirmCommand.Execute(null);
        post.Wait(deleting);
        post.Tick(5);
        lib.IsSheetOpen.Should().BeFalse("la fiche n'existe plus : elle se ferme");
        lib.Browser.Items.Should().NotContain(r => r.Id == row.Id);
    }
}
