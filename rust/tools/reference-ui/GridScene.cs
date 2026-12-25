using System.Collections.ObjectModel;
using System.Globalization;
using Avalonia.Controls;
using Avalonia.LogicalTree;

namespace Radio.ReferenceUi;

/// <summary>
/// Rend vivantes les scenes de grille, qui n'ont pas de code-behind. <c>Tag="lignes 20"</c> : la grille montre vingt lignes, et le TextBlock « Journal » dit son choix,
/// l'ordre de ses colonnes et le dernier tri demande. Les boutons changent la liste ou le choix : <c>retire 2</c>, <c>ajoute 0</c>, <c>montre 15</c>, <c>choisit 5</c>.
/// </summary>
internal static class GridScene
{
    /// <summary>Une ligne de la grille.</summary>
    public sealed record Row(int Rank, string Name);

    public static void Attach(Control root)
    {
        if (root.GetLogicalDescendants().OfType<DataGrid>().FirstOrDefault(g => g.Tag is string tag && tag.StartsWith("lignes ", StringComparison.Ordinal)) is not { } grid) return;
        var journal = root.FindControl<TextBlock>("Journal")!;
        var rows = new ObservableCollection<Row>(Enumerable.Range(0, Number(grid)).Select(NewRow));
        string sort = "";
        void Write()
        {
            string chosen = string.Join(',', grid.SelectedItems.OfType<Row>().Select(r => r.Rank).Order());
            string order = string.Join(',', grid.Columns.OrderBy(c => c.DisplayIndex).Select(c => c.Tag));
            string columns = string.Join(' ', grid.Columns.OrderBy(c => c.DisplayIndex).Select(c => c.ActualWidth.ToString("0.##", CultureInfo.InvariantCulture)));
            journal.Text = $"{chosen}\ncourant {(grid.SelectedItem as Row)?.Rank} en {grid.SelectedIndex}, colonnes {order}\n{columns}\n{sort}";
        }

        grid.SelectionChanged += (_, _) => Write();
        grid.ColumnReordered += (_, _) => Write();
        grid.LayoutUpdated += (_, _) => Write();
        grid.Sorting += (_, e) =>
        {
            sort += $" tri {e.Column.Tag}";
            e.Handled = true;
            Write();
        };
        grid.ItemsSource = rows;
        foreach (var button in root.GetLogicalDescendants().OfType<Button>())
        {
            if (button.Tag is not string tag) continue;
            button.Click += (_, _) =>
            {
                int number = Number(button);
                if (tag.StartsWith("retire", StringComparison.Ordinal)) rows.RemoveAt(number);
                else if (tag.StartsWith("ajoute", StringComparison.Ordinal)) rows.Insert(number, NewRow(rows.Count + 100));
                else if (tag.StartsWith("montre", StringComparison.Ordinal)) grid.ScrollIntoView(rows[number], null);
                else grid.SelectedItem = rows[number];
                Write();
            };
        }
        Write();
    }

    private static Row NewRow(int rank) => new(rank, $"Ligne {rank}");

    private static int Number(Control control) => int.Parse(((string)control.Tag!).Split(' ')[1], CultureInfo.InvariantCulture);
}
