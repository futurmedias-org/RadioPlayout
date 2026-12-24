using System.Runtime.InteropServices;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Primitives;
using Avalonia.Headless;
using Avalonia.Automation;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Interactivity;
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
/// Programmation › HORLOGES, creneau « Condition » (contrat 1.30, complement ADR-0033 du 2026-11-12), en demonstration headless :
/// ajout par le menu, cas edites dans le volet (jours, heures, contenu), ordre, ligne de la liste, apercu « pour [jour] à [heure] » qui pilote le
/// cadran, messages, entree grisee face a un serveur ancien ; captures hors ecran 1280 × 720 et 1600 × 900 et contraste AA des textes ajoutes.
/// </summary>
public sealed class ClockConditionPageTests
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_CONDITION") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "condition");

    private static (ProgrammingScreenViewModel Prog, ClockEditorViewModel Clocks, ClocksPage Page) OpenWeekend(DemoPost post, Action<DemoLogStore>? setup = null)
    {
        setup?.Invoke((DemoLogStore)post.Session.Log);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(4); // WEEKEND : jingle, condition, remplissage
        ProgrammingTests.Settle(post, 3);
        post.Wait(clocks.LookupTask);
        ProgrammingTests.Settle(post, 2);
        return (prog, clocks, post.Window.GetVisualDescendants().OfType<ClocksPage>().Single());
    }

    private static T Named<T>(Control root, string name) where T : Control
        => root.GetVisualDescendants().OfType<T>().First(c => c.Name == name);

    private static ClockSlotViewModel Condition(ClockEditorViewModel clocks) => clocks.Slots.Single(s => s.Kind == ClockSlotKind.Condition);

    [AvaloniaFact]
    public async Task The_demo_weekend_clock_reads_its_condition_in_the_list_and_the_panel()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        slot.Headline.Should().Be("Habillage selon l'heure");
        slot.SourceText.Should().Be("sam, dim 07:00–12:00 : Radio Démo — Le son de votre été · dim 20:00–02:00 : un titre de JINGLE · sinon : rien");
        slot.JudgedText.Should().Be("jugé à +00:00", "juste après le jingle du top, enchaîné : jugé au top");
        slot.KindShort.Should().Be("Condition");
        slot.Branches.Select(b => b.ReachText).Should().Equal("s'applique à 10 heures sur 168", "s'applique à 6 heures sur 168", "le reste : 152 heures sur 168");
        slot.Branches[1].CrossesMidnight.Should().BeTrue();
        clocks.IsDirty.Should().BeFalse("lire une condition ne modifie pas l'horloge");

        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        Named<StackPanel>(page, "ConditionPanel").IsEffectivelyVisible.Should().BeTrue();
        Named<ItemsControl>(page, "BranchList").GetVisualDescendants().OfType<Border>().Count(b => b.Classes.Contains("branch")).Should().Be(3);
        Named<StackPanel>(page, "PreviewPanel").IsEffectivelyVisible.Should().BeTrue("l'horloge a une condition : l'aperçu est sous le cadran");
        clocks.IsDirty.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task The_preview_day_and_hour_choose_the_case_the_wheel_counts()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        int index = clocks.Slots.IndexOf(slot);

        clocks.Preview(DayOfWeek.Saturday, 8);
        ProgrammingTests.Settle(post, 2);
        slot.Branches.Select(b => b.IsPreviewed).Should().Equal(true, false, false);
        clocks.PreviewText.Should().Be("Créneau 2 · cas 1 (sam, dim 07:00–12:00 : Radio Démo — Le son de votre été) · jugé à +00:00");
        slot.PlannedMs.Should().Be(5_500, "le temps d'antenne du sweeper du premier cas (6 s, jusqu'au cue-out)");
        clocks.Segments.Single(s => s.SlotIndex == index).Kind.Should().Be(ClockSlotKind.Item, "le cadran montre ce que l'heure jouerait");
        Named<TextBlock>(page, "PreviewLines").Text.Should().Be(clocks.PreviewText);

        clocks.Preview(DayOfWeek.Monday, 1);
        ProgrammingTests.Settle(post, 2);
        slot.Branches.Select(b => b.IsPreviewed).Should().Equal(new[] { false, true, false }, "lundi 01:00 : la plage du dimanche 20:00–02:00 continue");
        slot.PlannedMs.Should().BeGreaterThan(0);

        clocks.Preview(DayOfWeek.Monday, 8);
        ProgrammingTests.Settle(post, 2);
        slot.Branches.Select(b => b.IsPreviewed).Should().Equal(false, false, true);
        clocks.PreviewText.Should().Be("Créneau 2 · sinon : rien · jugé à +00:00");
        slot.PlannedMs.Should().Be(0);
        // Les listes de l'apercu : un null venu de la vue ne change rien.
        clocks.PreviewDay = null;
        clocks.PreviewHour = null;
        (clocks.PreviewDay!.Day, clocks.PreviewHour!.Hour).Should().Be((DayOfWeek.Monday, 8));
        Named<ComboBox>(page, "PreviewDayBox").SelectedItem.Should().Be(clocks.PreviewDay);
        clocks.IsDirty.Should().BeFalse("l'aperçu ne modifie pas l'horloge");
    }

    [AvaloniaFact]
    public async Task A_condition_is_added_from_the_menu_and_its_cases_are_edited_and_ordered()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = clocks.Slots[0];
        page.BuildAddMenu();
        var flyout = (MenuFlyout)page.FindControl<Button>("AddSlotButton")!.Flyout!;
        var entry = flyout.Items.OfType<MenuItem>().Single(m => m.Name == "AddCondition");
        (entry.Header, entry.IsEnabled).Should().Be(("Condition", true));
        flyout.Items.IndexOf(entry).Should().Be(flyout.Items.Count - 1, "en dernier, après un trait");
        flyout.Items[^2].Should().BeOfType<Separator>();
        entry.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        ProgrammingTests.Settle(post, 2);

        var slot = clocks.SelectedSlot!;
        (slot.Kind, clocks.Slots.IndexOf(slot)).Should().Be((ClockSlotKind.Condition, 1));
        clocks.Status.Should().Be("Créneau « Condition » ajouté en position 2 : pour chaque cas, les jours, la plage horaire et le contenu");
        slot.Branches.Select(b => b.Description).Should().Equal("lun–ven 06:00–10:00 : élément à choisir", "sinon : rien");
        clocks.IsDirty.Should().BeTrue();

        // Le volet : bascules de jours, heures saisies librement, contenu.
        var first = slot.Branches[0];
        var cards = Named<ItemsControl>(page, "BranchList").GetVisualDescendants().OfType<Border>().Where(b => b.Classes.Contains("branch")).ToList();
        var days = cards[0].GetVisualDescendants().OfType<ToggleButton>().Where(t => t.Classes.Contains("day")).ToList();
        days.Select(d => d.Content).Should().Equal("lun", "mar", "mer", "jeu", "ven", "sam", "dim");
        days[5].IsChecked = true;
        days[0].IsChecked = false;
        first.DaysMask.Should().Be(0b1111100, "mardi à samedi");
        var from = cards[0].GetVisualDescendants().OfType<TextBox>().Single(t => t.Name == "FromBox");
        var to = cards[0].GetVisualDescendants().OfType<TextBox>().Single(t => t.Name == "ToBox");
        Type(post, from, "06h30");
        Type(post, to, "0915", Key.Enter);
        ProgrammingTests.Settle(post, 1);
        (first.FromMinute, first.ToMinute).Should().Be((6 * 60 + 30, 9 * 60 + 15));
        first.IsPick = true;
        first.CategoryChoice = first.Choices.Categories.First(c => c.Code == "JINGLE");
        ProgrammingTests.Settle(post, 1);
        first.Description.Should().Be("mar–sam 06:30–09:15 : un titre de JINGLE");
        slot.SourceText.Should().Be("mar–sam 06:30–09:15 : un titre de JINGLE · sinon : rien");

        // Ordre : un cas ajoute avant « Sinon », monte, descend ; « Sinon » reste le dernier.
        slot.AddBranchCommand.Execute(null);
        var second = slot.Branches[1];
        second.IsAllDay = true;
        second.Days.ToList().ForEach(d => d.IsChecked = d.Day is DayOfWeek.Saturday or DayOfWeek.Sunday);
        slot.Branches.Select(b => b.Title).Should().Equal("Cas 1", "Cas 2", "Sinon");
        slot.MoveBranchUpCommand.Execute(second);
        slot.Branches[0].Should().BeSameAs(second);
        (second.CanMoveUp, second.CanMoveDown, first.CanMoveUp, first.CanMoveDown).Should().Be((false, true, true, false));
        slot.MoveBranchDownCommand.Execute(first);
        slot.Branches[^1].IsOtherwise.Should().BeTrue("« Sinon » ne se déplace jamais");
        slot.DuplicateBranchCommand.Execute(first);
        slot.Branches.Should().HaveCount(4);
        slot.RemoveBranchCommand.Execute(slot.Branches[2]);
        slot.RemoveBranchCommand.Execute(slot.Branches[^1]);
        slot.Branches.Should().HaveCount(3, "« Sinon » ne se retire pas");
        slot.SourceText.Should().Be("sam, dim toute la journée : rien · mar–sam 06:30–09:15 : un titre de JINGLE · sinon : rien");
        // Le premier qui correspond gagne : le samedi de 06:30 a 09:15 est pris par le cas 1, le cas 2 ne garde que mar–ven.
        slot.Branches.Select(b => b.Hits).Should().Equal(48, 12, 108);

        // Enregistre : la demonstration rend les cas, l'horloge redevient propre.
        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 2);
        clocks.HasError.Should().BeFalse(clocks.Status);
        clocks.IsDirty.Should().BeFalse();
        clocks.Slots[1].Branches.Select(b => b.Description).Should().Equal("sam, dim toute la journée : rien", "mar–sam 06:30–09:15 : un titre de JINGLE", "sinon : rien");
    }

    [AvaloniaFact]
    public async Task Never_reached_cases_and_a_start_that_would_change_the_case_are_said()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        // Un cas sous un cas qui le couvre : jamais atteint, pastille ambre ; la ligne passe a l'ambre.
        slot.AddBranchCommand.Execute(null);
        var hidden = slot.Branches[2];
        hidden.Days.ToList().ForEach(d => d.IsChecked = d.Day is DayOfWeek.Saturday);
        hidden.FromText = "08:00";
        hidden.ToText = "09:00";
        ProgrammingTests.Settle(post, 2);
        (hidden.IsNeverReached, hidden.NeverText, slot.ConditionTone).Should().Be((true, "jamais atteint à +00:00", "warning"));

        // Le jingle du top devient un titre tire (≈ 3:30) : le creneau part vers 3:30, juge au top. Une plage qui commence a 07:02 change de cas.
        slot.Branches[0].FromText = "07:02";
        clocks.Slots[0].Kind = ClockSlotKind.Pick;
        ProgrammingTests.Settle(post, 2);
        slot.HasDrift.Should().BeTrue();
        slot.DriftText.Should().Be($"prévu vers {ClockPlanner.Time(slot.StartMs)}, jugé à 0:00 : donnez-lui une heure souple");
        Named<Grid>(page, "DriftWarning").IsEffectivelyVisible.Should().BeTrue();
        // Une heure souple : juge a sa propre minute, plus d'avertissement.
        slot.IsSoft = true;
        slot.OffsetText = "3:30";
        ProgrammingTests.Settle(post, 2);
        (slot.HasDrift, slot.JudgedText).Should().Be((false, "jugé à +03:30"));
    }

    [AvaloniaFact]
    public async Task Facing_an_older_server_the_entry_is_greyed_with_its_reason()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post, demo => demo.ConditionSlots = false);
        page.BuildAddMenu();
        var entry = ((MenuFlyout)page.FindControl<Button>("AddSlotButton")!.Flyout!).Items.OfType<MenuItem>().Single(m => m.Name == "AddCondition");
        entry.IsEnabled.Should().BeFalse();
        ToolTip.GetTip(entry).Should().Be(ClockConditions.TooOldServer);
        ToolTip.GetShowOnDisabled(entry).Should().BeTrue("l'infobulle dit pourquoi, même grisée");
        int count = clocks.Slots.Count;
        entry.RaiseEvent(new RoutedEventArgs(MenuItem.ClickEvent));
        clocks.Slots.Should().HaveCount(count);
        clocks.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition).IsAvailable.Should().BeFalse("la liste du volet la grise aussi");
    }

    // ------------------------------------------------------------------ saisie reelle au clavier (relecture : une heure tapee lettre a lettre)

    private static List<Border> Cards(ClocksPage page)
        => Named<ItemsControl>(page, "BranchList").GetVisualDescendants().OfType<Border>().Where(b => b.Classes.Contains("branch")).ToList();

    /// <summary>Tape comme un operateur : focus, tout selectionne, une lettre a la fois, puis Tab (sortie du champ) ou Entree.</summary>
    private static void Type(DemoPost post, TextBox box, string text, Key end = Key.Tab)
    {
        box.Focus();
        ProgrammingTests.Settle(post, 1);
        box.SelectAll();
        if (text.Length == 0) post.Window.KeyPress(Key.Back, RawInputModifiers.None, PhysicalKey.Backspace, null);
        foreach (char ch in text)
        {
            post.Window.KeyTextInput(ch.ToString());
            ProgrammingTests.Settle(post, 1);
        }
        post.Window.KeyPress(end, RawInputModifiers.None, end == Key.Tab ? PhysicalKey.Tab : PhysicalKey.Enter, null);
        ProgrammingTests.Settle(post, 2);
    }

    [AvaloniaTheory]
    [InlineData("18:30", 18 * 60 + 30, "")]
    [InlineData("1830", 18 * 60 + 30, "")]
    [InlineData("18h30", 18 * 60 + 30, "")]
    [InlineData("18 h 30", 18 * 60 + 30, "")]
    [InlineData("6:30", 6 * 60 + 30, "")]
    [InlineData("25:00", 7 * 60, "« 25:00 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.")]
    [InlineData("7:3", 7 * 60, "« 7:3 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.")]
    [InlineData("", 7 * 60, "Heure vide : le début reste 07:00.")]
    public async Task A_start_typed_letter_by_letter_is_kept_exactly_or_refused_with_its_reason(string typed, int expected, string problem)
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var first = slot.Branches[0];
        var box = Cards(page)[0].GetVisualDescendants().OfType<TextBox>().Single(t => t.Name == "FromBox");
        box.Text.Should().Be("07:00");

        Type(post, box, typed);
        first.FromMinute.Should().Be(expected, $"« {typed} » tapé lettre à lettre");
        box.Text.Should().Be(ClockConditions.Time(expected), "le champ montre exactement ce qui sera enregistré");
        first.InputProblem.Should().Be(problem);
        var message = Cards(page)[0].GetVisualDescendants().OfType<TextBlock>().Single(t => t.Name == "BranchInputProblem");
        (message.IsEffectivelyVisible, message.Text).Should().Be((problem.Length > 0, problem));
        clocks.IsDirty.Should().Be(expected != 7 * 60, "une saisie refusée ne modifie pas l'horloge");
        clocks.Slots[clocks.Slots.IndexOf(slot)].ToDto(1).Branches![0].FromMinute.Should().Be(expected, "ce qui partirait au serveur");
    }

    [AvaloniaFact]
    public async Task An_end_is_applied_on_enter_and_never_while_typing()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var first = slot.Branches[0];
        var to = Cards(page)[0].GetVisualDescendants().OfType<TextBox>().Single(t => t.Name == "ToBox");

        to.Focus();
        ProgrammingTests.Settle(post, 1);
        to.SelectAll();
        foreach (char ch in "9:45")
        {
            post.Window.KeyTextInput(ch.ToString());
            ProgrammingTests.Settle(post, 1);
            first.ToMinute.Should().Be(12 * 60, "rien n'est appliqué pendant la frappe");
        }
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        ProgrammingTests.Settle(post, 2);
        (first.ToMinute, to.Text).Should().Be((9 * 60 + 45, "09:45"), "Entrée applique la saisie");

        Type(post, to, "24:00", Key.Enter);
        (first.ToMinute, to.Text).Should().Be((ClockConditions.DayMinutes, "00:00"), "minuit en fin de journée");
        Type(post, to, "24:30");
        (first.ToMinute, to.Text, first.InputProblem).Should().Be((ClockConditions.DayMinutes, "00:00", "« 24:30 » n'est pas une heure de 00:00 à 24:00 : la fin reste 00:00."));
    }

    [AvaloniaFact]
    public async Task Fixed_times_and_fill_bounds_typed_letter_by_letter_are_kept_exactly_or_refused()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        slot.IsSoft = true;
        ProgrammingTests.Settle(post, 2);
        var offset = Named<TextBox>(page, "OffsetBox");
        Type(post, offset, "15:30");
        (slot.OffsetMs, offset.Text, slot.InputProblem).Should().Be((15 * 60_000 + 30_000, "15:30", ""));
        // Avant : « 15:3 » etait retenu a la frappe, « 15:3x » laissait 15:03 sans rien dire.
        Type(post, offset, "15:3x");
        (slot.OffsetMs, offset.Text).Should().Be((15 * 60_000 + 30_000, "15:30"));
        slot.InputProblem.Should().Be("« 15:3x » n'est pas une heure depuis le top (m:ss, de 0:00 à 24:00:00) : l'heure reste 15:30.");
        Named<TextBlock>(page, "SlotInputProblem").IsEffectivelyVisible.Should().BeTrue();
        // Avant : ramene a 24:00:00 en silence.
        Type(post, offset, "25:00:00");
        (slot.OffsetMs, offset.Text).Should().Be((15 * 60_000 + 30_000, "15:30"));

        clocks.SelectedSlot = clocks.Slots.Single(s => s.Kind == ClockSlotKind.Fill);
        ProgrammingTests.Settle(post, 2);
        var fill = clocks.SelectedSlot!;
        var until = Named<TextBox>(page, "FillUntilBox");
        Type(post, until, "45:00", Key.Enter);
        (fill.FillUntilMs, until.Text).Should().Be((45 * 60_000, "45:00"));
        Type(post, until, "45:0x");
        (fill.FillUntilMs, until.Text).Should().Be((45 * 60_000, "45:00"));
        fill.InputProblem.Should().Be("« 45:0x » n'est pas une heure depuis le top (m:ss, vide = repère suivant) : la borne reste 45:00.");
        Type(post, until, "");
        (fill.FillUntilMs, until.Text, fill.InputProblem).Should().Be(((int?)null, "", ""), "vide = repère suivant");
    }

    [AvaloniaFact]
    public async Task A_null_from_the_category_list_of_a_case_never_clears_its_category()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var second = slot.Branches[1];
        var category = second.Category!;
        var before = clocks.Slots.Select((s, i) => s.ToDto(i)).ToList();
        second.CategoryChoice = null;
        second.Category.Should().BeSameAs(category, "un null venu de la vue n'est pas un choix");
        // La liste videe sous la carte affichee (relecture des choix, vue detachee) : l'arbre du cas n'ecrit jamais « aucune ».
        string Shown() => Cards(page)[1].GetVisualDescendants().OfType<Button>().Single(b => b.Classes.Contains("catchoice")).GetVisualDescendants().OfType<TextBlock>().First().Text!;
        Shown().Should().Be(CategoryTreePickerViewModel.ChoiceText(category, clocks.Categories));
        var saved = clocks.Categories.ToList();
        clocks.Categories.Clear();
        ProgrammingTests.Settle(post, 2);
        second.CategoryPicker.Open(); // ouvert sur une liste vide : rien a prendre, rien d'efface
        ProgrammingTests.Settle(post, 2);
        second.CategoryPicker.Rows.Should().BeEmpty();
        second.CategoryPicker.Accept().Should().BeFalse();
        second.CategoryPicker.Close();
        foreach (var c in saved) clocks.Categories.Add(c);
        ProgrammingTests.Settle(post, 2);
        second.Category.Should().BeSameAs(category);
        Shown().Should().Be(CategoryTreePickerViewModel.ChoiceText(category, clocks.Categories));
        clocks.Slots.Select((s, i) => s.ToDto(i)).Should().BeEquivalentTo(before, o => o.WithStrictOrdering());
        clocks.IsDirty.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Case_buttons_and_fields_are_named_escape_closes_a_case_search_and_problems_show_while_editing()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var card = Cards(page)[1];
        card.GetVisualDescendants().OfType<Button>().Where(b => b.Classes.Contains("branchtool")).Select(b => AutomationProperties.GetName(b))
            .Should().Equal("Monter le cas 2", "Descendre le cas 2", "Dupliquer le cas 2", "Retirer le cas 2");
        card.GetVisualDescendants().OfType<TextBox>().Where(t => t.Name is "FromBox" or "ToBox").Select(b => AutomationProperties.GetName(b)).Should().Equal("Début du cas 2", "Fin du cas 2");

        // Échap pendant la recherche d'element d'un cas : la recherche se ferme, le volet reste.
        var first = slot.Branches[0];
        first.Picker.OpenCommand.Execute(null);
        ProgrammingTests.Settle(post, 2);
        var search = Cards(page)[0].GetVisualDescendants().OfType<TextBox>().First(t => t.Watermark?.ToString()?.StartsWith("Rechercher", StringComparison.Ordinal) == true);
        search.Focus();
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        ProgrammingTests.Settle(post, 2);
        first.Picker.IsOpen.Should().BeFalse();
        clocks.SelectedSlot.Should().BeSameAs(slot);

        // Aucun jour, plage vide : dit sous le cas pendant la saisie.
        foreach (var d in first.Days) d.IsChecked = false;
        first.ToMinute = first.FromMinute;
        ProgrammingTests.Settle(post, 2);
        var texts = Cards(page)[0].GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text).ToList();
        texts.Should().Contain(new[] { ClockBranchViewModel.NoDayText, ClockBranchViewModel.EmptyRangeText });
    }

    // ------------------------------------------------------------------ saisie en cours : enregistrer, relire, changer de creneau (seconde relecture)

    /// <summary>Tape sans quitter le champ : la saisie attend (ni Tab ni Entree).</summary>
    private static void TypeAndStay(DemoPost post, TextBox box, string text)
    {
        box.Focus();
        ProgrammingTests.Settle(post, 1);
        box.SelectAll();
        foreach (char ch in text)
        {
            post.Window.KeyTextInput(ch.ToString());
            ProgrammingTests.Settle(post, 1);
        }
    }

    private static TextBox FromBox(ClocksPage page, int card = 0) => Cards(page)[card].GetVisualDescendants().OfType<TextBox>().Single(t => t.Name == "FromBox");

    private static async Task<ClockSlotBranchDto> StoredFirstCase(DemoPost post)
        => (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 4).Slots.Single(s => s.Kind == ClockSlotKind.Condition).Branches![0];

    private static void CtrlS(DemoPost post)
    {
        post.Window.KeyPress(Key.S, RawInputModifiers.Control, PhysicalKey.S, null);
        ProgrammingTests.Settle(post, 4);
    }

    [AvaloniaTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task Ctrl_s_while_typing_saves_the_typed_time(bool alreadyModified)
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        if (alreadyModified) { slot.Branches[0].Days[0].IsChecked = true; ProgrammingTests.Settle(post, 1); }
        clocks.IsDirty.Should().Be(alreadyModified);

        TypeAndStay(post, FromBox(page), "18:30");
        clocks.HasPendingInput.Should().BeTrue("une heure tapée attend");
        clocks.SaveCommand.CanExecute(null).Should().BeTrue("Enregistrer reste possible, même sur une horloge propre");
        CtrlS(post);

        clocks.HasError.Should().BeFalse(clocks.Status);
        clocks.Status.Should().StartWith("Horloge WEEKEND enregistrée");
        (await StoredFirstCase(post)).FromMinute.Should().Be(18 * 60 + 30, "le serveur reçoit l'heure tapée");
        clocks.IsDirty.Should().BeFalse();
        clocks.HasPendingInput.Should().BeFalse();
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        FromBox(page).Text.Should().Be("18:30", "le champ montre ce qui est enregistré");
    }

    [AvaloniaFact]
    public async Task Ctrl_s_with_a_refused_time_saves_nothing_and_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        slot.Branches[0].Days[0].IsChecked = true;
        ProgrammingTests.Settle(post, 1);
        TypeAndStay(post, FromBox(page), "25:00");
        CtrlS(post);
        clocks.HasError.Should().BeTrue();
        clocks.Status.Should().Be("Rien n'a été enregistré : « 25:00 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.");
        clocks.IsDirty.Should().BeTrue();
        var stored = await StoredFirstCase(post);
        (stored.FromMinute, stored.DaysMask).Should().Be((7 * 60, 65), "rien n'est parti");
        FromBox(page).Text.Should().Be("07:00");
    }

    [AvaloniaFact]
    public async Task A_click_on_save_while_typing_saves_the_typed_time()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        TypeAndStay(post, FromBox(page), "0815");
        var save = page.FindControl<Button>("SaveButton")!;
        save.IsEffectivelyEnabled.Should().BeTrue();
        var at = save.TranslatePoint(new Point(save.Bounds.Width / 2, save.Bounds.Height / 2), post.Window)!.Value;
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        ProgrammingTests.Settle(post, 4);
        clocks.HasError.Should().BeFalse(clocks.Status);
        (await StoredFirstCase(post)).FromMinute.Should().Be(8 * 60 + 15);
    }

    [AvaloniaFact]
    public async Task A_reload_from_elsewhere_waits_for_the_time_being_typed()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        var box = FromBox(page);
        TypeAndStay(post, box, "18:30");
        // Ailleurs, une autre horloge change : la relecture attend la saisie.
        var night = (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 3);
        await post.Session.Log.SaveClockAsync(night with { Name = "Nuit (modifiée ailleurs)" });
        post.Session.Sync.Notify(new[] { SyncDomains.Clocks });
        ProgrammingTests.Settle(post, 4);
        box.Text.Should().Be("18:30", "la saisie n'est pas effacée par la relecture");
        post.Window.KeyPress(Key.Tab, RawInputModifiers.None, PhysicalKey.Tab, null);
        ProgrammingTests.Settle(post, 3);
        Condition(clocks).Branches[0].FromMinute.Should().Be(18 * 60 + 30);
        clocks.IsDirty.Should().BeTrue("l'horloge modifiée n'est pas relue par-dessus");
        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 4);
        clocks.Clocks.Single(c => c.Id == 3).Name.Should().Be("Nuit (modifiée ailleurs)", "la relecture attendue se fait une fois l'horloge enregistrée");
    }

    [AvaloniaFact]
    public async Task A_slot_change_by_code_while_typing_applies_the_time_to_the_slot_it_was_typed_for()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2); // MATIN : repere du flash a 30:00
        ProgrammingTests.Settle(post, 3);
        var page = post.Window.GetVisualDescendants().OfType<ClocksPage>().Single();
        var marker = clocks.Slots.First(s => s.Kind == ClockSlotKind.Marker);
        var other = clocks.Slots.First(s => s.Kind == ClockSlotKind.Pick);
        other.IsSoft = true;
        other.OffsetText = "10:00";
        clocks.SelectedSlot = marker;
        ProgrammingTests.Settle(post, 2);
        TypeAndStay(post, Named<TextBox>(page, "OffsetBox"), "31:00");
        clocks.SelectedSlot = other; // le cadran, un raccourci : sans deplacer le focus
        ProgrammingTests.Settle(post, 2);
        (marker.OffsetMs, other.OffsetMs).Should().Be((31 * 60_000, 10 * 60_000), "l'heure tapée va au repère, jamais au créneau suivant");
        Named<TextBox>(page, "OffsetBox").Text.Should().Be("10:00");
        post.Window.KeyPress(Key.Tab, RawInputModifiers.None, PhysicalKey.Tab, null);
        ProgrammingTests.Settle(post, 2);
        other.OffsetMs.Should().Be(10 * 60_000);
    }

    [AvaloniaFact]
    public async Task Input_messages_go_away_with_the_slot_or_the_cancel_and_an_hour_past_the_target_is_said_at_once()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        slot.IsSoft = true;
        ProgrammingTests.Settle(post, 2);
        Type(post, Named<TextBox>(page, "OffsetBox"), "75:00");
        (slot.OffsetMs, slot.InputProblem).Should().Be((75 * 60_000, "L'heure 1:15:00 dépasse la cible de l'horloge (1:00:00) : l'enregistrement sera refusé."));
        Named<TextBlock>(page, "SlotInputProblem").IsEffectivelyVisible.Should().BeTrue();
        Type(post, FromBox(page), "25:00");
        slot.Branches[0].HasInputProblem.Should().BeTrue();
        // Un autre creneau : les messages du creneau quitte s'effacent.
        clocks.SelectedSlot = clocks.Slots[0];
        ProgrammingTests.Settle(post, 2);
        (slot.HasInputProblem, slot.Branches[0].HasInputProblem).Should().Be((false, false));
        // Annuler : rien ne reste.
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        Type(post, Named<TextBox>(page, "OffsetBox"), "1:2x");
        slot.HasInputProblem.Should().BeTrue();
        clocks.RevertCommand.Execute(null);
        ProgrammingTests.Settle(post, 2);
        clocks.Slots.Should().OnlyContain(s => !s.HasInputProblem && s.Branches.All(b => !b.HasInputProblem));
        clocks.HasPendingInput.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Max_items_block_and_voice_duration_are_applied_on_leaving_the_field()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(1); // STD : remplissages et voice tracks
        ProgrammingTests.Settle(post, 3);
        var page = post.Window.GetVisualDescendants().OfType<ClocksPage>().Single();
        var fill = clocks.Slots.First(s => s.Kind == ClockSlotKind.Fill);
        clocks.SelectedSlot = fill;
        ProgrammingTests.Settle(post, 2);
        int block = fill.Block;
        Type(post, Named<TextBox>(page, "BlockBox"), "2x");
        (fill.Block, Named<TextBox>(page, "BlockBox").Text, fill.InputProblem).Should().Be((block, block.ToString(), $"« 2x » n'est pas un numéro de bloc (1, 2…) : le bloc reste {block}."));
        Type(post, Named<TextBox>(page, "MaxItemsBox"), "12");
        fill.MaxItems.Should().Be(12);
        Type(post, Named<TextBox>(page, "MaxItemsBox"), "1a");
        (fill.MaxItems, Named<TextBox>(page, "MaxItemsBox").Text).Should().Be(((int?)12, "12"), "avant : « 1 » était retenu à la frappe");

        var voice = clocks.Slots.First(s => s.Kind == ClockSlotKind.VoiceTrack);
        clocks.SelectedSlot = voice;
        ProgrammingTests.Settle(post, 2);
        var duration = post.Find<TextBox>("VoiceDurationBox")!;
        Type(post, duration, "45", Key.Enter);
        voice.DurationMs.Should().Be(45_000);
        Type(post, duration, "25:00");
        (voice.DurationMs, duration.Text, voice.InputProblem).Should().Be((VoiceSlotRules.MaxNominalMs, "10:00", "Durée ramenée à 10:00 (de 0:01 à 10:00)."), "avant : « 2 » puis « 25 » secondes à la frappe");
        Type(post, duration, "3x");
        (voice.DurationMs, duration.Text).Should().Be((VoiceSlotRules.MaxNominalMs, "10:00"));
    }

    // ------------------------------------------------------------------ fermeture, Échap, refus garde, reformulation (troisieme relecture)

    [AvaloniaFact]
    public async Task Closing_the_post_while_typing_a_time_asks_and_names_the_clock()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        TypeAndStay(post, FromBox(page), "18:30");
        clocks.IsDirty.Should().BeFalse("la saisie n'est pas encore appliquée");
        post.Shell.NeedsCloseConfirmation.Should().BeTrue("une heure tapée serait perdue");
        prog.Tabs[(int)ProgrammingTab.Clocks].HasUnsaved.Should().BeTrue("le point de l'onglet la compte");
        prog.UnsavedText.Should().Be("Non enregistré : l'horloge WEEKEND");

        post.Window.Close();
        post.Tick(2);
        post.Dialogs.Current.Should().NotBeNull("la fermeture demande confirmation");
        post.Dialogs.Current!.Question.Should().Be("Quitter sans enregistrer la programmation ?");
        post.Dialogs.Current.Detail.Should().StartWith("Non enregistré : l'horloge WEEKEND");
        Condition(clocks).Branches[0].FromMinute.Should().Be(18 * 60 + 30, "la saisie est appliquée avant de demander");
        post.Dialogs.Current.CancelCommand.Execute(null);
        ProgrammingTests.Settle(post, 2);
        post.Window.IsVisible.Should().BeTrue();
        clocks.IsDirty.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task Closing_the_post_with_a_refused_time_keeps_it_open_and_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        TypeAndStay(post, FromBox(page), "25:00");
        post.Window.Close();
        post.Tick(2);
        post.Window.IsVisible.Should().BeTrue("le poste ne se ferme pas en perdant la saisie");
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Programming);
        (clocks.Status, clocks.HasError).Should().Be(("« 25:00 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.", true));
    }

    [AvaloniaFact]
    public async Task Escape_in_a_time_field_drops_what_was_typed()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var box = FromBox(page);
        TypeAndStay(post, box, "18:30");
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        ProgrammingTests.Settle(post, 2);
        (box.Text, slot.Branches[0].FromMinute, clocks.IsDirty, clocks.HasPendingInput).Should().Be(("07:00", 7 * 60, false, false), "Échap abandonne la saisie");
        clocks.SelectedSlot.Should().BeSameAs(slot, "le premier Échap n'a fait qu'abandonner la saisie");
        post.Window.KeyPress(Key.Tab, RawInputModifiers.None, PhysicalKey.Tab, null);
        ProgrammingTests.Settle(post, 2);
        (slot.Branches[0].FromMinute, clocks.IsDirty).Should().Be((7 * 60, false), "rien n'est appliqué en quittant le champ");
    }

    [AvaloniaFact]
    public async Task A_refusal_stays_readable_after_the_deferred_reload()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        TypeAndStay(post, FromBox(page), "25:00");
        var night = (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 3);
        await post.Session.Log.SaveClockAsync(night with { Name = "Nuit (modifiée ailleurs)" });
        post.Session.Sync.Notify(new[] { SyncDomains.Clocks });
        ProgrammingTests.Settle(post, 4);
        clocks.Clocks.Single(c => c.Id == 3).Name.Should().NotBe("Nuit (modifiée ailleurs)", "la relecture attend la saisie");
        post.Window.KeyPress(Key.Tab, RawInputModifiers.None, PhysicalKey.Tab, null);
        ProgrammingTests.Settle(post, 4);
        clocks.Clocks.Single(c => c.Id == 3).Name.Should().Be("Nuit (modifiée ailleurs)", "la saisie refusée, la relecture attendue se fait");
        (clocks.Status, clocks.HasError).Should().Be(("« 25:00 » n'est pas une heure de 00:00 à 23:59 : le début reste 07:00.", true), "le refus reste lisible");
    }

    [AvaloniaFact]
    public async Task Retyping_the_same_time_differently_is_not_a_pending_change()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, clocks, page) = OpenWeekend(post);
        clocks.SelectedSlot = Condition(clocks);
        ProgrammingTests.Settle(post, 2);
        var box = FromBox(page);
        TypeAndStay(post, box, "7:00");
        (clocks.HasPendingInput, clocks.SaveCommand.CanExecute(null)).Should().Be((false, false), "« 7:00 » dit 07:00 : rien à enregistrer");
        post.Shell.NeedsCloseConfirmation.Should().BeFalse();
        post.Window.KeyPress(Key.Tab, RawInputModifiers.None, PhysicalKey.Tab, null);
        ProgrammingTests.Settle(post, 2);
        (box.Text, clocks.IsDirty).Should().Be(("07:00", false));
    }

    // ------------------------------------------------------------------ captures et contraste

    private static Color DominantPixel(DemoPost post, Control control)
    {
        var origin = control.TranslatePoint(new Point(0, 0), post.Window)!.Value;
        using var frame = post.Window.CaptureRenderedFrame()!;
        using var fb = frame.Lock();
        bool bgra = fb.Format == Avalonia.Platform.PixelFormat.Bgra8888;
        var row = new int[fb.Size.Width];
        var counts = new Dictionary<int, int>();
        int top = Math.Max(0, (int)origin.Y), bottom = Math.Min(fb.Size.Height, (int)(origin.Y + control.Bounds.Height));
        int left = Math.Max(0, (int)origin.X), right = Math.Min(fb.Size.Width, (int)(origin.X + control.Bounds.Width));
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

    /// <summary>Chaque texte visible et actif du volet de la condition et de l'apercu : contraste AA (4,5:1) contre le fond vu derriere lui.</summary>
    private static List<string> ContrastProblems(DemoPost post, ClocksPage page)
    {
        var problems = new List<string>();
        var roots = new Control[] { Named<StackPanel>(page, "ConditionPanel"), Named<StackPanel>(page, "PreviewPanel") };
        var viewport = page.FindControl<ScrollViewer>("SideScroll")!;
        var view = new Rect(viewport.TranslatePoint(new Point(0, 0), post.Window)!.Value, viewport.Bounds.Size);
        foreach (var text in roots.SelectMany(r => r.GetVisualDescendants().OfType<TextBlock>()).Where(t => t.IsEffectivelyVisible && t.IsEffectivelyEnabled && !string.IsNullOrWhiteSpace(t.Text)))
        {
            var at = text.TranslatePoint(new Point(0, 0), post.Window)!.Value;
            if (!view.Contains(new Rect(at, text.Bounds.Size))) continue; // hors de la partie visible du volet
            if (text.Foreground is not ISolidColorBrush fg) continue;
            if (text.FindAncestorOfType<ComboBox>() is not null || text.FindAncestorOfType<ToggleButton>() is not null || text.FindAncestorOfType<RadioButton>() is not null) continue; // controles du systeme de design
            var bg = DominantPixel(post, text);
            double ratio = Contrast(fg.Color, bg);
            if (ratio < 4.5) problems.Add($"« {text.Text} » : {ratio:0.0}:1 ({fg.Color} sur {bg})");
        }
        return problems;
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Shots_of_the_condition_panel_and_readable_texts(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        var (_, clocks, page) = OpenWeekend(post);
        var slot = Condition(clocks);
        clocks.Preview(DayOfWeek.Saturday, 8);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 3);
        var scroll = page.FindControl<ScrollViewer>("SideScroll")!;
        var problems = new List<string>();

        post.Shot($"condition-volet-{width}", ShotsDir);
        problems.AddRange(ContrastProblems(post, page));
        scroll.Offset = new Vector(0, Named<StackPanel>(page, "ConditionPanel").TranslatePoint(new Point(0, 0), scroll.Content as Visual ?? scroll)!.Value.Y);
        ProgrammingTests.Settle(post, 2);
        post.Shot($"condition-cas-{width}", ShotsDir);
        problems.AddRange(ContrastProblems(post, page));
        scroll.Offset = new Vector(0, scroll.Extent.Height);
        ProgrammingTests.Settle(post, 2);
        post.Shot($"condition-sinon-{width}", ShotsDir);
        problems.AddRange(ContrastProblems(post, page));

        // Avertissements : un cas jamais atteint, un depart estime qui changerait de cas ; message de Save.
        slot.AddBranchCommand.Execute(null);
        var hidden = slot.Branches[2];
        hidden.Days.ToList().ForEach(d => d.IsChecked = d.Day is DayOfWeek.Saturday);
        hidden.FromText = "08:00";
        hidden.ToText = "09:00";
        slot.Branches[0].FromText = "07:02";
        clocks.Slots[0].Kind = ClockSlotKind.Pick;
        clocks.Slots[0].Category = clocks.Categories.First();
        slot.Branches[0].MediaItemId = null;
        await clocks.SaveCommand.ExecuteAsync(null);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 3);
        scroll.Offset = new Vector(0, Named<StackPanel>(page, "ConditionPanel").TranslatePoint(new Point(0, 0), scroll.Content as Visual ?? scroll)!.Value.Y);
        ProgrammingTests.Settle(post, 2);
        post.Shot($"condition-avertissements-{width}", ShotsDir);
        problems.AddRange(ContrastProblems(post, page));

        // Une heure illisible tapee au clavier : refusee, le champ reprend l'heure gardee, la raison sous le cas.
        Type(post, Cards(page)[0].GetVisualDescendants().OfType<TextBox>().Single(t => t.Name == "FromBox"), "25:00");
        post.Shot($"condition-saisie-refusee-{width}", ShotsDir);
        problems.AddRange(ContrastProblems(post, page));

        // Nouveau creneau ajoute par le menu, juste apres le jingle.
        clocks.RevertCommand.Execute(null);
        clocks.SelectedSlot = clocks.Slots[0];
        clocks.AddSlotCommand.Execute(clocks.Choices.Kinds.Single(k => k.Kind == ClockSlotKind.Condition));
        ProgrammingTests.Settle(post, 3);
        scroll.Offset = default;
        ProgrammingTests.Settle(post, 2);
        post.Shot($"condition-nouveau-{width}", ShotsDir);
        problems.AddRange(ContrastProblems(post, page));

        // Une ligne de la liste ne deborde jamais de la liste : la precision longue d'une condition s'abrege (la duree prevue restait coupee).
        foreach (var row in page.FindControl<ListBox>("SlotList")!.GetVisualDescendants().OfType<Grid>().Where(g => g.ColumnDefinitions.Count == 8))
        {
            double used = row.ColumnDefinitions.Sum(c => c.ActualWidth);
            if (used > row.Bounds.Width + 0.5) problems.Add($"{width} px : ligne de créneau de {used:0} px pour {row.Bounds.Width:0}");
        }
        // Le volet tient dans sa colonne : aucune carte de cas plus large que le volet.
        var editor = page.FindControl<Border>("SlotEditor")!;
        foreach (var card in Named<ItemsControl>(page, "BranchList").GetVisualDescendants().OfType<Border>().Where(b => b.Classes.Contains("branch")))
            foreach (var c in card.GetVisualDescendants().OfType<Control>().Where(c => c.IsEffectivelyVisible))
            {
                var right = c.TranslatePoint(new Point(c.Bounds.Width, 0), editor)!.Value.X;
                if (right > editor.Bounds.Width + 0.5) problems.Add($"{width} px : {c.GetType().Name} {c.Name} dépasse le volet ({right:0} > {editor.Bounds.Width:0})");
            }
        problems.Distinct().Should().BeEmpty();
    }
}
