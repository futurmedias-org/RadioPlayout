using Avalonia;
using Avalonia.Controls;
using Avalonia.VisualTree;

namespace Radio.Client.Desktop.Views.Shell;

/// <summary>
/// Le clavier suit la fenetre active. Le focus est unique pour tout le poste : une fenetre qui n'a encore rien de focalise ne le reprend pas en s'activant, et la touche repart vers
/// l'element focalise de l'autre fenetre. Espace, tape dans la fenetre detachee de l'Antenne, partait alors a la Programmation ouverte dans la fenetre principale, et ne faisait rien.
/// </summary>
internal static class WindowKeyboard
{
    public static void Follow(Window window)
    {
        window.Focusable = true;
        window.IsTabStop = false;
        window.Activated += (_, _) =>
        {
            // Un element de cette fenetre garde son focus : seul un focus reste ailleurs revient ici.
            if (window.FocusManager?.GetFocusedElement() is Visual focused && ReferenceEquals(focused.GetVisualRoot(), window)) return;
            window.Focus();
        };
    }
}
