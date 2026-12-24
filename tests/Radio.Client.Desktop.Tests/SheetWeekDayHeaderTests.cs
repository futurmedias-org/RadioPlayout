using Avalonia;
using Avalonia.Automation;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Masque de diffusion de la fiche (ADR-0028) : un clic sur l'en-tete d'un jour ouvre ou ferme toute la colonne, comme le
/// bouton d'une heure le fait pour la ligne. L'en-tete est un bouton libelle (nom du jour et effet en toutes lettres, pas la couleur seule),
/// atteignable au clavier (Tab, puis Espace ou Entrée). Sans le droit de modifier, il ne change rien et le dit.
/// </summary>
public sealed class SheetWeekDayHeaderTests
{
    private static MediaDetailViewModel OpenSheet(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        lib.Browser.SelectedNode = lib.Browser.Nodes.First(n => n.IsCategory && n.DisplayLabel == "Gold");
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Tick(2);
        long id = lib.Browser.Items.First(r => !r.IsMissing).Id;
        post.Wait(lib.OpenSheetAsync(id));
        Settle(post);
        var sheet = lib.Sheet!;
        sheet.SelectedSection = MediaDetailSection.Scheduling;
        Settle(post);
        return sheet;
    }

    private static void Settle(DemoPost post)
    {
        for (int i = 0; i < 3; i++) { post.Tick(3); post.Wait(Task.Delay(1)); }
    }

    private static List<Button> DayButtons(DemoPost post) => post.Window.GetVisualDescendants().OfType<Button>()
        .Where(b => b.Classes.Contains("daybtn") && b.IsEffectivelyVisible).ToList();

    private static List<WeekCellViewModel> Column(MediaDetailViewModel sheet, int dayOfWeek) => sheet.AllWeekCells.Where(c => c.DayOfWeek == dayOfWeek).ToList();

    private static void Click(Window window, Visual visual)
    {
        var at = visual.TranslatePoint(new Point(visual.Bounds.Width / 2, visual.Bounds.Height / 2), window)!.Value;
        window.MouseMove(at);
        window.MouseDown(at, MouseButton.Left);
        window.MouseUp(at, MouseButton.Left);
    }

    [AvaloniaFact]
    public async Task A_click_on_a_day_header_opens_or_closes_the_whole_column_and_the_header_says_what_it_will_do()
    {
        await using var post = new DemoPost(1600, 900);
        var sheet = OpenSheet(post);
        sheet.AllWeekCommand.Execute(null);
        Settle(post);

        var days = DayButtons(post);
        days.Select(b => b.Content as string).Should().Equal("Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim");
        days.Should().OnlyContain(b => b.Focusable && b.IsTabStop && b.IsEnabled, "chaque en-tete se joint au clavier");
        var wednesday = days[2];
        AutomationProperties.GetName(wednesday).Should().Be("Mercredi : fermer les 24 heures");
        ToolTip.GetTip(wednesday).Should().Be("Mercredi : fermer les 24 heures");

        Click(post.Window, wednesday);
        Settle(post);

        Column(sheet, 3).Should().OnlyContain(c => !c.IsOn, "le mercredi entier passe hors diffusion");
        sheet.AllWeekCells.Where(c => c.DayOfWeek != 3).Should().OnlyContain(c => c.IsOn, "les autres jours ne bougent pas");
        sheet.WeekSummary.Should().Be("144/168 heures diffusables");
        sheet.IsDirty.Should().BeTrue("comme une case, le masque s'enregistre avec la fiche");
        AutomationProperties.GetName(wednesday).Should().Be("Mercredi : ouvrir les 24 heures", "le libelle dit le prochain effet");

        // Une colonne en partie ouverte s'ouvre entierement au clic suivant.
        Column(sheet, 3)[8].IsOn = true;
        Click(post.Window, wednesday);
        Settle(post);
        Column(sheet, 3).Should().OnlyContain(c => c.IsOn);
        post.Window.MouseMove(new Point(5, 5));
        Settle(post);
        post.Shot("fiche-masque-en-tetes-1600x900", Path.Combine(Path.GetTempPath(), "radio-shots", "masque"));
    }

    [AvaloniaFact]
    public async Task The_day_header_is_reached_with_the_keyboard_and_space_or_enter_toggles_the_column()
    {
        await using var post = new DemoPost(1600, 900);
        var sheet = OpenSheet(post);
        sheet.AllWeekCommand.Execute(null);
        Settle(post);

        var sunday = DayButtons(post).Last();
        sunday.Focus(NavigationMethod.Tab).Should().BeTrue();
        post.Tick(2);
        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Window.KeyRelease(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        Settle(post);
        Column(sheet, 0).Should().OnlyContain(c => !c.IsOn, "Espace ferme tout le dimanche");

        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Window.KeyRelease(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        Settle(post);
        Column(sheet, 0).Should().OnlyContain(c => c.IsOn, "Entrée le rouvre");
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_edit_the_day_headers_are_plain_labels_out_of_the_tab_order_that_say_why()
    {
        await using var post = new DemoPost(1600, 900, role: UserRole.Observer);
        var sheet = OpenSheet(post);
        sheet.CanEdit.Should().BeFalse("un observateur ne programme pas");
        string before = string.Concat(sheet.AllWeekCells.Select(c => c.IsOn ? '1' : '0'));
        before.Should().Contain("1", "un clic qui agirait fermerait des heures ouvertes");

        DayButtons(post).Should().BeEmpty("en lecture seule, pas de bouton joignable par Tab ni de survol qui promettrait un effet");
        var heads = post.Window.GetVisualDescendants().OfType<TextBlock>().Where(t => t.Classes.Contains("dayhead") && t.IsEffectivelyVisible).ToList();
        heads.Select(t => t.Text).Should().Equal("Lun", "Mar", "Mer", "Jeu", "Ven", "Sam", "Dim");
        heads.Should().OnlyContain(t => !t.Focusable);
        var monday = heads[0];
        ToolTip.GetTip(monday).Should().Be("Lundi : lecture seule, votre compte ne peut pas modifier le masque de diffusion");
        AutomationProperties.GetName(monday).Should().Be("Lundi : lecture seule, votre compte ne peut pas modifier le masque de diffusion");

        Click(post.Window, monday);
        Settle(post);
        string.Concat(sheet.AllWeekCells.Select(c => c.IsOn ? '1' : '0')).Should().Be(before, "le clic sur l'en-tete ne change rien");
    }
}
