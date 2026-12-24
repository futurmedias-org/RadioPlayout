using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.Interactivity;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Fenetre d'un ecran detache. Code-behind visuel seulement : le clavier global passe par <see cref="KeyRouter"/> comme dans la fenetre principale, mais pour
/// l'ecran de cette fenetre (FADE et STOP valent partout, Espace ne joue que si cette fenetre montre l'Antenne). Ouverte et fermee par <see cref="DetachedWindows"/>.
/// </summary>
public partial class DetachedScreenWindow : Window
{
    public DetachedScreenWindow()
    {
        InitializeComponent();
        AddHandler(KeyDownEvent, OnKeyDownTunnel, RoutingStrategies.Tunnel);
        WindowKeyboard.Follow(this);
        WindowTitleBar.Attach(TitleBar);
    }

    private void OnKeyDownTunnel(object? sender, KeyEventArgs e)
    {
        if (DataContext is DetachedScreenViewModel vm) KeyRouter.Handle(vm.Shell, e, FocusManager?.GetFocusedElement(), vm.Screen);
    }

    private void OnOnAirStripPressed(object? sender, PointerPressedEventArgs e)
    {
        if (DataContext is DetachedScreenViewModel vm) vm.Shell.Navigate("antenne");
    }
}
