using Avalonia.Controls;
using Avalonia.Data.Converters;
using Avalonia.Input;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Programmation › CAMPAGNES. Code-behind visuel seulement : clic sur une case = reserver ou liberer, Maj+clic = un passage de plus, liste
/// plus etroite sous 1300 px, fermeture du rapport par le voile. Toute decision est dans CampaignPageViewModel / CampaignEditorViewModel.
/// </summary>
public partial class CampaignsPage : UserControl
{
    /// <summary>Une campagne terminee s'ecrit attenuee (son etat reste ecrit : TERMINÉE).</summary>
    public static readonly IValueConverter EndedOpacity = new FuncValueConverter<CampaignStatus, double>(s => s == CampaignStatus.Ended ? 0.6 : 1.0);

    public CampaignsPage() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        Body.ColumnDefinitions[0].Width = new GridLength(e.NewSize.Width < 1300 ? 250 : 290);
    }

    private void OnCellPressed(object? sender, PointerPressedEventArgs e)
    {
        if (sender is not Control { DataContext: CampaignCellViewModel cell } || DataContext is not CampaignPageViewModel vm) return;
        if (!e.GetCurrentPoint(this).Properties.IsLeftButtonPressed) return;
        var command = e.KeyModifiers.HasFlag(KeyModifiers.Shift) ? vm.Campaign.AddPassCommand : vm.Campaign.ToggleCellCommand;
        command.Execute(cell);
        e.Handled = true;
    }

    private void OnReportScrimPressed(object? sender, PointerPressedEventArgs e) => (DataContext as CampaignPageViewModel)?.CloseReportCommand.Execute(null);
}
