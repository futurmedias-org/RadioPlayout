using System.ComponentModel;
using System.Globalization;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Data.Converters;
using Avalonia.Input;
using Avalonia.Interactivity;
using Avalonia.Media;
using Avalonia.Threading;
using Avalonia.VisualTree;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Coquille. Code-behind visuel seulement : deplacer la fenetre par la barre de titre, focus de la palette, clic sur une action de la palette.
/// Toute decision est dans ShellViewModel ; bandeaux et dialogue ont leur controle (ToastLayer, DialogLayer), partage avec les fenetres detachees.
/// </summary>
public partial class ShellView : UserControl
{
    private ShellViewModel? _vm;

    /// <summary>Sous cette largeur, la barre de titre replie ses libelles secondaires (role du compte, touches de la palette, titre a l'antenne, liaison qui va bien).</summary>
    public const double CompactWidth = 1500;
    /// <summary>A partir de cette largeur, Se déconnecter et la liaison qui va bien gardent leur libelle.</summary>
    public const double WideWidth = 1900;
    /// <summary>A partir de cette largeur, Détacher et la palette gardent aussi le leur (les stations passent avant).</summary>
    public const double XWideWidth = 2400;

    public ShellView()
    {
        InitializeComponent();
        AddHandler(DragDrop.DragOverEvent, OnRailDragOver);
        WindowTitleBar.Attach(TitleBar);
        // Ranger les stations a la souris : la station tombe avant ou apres celle qu'on vise ; l'ordre s'enregistre sur le poste.
        StationDrag = new StationStripDrag(StationChips,
            (item, target, after) => _vm?.Antenna is { } a && item is StationChip c && target is StationChip t && a.WouldMove(c, t, after),
            (item, target, after) => { if (_vm?.Antenna is { } a && item is StationChip c && target is StationChip t) a.MoveBeside(c, t, after); });
        // Le nombre de stations visibles suit la place laissee par le reste de la barre.
        TitleGrid.LayoutUpdated += (_, _) => FitStations();
    }

    /// <summary>Glisser une station de la barre de titre pour la ranger.</summary>
    internal StationStripDrag StationDrag { get; }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.Palette.PropertyChanged -= OnPaletteChanged;
        _vm = DataContext as ShellViewModel;
        if (_vm is not null) _vm.Palette.PropertyChanged += OnPaletteChanged;
    }

    // ------------------------------------------------------------------ stations de la barre de titre

    /// <summary>
    /// Place gardee au milieu pour le rappel de l'antenne quand il est affiche (hors de l'ecran Antenne : ON AIR et le reste, le titre s'il reste de la place). A l'ecran
    /// Antenne, ou l'on passe le plus de temps, cette place revient aux stations ; ailleurs, une station peut passer derriere « +N ».
    /// </summary>
    internal const double StripReserveCompact = 150, StripReserve = 210, MinGap = 16;
    private const int SwitcherColumn = 2, StripColumn = 4;
    private readonly Dictionary<string, double> _textWidths = new(StringComparer.Ordinal);
    private readonly Dictionary<string, double> _chipWidths = new(StringComparer.OrdinalIgnoreCase);
    /// <summary>Ce qu'une station ajoute a son code (marges, point, bord), mesure sur une station affichee.</summary>
    private double _chipChrome = 33;

    /// <summary>
    /// Combien de stations tiennent dans la barre : la largeur de la grille, moins tout le reste (colonnes mesurees), moins la reserve du rappel de l'antenne. Les stations
    /// affichees donnent leur largeur ; les autres s'estiment d'apres leur code, au gabarit d'une station affichee. La station ouverte reste toujours visible ; « +N » prend
    /// sa place quand toutes ne tiennent pas.
    /// </summary>
    private void FitStations()
    {
        if (_vm?.Antenna is not { HasChoice: true } antenna || TitleGrid.Bounds.Width <= 0) return;
        var cols = TitleGrid.ColumnDefinitions;
        double others = 0;
        for (int i = 0; i < cols.Count; i++) if (i != SwitcherColumn && i != StripColumn) others += cols[i].ActualWidth;
        var sw = StationSwitcher;
        double chrome = sw.Margin.Left + sw.Margin.Right + sw.Padding.Left + sw.Padding.Right + sw.BorderThickness.Left + sw.BorderThickness.Right;
        double reserve = !_vm.ShowOnAirStrip ? MinGap : Classes.Contains("compact") ? StripReserveCompact : StripReserve;
        double room = TitleGrid.Bounds.Width - others - chrome - reserve;

        // Une station deja affichee garde sa largeur mesuree, meme repliee ensuite : sans cela, une estimation un peu juste ferait osciller la barre.
        foreach (var c in StationChips.GetRealizedContainers())
            if (c.IsVisible && c.Bounds.Width > 0 && c.DataContext is StationChip chip)
            {
                _chipWidths[chip.Code] = c.Bounds.Width;
                _chipChrome = c.Bounds.Width - TextWidth(chip.Code);
            }
        var widths = antenna.All.Select(c => _chipWidths.TryGetValue(c.Code, out double w) ? w : _chipChrome + TextWidth(c.Code)).ToList();
        double more = StationMore.IsVisible && StationMore.Bounds.Width > 0 ? StationMore.Bounds.Width : 46;
        int current = antenna.All.ToList().FindIndex(c => c.IsCurrent);
        int fit = StationStripFit.Count(widths, current, room, more, spacing: 2);
        if (fit != antenna.VisibleLimit) antenna.VisibleLimit = fit;
    }

    /// <summary>Largeur du code d'une station au gabarit de la barre (12 px, demi-gras), bornee comme le texte d'une station.</summary>
    private double TextWidth(string code)
    {
        if (_textWidths.TryGetValue(code, out double w)) return w;
        var family = this.TryFindResource("Font.UI", out var f) && f is FontFamily ff ? ff : FontFamily.Default;
        double size = this.TryFindResource("FontSize.Small", out var s) && s is double d ? d : 12;
        var text = new FormattedText(code, CultureInfo.CurrentCulture, FlowDirection.LeftToRight, new Typeface(family, FontStyle.Normal, FontWeight.SemiBold), size, null);
        w = Math.Min(104, text.WidthIncludingTrailingWhitespace + code.Length * 0.3);
        _textWidths[code] = w;
        return w;
    }

    /// <summary>
    /// Une station choisie dans la liste « +N » (ou l'ordre des stations) : la liste se ferme, apres la commande du bouton (Click passe avant elle ; fermer tout de suite
    /// detacherait la ligne de ses donnees et la commande ne partirait pas).
    /// </summary>
    private void OnOverflowStationClick(object? sender, RoutedEventArgs e) => Dispatcher.UIThread.Post(() => StationMore.Flyout?.Hide());

    private void OnPaletteChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(CommandPaletteViewModel.IsOpen) && _vm?.Palette.IsOpen == true)
        {
            // Ouverte au clavier depuis une fenetre detachee : la palette est ici, le clavier y vient.
            if (TopLevel.GetTopLevel(this) is Window { IsActive: false } window) window.Activate();
            Dispatcher.UIThread.Post(() => PaletteSearch.Focus(), DispatcherPriority.Loaded);
        }
        if (e.PropertyName == nameof(CommandPaletteViewModel.Selected) && _vm?.Palette.Selected is { } sel)
            PaletteList.ScrollIntoView(sel);
    }

    /// <summary>Clic droit sur le rail : rien a proposer sur les entrees qui ne se detachent pas (editeurs, administration).</summary>
    private void OnRailMenuOpening(object? sender, CancelEventArgs e)
    {
        if (sender is Control { DataContext: NavigationItem { CanDetach: false } }) e.Cancel = true;
    }

    private void OnScrimPressed(object? sender, PointerPressedEventArgs e) => _vm?.Palette.Close();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        Classes.Set("compact", e.NewSize.Width < CompactWidth);
        Classes.Set("wide", e.NewSize.Width >= WideWidth);
        Classes.Set("xwide", e.NewSize.Width >= XWideWidth);
        // Rail plus serre sous 820 px de haut (entrees de 44 px) : les douze entrees (dont Paramètres et Aide en bas) tiennent sans defiler en 1280 × 720.
        Classes.Set("short", e.NewSize.Height < 820);
    }

    private void OnOnAirStripPressed(object? sender, PointerPressedEventArgs e) => _vm?.Navigate("antenne");

    /// <summary>Survol d'une entree du rail pendant un glisser de lignes de la mediatheque : l'ecran s'ouvre apres ce delai (depot dans la playlist, ou sur une case du cartoucheur).</summary>
    private static readonly TimeSpan SpringDelay = TimeSpan.FromMilliseconds(600);
    private string? _springKey;
    private DateTime _springSince;

#pragma warning disable CS0618 // IDataObject : API de glisser-deposer d'Avalonia 11
    private void OnRailDragOver(object? sender, DragEventArgs e)
    {
        if (_vm is null || !e.Data.Contains(Library.MediaLibraryScreenView.MediaRowsFormat)) return;
        string? key = (e.Source as Visual)?.FindAncestorOfType<Button>(includeSelf: true)?.Tag as string;
        if (key is not ("antenne" or "cartoucheur")) { _springKey = null; return; }
        e.DragEffects = DragDropEffects.None;
        if (_springKey != key) { _springKey = key; _springSince = DateTime.UtcNow; return; }
        if (DateTime.UtcNow - _springSince >= SpringDelay) { _vm.Navigate(key); _springKey = null; }
    }
#pragma warning restore CS0618

    private void OnPaletteItemTapped(object? sender, TappedEventArgs e)
    {
        if (sender is Control { DataContext: PaletteCommand cmd }) _vm?.Palette.Execute(cmd);
    }
}

/// <summary>Combien de stations la barre de titre peut montrer (logique pure, testee a part).</summary>
internal static class StationStripFit
{
    /// <summary>
    /// Le plus grand nombre de stations qui tiennent dans <paramref name="room"/> : les premieres de l'ordre, la station ouverte (<paramref name="current"/>, -1 sans) a la
    /// derniere place visible si elle est plus loin, plus « +N » (<paramref name="more"/>) quand toutes ne tiennent pas. Au moins une.
    /// </summary>
    public static int Count(IReadOnlyList<double> widths, int current, double room, double more, double spacing)
    {
        int total = widths.Count;
        if (total == 0) return 0;
        double Width(int n)
        {
            double sum = 0;
            for (int i = 0; i < n; i++) sum += widths[i];
            if (current >= n) sum += widths[current] - widths[n - 1];
            return sum + spacing * (n - 1);
        }
        if (Width(total) <= room) return total;
        for (int n = total - 1; n >= 1; n--)
            if (Width(n) + spacing + more <= room) return n;
        return 1;
    }
}

/// <summary>Convertisseurs propres a la coquille.</summary>
public static class ShellConverters
{
    /// <summary>(fraction 0..1, largeur disponible) → largeur du filet de progression d'un bandeau.</summary>
    public static readonly IMultiValueConverter ProgressWidth = new FuncMultiValueConverter<object?, double>(values =>
    {
        var list = values.ToList();
        double f = list.Count > 0 && list[0] is double d ? d : 0;
        double w = list.Count > 1 && list[1] is double width ? width : 0;
        return Math.Max(0, Math.Clamp(f, 0, 1) * Math.Max(0, w - 12));
    });

    /// <summary>Ton d'un badge du rail : « onair » (prise en cours) → aplat rouge.</summary>
    public static readonly IValueConverter IsOnAirTone = new FuncValueConverter<string?, bool>(t => t == "onair");
}
