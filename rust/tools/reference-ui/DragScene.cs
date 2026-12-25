using System.Globalization;
using Avalonia.Controls;
using Avalonia.Input;
using Avalonia.LogicalTree;

namespace Radio.ReferenceUi;

/// <summary>
/// Rend vivantes les scenes de glisser-deposer, qui n'ont pas de code-behind. <c>Tag="source 3"</c> : la souris qui bouge bouton enfonce glisse l'element, avec ces effets permis.
/// <c>Tag="cible 2"</c> : l'element note ce qu'il recoit dans le TextBlock « Journal », et n'accepte que ces effets ; sans nombre, il laisse passer.
/// Les effets sont ceux de <see cref="DragDropEffects"/> : 1 copie, 2 deplace, 4 lie. Le Journal garde ses douze dernieres lignes.
/// </summary>
internal static class DragScene
{
    private const string Format = "radio/essai";

    public static void Attach(Control root)
    {
        if (root.FindControl<TextBlock>("Journal") is not { } journal) return;
        void Write(string line) => journal.Text = string.Join('\n', $"{journal.Text}\n{line}".Trim('\n').Split('\n').TakeLast(12));
        foreach (var control in root.GetLogicalDescendants().OfType<Control>())
        {
            string[] words = (control.Tag as string ?? "").Split(' ');
            var effects = words.Length > 1 ? (DragDropEffects)int.Parse(words[1], CultureInfo.InvariantCulture) : (DragDropEffects?)null;
            if (words[0] == "source") Source(control, effects!.Value, Write);
            if (words[0] == "cible") Target(control, effects, Write);
        }
    }

    private static void Source(Control control, DragDropEffects allowed, Action<string> write)
    {
        bool isDragging = false;
        control.PointerMoved += async (_, e) =>
        {
            if (isDragging || !e.GetCurrentPoint(control).Properties.IsLeftButtonPressed) return;
            isDragging = true;
#pragma warning disable CS0618 // Le client emploie encore cette forme.
            var data = new DataObject();
            data.Set(Format, control.Name!);
            var effect = await DragDrop.DoDragDrop(e, data, allowed);
#pragma warning restore CS0618
            isDragging = false;
            write($"fini {(int)effect}");
        };
    }

    private static void Target(Control control, DragDropEffects? accepted, Action<string> write)
    {
        void Listen(string name, Avalonia.Interactivity.RoutedEvent<DragEventArgs> routed) => control.AddHandler(routed, (_, e) =>
        {
            var at = e.GetPosition(control);
#pragma warning disable CS0618
            write(string.Create(CultureInfo.InvariantCulture, $"{name} {control.Name} {at.X},{at.Y} {e.Data.Get(Format)} {(int)e.DragEffects} {(int)e.KeyModifiers}"));
#pragma warning restore CS0618
            if (accepted is not { } effects) return;
            e.DragEffects = effects;
            e.Handled = true;
        });
        Listen("entre", DragDrop.DragEnterEvent);
        Listen("passe", DragDrop.DragOverEvent);
        Listen("sort", DragDrop.DragLeaveEvent);
        Listen("depose", DragDrop.DropEvent);
    }
}
