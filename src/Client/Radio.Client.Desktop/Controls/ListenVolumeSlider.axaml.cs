using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// Pastille du volume d'ecoute (voir ListenVolumeViewModel). Reglee a la souris, elle rend le focus a ce qui l'avait : les fleches ne restent pas
/// prisonnieres du curseur (elles deplacent le curseur de l'onde, la ligne de la liste). Atteint au clavier (Tab), il garde ses fleches.
/// </summary>
public sealed partial class ListenVolumeSlider : UserControl
{
    private IInputElement? _focusBefore;
    private bool _pressed;

    public ListenVolumeSlider()
    {
        InitializeComponent();
        // Tunnel : avant que le clic ne donne le focus au curseur, et meme quand le curseur a deja traite le relachement.
        AddHandler(PointerPressedEvent, OnPressed, RoutingStrategies.Tunnel, handledEventsToo: true);
        AddHandler(PointerReleasedEvent, OnReleased, RoutingStrategies.Tunnel, handledEventsToo: true);
        // Molette n'importe ou sur la pastille, sans faire defiler la liste dessous : meme pas que les fleches.
        AddHandler(PointerWheelChangedEvent, OnWheel, RoutingStrategies.Tunnel);
    }

    private void OnWheel(object? sender, PointerWheelEventArgs e)
    {
        if (DataContext is not ListenVolumeViewModel volume || e.Delta.Y == 0) return;
        volume.Percent = Math.Clamp(volume.Percent + Math.Sign(e.Delta.Y) * 5, 0, 100);
        e.Handled = true;
    }

    private void OnPressed(object? sender, PointerPressedEventArgs e)
    {
        _focusBefore = TopLevel.GetTopLevel(this)?.FocusManager?.GetFocusedElement();
        _pressed = true;
    }

    private void OnReleased(object? sender, PointerReleasedEventArgs e)
    {
        if (!_pressed) return;
        _pressed = false;
        var before = _focusBefore;
        _focusBefore = null;
        if (before is Slider) return; // deja sur un curseur au clavier : il le reste
        if (before is { IsEffectivelyVisible: true } && before.Focus()) return;
        TopLevel.GetTopLevel(this)?.FocusManager?.ClearFocus();
    }
}
