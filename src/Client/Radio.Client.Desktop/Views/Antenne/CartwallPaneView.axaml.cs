using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Antenne;

/// <summary>
/// Un volet de l'ecran Cartoucheur. Code-behind visuel seulement : le depot sur une case (le survol marque la case, la decision et les refus sont dans <see cref="CartwallViewModel"/>).
/// Un depot qu'on va refuser reste accepte par le systeme : un curseur « interdit » ne dirait pas pourquoi, le bandeau du depot le dit.
/// </summary>
public partial class CartwallPaneView : UserControl
{
    private Button? _over;

    public CartwallPaneView()
    {
        InitializeComponent();
        // Le premier survol d'un volet arrive en DragEnter (l'ecran vient de s'ouvrir sous le pointeur, par le rail) : il compte comme un survol.
        AddHandler(DragDrop.DragEnterEvent, OnDragOver);
        AddHandler(DragDrop.DragOverEvent, OnDragOver);
        AddHandler(DragDrop.DragLeaveEvent, OnDragLeave);
        AddHandler(DragDrop.DropEvent, OnDrop);
    }

    /// <summary>La case sous le pointeur, marge comprise : un depot entre deux cases ne se perd pas.</summary>
    private Button? CellAt(DragEventArgs e)
    {
        foreach (var button in this.GetVisualDescendants().OfType<Button>().Where(b => b.Classes.Contains("cart")))
            if (new Rect(button.Bounds.Size).Inflate(button.Margin).Contains(e.GetPosition(button))) return button;
        return null;
    }

    private void Mark(Button? cell)
    {
        if (ReferenceEquals(_over, cell)) return;
        _over?.Classes.Remove("dropover");
        cell?.Classes.Add("dropover");
        _over = cell;
    }

#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
    private static bool IsForUs(DragEventArgs e)
        => e.Data.Contains(MediaLibraryScreenView.MediaRowsFormat) || e.Data.Contains(MediaLibraryScreenView.MoveRowsFormat) || e.Data.Contains(DataFormats.Files);

    private void OnDragOver(object? sender, DragEventArgs e)
    {
        if (!IsForUs(e)) return;
        var cell = CellAt(e);
        Mark(cell);
        e.DragEffects = cell is null ? DragDropEffects.None : DragDropEffects.Copy;
        e.Handled = true;
    }

    private void OnDragLeave(object? sender, DragEventArgs e) => Mark(null);

    private async void OnDrop(object? sender, DragEventArgs e)
    {
        var button = CellAt(e);
        Mark(null);
        if (!IsForUs(e) || button?.DataContext is not CartCellViewModel cell || DataContext is not CartwallPaneViewModel pane) return;
        e.Handled = true;
        if (e.Data.Get(MediaLibraryScreenView.MediaRowsFormat) is string ids)
            await pane.Owner.DropMediaAsync(cell, ids.Split(',', StringSplitOptions.RemoveEmptyEntries).Select(s => long.TryParse(s, out var id) ? id : -1).Where(id => id > 0).ToList());
        else if (e.Data.Contains(MediaLibraryScreenView.MoveRowsFormat))
            pane.Owner.Refuse("Fichier manquant ou fiche hors diffusion : cet élément ne peut pas aller sur un cart.");
        else
            pane.Owner.Refuse("Un cart joue un élément de la médiathèque.", "Ajoutez d'abord ce fichier à la Médiathèque, puis glissez-le sur la case.");
    }
#pragma warning restore CS0618
}
