using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Bande AJOUTS de la Médiathèque : chaque ligne garde ses places. La barre de progression ne passe jamais sur la taille ni sur l'état (défaut vu sur un poste : un trait bleu barrait
/// « 5,9 Mo » et « AJOUTÉ »), elle ne se montre que pendant l'envoi et l'analyse, et un nom de fichier trop long s'abrège au lieu de déborder sur la taille. Tous les états, 1280 × 720 et 1600 × 900.
/// </summary>
public sealed class ImportsBandLayoutTests
{
    private static readonly (MediaImportState State, double Progress)[] States =
    {
        (MediaImportState.Pending, 0), (MediaImportState.Uploading, 0.43), (MediaImportState.Analyzing, 1), (MediaImportState.Added, 1),
        (MediaImportState.Duplicate, 1), (MediaImportState.Cancelled, 0.2), (MediaImportState.Error, 0.6),
    };

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task The_progress_bar_never_crosses_the_size_or_the_state_of_a_row(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        var imports = lib.Browser.Imports;

        // La liste de la bande montre quelques lignes a la fois (elle defile) : les etats passent par lots.
        foreach (var batch in States.Chunk(4))
        {
            imports.Items.Clear();
            for (int i = 0; i < batch.Length; i++)
            {
                // Un nom court comme sur la capture, et un nom demesure : ni l'un ni l'autre ne passe sur la taille.
                string name = i % 2 == 0 ? "Dorothée - La chanson d'Emilie.mp3"
                    : "Un artiste au nom vraiment très long - Un titre qui ne finit jamais (version longue remasterisée pour la radio) - Remix 2026.mp3";
                var item = new MediaImportItem(Path.Combine(Path.GetTempPath(), name), 6_200_000, 3, "Nouveautés") { State = batch[i].State, Progress = batch[i].Progress };
                imports.Items.Add(item);
            }
            post.Tick(6);

            var rows = post.Window.GetVisualDescendants().OfType<ListBoxItem>().Where(r => r.DataContext is MediaImportItem).ToList();
            rows.Should().HaveCount(batch.Length, "chaque ligne de ce lot est affichée");
            // Les colonnes tombent au meme endroit sur chaque ligne, avec ou sans bouton d'annulation.
            rows.Select(r => BoxIn(Named<TextBlock>(r, "ImportSize"), Named<Grid>(r, "ImportRow")).Right).Distinct().Should().HaveCount(1, "la taille s'aligne d'une ligne à l'autre ({0} px)", width);
            rows.Select(r => BoxIn(Named<Control>(r, "ImportState"), Named<Grid>(r, "ImportRow")).Left).Distinct().Should().HaveCount(1, "l'état s'aligne d'une ligne à l'autre ({0} px)", width);
            foreach (var row in rows)
            {
                var item = (MediaImportItem)row.DataContext!;
                var grid = Named<Grid>(row, "ImportRow");
                var size = Named<TextBlock>(row, "ImportSize");
                var state = Named<Control>(row, "ImportState");
                var name = Named<TextBlock>(row, "ImportName");
                var bar = Named<ProgressBar>(row, "ImportProgress");
                Rect sizeBox = BoxIn(size, grid), stateBox = BoxIn(state, grid), nameBox = BoxIn(name, grid);

                sizeBox.Width.Should().BeGreaterThan(0, "la taille s'affiche ({0})", item.State);
                stateBox.Width.Should().BeGreaterThan(0, "l'état s'affiche ({0})", item.State);
                nameBox.Right.Should().BeLessThanOrEqualTo(sizeBox.Left + 0.5, "le nom s'abrège avant la taille ({0}, {1} px)", item.State, width);
                sizeBox.Right.Should().BeLessThanOrEqualTo(stateBox.Left + 0.5, "la taille reste avant l'état ({0}, {1} px)", item.State, width);
                stateBox.Right.Should().BeLessThanOrEqualTo(grid.Bounds.Width + 0.5, "l'état tient dans la ligne ({0}, {1} px)", item.State, width);

                // Ou qu'elle se montre, la barre reste dans sa colonne ; puis elle ne se montre que pendant l'envoi et l'analyse.
                if (bar.IsEffectivelyVisible)
                {
                    Rect barBox = BoxIn(bar, grid);
                    barBox.Width.Should().BeGreaterThan(20, "la barre se voit pendant l'envoi ({0}, {1} px)", item.State, width);
                    barBox.Intersects(sizeBox).Should().BeFalse("la barre ne passe pas sur la taille ({0}, {1} px : barre {2}, taille {3})", item.State, width, barBox, sizeBox);
                    barBox.Intersects(stateBox).Should().BeFalse("la barre ne passe pas sur l'état ({0}, {1} px : barre {2}, état {3})", item.State, width, barBox, stateBox);
                    barBox.Left.Should().BeGreaterThanOrEqualTo(sizeBox.Right, "la barre a sa place après la taille ({0})", item.State);
                    barBox.Right.Should().BeLessThanOrEqualTo(stateBox.Left, "la barre a sa place avant l'état ({0})", item.State);
                }
                bool inProgress = item.State is MediaImportState.Uploading or MediaImportState.Analyzing;
                bar.IsEffectivelyVisible.Should().Be(inProgress, "la barre ne se montre que pendant l'envoi et l'analyse ({0})", item.State);
            }
        }
        // Capture d'un lot qui melange envoi, analyse et lignes terminees.
        imports.Items.Clear();
        foreach (var (s, p) in States)
            imports.Items.Add(new MediaImportItem(Path.Combine(Path.GetTempPath(), $"Titre {(int)s + 1} - {s}.mp3"), 5_900_000, 3, "Nouveautés") { State = s, Progress = p });
        post.Tick(6);
        // Tous les etats a la fois : le resume (« 2 en cours · 1 en attente · … ») s'abrege avant les boutons au lieu de passer dessous.
        var summary = post.Find<TextBlock>("ImportsSummary") ?? throw new InvalidOperationException("ImportsSummary absent");
        var actions = post.Find<StackPanel>("ImportsActions") ?? throw new InvalidOperationException("ImportsActions absent");
        var header = (Visual)summary.GetVisualParent()!;
        BoxIn(summary, header).Right.Should().BeLessThanOrEqualTo(BoxIn(actions, header).Left + 0.5, "le résumé ne passe pas sous les boutons ({0} px)", width);
        post.Shot2($"mediatheque-ajouts-etats-{width}x{height}");
    }

    private static T Named<T>(Control root, string name) where T : Control
        => root.GetVisualDescendants().OfType<T>().FirstOrDefault(c => c.Name == name) ?? throw new InvalidOperationException($"{name} absent de la ligne");

    /// <summary>Rectangle de <paramref name="control"/> dans le repere de la ligne.</summary>
    private static Rect BoxIn(Control control, Visual row)
        => control.TranslatePoint(default, row) is { } origin ? new Rect(origin, control.Bounds.Size) : throw new InvalidOperationException($"{control.Name} hors de la ligne");
}
