using System.ComponentModel;
using System.Globalization;
using Avalonia.Controls;
using Avalonia.Data;
using Avalonia.Data.Converters;
using Avalonia.Threading;
using Radio.Client.Presentation.Settings;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Settings;

/// <summary>
/// Ecran Paramètres du poste. Code-behind visuel seulement : classe de taille (« compact » sous 1400 px : navigation plus etroite, touches
/// Alt+n masquees), defilement remis en haut quand la section change, ligne choisie ramenee a l'ecran pendant une capture. Toute decision
/// est dans PosteSettingsScreenViewModel.
/// </summary>
public partial class SettingsScreenView : UserControl
{
    private PosteSettingsScreenViewModel? _vm;

    public SettingsScreenView()
    {
        InitializeComponent();
        // Connexion au serveur › Ordre des stations : une ligne se glisse a la souris (les fleches et « Mettre en premier » restent) ; enregistre tout de suite.
        StationOrderDrag = new Shell.ListRowDrag(StationOrderList,
            item => item is StationChip,
            (item, target, after) => _vm?.Stations is { } s && item is StationChip c && target is StationChip t && s.WouldMove(c, t, after),
            (item, target, after) => { if (_vm?.Stations is { } s && item is StationChip c && target is StationChip t) s.MoveBeside(c, t, after); });
    }

    /// <summary>Glisser une station dans l'ordre des stations.</summary>
    internal Shell.ListRowDrag StationOrderDrag { get; }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < 1400;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[0].Width = new GridLength(compact ? 228 : 260);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnScreenChanged;
        _vm = DataContext as PosteSettingsScreenViewModel;
        if (_vm is not null) _vm.PropertyChanged += OnScreenChanged;
    }

    private void OnScreenChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(PosteSettingsScreenViewModel.SelectedPage))
            Dispatcher.UIThread.Post(() => PageScroll.Offset = default, DispatcherPriority.Loaded);
    }
}

/// <summary>Convertisseurs des Paramètres : champs numeriques (NumericUpDown travaille en decimal).</summary>
public static class SettingsConverters
{
    public static readonly IValueConverter Integer = new IntDecimal();
    public static readonly IValueConverter Double = new DoubleDecimal();

    private sealed class IntDecimal : IValueConverter
    {
        public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture) => value is int i ? (decimal)i : null;
        public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture) => value is decimal d ? (int)Math.Round(d) : BindingOperations.DoNothing;
    }

    private sealed class DoubleDecimal : IValueConverter
    {
        public object? Convert(object? value, Type targetType, object? parameter, CultureInfo culture) => value is double v && !double.IsNaN(v) ? (decimal)v : null;
        public object? ConvertBack(object? value, Type targetType, object? parameter, CultureInfo culture) => value is decimal d ? (double)d : BindingOperations.DoNothing;
    }
}
