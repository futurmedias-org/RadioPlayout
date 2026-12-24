using System.ComponentModel;
using Avalonia.Controls;
using Avalonia.Threading;
using Radio.Client.Presentation.Programming;

namespace Radio.Client.Desktop.Views.Programming;

/// <summary>
/// Ecran Programmation. Code-behind visuel seulement : classe de taille (« compact » sous 1400 px de large, « short » sous 680 px de haut :
/// les onglets ecrivent alors moins), focus donne a la page choisie quand l'onglet change. Toute decision est dans ProgrammingScreenViewModel.
/// </summary>
public partial class ProgrammingScreenView : UserControl
{
    public const double CompactWidth = 1400, ShortHeight = 680;
    private ProgrammingScreenViewModel? _vm;

    public ProgrammingScreenView() => InitializeComponent();

    protected override void OnSizeChanged(SizeChangedEventArgs e)
    {
        base.OnSizeChanged(e);
        Classes.Set("compact", e.NewSize.Width < CompactWidth);
        Classes.Set("short", e.NewSize.Height < ShortHeight);
    }

    protected override void OnDataContextChanged(EventArgs e)
    {
        base.OnDataContextChanged(e);
        if (_vm is not null) _vm.PropertyChanged -= OnScreenChanged;
        _vm = DataContext as ProgrammingScreenViewModel;
        if (_vm is null) return;
        _vm.PropertyChanged += OnScreenChanged;
        _ = _vm.EnsureLoadedAsync();
    }

    private void OnScreenChanged(object? sender, PropertyChangedEventArgs e)
    {
        if (e.PropertyName != nameof(ProgrammingScreenViewModel.SelectedTab)) return;
        // L'onglet choisi prend le clavier tout de suite (fleches de la grille, liste des creneaux…).
        Dispatcher.UIThread.Post(FocusPage, DispatcherPriority.Loaded);
    }

    protected override void OnAttachedToVisualTree(Avalonia.VisualTreeAttachmentEventArgs e)
    {
        base.OnAttachedToVisualTree(e);
        Dispatcher.UIThread.Post(FocusPage, DispatcherPriority.Loaded);
    }

    private void FocusPage()
    {
        if (_vm is null || !IsEffectivelyVisible) return;
        switch (_vm.SelectedTab)
        {
            case Radio.Client.Presentation.ViewModels.ProgrammingTab.Log: LogPageView.FocusList(); break;
            case Radio.Client.Presentation.ViewModels.ProgrammingTab.Grid: GridPageView.FocusGrid(); break;
            case Radio.Client.Presentation.ViewModels.ProgrammingTab.Clocks: ClocksPageView.FocusSlots(); break;
            case Radio.Client.Presentation.ViewModels.ProgrammingTab.VoiceTracks: VoiceTrackPageView.FocusList(); break;
            default: Focus(); break;
        }
    }
}
