using System.ComponentModel;
using Avalonia.Controls;
using Avalonia.Threading;
using Radio.Client.Presentation.Editors;

namespace Radio.Client.Desktop.Views.Editors;

/// <summary>Ecran Éditeur de mix. Code-behind visuel seulement : la ligne de temps prend le focus a l'ouverture.</summary>
public partial class MixEditorScreenView : UserControl
{
    private MixEditorScreenViewModel? _screen;

    public MixEditorScreenView() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        Classes.Set("compact", e.NewSize.Width < 1400);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_screen is not null) _screen.PropertyChanged -= OnScreenChanged;
        _screen = DataContext as MixEditorScreenViewModel;
        if (_screen is not null) _screen.PropertyChanged += OnScreenChanged;
        FocusTimeline();
    }

    private void OnScreenChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName == nameof(MixEditorScreenViewModel.Editor)) FocusTimeline();
    }

    private void FocusTimeline()
    {
        if (_screen?.Editor is not null) Dispatcher.UIThread.Post(() => Timeline.Focus(), DispatcherPriority.Loaded);
    }
}

/// <summary>Pas de calage des boutons (ms) : les memes que les fleches (regle T6 : 0,1 s ; Maj ×10 ; Ctrl ÷10).</summary>
public static class MixSteps
{
    public static readonly int MinusSecond = -1000, MinusTenth = -100, MinusHundredth = -10, PlusHundredth = 10, PlusTenth = 100, PlusSecond = 1000;
}
