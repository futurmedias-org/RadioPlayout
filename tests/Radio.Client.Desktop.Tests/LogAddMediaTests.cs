using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Input.Raw;
using Avalonia.Media;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Composer une heure depuis la mediatheque dans Programmation › LOG : fenetre « Ajouter des éléments » (Inser, bouton), au
/// clavier de bout en bout ; titres glisses depuis cette fenetre ou le volet Médiathèque, a la place voulue, dans leur ordre ; jamais au milieu
/// d'un ecran pub ; depot refuse qui dit pourquoi. Gestes reels (systeme d'entree headless, depot reel) ; captures 1280×720 et 1600×900 dans
/// RADIO_SHOTS_DIR_LOGADD, sinon un dossier temporaire.
/// </summary>
public sealed class LogAddMediaTests
{
    private const DragDropEffects Allowed = DragDropEffects.Copy | DragDropEffects.Move;

    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_LOGADD")
        ?? Path.Combine(Path.GetTempPath(), "radio-shots", "log-ajout");

    private static void Press(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        var physical = key switch { Key.Down => PhysicalKey.ArrowDown, Key.Up => PhysicalKey.ArrowUp, Key.Enter => PhysicalKey.Enter, Key.Space => PhysicalKey.Space, _ => Enum.Parse<PhysicalKey>(key.ToString()) };
        post.Window.KeyPress(key, mods, physical, null);
        post.Tick(2);
    }

    private static T Named<T>(Visual root, string name) where T : Control => root.GetVisualDescendants().OfType<T>().First(c => c.Name == name);

    private static Point Center(DemoPost post, Visual v) => v.TranslatePoint(new Point(v.Bounds.Width / 2, v.Bounds.Height / 2), post.Window)!.Value;

    private static LogPage Page(DemoPost post) => post.Window.GetVisualDescendants().OfType<LogPage>().Single();

    private static void WaitUntil(DemoPost post, Func<bool> condition, string what, int frames = 300)
    {
        for (int i = 0; i < frames && !condition(); i++) { post.Tick(); Thread.Sleep(2); }
        condition().Should().BeTrue(what);
    }

    /// <summary>Ligne de musique (hors ecran pub) de l'heure choisie, planifiee et donc modifiable.</summary>
    private static LogEntryViewModel MusicLine(ProgrammingScreenViewModel prog, int skip = 0)
        => prog.Log.Entries.Where(e => e.Type == ItemType.Music && !e.IsInScreen && !e.HasOverlay).Skip(skip).First();

    private static LogAddPickerViewModel OpenWithInsert(DemoPost post, ProgrammingScreenViewModel prog)
    {
        Press(post, Key.Insert);
        post.Tick(3);
        var picker = prog.LogPage.AddPicker;
        picker.Should().NotBeNull("Inser ouvre « Ajouter des éléments » dans le LOG");
        picker!.SearchDelayMs = 0;
        post.Wait(picker.SearchTask);
        post.Wait(picker.TreeTask);
        ProgrammingTests.Settle(post, 2);
        return picker;
    }

    /// <summary>Rangee de la liste du jour d'une ligne, et son conteneur a l'ecran.</summary>
    private static ListBoxItem Container(DemoPost post, ProgrammingScreenViewModel prog, LogEntryViewModel entry)
    {
        var list = Named<ListBox>(post.Window, "DayList");
        var row = prog.LogPage.Rows.OfType<LogLineRow>().Single(r => r.Entry.Id == entry.Id);
        // Loin des bords de la liste (le survol pres d'un bord la fait defiler) : quelques rangees au-dessus et au-dessous restent a l'ecran.
        int index = prog.LogPage.Rows.IndexOf(row);
        list.ScrollIntoView(Math.Min(prog.LogPage.Rows.Count - 1, index + 4));
        post.Tick(2);
        list.ScrollIntoView(Math.Max(0, index - 4));
        post.Tick(3);
        return (ListBoxItem)list.ContainerFromItem(row)!;
    }

    /// <summary>Point dans la moitie haute (avant) ou basse (apres) d'une rangee.</summary>
    private static Point On(DemoPost post, Visual row, bool after)
        => row.TranslatePoint(new Point(row.Bounds.Width / 2, after ? row.Bounds.Height * 0.8 : row.Bounds.Height * 0.2), post.Window)!.Value;

#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11
    private static IDataObject Rows(params long[] ids)
    {
        var data = new DataObject();
        data.Set(MediaLibraryScreenView.MediaRowsFormat, string.Join(",", ids));
        return data;
    }

    private static void DragOver(DemoPost post, Point at, IDataObject data)
    {
        post.Window.DragDrop(at, RawDragEventType.DragEnter, data, Allowed, RawInputModifiers.None);
        post.Window.DragDrop(at, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.None);
        post.Tick(2);
    }

    private static void Drop(DemoPost post, Point at, IDataObject data)
    {
        DragOver(post, at, data);
        post.Window.DragDrop(at, RawDragEventType.Drop, data, Allowed, RawInputModifiers.None);
        post.Tick(2);
    }

    private static long[] IdsOf(IDataObject? data) => ((string)data!.Get(MediaLibraryScreenView.MediaRowsFormat)!).Split(',').Select(long.Parse).ToArray();
#pragma warning restore CS0618

    private static async Task<IReadOnlyList<MediaItemDto>> Music(DemoPost post, int take)
        => (await post.Session.Media.PageAsync(new MediaQueryDto(Kind: ItemKind.Music, Take: take + 5))).Items.Where(i => !i.IsMissing).Take(take).ToList();

    // ================================================================== fenetre « Ajouter des éléments », au clavier

    [AvaloniaFact]
    public async Task Insert_opens_the_window_down_then_enter_inserts_after_the_selected_line_and_the_window_stays_to_compose()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        var line = MusicLine(prog);
        prog.Log.SelectedEntry = line;
        int count = prog.Log.Entries.Count;

        var picker = OpenWithInsert(post, prog);
        Named<Panel>(post.Window, "AddPickerHost").IsEffectivelyVisible.Should().BeTrue("la fenetre se pose a la place du volet de droite");
        Named<ListBox>(post.Window, "DayList").IsEffectivelyVisible.Should().BeTrue("sans voile : la liste du jour reste visible et utilisable");
        Named<TextBox>(post.Window, "PickerSearch").IsFocused.Should().BeTrue("la frappe va tout de suite a la recherche");
        prog.LogPage.FocusInPicker.Should().BeTrue();
        picker.WhereText.Should().Be($"Heure {prog.Log.SelectedHour!.Label} · après {TimeText.ItemQuoted(line.Artist, line.Title)}");
        picker.Results.Count.Should().BeGreaterThan(2);

        Press(post, Key.Down);
        picker.Selected.Should().BeSameAs(picker.Results[1], "↓ choisit la ligne suivante, le focus reste au champ");
        Named<TextBox>(post.Window, "PickerSearch").IsFocused.Should().BeTrue();
        var chosen = picker.Selected!;

        // Le resultat actif porte un filet a gauche, de la couleur de selection ; les autres non.
        var results = Named<ListBox>(post.Window, "PickerResults");
        var active = (ListBoxItem)results.ContainerFromItem(chosen)!;
        var other = (ListBoxItem)results.ContainerFromItem(picker.Results[0])!;
        active.BorderThickness.Left.Should().Be(3);
        ((ISolidColorBrush)active.BorderBrush!).Color.Should().Be(((ISolidColorBrush)post.Window.FindResource("Brush.Cue")!).Color, "filet sur le resultat actif");
        (other.BorderBrush as ISolidColorBrush)?.Color.A.Should().Be(0, "un resultat inactif n'a pas de filet");

        Press(post, Key.Enter);
        WaitUntil(post, () => prog.Log.Entries.Count == count + 1, "Entrée insere le resultat actif");
        ProgrammingTests.Settle(post, 2);
        var inserted = prog.Log.Entries.Single(e => e.Position == line.Position + 1);
        chosen.Headline.Should().Contain(inserted.Title, "c'est le resultat choisi par ↓ qui entre, juste apres la ligne choisie");
        prog.LogPage.AddPicker.Should().BeSameAs(picker, "la fenetre reste ouverte pour composer l'heure");
        prog.Log.SelectedEntry!.Id.Should().Be(inserted.Id, "la ligne inseree devient la ligne choisie : la suivante se pose apres elle");
        picker.WhereText.Should().Contain(inserted.Title);
        picker.Status.Should().Contain("ajouté à l'heure").And.Contain(line.Title);

        // Encore Entrée : le resultat suivant se pose apres celui qui vient d'entrer (l'ordre de composition est garde).
        Press(post, Key.Down);
        var second = picker.Selected!;
        Press(post, Key.Enter);
        WaitUntil(post, () => prog.Log.Entries.Count == count + 2, "une seconde Entrée insere a nouveau");
        ProgrammingTests.Settle(post, 2);
        second.Headline.Should().Contain(prog.Log.Entries.Single(e => e.Position == line.Position + 2).Title);

        // Maj+Entrée : en fin d'heure.
        Press(post, Key.Enter, RawInputModifiers.Shift);
        WaitUntil(post, () => prog.Log.Entries.Count == count + 3, "Maj+Entrée insere en fin d'heure");
        ProgrammingTests.Settle(post, 2);
        second.Headline.Should().Contain(prog.Log.Entries[^1].Title);

        // Échap ferme ; le clavier revient a la liste du jour.
        Press(post, Key.Escape);
        ProgrammingTests.Settle(post, 2);
        prog.LogPage.AddPicker.Should().BeNull();
        Named<Panel>(post.Window, "AddPickerHost").IsEffectivelyVisible.Should().BeFalse();
        Named<Border>(post.Window, "SidePane").IsEffectivelyVisible.Should().BeTrue("le volet de droite revient");
        Named<ListBox>(post.Window, "DayList").IsKeyboardFocusWithin.Should().BeTrue("le clavier revient a la liste du jour");
    }

    [AvaloniaFact]
    public async Task Kind_chips_and_the_category_tree_filter_the_search_and_the_button_opens_the_window()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        prog.Log.SelectedEntry = MusicLine(prog);
        post.Tick(2);
        var button = Named<Button>(post.Window, "AddMediaButton");
        button.IsEffectivelyVisible.Should().BeTrue();
        var at = Center(post, button);
        post.Window.MouseMove(at);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        ProgrammingTests.Settle(post, 2);
        var picker = prog.LogPage.AddPicker;
        picker.Should().NotBeNull("le bouton « Ajouter… » ouvre la meme fenetre qu'Inser");
        picker!.SearchDelayMs = 0;
        post.Wait(picker.SearchTask);
        post.Wait(picker.TreeTask);
        ProgrammingTests.Settle(post, 2);

        // La pastille « Jingles » : sa commande est lue sur le contexte de la fenetre, un vrai clic filtre.
        var chip = Named<ItemsControl>(post.Window, "PickerKinds").GetVisualDescendants().OfType<Button>().First(b => (b.Content as string) == Wording.KindPlural(ItemKind.Jingle));
        at = Center(post, chip);
        post.Window.MouseMove(at);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        post.Wait(picker.SearchTask);
        ProgrammingTests.Settle(post, 2);
        picker.KindChips.Single(c => c.IsSelected).Kind.Should().Be(ItemKind.Jingle);
        picker.Results.Should().NotBeEmpty().And.OnlyContain(r => r.KindLabel == Wording.KindName(ItemKind.Jingle));

        // Categorie : l'arbre (bouton, recherche dans l'arbre, ↓ puis Entrée) limite la recherche a la categorie prise.
        picker.SetKindCommand.Execute(picker.KindChips[0]);
        post.Wait(picker.SearchTask);
        picker.HasCategories.Should().BeTrue();
        picker.CategoryText.Should().Be(LogAddPickerViewModel.AllMedia);
        var categories = await post.Session.Media.CategoriesAsync();
        var tree = await post.Session.Media.TreeAsync();
        var counted = tree.Nodes.Where(n => n.CategoryId is not null && n.Count > 0).Select(n => n.CategoryId!.Value).ToHashSet();
        var category = categories.Where(c => c.Kind == ItemKind.Music && counted.Contains(c.Id)).OrderBy(c => c.Name.Length).First();
        at = Center(post, Named<Button>(post.Window, "PickerCategoryButton"));
        post.Window.MouseMove(at);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseUp(at, MouseButton.Left);
        ProgrammingTests.Settle(post, 2);
        picker.CategoryPicker.IsOpen.Should().BeTrue("le bouton ouvre l'arbre des categories");
        Named<ListBox>(post.Window, "PickerResults").IsEffectivelyVisible.Should().BeFalse("l'arbre prend la place des resultats");
        post.Window.KeyTextInput(category.Name);
        ProgrammingTests.Settle(post, 2);
        Press(post, Key.Down);
        Press(post, Key.Enter);
        post.Wait(picker.SearchTask);
        ProgrammingTests.Settle(post, 2);
        picker.CategoryPicker.IsOpen.Should().BeFalse();
        picker.Category!.Id.Should().Be(category.Id);
        picker.CategoryText.Should().Contain(category.Code);
        Named<TextBox>(post.Window, "PickerSearch").IsFocused.Should().BeTrue("le clavier revient a la recherche");
        var page = await post.Session.Media.PageAsync(new MediaQueryDto(CategoryId: category.Id, Take: LogAddPickerViewModel.PageSize));
        picker.Results.Select(r => r.Id).Should().Equal(page.Items.Where(i => !i.IsMissing).Select(i => i.Id), "seuls les elements de la categorie choisie");
        picker.ClearCategoryCommand.Execute(null);
        post.Wait(picker.SearchTask);
        picker.CategoryText.Should().Be(LogAddPickerViewModel.AllMedia);
    }

    [AvaloniaFact]
    public async Task A_line_of_a_screen_inserts_after_the_whole_screen_and_a_closed_hour_says_why()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        var screenLine = prog.Log.Entries.First(e => e.IsInScreen);
        var lastOfScreen = prog.Log.Entries.SkipWhile(e => e.Id != screenLine.Id).TakeWhile(e => e.Dto.ScreenListId == screenLine.Dto.ScreenListId).Last();
        prog.Log.SelectedEntry = screenLine;
        int count = prog.Log.Entries.Count;
        var picker = OpenWithInsert(post, prog);
        picker.WhereText.Should().Contain($"après l'écran « {screenLine.ScreenName}", "une ligne d'ecran choisie : l'insertion se pose apres tout l'ecran");
        Press(post, Key.Enter);
        WaitUntil(post, () => prog.Log.Entries.Count == count + 1, "Entrée insere");
        ProgrammingTests.Settle(post, 2);
        var inserted = prog.Log.Entries.Single(e => e.Position == lastOfScreen.Position + 1);
        inserted.IsInScreen.Should().BeFalse("l'ecran n'est pas coupe");

        // Une heure passee : la fenetre le dit sous son titre, Entrée n'insere rien et le refus reste ecrit.
        Press(post, Key.Up, RawInputModifiers.Alt);
        ProgrammingTests.Settle(post, 3);
        prog.Log.SelectedHour!.HourStartUtc.Should().BeBefore(DateTime.UtcNow.AddHours(-1).AddMinutes(1));
        picker.IsWhereRefused.Should().BeTrue();
        picker.WhereText.Should().Contain("passée");
        int before = prog.Log.Entries.Count;
        Named<TextBox>(post.Window, "PickerSearch").Focus();
        post.Tick(2);
        Press(post, Key.Enter);
        ProgrammingTests.Settle(post, 2);
        prog.Log.Entries.Count.Should().Be(before);
        picker.IsRefused.Should().BeTrue();
        picker.Status.Should().Be($"Insertion refusée : heure {prog.Log.SelectedHour.Label} passée");
    }

    // ================================================================== glisser-deposer

    [AvaloniaFact]
    public async Task Several_titles_dropped_on_a_line_enter_after_it_in_their_order()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        var line = MusicLine(prog, skip: 1);
        prog.Log.SelectedEntry = line;
        post.Tick(2);
        var titles = await Music(post, 3);
        int count = prog.Log.Entries.Count;

        Drop(post, On(post, Container(post, prog, line), after: true), Rows(titles.Select(t => t.Id).ToArray()));
        WaitUntil(post, () => prog.Log.Entries.Count == count + 3, "les trois titres entrent");
        ProgrammingTests.Settle(post, 2);
        prog.Log.Entries.Where(e => e.Position > line.Position && e.Position <= line.Position + 3).Select(e => e.Title)
            .Should().Equal(titles.Select(t => t.Title), "dans leur ordre, juste apres la ligne visee");
        prog.Log.Status.Should().StartWith($"3 éléments ajoutés à l'heure {prog.Log.SelectedHour!.Label}, après");
        Page(post).ShownDropRefusal.Should().BeNull();

        // Moitie haute d'une ligne : avant elle.
        var target = MusicLine(prog, skip: 0);
        int at = target.Position;
        Drop(post, On(post, Container(post, prog, target), after: false), Rows(titles[0].Id));
        WaitUntil(post, () => prog.Log.Entries.Count == count + 4, "le titre entre");
        ProgrammingTests.Settle(post, 2);
        prog.Log.Entries.Single(e => e.Position == at).Title.Should().Be(titles[0].Title, "pose avant la ligne visee");
    }

    [AvaloniaFact]
    public async Task A_title_dropped_inside_an_ad_screen_goes_to_its_edge()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        // Un ecran d'au moins deux lignes : on vise la moitie haute de sa deuxieme ligne (entre deux spots).
        var screen = prog.Log.Entries.Where(e => e.IsInScreen).GroupBy(e => e.Dto.ScreenListId).First(g => g.Count() >= 2).OrderBy(e => e.Position).ToList();
        prog.Log.SelectedEntry = screen[0];
        post.Tick(2);
        var title = (await Music(post, 1))[0];
        int count = prog.Log.Entries.Count, first = screen[0].Position;

        Drop(post, On(post, Container(post, prog, screen[1]), after: false), Rows(title.Id));
        WaitUntil(post, () => prog.Log.Entries.Count == count + 1, "le titre entre");
        ProgrammingTests.Settle(post, 2);
        var inserted = prog.Log.Entries.Single(e => e.Title == title.Title && !e.IsInScreen && e.Position == first);
        inserted.Should().NotBeNull();
        prog.Log.Entries.Where(e => e.Dto.ScreenListId == screen[0].Dto.ScreenListId).Select(e => e.Position).Should().BeInAscendingOrder()
            .And.Subject.Should().Equal(Enumerable.Range(first + 1, screen.Count), "l'ecran reste d'un seul tenant, le titre est pose a son bord");
        prog.Log.Status.Should().Contain($"placé avant l'écran « {screen[0].ScreenName} », pour ne pas le couper");
    }

    [AvaloniaFact]
    public async Task A_refused_drop_says_why_on_the_line_and_in_the_status_line()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        var current = prog.Log.SelectedHour!;
        var title = (await Music(post, 1))[0];
        var page = Page(post);
        int day = prog.Log.DayEntries.Count;

        // Autre heure : l'heure suivante depliee, sans y avoir clique.
        var next = prog.Log.Hours[prog.Log.Hours.IndexOf(current) + 1];
        next.IsExpanded = true;
        ProgrammingTests.Settle(post, 2);
        prog.Log.SelectedHour.Should().BeSameAs(current);
        var nextLine = next.Lines.First(e => !e.IsInScreen);
        var point = On(post, Container(post, prog, nextLine), after: true);
        DragOver(post, point, Rows(title.Id));
        page.ShownDropRefusal.Should().Be($"autre heure : cliquez d'abord dans l'heure {next.Label}", "la raison s'ecrit sur la ligne visee pendant le survol");
        Drop(post, point, Rows(title.Id));
        ProgrammingTests.Settle(post, 2);
        prog.Log.Status.Should().Be($"Dépôt refusé : autre heure : cliquez d'abord dans l'heure {next.Label}");
        prog.Log.HasError.Should().BeTrue();
        prog.Log.DayEntries.Count.Should().Be(day, "rien n'entre");
        page.ShownDropRefusal.Should().BeNull("le depot efface l'etiquette");

        // Heure passee.
        var previous = prog.Log.Hours[prog.Log.Hours.IndexOf(current) - 1];
        previous.IsExpanded = true;
        ProgrammingTests.Settle(post, 2);
        var pastLine = previous.Lines.First(e => !e.IsInScreen);
        Drop(post, On(post, Container(post, prog, pastLine), after: true), Rows(title.Id));
        ProgrammingTests.Settle(post, 2);
        prog.Log.Status.Should().Be($"Dépôt refusé : heure {previous.Label} passée");
        prog.Log.DayEntries.Count.Should().Be(day);
    }

    [AvaloniaFact]
    public async Task A_loaded_hour_refuses_the_drop_and_says_it_changes_on_air()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = (DemoLogStore)post.Session.Log;
        demo.EditsLoaded = false; // serveur de moins de 1.35 : le LOG d'une heure chargee reste en lecture seule
        var now = DateTime.UtcNow;
        var next = new DateTime(now.Year, now.Month, now.Day, now.Hour, 0, 0, DateTimeKind.Utc).AddHours(1);
        demo.MarkLoaded(next);
        var prog = ProgrammingTests.Open(post);
        post.Wait(prog.Log.GoToEntryAsync(next, -1));
        ProgrammingTests.Settle(post);
        var hour = prog.Log.SelectedHour!;
        hour.IsLoaded.Should().BeTrue();
        var title = (await Music(post, 1))[0];
        int day = prog.Log.DayEntries.Count;
        Drop(post, On(post, Container(post, prog, hour.Lines.First(e => !e.IsInScreen)), after: true), Rows(title.Id));
        ProgrammingTests.Settle(post, 2);
        prog.Log.Status.Should().Be($"Dépôt refusé : heure {hour.Label} chargée dans la playlist : elle se modifie à l'antenne");
        prog.Log.DayEntries.Count.Should().Be(day);
    }

    [AvaloniaFact]
    public async Task Titles_chosen_in_the_window_are_dragged_together_in_list_order_to_the_hour()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        var line = MusicLine(prog);
        prog.Log.SelectedEntry = line;
        int count = prog.Log.Entries.Count;
        var picker = OpenWithInsert(post, prog);
        var results = Named<ListBox>(post.Window, "PickerResults");

        // Le premier resultat est actif ; Ctrl+clic sur la quatrieme puis la troisieme : la selection garde l'ordre de la liste.
        ListBoxItem Item(int i) => (ListBoxItem)results.ContainerFromItem(picker.Results[i])!;
        var third = Center(post, Item(2));
        post.Window.MouseDown(third, MouseButton.Left, RawInputModifiers.Control);
        post.Window.MouseUp(third, MouseButton.Left, RawInputModifiers.Control);
        var firstAt = Center(post, Item(3));
        post.Window.MouseDown(firstAt, MouseButton.Left, RawInputModifiers.Control);
        post.Window.MouseUp(firstAt, MouseButton.Left, RawInputModifiers.Control);
        post.Tick(2);
        results.SelectedItems!.Count.Should().BeGreaterThanOrEqualTo(2);
        picker.SelectionText.Should().StartWith($"{results.SelectedItems.Count} choisis");

        // On attrape la troisieme (deja choisie) et on glisse : toute la selection part, dans l'ordre de la liste.
        var view = post.Window.GetVisualDescendants().OfType<LogAddPickerView>().Single();
        post.Window.MouseMove(third);
        post.Window.MouseDown(third, MouseButton.Left);
        post.Tick();
        results.SelectedItems.Count.Should().BeGreaterThanOrEqualTo(2, "attraper une ligne choisie ne reduit pas la selection");
        post.Window.MouseMove(third + new Point(-40, 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(third + new Point(-120, 30), RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(third + new Point(-120, 30), MouseButton.Left);
        post.Tick(2);
        var expected = picker.Results.Where(r => results.SelectedItems.Contains(r)).Select(r => r.Id).ToArray();
        IdsOf(view.RowDrag.LastData).Should().Equal(expected, "les lignes choisies partent ensemble, dans l'ordre de la liste");

        Drop(post, On(post, Container(post, prog, line), after: true), view.RowDrag.LastData!);
        WaitUntil(post, () => prog.Log.Entries.Count == count + expected.Length, "les titres glisses entrent");
        ProgrammingTests.Settle(post, 2);
        prog.Log.Entries.Where(e => e.Position > line.Position && e.Position <= line.Position + expected.Length).Select(e => e.Dto.MediaItemId)
            .Should().Equal(expected.Cast<long?>(), "dans l'ordre de la fenetre, juste apres la ligne visee");
    }

    [AvaloniaFact]
    public async Task The_media_side_panel_is_a_drag_source_too()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post);
        var line = MusicLine(prog);
        prog.Log.SelectedEntry = line;
        Press(post, Key.M, RawInputModifiers.Control);
        post.Wait(prog.LogPage.EnsureMediaAsync());
        ProgrammingTests.Settle(post);
        var media = prog.LogPage.Media!;
        var list = Named<ListBox>(post.Window, "MediaList");
        var rows = media.Items.Where(r => !r.IsMissing && !r.IsDisabled).Take(2).ToList();
        list.SelectedItems!.Clear();
        list.SelectedItems.Add(rows[1]);
        list.SelectedItems.Add(rows[0]);
        post.Tick(2);
        media.SelectedRows.Select(r => r.Id).Should().Equal(rows.Select(r => r.Id), "la selection du volet passe au navigateur, dans l'ordre de la liste");
        list.ScrollIntoView(rows[0]);
        post.Tick(2);
        var at = Center(post, list.ContainerFromItem(rows[0])!);
        post.Window.MouseMove(at);
        post.Window.MouseDown(at, MouseButton.Left);
        post.Window.MouseMove(at + new Point(-60, 10), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(at + new Point(-200, 20), RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(at + new Point(-200, 20), MouseButton.Left);
        post.Tick(2);
        var data = Page(post).MediaDrag.LastData;
        IdsOf(data).Should().Equal(rows.Select(r => r.Id).ToArray());

        int count = prog.Log.Entries.Count;
        Drop(post, On(post, Container(post, prog, line), after: true), data!);
        WaitUntil(post, () => prog.Log.Entries.Count == count + 2, "les deux titres du volet entrent");
        ProgrammingTests.Settle(post, 2);
        prog.Log.Entries.Where(e => e.Position > line.Position && e.Position <= line.Position + 2).Select(e => e.Dto.MediaItemId)
            .Should().Equal(rows.Select(r => (long?)r.Id));
    }

    [AvaloniaFact]
    public void Insert_is_in_the_keys_of_the_log()
        => ShortcutCatalog.UsesIn(ShortcutScope.Log).Should().Contain(u => u.Gesture == "Insert" && u.Action.StartsWith("Ajouter des éléments"));

    // ================================================================== captures

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Shots(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        string size = $"{width}x{height}";
        var prog = ProgrammingTests.Open(post);
        var line = MusicLine(prog);
        prog.Log.SelectedEntry = line;
        var picker = OpenWithInsert(post, prog);
        Press(post, Key.Down);
        post.Shot($"log-ajouter-{size}", ShotsDir);
        picker.CategoryPicker.ToggleCommand.Execute(null);
        ProgrammingTests.Settle(post, 2);
        post.Shot($"log-ajouter-categorie-{size}", ShotsDir);
        picker.CategoryPicker.Close();
        ProgrammingTests.Settle(post, 2);

        var results = Named<ListBox>(post.Window, "PickerResults");
        results.SelectedItems!.Add(picker.Results[3]);
        post.Tick(2);
        var title = (await Music(post, 1))[0];
        DragOver(post, On(post, Container(post, prog, MusicLine(prog, 1)), after: true), Rows(title.Id));
        post.Shot($"log-glisser-{size}", ShotsDir);

        var next = prog.Log.Hours[prog.Log.Hours.IndexOf(prog.Log.SelectedHour!) + 1];
        next.IsExpanded = true;
        ProgrammingTests.Settle(post, 2);
        DragOver(post, On(post, Container(post, prog, next.Lines.First(e => !e.IsInScreen)), after: true), Rows(title.Id));
        post.Shot($"log-depot-refuse-{size}", ShotsDir);
#pragma warning disable CS0618
        post.Window.DragDrop(default, RawDragEventType.DragLeave, Rows(title.Id), Allowed, RawInputModifiers.None);
#pragma warning restore CS0618

        Press(post, Key.Escape);
        Press(post, Key.M, RawInputModifiers.Control);
        post.Wait(prog.LogPage.EnsureMediaAsync());
        ProgrammingTests.Settle(post);
        post.Shot($"log-volet-{size}", ShotsDir);
    }
}
