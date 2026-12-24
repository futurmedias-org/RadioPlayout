using Avalonia.Controls;
using Avalonia.Input;
using Radio.Client.Presentation.Shell;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>Bandeaux du poste : au survol, le compte a rebours s'arrete (sur toutes les fenetres : c'est le meme bandeau).</summary>
public partial class ToastLayer : UserControl
{
    public ToastLayer() => InitializeComponent();

    private void OnToastEnter(object? sender, PointerEventArgs e)
    {
        if (sender is Control { DataContext: ToastViewModel t }) t.IsHeld = true;
    }

    private void OnToastExit(object? sender, PointerEventArgs e)
    {
        if (sender is Control { DataContext: ToastViewModel t }) t.IsHeld = false;
    }
}
