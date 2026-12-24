using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Programmation › HORLOGES, choix d'un element dans la recherche en ligne : au clic, a Entree, a la fleche bas puis Entree,
/// pour un cas « Élément fixe » d'un creneau Condition et pour le creneau fixe ordinaire. L'element est pris (libelle, identifiant, envoi), la
/// recherche se ferme, l'horloge devient modifiee, le choix tient apres un changement de creneau, d'onglet et de page, et l'enregistrement passe.
/// Le resultat actif de la liste se voit (contraste du repere de selection).
/// </summary>
public sealed class ClockItemPickTests
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_PICK") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "choix-element");

    public enum Way { Click, Enter, DownEnter }

    private static (ProgrammingScreenViewModel Prog, ClockEditorViewModel Clocks, ClocksPage Page) OpenWeekend(DemoPost post)
    {
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(4); // WEEKEND : jingle, condition, remplissage
        ProgrammingTests.Settle(post, 3);
        post.Wait(clocks.LookupTask);
        ProgrammingTests.Settle(post, 2);
        return (prog, clocks, post.Window.GetVisualDescendants().OfType<ClocksPage>().Single());
    }

    private static List<Border> Cards(ClocksPage page)
        => page.GetVisualDescendants().OfType<ItemsControl>().First(c => c.Name == "BranchList").GetVisualDescendants().OfType<Border>().Where(b => b.Classes.Contains("branch")).ToList();

    private static Point Center(DemoPost post, Visual v) => v.TranslatePoint(new Point(v.Bounds.Width / 2, v.Bounds.Height / 2), post.Window)!.Value;

    private static void Click(DemoPost post, Control v)
    {
        v.BringIntoView();
        ProgrammingTests.Settle(post, 2);
        var at = Center(post, v);
        post.Window.MouseMove(at);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        ProgrammingTests.Settle(post, 2);
    }

    private static void Press(DemoPost post, Key key)
    {
        var physical = key switch { Key.Down => PhysicalKey.ArrowDown, Key.Up => PhysicalKey.ArrowUp, Key.Enter => PhysicalKey.Enter, Key.Escape => PhysicalKey.Escape, _ => PhysicalKey.None };
        post.Window.KeyPress(key, RawInputModifiers.None, physical, null);
        ProgrammingTests.Settle(post, 2);
    }

    /// <summary>Ouvre la recherche par le bouton « Choisir… » de la zone, tape la recherche lettre a lettre et attend les resultats.</summary>
    private static ListBox Search(DemoPost post, Control area, string text, Func<Task?> searchTask)
    {
        Click(post, area.GetVisualDescendants().OfType<Button>().First(b => b.Content as string == "Choisir…" && b.IsEffectivelyVisible));
        var box = area.GetVisualDescendants().OfType<TextBox>().First(t => t.IsEffectivelyVisible && t.Watermark?.ToString()?.StartsWith("Rechercher", StringComparison.Ordinal) == true);
        box.Focus();
        ProgrammingTests.Settle(post, 1);
        foreach (char ch in text) { post.Window.KeyTextInput(ch.ToString()); ProgrammingTests.Settle(post, 1); }
        ProgrammingTests.Settle(post, 2);
        // La recherche part apres un court delai de frappe (250 ms) : on attend en temps reel qu'elle ait fini.
        var end = DateTime.UtcNow.AddSeconds(5);
        while (DateTime.UtcNow < end && (searchTask() is not { IsCompleted: true } || searchTask() is null)) ProgrammingTests.Settle(post, 1);
        ProgrammingTests.Settle(post, 3);
        var list = area.GetVisualDescendants().OfType<ListBox>().First(l => l.IsEffectivelyVisible && l.Classes.Contains("dense"));
        list.BringIntoView();
        ProgrammingTests.Settle(post, 2);
        list.ItemCount.Should().BeGreaterThan(1, "la recherche « {0} » trouve plusieurs éléments (champ : « {1} », état : « {2} »)", text, box.Text, box.DataContext switch { ClockBranchViewModel b => b.Picker.Status, ClockSlotViewModel s => s.ItemSearchStatus, _ => "?" });
        return list;
    }

    /// <summary>Prend un resultat comme l'operateur : clic sur le deuxieme, Entree dans le champ (le premier), fleche bas deux fois puis Entree (le deuxieme).</summary>
    private static MediaItemDto Take(DemoPost post, ListBox list, Way way)
    {
        var items = list.Items.OfType<MediaItemDto>().ToList();
        switch (way)
        {
            case Way.Click:
                Click(post, list.ContainerFromIndex(1)!);
                return items[1];
            case Way.Enter:
                Press(post, Key.Enter);
                return items[0];
            default:
                Press(post, Key.Down);
                list.SelectedIndex.Should().Be(0, "la flèche bas descend du champ dans la liste, sur le premier résultat");
                Press(post, Key.Down);
                list.SelectedIndex.Should().Be(1);
                Press(post, Key.Enter);
                return items[1];
        }
    }

    private static async Task<ClockSlotDto> StoredSlot(DemoPost post, Func<ClockSlotDto, bool> which)
        => (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 4).Slots.Single(which);

    /// <summary>Change de creneau, d'onglet puis de page, et revient a l'horloge et au creneau.</summary>
    private static ClocksPage GoAwayAndBack(DemoPost post, ClockEditorViewModel clocks, ClockSlotViewModel slot)
    {
        clocks.SelectedSlot = clocks.Slots.First(s => s != slot);
        ProgrammingTests.Settle(post, 2);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        post.Shell.Programming.SelectedTab = ProgrammingTab.Grid;
        ProgrammingTests.Settle(post, 3);
        post.Shell.Programming.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post, 3);
        post.Shell.Navigate("antenne");
        ProgrammingTests.Settle(post, 3);
        post.Shell.Navigate("programmation");
        ProgrammingTests.Settle(post, 3);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 3);
        return post.Window.GetVisualDescendants().OfType<ClocksPage>().Single();
    }

    [AvaloniaTheory]
    [InlineData(Way.Click)]
    [InlineData(Way.Enter)]
    [InlineData(Way.DownEnter)]
    public async Task A_case_of_a_new_condition_takes_the_item_chosen_in_its_search(Way way)
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = clocks.Slots[0];
        clocks.AddSlotCommand.Execute(clocks.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition));
        ProgrammingTests.Settle(post, 3);
        var slot = clocks.SelectedSlot!;
        var branch = slot.Branches[0];
        (slot.Kind, branch.Content, branch.MediaItemId).Should().Be((ClockSlotKind.Condition, ClockSlotKind.Item, (long?)null), "un nouveau cas : élément fixe à choisir");
        clocks.SaveCommand.CanExecute(null).Should().BeTrue();

        var list = Search(post, Cards(page)[0], "sweeper", () => branch.Picker.SearchTask);
        var chosen = Take(post, list, way);

        branch.MediaItemId.Should().Be(chosen.Id, "le résultat pris est l'élément du cas");
        branch.ItemText.Should().Be(ClockSlotViewModel.ItemTitle(chosen));
        branch.ToDto().MediaItemId.Should().Be(chosen.Id);
        branch.Picker.IsOpen.Should().BeFalse("la recherche se referme");
        clocks.IsDirty.Should().BeTrue("l'horloge est modifiée");
        Cards(page)[0].GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Should().Contain(ClockSlotViewModel.ItemTitle(chosen));

        page = GoAwayAndBack(post, clocks, slot);
        clocks.SelectedSlot!.Branches[0].MediaItemId.Should().Be(chosen.Id, "le choix tient après un aller-retour");
        Cards(page)[0].GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).Should().Contain(ClockSlotViewModel.ItemTitle(chosen));

        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 3);
        clocks.HasError.Should().BeFalse(clocks.Status);
        clocks.IsDirty.Should().BeFalse();
        (await StoredSlot(post, s => s.Kind == ClockSlotKind.Condition && s.Branches![0].MediaItemId == chosen.Id)).Branches![0].Kind.Should().Be(ClockSlotKind.Item);
    }

    [AvaloniaTheory]
    [InlineData(Way.Click)]
    [InlineData(Way.Enter)]
    [InlineData(Way.DownEnter)]
    public async Task A_fixed_slot_takes_the_item_chosen_in_its_search(Way way)
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = clocks.Slots[0];
        slot.Kind.Should().Be(ClockSlotKind.Item, "WEEKEND commence par un jingle fixe");
        long? before = slot.MediaItemId;
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);

        var area = (Control)page.FindControl<ListBox>("ItemResults")!.GetVisualParent()!.GetVisualParent()!;
        var list = Search(post, area, "sweeper", () => slot.SearchTask);
        var chosen = Take(post, list, way);

        (slot.MediaItemId, slot.IsPickingItem).Should().Be((chosen.Id, false));
        slot.ItemText.Should().Be(ClockSlotViewModel.ItemTitle(chosen));
        if (chosen.Id != before) clocks.IsDirty.Should().BeTrue();

        page = GoAwayAndBack(post, clocks, slot);
        clocks.Slots[0].MediaItemId.Should().Be(chosen.Id);
        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 3);
        clocks.HasError.Should().BeFalse(clocks.Status);
        (await StoredSlot(post, s => s.Position == 0)).MediaItemId.Should().Be(chosen.Id);
    }

    [AvaloniaFact]
    public async Task A_case_drawing_a_title_keeps_the_category_chosen_in_its_list()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = clocks.Slots[0];
        clocks.AddSlotCommand.Execute(clocks.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition));
        ProgrammingTests.Settle(post, 3);
        var slot = clocks.SelectedSlot!;
        var branch = slot.Branches[0];
        var pick = Cards(page)[0].GetVisualDescendants().OfType<RadioButton>().Single(r => r.Content as string == "Titre tiré");
        Click(post, pick);
        branch.Content.Should().Be(ClockSlotKind.Pick);
        // L'arbre des categories du cas : « Choisir une catégorie… », recherche, Entrée.
        Click(post, Cards(page)[0].GetVisualDescendants().OfType<Button>().Single(b => b.Classes.Contains("catchoice") && b.IsEffectivelyVisible));
        branch.CategoryPicker.IsOpen.Should().BeTrue();
        foreach (char ch in "deep") { post.Window.KeyTextInput(ch.ToString()); ProgrammingTests.Settle(post, 1); }
        Press(post, Key.Enter);
        var category = branch.Category!;
        category.Should().BeSameAs(clocks.Choices.Categories.Single(c => c.Code == "DEEP"), "la catégorie trouvée est prise, l'instance de la liste de l'éditeur");
        branch.CategoryPicker.IsOpen.Should().BeFalse();

        page = GoAwayAndBack(post, clocks, slot);
        clocks.SelectedSlot!.Branches[0].Category.Should().BeSameAs(category);
        Cards(page)[0].GetVisualDescendants().OfType<Button>().Single(b => b.Classes.Contains("catchoice") && b.IsEffectivelyVisible).GetVisualDescendants().OfType<TextBlock>().First().Text
            .Should().Be("DEEP · Genres › Électro › Deep house");

        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 3);
        clocks.HasError.Should().BeFalse(clocks.Status);
        (await StoredSlot(post, s => s.Kind == ClockSlotKind.Condition && s.Branches![0].Kind == ClockSlotKind.Pick)).Branches![0].Source!.CategoryId.Should().Be(category.Id);
    }

    // ------------------------------------------------------------------ resultat actif visible, captures

    private static Color DominantPixel(DemoPost post, Control control, Rect? part = null)
    {
        var origin = control.TranslatePoint(new Point(0, 0), post.Window)!.Value;
        var r = part ?? new Rect(control.Bounds.Size);
        using var frame = post.Window.CaptureRenderedFrame()!;
        using var fb = frame.Lock();
        bool bgra = fb.Format == Avalonia.Platform.PixelFormat.Bgra8888;
        var row = new int[fb.Size.Width];
        var counts = new Dictionary<int, int>();
        int top = Math.Max(0, (int)(origin.Y + r.Y)), bottom = Math.Min(fb.Size.Height, (int)(origin.Y + r.Bottom));
        int left = Math.Max(0, (int)(origin.X + r.X)), right = Math.Min(fb.Size.Width, (int)(origin.X + r.Right));
        for (int y = top; y < bottom; y++)
        {
            Marshal.Copy(fb.Address + y * fb.RowBytes, row, 0, row.Length);
            for (int x = left; x < right; x++) counts[row[x]] = counts.GetValueOrDefault(row[x]) + 1;
        }
        int v = counts.MaxBy(kv => kv.Value).Key;
        byte b0 = (byte)v, g = (byte)(v >> 8), b2 = (byte)(v >> 16);
        return bgra ? Color.FromRgb(b2, g, b0) : Color.FromRgb(b0, g, b2);
    }

    private static double Contrast(Color a, Color b) => ThemeColor.Contrast(new ThemeColor(255, a.R, a.G, a.B), new ThemeColor(255, b.R, b.G, b.B));

    [AvaloniaFact]
    public async Task The_active_result_stands_out_and_its_texts_stay_readable()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = clocks.Slots.Single(s => s.Kind == ClockSlotKind.Condition);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var card = Cards(page)[0];
        var list = Search(post, card, "sweeper", () => slot.Branches[0].Picker.SearchTask);
        list.BringIntoView();
        ProgrammingTests.Settle(post, 2);
        post.Shot("resultats-1600", ShotsDir);
        Press(post, Key.Down);
        Press(post, Key.Down);
        post.Shot("resultat-actif-1600", ShotsDir);

        var active = (ListBoxItem)list.ContainerFromIndex(1)!;
        var idle = (ListBoxItem)list.ContainerFromIndex(0)!;
        active.IsSelected.Should().BeTrue();
        // Repere du resultat actif : un filet a gauche, au moins 3:1 contre le fond d'un resultat inactif (WCAG 1.4.11).
        var idleBg = DominantPixel(post, idle);
        var mark = DominantPixel(post, active, new Rect(0, 2, 3, Math.Max(1, active.Bounds.Height - 4)));
        Contrast(mark, idleBg).Should().BeGreaterThanOrEqualTo(3.0, $"le repère du résultat actif ({mark}) se voit sur le fond de la liste ({idleBg})");
        // Textes du resultat actif : AA contre le fond vu.
        var activeBg = DominantPixel(post, active);
        foreach (var text in active.GetVisualDescendants().OfType<TextBlock>())
        {
            foreach (var run in text.Inlines!.OfType<Avalonia.Controls.Documents.Run>().Where(r => !string.IsNullOrWhiteSpace(r.Text)))
            {
                var fg = ((ISolidColorBrush)(run.Foreground ?? text.Foreground!)).Color;
                Contrast(fg, activeBg).Should().BeGreaterThanOrEqualTo(4.5, $"« {run.Text} » ({fg}) sur le résultat actif ({activeBg})");
            }
        }
    }
}
