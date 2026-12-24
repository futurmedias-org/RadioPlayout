using Avalonia.Controls;
using Avalonia.Data.Converters;
using Radio.Client.Presentation.Airchecks;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Airchecks;

/// <summary>
/// Ecran Piges. Code-behind visuel seulement : classe de taille (« compact » sous 1400 px de large : colonnes plus etroites, retention lue dans
/// l'infobulle) et chargement a la premiere visite. Toute decision est dans AircheckScreenViewModel.
/// </summary>
public partial class AircheckScreenView : UserControl
{
    public const double CompactWidth = 1400;

    public AircheckScreenView() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        bool compact = e.NewSize.Width < CompactWidth;
        Classes.Set("compact", compact);
        Body.ColumnDefinitions[0].Width = new GridLength(compact ? 190 : 220);
        Body.ColumnDefinitions[2].Width = new GridLength(compact ? 330 : 380);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (DataContext is AircheckScreenViewModel vm) _ = vm.EnsureLoadedAsync();
    }
}

/// <summary>Convertisseurs de l'ecran Piges (etat ecrit d'un telechargement).</summary>
public static class AircheckConverters
{
    public static readonly IValueConverter IsError = new FuncValueConverter<AircheckDownloadState, bool>(s => s == AircheckDownloadState.Error);
}
