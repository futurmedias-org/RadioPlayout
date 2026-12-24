using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Radio.Client.Presentation.Antenne;

namespace Radio.Client.Desktop.Views.Antenne;

/// <summary>Ecran Cartoucheur. Code-behind visuel seulement : tailles selon la place (<see cref="AntenneMetrics.ForCartwall"/>), fermeture du choix d'un son en cliquant a cote.</summary>
public partial class CartwallScreenView : UserControl
{
    private double _metrics;

    public CartwallScreenView()
    {
        InitializeComponent();
        ApplyMetrics(new Size(AntenneMetrics.ReferenceWidth, AntenneMetrics.ReferenceHeight));
    }

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        ApplyMetrics(e.NewSize);
    }

    private void ApplyMetrics(Size size)
    {
        double key = AntenneMetrics.Factor(size.Width, size.Height);
        if (key == _metrics) return;
        _metrics = key;
        var resources = new ResourceDictionary();
        foreach (var (name, value) in AntenneMetrics.ForCartwall(size.Width, size.Height)) resources[name] = value;
        Resources = resources;
    }

    private void OnScrimPressed(object? sender, PointerPressedEventArgs e) => (DataContext as CartwallScreenViewModel)?.Cartwall.ClosePicker();

    private void OnOpenLibrary(object? sender, RoutedEventArgs e) => (DataContext as CartwallScreenViewModel)?.BrowseLibrary();
}
