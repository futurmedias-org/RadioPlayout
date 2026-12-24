using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Antenne;

/// <summary>
/// Ecran Antenne. Code-behind visuel seulement : tailles continues selon la place (<see cref="AntenneMetrics"/>), classes pour ce qui change de
/// structure (compact sous 1360 px de large : FIN repliee ; short sous 760 px de haut ; wide a partir de 2100 px ; tall a partir de 1150 px de haut : sortie antenne),
/// et part de la playlist (un peu moins en compact : l'en-tete du deck a l'antenne garde ses boutons) ; tout le reste est dans AntenneScreenViewModel et MainViewModel.
/// </summary>
public partial class AntenneScreenView : UserControl
{
    public const double CompactWidth = 1360;
    public const double ShortHeight = 760;
    public const double WideWidth = 2100;
    public const double MediumHeight = 1000;
    public const double TallHeight = 1150;

    public AntenneScreenView()
    {
        InitializeComponent();
        ApplyMetrics(new Size(AntenneMetrics.ReferenceWidth, AntenneMetrics.ReferenceHeight));
        PlaylistList.AddHandler(DragDrop.DragOverEvent, OnPlaylistDragOver);
        PlaylistList.AddHandler(DragDrop.DropEvent, OnPlaylistDrop);
        // Une ligne en attente se glisse a la souris (2026-11-07) ; Ctrl+↑ / ↓ et le menu de la ligne restent.
        RowDrag = new ListRowDrag(PlaylistList,
            item => DataContext is AntenneScreenViewModel vm && item is PlaylistItemViewModel p && vm.Air.CanMoveItem(p),
            (item, target, after) => DropIndex(item, target, after) >= 0,
            (item, target, after) =>
            {
                if (DataContext is not AntenneScreenViewModel vm || item is not PlaylistItemViewModel p || DropIndex(item, target, after) is not (>= 0 and var to)) return;
                vm.Air.MoveItem(p, to);
                // La liste deselectionne une ligne deplacee : la ligne glissee reste choisie (y compris quand l'etat du serveur revient).
                vm.Air.SelectedItem = p;
                Avalonia.Threading.Dispatcher.UIThread.Post(() => { if (vm.Air.Playlist.Contains(p)) vm.Air.SelectedItem = p; }, Avalonia.Threading.DispatcherPriority.Background);
            },
            // Gardes de la regle partagee : une ligne qui part ou a heure fixe dit pourquoi elle ne se glisse pas ; un depot
            // refuse s'ecrit sur la ligne visee, puis dans le bandeau au lacher.
            dragRefusal: item => DataContext is AntenneScreenViewModel vm && item is PlaylistItemViewModel p ? vm.Air.MoveRefusal(p) : null,
            dropRefusal: (item, target, after) => DataContext is AntenneScreenViewModel vm && item is PlaylistItemViewModel p && target is PlaylistItemViewModel t
                ? vm.Air.DropRefusal(p, vm.Air.Playlist.IndexOf(t) + (after ? 1 : 0)) : null,
            refused: why => { if (DataContext is AntenneScreenViewModel vm) vm.Air.SayRefusal(why); });
    }

    /// <summary>Glisser une ligne de la playlist pour la deplacer.</summary>
    internal ListRowDrag RowDrag { get; }

    private int DropIndex(object item, object target, bool after)
        => DataContext is AntenneScreenViewModel vm && item is PlaylistItemViewModel p && target is PlaylistItemViewModel t
            ? vm.Air.DropIndexFor(p, vm.Air.Playlist.IndexOf(t) + (after ? 1 : 0)) : -1;

#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
    /// <summary>Lignes de la mediatheque glissees jusqu'ici (le rail bascule sur l'antenne au survol) : depot avant la ligne visee, ou en fin.</summary>
    private void OnPlaylistDragOver(object? sender, DragEventArgs e)
    {
        if (!e.Data.Contains(Library.MediaLibraryScreenView.MediaRowsFormat) || DataContext is not AntenneScreenViewModel vm) return;
        e.DragEffects = vm.Air.DropIndexForMedia(TargetIndex(e, vm)) >= 0 ? DragDropEffects.Copy : DragDropEffects.None;
        e.Handled = true;
    }

    private async void OnPlaylistDrop(object? sender, DragEventArgs e)
    {
        if (DataContext is not AntenneScreenViewModel vm || e.Data.Get(Library.MediaLibraryScreenView.MediaRowsFormat) is not string ids) return;
        e.Handled = true;
        // Dans l'ordre : chacun juste apres la ligne que le precedent a posee (un recalage ne renverse pas l'ordre).
        var media = ids.Split(',', StringSplitOptions.RemoveEmptyEntries).Select(s => long.TryParse(s, out var v) ? v : -1).Where(v => v > 0).ToList();
        await vm.Air.DropMediaRangeAsync(media, TargetIndex(e, vm));
    }
#pragma warning restore CS0618

    /// <summary>Clic hors de la recherche « Ajouter un élément… » : elle se ferme sans rien ajouter.</summary>
    private void OnAddScrimPressed(object? sender, PointerPressedEventArgs e)
    {
        if (DataContext is AntenneScreenViewModel vm) vm.CloseAddPicker();
        e.Handled = true;
    }

    private static int TargetIndex(DragEventArgs e, AntenneScreenViewModel vm)
        => (e.Source as Avalonia.Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is Radio.Client.Presentation.ViewModels.PlaylistItemViewModel item
            ? vm.Air.Playlist.IndexOf(item) : vm.Air.Playlist.Count;

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        ApplySizeClasses(e.NewSize);
    }

    private double _metrics;

    /// <summary>Tailles continues (<see cref="AntenneMetrics"/>) : un seul remplacement des ressources, seulement quand le facteur change.</summary>
    private void ApplyMetrics(Size size)
    {
        double key = AntenneMetrics.Factor(size.Width, size.Height);
        if (key == _metrics) return;
        _metrics = key;
        var resources = new ResourceDictionary();
        foreach (var (name, value) in AntenneMetrics.For(size.Width, size.Height)) resources[name] = value;
        Resources = resources;
    }

    public void ApplySizeClasses(Size size)
    {
        ApplyMetrics(size);
        Classes.Set("compact", size.Width < CompactWidth);
        Classes.Set("short", size.Height < ShortHeight);
        Classes.Set("wide", size.Width >= WideWidth);
        Classes.Set("medium", size.Height < MediumHeight);
        Classes.Set("tall", size.Height >= TallHeight);
        // Une definition de colonne ne se pose pas par style : la part de la playlist suit ici la classe compact.
        double playlist = size.Width < CompactWidth ? PlaylistShareCompact : PlaylistShare;
        if (Body.ColumnDefinitions.Count > 0 && Body.ColumnDefinitions[0].Width.Value != playlist)
            Body.ColumnDefinitions[0].Width = new GridLength(playlist, GridUnitType.Star);
    }

    /// <summary>Part de la playlist face aux decks (1 : la colonne des decks).</summary>
    public const double PlaylistShare = 1.45;
    public const double PlaylistShareCompact = 1.35;
}
