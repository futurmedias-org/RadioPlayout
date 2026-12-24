using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.VisualTree;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>Barre de titre dessinee par le poste (zone client etendue) : la fenetre se deplace par elle, un double clic la met en plein ecran ou l'en sort.</summary>
public static class WindowTitleBar
{
    public static void Attach(Control bar)
    {
        bar.PointerPressed += (_, e) =>
        {
            if (e.Source is Visual v && IsInteractive(v)) return;
            if (e.GetCurrentPoint(bar).Properties.IsLeftButtonPressed && e.ClickCount == 1 && TopLevel.GetTopLevel(bar) is Window w) w.BeginMoveDrag(e);
        };
        bar.DoubleTapped += (_, e) =>
        {
            if (e.Source is Visual v && IsInteractive(v)) return;
            if (TopLevel.GetTopLevel(bar) is Window w) w.WindowState = w.WindowState == WindowState.Maximized ? WindowState.Normal : WindowState.Maximized;
        };
    }

    private static bool IsInteractive(Visual v)
    {
        for (Visual? p = v; p is not null; p = p.GetVisualParent()) if (p is Button or TextBox) return true;
        return false;
    }
}
