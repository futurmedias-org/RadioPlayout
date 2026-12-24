using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// « Déplacement son dans programmation » : un creneau d'horloge glisse par sa poignee tombe la ou le trait bleu d'insertion
/// le montre, en descendant comme en montant. Avant : en descendant, il se placait un cran sous le trait (retire de sa place avant d'etre
/// insere, l'index vise n'etait pas corrige). Meme regle que le LOG et la playlist (ListRowDrag) : moitie haute de la ligne visee = trait
/// au-dessus, moitie basse = trait en dessous ; aucun trait la ou rien ne bougerait.
/// </summary>
public sealed class ClockSlotDragTests
{
    private static (ClockEditorViewModel Clocks, ListBox List) OpenStd(DemoPost post)
    {
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(1); // STD : 13 creneaux, tous visibles en 1600 × 900
        ProgrammingTests.Settle(post, 2);
        clocks.Code.Should().Be("STD");
        return (clocks, post.Find<ListBox>("SlotList")!);
    }

    private static ListBoxItem Row(ListBox list, ClockSlotViewModel slot) => (ListBoxItem)list.ContainerFromItem(slot)!;

    private static Point At(DemoPost post, Control c, double x, double y) => c.TranslatePoint(new Point(x, y), post.Window) ?? default;

    private static Point Grip(DemoPost post, ListBox list, ClockSlotViewModel slot)
    {
        var grip = Row(list, slot).GetVisualDescendants().OfType<Border>().First(b => b.Classes.Contains("grip"));
        return At(post, grip, grip.Bounds.Width / 2, grip.Bounds.Height / 2);
    }

    /// <summary>Point de la ligne visee : haut (trait au-dessus) ou bas (trait en dessous).</summary>
    private static Point Over(DemoPost post, ListBoxItem row, bool after) => At(post, row, row.Bounds.Width / 2, after ? row.Bounds.Height - 4 : 4);

    private static string[] Marks(ListBox list) => list.GetVisualDescendants().OfType<ListBoxItem>()
        .SelectMany(r => r.Classes.Where(c => c is "dropbefore" or "dropafter").Select(c => $"{((ClockSlotViewModel)r.DataContext!).Number}:{c}")).ToArray();

    /// <summary>Attrape la poignee du creneau, glisse au-dessus (ou en dessous) de la ligne visee ; rend les traits vus juste avant de lacher.</summary>
    private static string[] Drag(DemoPost post, ListBox list, ClockSlotViewModel slot, ClockSlotViewModel target, bool after)
    {
        var from = Grip(post, list, slot);
        var to = Over(post, Row(list, target), after);
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y + (to.Y > from.Y ? 12 : -12)), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(to, RawInputModifiers.LeftMouseButton);
        post.Tick();
        var marks = Marks(list);
        post.Window.MouseUp(to, MouseButton.Left);
        post.Tick();
        return marks;
    }

    /// <summary>
    /// Position finale exacte, en descendant et en montant, trait au-dessus ou en dessous de la ligne visee. Le cas signale par un animateur : trait entre
    /// deux lignes en descendant (au-dessus de la suivante ou en dessous de la precedente : meme place), le creneau s'y place, pas un cran plus bas.
    /// </summary>
    [AvaloniaTheory]
    [InlineData(1, 5, false, 4)]  // descente, trait au-dessus de la 6e ligne : entre la 5e et la 6e
    [InlineData(1, 4, true, 4)]   // descente, trait sous la 5e ligne : meme place
    [InlineData(2, 12, true, 12)] // descente jusqu'en fin d'horloge (sous la derniere ligne)
    [InlineData(9, 3, false, 3)]  // montee, trait au-dessus de la 4e ligne
    [InlineData(9, 2, true, 3)]   // montee, trait sous la 3e ligne : meme place
    [InlineData(10, 0, false, 0)] // montee jusqu'en tete
    public async Task A_dragged_slot_lands_exactly_where_the_insertion_bar_shows(int from, int over, bool after, int expected)
    {
        await using var post = new DemoPost(1600, 900);
        var (clocks, list) = OpenStd(post);
        var slot = clocks.Slots[from];
        var target = clocks.Slots[over];
        var others = clocks.Slots.Where(s => !ReferenceEquals(s, slot)).ToList();

        var marks = Drag(post, list, slot, target, after);

        clocks.Slots.IndexOf(slot).Should().Be(expected, $"lache avec le trait {(after ? "sous" : "au-dessus de")} la ligne {over + 1}, le creneau {from + 1} se place sur le trait");
        (after ? clocks.Slots[expected - 1] : clocks.Slots[expected + 1]).Should().BeSameAs(target, after ? "juste sous la ligne visee" : "juste au-dessus de la ligne visee");
        clocks.Slots.Where(s => !ReferenceEquals(s, slot)).Should().Equal(others, "les autres creneaux gardent leur ordre");
        marks.Should().Equal(new[] { $"{over + 1}:{(after ? "dropafter" : "dropbefore")}" }, "un seul trait, la ou le creneau tombera");
        clocks.SelectedSlot.Should().BeSameAs(slot, "la selection suit le creneau");
        clocks.IsDirty.Should().BeTrue();
        clocks.Status.Should().Be($"Créneau déplacé en position {expected + 1}");
        clocks.Slots.Select(s => s.Number).Should().Equal(Enumerable.Range(1, clocks.Slots.Count), "numeros et departs recomptes");
        Marks(list).Should().BeEmpty("le trait disparait au lacher");
    }

    /// <summary>Le trait suit la moitie de ligne survolee ; aucun trait (et rien ne bouge) juste au-dessus ou juste sous le creneau lui-meme ; Échap annule.</summary>
    [AvaloniaFact]
    public async Task The_bar_follows_the_half_row_and_hides_where_nothing_would_move()
    {
        await using var post = new DemoPost(1600, 900);
        var (clocks, list) = OpenStd(post);
        var slot = clocks.Slots[5];
        var order = clocks.Slots.ToList();
        var from = Grip(post, list, slot);
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y + 12), RawInputModifiers.LeftMouseButton);

        void Hover(int row, bool after) { post.Window.MouseMove(Over(post, Row(list, clocks.Slots[row]), after), RawInputModifiers.LeftMouseButton); post.Tick(); }
        Hover(8, after: false);
        Marks(list).Should().Equal("9:dropbefore");
        Hover(8, after: true);
        Marks(list).Should().Equal("9:dropafter");
        Hover(6, after: false);
        Marks(list).Should().BeEmpty("juste sous le creneau : il ne bougerait pas");
        Hover(4, after: true);
        Marks(list).Should().BeEmpty("juste au-dessus du creneau : il ne bougerait pas");
        Hover(5, after: true);
        Marks(list).Should().BeEmpty("sur le creneau lui-meme");
        Hover(2, after: false);
        Marks(list).Should().Equal("3:dropbefore");

        post.Window.KeyPress(Key.Escape, RawInputModifiers.LeftMouseButton, PhysicalKey.Escape, null);
        post.Tick();
        Marks(list).Should().BeEmpty("Échap annule le glisser");
        post.Window.MouseUp(Over(post, Row(list, clocks.Slots[2]), false), MouseButton.Left);
        post.Tick();
        clocks.Slots.Should().Equal(order, "rien ne bouge");
        clocks.IsDirty.Should().BeFalse();
    }

    /// <summary>Seule la poignee fait partir le creneau : glisser depuis le libelle d'une ligne ne deplace rien.</summary>
    [AvaloniaFact]
    public async Task Only_the_grip_drags_a_slot()
    {
        await using var post = new DemoPost(1600, 900);
        var (clocks, list) = OpenStd(post);
        var order = clocks.Slots.ToList();
        var row = Row(list, clocks.Slots[1]);
        var from = At(post, row, row.Bounds.Width / 2, row.Bounds.Height / 2);
        var to = Over(post, Row(list, clocks.Slots[6]), after: false);
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y + 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(to, RawInputModifiers.LeftMouseButton);
        post.Tick();
        Marks(list).Should().BeEmpty();
        post.Window.MouseUp(to, MouseButton.Left);
        post.Tick();
        clocks.Slots.Should().Equal(order);
        clocks.IsDirty.Should().BeFalse();
    }
}
