using Avalonia;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Platform;
using Radio.Client.Presentation.Programming;

namespace Radio.Client.Desktop.Views.Programming;

// Selection de plusieurs lignes du LOG a la souris : Ctrl+clic (Cmd+clic sur macOS) ajoute ou enleve une ligne, Maj+clic etend
// depuis l'ancre. Le clic simple reste celui de la liste (une seule ligne). Toute decision est dans LogEditorViewModel.
public partial class LogPage
{
    /// <summary>Ctrl+clic / Maj+clic sur une ligne : la liste ne change pas sa selection elle-meme, le LOG marque les lignes.</summary>
    internal void OnDayListModifiedPress(object? sender, PointerPressedEventArgs e)
    {
        if (_vm is null || !e.GetCurrentPoint(DayList).Properties.IsLeftButtonPressed) return;
        bool toggle = e.KeyModifiers.HasFlag(KeyModifiers.Control) || (PlatformChrome.IsMacOS && e.KeyModifiers.HasFlag(KeyModifiers.Meta));
        bool extend = e.KeyModifiers.HasFlag(KeyModifiers.Shift);
        if (!toggle && !extend)
        {
            // Clic simple sur la ligne courante : la liste ne change rien, la selection revient a cette seule ligne (et elle redevient glissable).
            if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is LogLineRow plain) _vm.Log.PlainClick(plain.Entry);
            return;
        }
        if ((e.Source as Visual)?.FindAncestorOfType<ListBoxItem>(includeSelf: true)?.DataContext is not LogLineRow row) return;
        if (extend) _vm.Log.ExtendTo(row.Entry);
        else _vm.Log.ToggleMark(row.Entry);
        DayList.Focus(NavigationMethod.Pointer);
        e.Handled = true;
    }
}
