using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.Input.Raw;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Automation.Cartwall;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// L'ecran Cartoucheur : remplir une case par le geste reel (systeme d'entree, depot reel), en demonstration et contre un radio-server d'essai (<see cref="LiveServer"/>), remplacer, retirer,
/// refus ecrits, contenu relu apres un redemarrage, touches depuis l'Antenne et depuis le Cartoucheur, meme detache.
/// </summary>
public sealed class CartwallFillTests
{
    private const DragDropEffects Allowed = DragDropEffects.Copy | DragDropEffects.Move;

    private static Button CellButton(Visual root, string pane, int index)
        => root.GetVisualDescendants().OfType<CartwallPaneView>().First(p => p.Name == pane).GetVisualDescendants().OfType<Button>()
            .First(b => b.Classes.Contains("cart") && b.DataContext is CartCellViewModel c && c.Index == index);

    private static CartCellViewModel Cell(Button button) => (CartCellViewModel)button.DataContext!;

    private static Point Center(Window window, Visual visual) => visual.TranslatePoint(new Point(visual.Bounds.Width / 2, visual.Bounds.Height / 2), window)!.Value;

    private static T Named<T>(Visual root, string name) where T : Control => root.GetVisualDescendants().OfType<T>().First(c => c.Name == name);

#pragma warning disable CS0618 // DataObject : API de glisser-deposer d'Avalonia 11
    private static IDataObject Rows(params long[] ids)
    {
        var data = new DataObject();
        data.Set(MediaLibraryScreenView.MediaRowsFormat, string.Join(",", ids));
        return data;
    }

    private static void DropOn(Window window, Point at, IDataObject data)
    {
        window.DragDrop(at, RawDragEventType.DragEnter, data, Allowed, RawInputModifiers.None);
        window.DragDrop(at, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.None);
        window.DragDrop(at, RawDragEventType.Drop, data, Allowed, RawInputModifiers.None);
    }
#pragma warning restore CS0618

    private static void Click(Window window, Point at, MouseButton button = MouseButton.Left)
    {
        window.MouseMove(at);
        window.MouseDown(at, button);
        window.MouseUp(at, button);
    }

    private static void Press(Window window, Key key, RawInputModifiers modifiers = RawInputModifiers.None)
    {
        var physical = key switch { Key.Down => PhysicalKey.ArrowDown, Key.Enter => PhysicalKey.Enter, Key.Space => PhysicalKey.Space, _ => Enum.Parse<PhysicalKey>(key.ToString()) };
        window.KeyPress(key, modifiers, physical, null);
    }

    private static async Task<DemoPost> OpenCartwall(double width = 1600, double height = 900, UserRole? role = null, string? dir = null)
    {
        var post = new DemoPost(width, height, role, dir);
        post.Shell.Navigate("cartoucheur");
        post.Tick(5);
        await Task.Yield();
        return post;
    }

    private static string SavedLayout(DemoPost post) => File.ReadAllText(Path.Combine(post.DataDir, "demo", "cartwall-1.json"));

    private static IEnumerable<string> ToastsOf(ToastService toasts) => toasts.Items.Select(t => t.Message);

    // ------------------------------------------------------------------ demonstration

    [AvaloniaFact]
    public async Task Demo_a_click_on_an_empty_cell_searches_places_and_the_content_stays_after_a_restart()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", "carts-" + Guid.NewGuid().ToString("N"));
        var post = await OpenCartwall(dir: dir);
        await using (post)
        {
            var button = CellButton(post.Window, "CartLeft", 11);
            var cell = Cell(button);
            cell.HasContent.Should().BeFalse("la case 12 de la demonstration est vide");
            cell.ShowsAddHint.Should().BeTrue("un + dit qu'elle se remplit");
            cell.TipText.Should().Contain("cliquez");

            Click(post.Window, Center(post.Window, button));
            post.Tick(5);
            var picker = post.Main.Cartwall.Picker;
            picker.Should().NotBeNull("le clic sur une case vide ouvre la recherche");
            Named<Grid>(post.Window, "PickerOverlay").IsEffectivelyVisible.Should().BeTrue();
            picker!.Title.Should().Contain("case 12");
            post.Wait(picker.SearchTask);
            post.Tick(3);
            picker.Results.Should().NotBeEmpty();
            int all = picker.Results.Count;

            // La frappe va au champ, le serveur (ici la demonstration) cherche, ↓ choisit, Entrée place.
            Named<TextBox>(post.Window, "SearchBox").IsFocused.Should().BeTrue("la frappe va tout de suite a la recherche");
            picker.SearchDelayMs = 0;
            post.Window.KeyTextInput("a");
            post.Tick(2);
            picker.Query.Should().Be("a");
            post.Wait(picker.SearchTask);
            post.Tick(2);
            picker.Results.Count.Should().BeLessThanOrEqualTo(all);
            Press(post.Window, Key.Down);
            post.Tick(2);
            picker.Selected.Should().BeSameAs(picker.Results[Math.Min(1, picker.Results.Count - 1)], "↓ change la ligne choisie, le focus reste au champ");
            string headline = picker.Selected!.Headline;
            Press(post.Window, Key.Enter);
            for (int i = 0; i < 100 && post.Main.Cartwall.Picker is not null; i++) { post.Tick(); await Task.Delay(5); }
            post.Main.Cartwall.Picker.Should().BeNull("le son est place, le choix se referme");
            post.Tick(5);

            cell.HasContent.Should().BeTrue();
            cell.ShowsAddHint.Should().BeFalse();
            headline.Should().Contain(cell.Label);
            ToastsOf(post.Toasts).Should().Contain(m => m.Contains(cell.Label) && m.Contains("placé"));
            SavedLayout(post).Should().Contain(cell.Label.Replace("'", "\\u0027"), "enregistre tout de suite, sans bouton Enregistrer");
        }

        // Le poste redemarre : meme dossier, nouvelle session.
        var again = await OpenCartwall(dir: dir);
        await using (again)
        {
            var cell = Cell(CellButton(again.Window, "CartLeft", 11));
            cell.HasContent.Should().BeTrue("le contenu reste apres un redemarrage");
            again.Tick(10);
            cell.IsError.Should().BeFalse();
        }
    }

    [AvaloniaFact]
    public async Task Demo_a_row_dropped_on_an_empty_cell_fills_it_and_several_rows_fill_the_next_empty_cells()
    {
        await using var post = await OpenCartwall();
        var page = await post.Session.Media.PageAsync(new MediaQueryDto(Take: 5));
        var right = post.Main.Cartwall.Right.SelectedPage!;
        right.Cells.Count(c => c.HasContent).Should().Be(5);

        var target = CellButton(post.Window, "CartRight", 5);
        DropOn(post.Window, Center(post.Window, target), Rows(page.Items[0].Id));
        post.Tick(30);
        for (int i = 0; i < 100 && !Cell(target).HasContent; i++) { post.Tick(); await Task.Delay(5); }
        Cell(target).HasContent.Should().BeTrue("un element depose sur une case vide la remplit");
        Cell(target).Label.Should().Be(page.Items[0].Title);
        Cell(target).TipText.Should().Contain("clic droit");

        // Plusieurs lignes : la case visee, puis les cases vides suivantes, sur la meme page.
        var third = CellButton(post.Window, "CartRight", 9);
        DropOn(post.Window, Center(post.Window, third), Rows(page.Items[1].Id, page.Items[2].Id, page.Items[3].Id, page.Items[4].Id));
        for (int i = 0; i < 200 && !right.Cells[11].HasContent; i++) { post.Tick(); await Task.Delay(5); }
        post.Tick(5);
        right.Cells[9].Label.Should().Be(page.Items[1].Title);
        right.Cells[10].Label.Should().Be(page.Items[2].Title);
        right.Cells[11].Label.Should().Be(page.Items[3].Title);
        ToastsOf(post.Toasts).Should().Contain(m => m.Contains("3 sons placés sur 4"), "plus de case vide : ecrit");
    }

    [AvaloniaFact]
    public async Task Demo_the_rail_opens_the_cartwall_during_a_drag_from_the_library()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("mediatheque");
        post.Wait(post.Shell.Library.EnsureLoadedAsync());
        post.Tick(5);
        var row = post.Shell.Library.Browser.Items.First(r => !r.IsMissing);

        var rail = post.Window.GetVisualDescendants().OfType<Button>().First(b => b.Classes.Contains("rail") && Equals(b.Tag, "cartoucheur"));
        var data = Rows(row.Id);
        var over = Center(post.Window, rail);
#pragma warning disable CS0618
        post.Window.DragDrop(over, RawDragEventType.DragEnter, data, Allowed, RawInputModifiers.None);
        post.Window.DragDrop(over, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.None);
        await Task.Delay(650);
        post.Window.DragDrop(over, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.None);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<CartwallScreenViewModel>("le survol du rail ouvre le Cartoucheur, le glisser continue");

        var button = CellButton(post.Window, "CartLeft", 11);
        var at = Center(post.Window, button);
        post.Window.DragDrop(at, RawDragEventType.DragOver, data, Allowed, RawInputModifiers.None);
        button.Classes.Should().Contain("dropover", "la case visee se marque");
        post.Tick(2);
        post.Shot("cartoucheur-depot-1600x900", AntenneRowsMeasure.Dir);
        post.Window.DragDrop(at, RawDragEventType.Drop, data, Allowed, RawInputModifiers.None);
#pragma warning restore CS0618
        for (int i = 0; i < 100 && !Cell(button).HasContent; i++) { post.Tick(); await Task.Delay(5); }
        Cell(button).HasContent.Should().BeTrue();
        button.Classes.Should().NotContain("dropover");
    }

    [AvaloniaFact]
    public async Task Demo_the_right_click_replaces_and_removes_with_a_confirmation_and_a_drop_on_a_full_cell_asks()
    {
        await using var post = await OpenCartwall();
        var button = CellButton(post.Window, "CartLeft", 2);
        var cell = Cell(button);
        string before = cell.Label;

        Click(post.Window, Center(post.Window, button), MouseButton.Right);
        post.Tick(3);
        button.ContextMenu!.IsOpen.Should().BeTrue("le clic droit propose remplacer et retirer");
        cell.ChooseLabel.Should().Be("Remplacer le son…");
        button.ContextMenu.Items.OfType<MenuItem>().Single(m => m.Name == "RemoveItem").IsVisible.Should().BeTrue();
        button.ContextMenu.Close();
        post.Main.Cartwall.Picker.Should().BeNull("le clic droit ne joue rien et n'ouvre rien tout seul");

        // Remplacer par le choix : le geste est explicite, pas de confirmation.
        cell.ChooseCommand.Execute(null);
        var picker = post.Main.Cartwall.Picker!;
        picker.Title.Should().Contain("Remplacer").And.Contain(before);
        post.Wait(picker.SearchTask);
        var other = picker.Results.First(r => !r.Headline.Contains(before));
        picker.Selected = other;
        await picker.ConfirmCommand.ExecuteAsync(null);
        post.Tick(5);
        cell.Label.Should().NotBe(before);
        string replaced = cell.Label;

        // Deposer sur une case pleine : confirme, ce qui y etait est perdu.
        var page = await post.Session.Media.PageAsync(new MediaQueryDto(Take: 5));
        long id = page.Items.First(i => i.Title != replaced).Id;
        DropOn(post.Window, Center(post.Window, button), Rows(id));
        post.Tick(3);
        post.Dialogs.Current.Should().NotBeNull();
        post.Dialogs.Current!.CancelCommand.Execute(null);
        post.Tick(5);
        cell.Label.Should().Be(replaced, "Annuler : rien ne change");

        // Retirer : confirme, puis la case est vide, retire aussi du fichier.
        var removal = cell.RemoveCommand.ExecuteAsync(null);
        post.Tick(3);
        post.Dialogs.Current!.Verb.Should().Be("Retirer");
        post.Dialogs.Current.ConfirmCommand.Execute(null);
        post.Wait(removal);
        post.Tick(5);
        cell.HasContent.Should().BeFalse();
        cell.ShowsAddHint.Should().BeTrue();
        CartwallLayout.FromJson(SavedLayout(post)).Pages[0].Cell(2).HasContent.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Demo_a_refused_gesture_is_said_a_cart_on_air_and_a_read_only_account()
    {
        await using var post = await OpenCartwall();
        var button = CellButton(post.Window, "CartLeft", 0);
        var cell = Cell(button);
        string label = cell.Label;
        Press(post.Window, Key.F1);
        post.Tick(3);
        cell.IsPlaying.Should().BeTrue();

        cell.ChooseCommand.Execute(null);
        post.Tick(3);
        post.Main.Cartwall.Picker.Should().BeNull();
        ToastsOf(post.Toasts).Should().Contain(m => m.Contains(label) && m.Contains("à l'antenne"));
        post.Toasts.Items.Clear();
        var page = await post.Session.Media.PageAsync(new MediaQueryDto(Take: 2));
        DropOn(post.Window, Center(post.Window, button), Rows(page.Items[0].Id));
        post.Tick(3);
        ToastsOf(post.Toasts).Should().Contain(m => m.Contains("à l'antenne"), "un depot refuse le dit, le curseur seul ne dirait pas pourquoi");
        cell.Label.Should().Be(label);
        post.Main.Cartwall.StopAllCommand.Execute(null);

        // Depot d'autre chose qu'un element jouable.
        post.Toasts.Items.Clear();
#pragma warning disable CS0618
        var missing = new DataObject();
        missing.Set(MediaLibraryScreenView.MoveRowsFormat, "1");
        DropOn(post.Window, Center(post.Window, CellButton(post.Window, "CartLeft", 11)), missing);
#pragma warning restore CS0618
        post.Tick(3);
        ToastsOf(post.Toasts).Should().Contain(m => m.Contains("manquant"));
    }

    [AvaloniaFact]
    public async Task Demo_a_read_only_account_is_told_and_cannot_fill()
    {
        await using var post = await OpenCartwall(role: UserRole.Observer);
        post.Toasts.Items.Clear();
        var button = CellButton(post.Window, "CartLeft", 11);
        Cell(button).ShowsAddHint.Should().BeFalse("rien ne promet un remplissage impossible");
        Click(post.Window, Center(post.Window, button));
        post.Tick(3);
        post.Main.Cartwall.Picker.Should().BeNull();
        ToastsOf(post.Toasts).Should().Contain(m => m.Contains("lecture seule"));
    }

    [AvaloniaFact]
    public async Task Demo_a_full_cell_plays_on_click_solo_mix_is_saved_and_a_file_from_the_system_is_explained()
    {
        await using var post = await OpenCartwall();
        var button = CellButton(post.Window, "CartLeft", 3);
        Click(post.Window, Center(post.Window, button));
        post.Tick(3);
        Cell(button).IsPlaying.Should().BeTrue("une case pleine joue au clic");
        post.Main.Cartwall.PlayingSummary.Should().Contain(Cell(button).Label);
        post.Main.Cartwall.StopAllCommand.Execute(null);

        post.Main.Cartwall.SetMixCommand.Execute(null);
        post.Tick(3);
        for (int i = 0; i < 100 && post.Main.Cartwall.IsDirty; i++) { post.Tick(); await Task.Delay(5); }
        CartwallLayout.FromJson(SavedLayout(post)).Mode.Should().Be(CartwallMode.Mix, "SOLO / MIX reste apres un redemarrage");
        post.Main.Cartwall.SetSoloCommand.Execute(null);
        for (int i = 0; i < 100 && post.Main.Cartwall.IsDirty; i++) { post.Tick(); await Task.Delay(5); }

        // Un fichier du systeme deposé sur une case : le bandeau dit quoi faire, le cart joue un element de la mediatheque.
        post.Toasts.Items.Clear();
#pragma warning disable CS0618
        var file = new DataObject();
        file.Set(DataFormats.Files, Array.Empty<Avalonia.Platform.Storage.IStorageItem>());
        DropOn(post.Window, Center(post.Window, CellButton(post.Window, "CartLeft", 11)), file);
#pragma warning restore CS0618
        post.Tick(3);
        post.Toasts.Items.Should().Contain(t => t.Message.Contains("médiathèque") && t.HasDetail);
    }

    // ------------------------------------------------------------------ touches

    [AvaloniaFact]
    public async Task Keys_play_from_the_antenna_without_the_cartwall_on_screen_and_say_when_a_cell_is_empty()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>();
        post.Window.GetVisualDescendants().OfType<CartwallPaneView>().Should().BeEmpty("le cartoucheur n'est plus sur l'Antenne");
        var cart = post.Main.Cartwall;
        Press(post.Window, Key.F2);
        post.Tick(3);
        cart.Left.SelectedPage!.Cells[1].IsPlaying.Should().BeTrue("F2 joue le volet de gauche, le cartoucheur n'a pas a etre affiche");
        cart.HasPlaying.Should().BeTrue();
        var pill = post.Find<Button>("CartsPlaying")!;
        pill.IsEffectivelyVisible.Should().BeTrue("un cart qui joue s'ecrit, sur tous les ecrans");
        pill.Command.Should().BeSameAs(cart.StopAllCommand);

        Press(post.Window, Key.F2);
        post.Tick(2);
        cart.StopAllCommand.Execute(null);
        for (int i = 0; i < 100 && cart.HasPlaying; i++) { post.Tick(); await Task.Delay(5); }

        cart.SetMixCommand.Execute(null);
        Press(post.Window, Key.F1, RawInputModifiers.Shift);
        post.Tick(3);
        cart.Right.SelectedPage!.Cells[0].IsPlaying.Should().BeTrue("Maj+F1 joue le volet de droite");
        cart.StopAllCommand.Execute(null);
        cart.SetSoloCommand.Execute(null);

        // Une case vide : un bandeau, pas un silence.
        post.Toasts.Items.Clear();
        Press(post.Window, Key.F9, RawInputModifiers.Shift);
        post.Tick(3);
        ToastsOf(post.Toasts).Should().Contain(m => m.Contains("vide"));
    }

    [AvaloniaFact]
    public async Task Keys_play_from_the_cartwall_screen_and_space_never_plays_next_there()
    {
        await using var post = await OpenCartwall();
        var cart = post.Main.Cartwall;
        post.Main.SetModeCommand.Execute(PlayoutMode.Assist);
        post.Tick(2);
        var current = post.Main.Current;
        Press(post.Window, Key.Space);
        post.Tick(3);
        post.Main.Current.Should().BeSameAs(current, "Espace ne lance jamais PLAY NEXT depuis le cartoucheur");

        Press(post.Window, Key.F3);
        post.Tick(3);
        cart.Left.SelectedPage!.Cells[2].IsPlaying.Should().BeTrue("F3 joue ici aussi");
        cart.StopAllCommand.Execute(null);
    }

    [AvaloniaFact]
    public async Task The_cartwall_detaches_to_the_second_screen_and_its_window_plays_on_keys()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("cartoucheur");
        post.Tick(3);
        post.Shell.CanDetachCurrent.Should().BeTrue("le bouton Détacher vaut pour cet ecran");
        post.Shell.DetachCurrentCommand.Execute(null);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>();
        var window = post.Window.Detached.Windows.Should().ContainSingle().Subject;
        window.GetVisualDescendants().OfType<CartwallScreenView>().Should().ContainSingle();
        post.Window.GetVisualDescendants().OfType<CartwallScreenView>().Should().BeEmpty();

        var cart = post.Main.Cartwall;
        Press(window, Key.F4);
        post.Tick(3);
        cart.Left.SelectedPage!.Cells[3].IsPlaying.Should().BeTrue("F4 dans la fenetre detachee");
        cart.StopAllCommand.Execute(null);

        // Remplir depuis la fenetre detachee : le depot vient directement de la mediatheque de la fenetre principale.
        var page = await post.Session.Media.PageAsync(new MediaQueryDto(Take: 3));
        var button = CellButton(window, "CartLeft", 11);
        DropOn(window, Center(window, button), Rows(page.Items[0].Id));
        for (int i = 0; i < 100 && !Cell(button).HasContent; i++) { post.Tick(); await Task.Delay(5); }
        Cell(button).HasContent.Should().BeTrue();

        // Le rail amene sa fenetre devant ; le survol pendant un glisser ne change pas la fenetre principale.
        post.Shell.Navigate("cartoucheur");
        post.Tick(2);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>();
        post.Shell.BringBack(post.Shell.Cartwall);
        post.Tick(3);
        post.Shell.CurrentScreen.Should().BeOfType<CartwallScreenViewModel>();
    }

    // ------------------------------------------------------------------ captures

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    [InlineData(1920, 1080)]
    [InlineData(2560, 1440)]
    public async Task The_cartwall_screen_fills_its_place_at_each_size(double width, double height)
    {
        await using var post = await OpenCartwall(width, height);
        post.Tick(10);
        var left = post.Window.GetVisualDescendants().OfType<CartwallPaneView>().First(p => p.Name == "CartLeft");
        var right = post.Window.GetVisualDescendants().OfType<CartwallPaneView>().First(p => p.Name == "CartRight");
        left.IsEffectivelyVisible.Should().BeTrue();
        right.IsEffectivelyVisible.Should().BeTrue();
        var view = post.Window.GetVisualDescendants().OfType<CartwallScreenView>().Single();
        left.Bounds.Height.Should().BeGreaterThan(view.Bounds.Height * 0.9, "pleine hauteur");
        var firstCell = CellButton(post.Window, "CartLeft", 0);
        firstCell.Bounds.Height.Should().BeGreaterThan(height / 6.5, "des cases grandes, faciles a viser");
        foreach (var label in left.GetVisualDescendants().OfType<FitTextBlock>().Where(t => !string.IsNullOrEmpty(t.Text) && t.IsEffectivelyVisible))
            label.Fits.Should().BeTrue($"« {label.Text} » en {width} × {height}");
        new FileInfo(post.Shot($"cartoucheur-{width}x{height}", AntenneRowsMeasure.Dir)).Length.Should().BeGreaterThan(20_000);

        Click(post.Window, Center(post.Window, CellButton(post.Window, "CartLeft", 11)));
        post.Tick(5);
        post.Wait(post.Main.Cartwall.Picker!.SearchTask);
        post.Tick(5);
        var card = Named<Border>(post.Window, "Card");
        var top = card.TranslatePoint(default, post.Window)!.Value;
        top.Y.Should().BeGreaterThanOrEqualTo(0);
        (top.Y + card.Bounds.Height).Should().BeLessThanOrEqualTo(height, "le choix d'un son tient dans la fenetre");
        new FileInfo(post.Shot($"cartoucheur-choix-{width}x{height}", AntenneRowsMeasure.Dir)).Length.Should().BeGreaterThan(20_000);
    }

    // ------------------------------------------------------------------ poste relie a un serveur d'essai

    /// <summary>
    /// Le chemin relie, contre un radio-server lance a part (ignore sans RADIO_LIVE_SERVER) : station en AUTO, des milliers d'elements, disposition neuve du serveur. Geste reel,
    /// relecture au serveur et apres un redemarrage du poste, compte animateur et compte observateur.
    /// </summary>
    [AvaloniaFact]
    public async Task Live_the_host_fills_replaces_removes_and_the_content_comes_back_from_the_server()
    {
        if (LiveServer.Url is null) return;
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", "live-" + Guid.NewGuid().ToString("N"));
        using var reader = new ApiClient(new Uri(LiveServer.Url), TimeSpan.FromSeconds(30));
        await reader.LoginAsync(LiveServer.Host, LiveServer.HostPassword, "essai-relecture");
        async Task<CartwallLayout> OnServer() => CartwallLayout.FromJson(await reader.GetStringAsync($"/api/stations/{LiveServer.Station}/cartwall"));
        // Une station neuve : ce que lit un poste qui n'a jamais enregistre, sans les restes d'un essai precedent.
        await reader.PutRawAsync($"/api/stations/{LiveServer.Station}/cartwall", CartwallLayout.Default().ToJson(), "application/json");

        string applause, pageId;
        var post = await LivePost.OpenAsync(LiveServer.Host, LiveServer.HostPassword, dir);
        await using (post)
        {
            post.Shell.Navigate("cartoucheur");
            post.Tick(5);
            post.Main.Cartwall.DirectEditing.Should().BeTrue();
            post.Main.Cartwall.CanPrepare.Should().BeTrue();
            post.WaitUntil(() => post.Main.Mode == PlayoutMode.Auto, "la station d'essai tourne en AUTO");
            post.Main.IsTransportLocked.Should().BeTrue();

            // Au clic : la recherche passe par le serveur, sur plusieurs milliers d'elements.
            var button = CellButton(post.Window, "CartLeft", 2);
            var cell = Cell(button);
            cell.HasContent.Should().BeFalse();
            Click(post.Window, Center(post.Window, button));
            post.Tick(3);
            var picker = post.Main.Cartwall.Picker!;
            picker.Should().NotBeNull("la case vide ouvre la recherche, station en AUTO comprise");
            post.WaitUntil(() => picker.Results.Count > 0, "les premieres lignes de la mediatheque");
            picker.Status.Should().Contain("premiers sur").And.Contain("3", "plusieurs milliers d'elements : une page arrive, le total est dit");
            picker.Results.Count.Should().Be(CartPickerViewModel.PageSize);
            post.Shot("live-cartoucheur-choix-1600x900", AntenneRowsMeasure.Dir);
            picker.SearchDelayMs = 0;
            picker.Query = "Applaudissements";
            post.WaitUntil(() => picker.Results.Count == 1, "la recherche du serveur");
            picker.Status.Should().Be("1 élément");
            Press(post.Window, Key.Enter);
            post.WaitUntil(() => post.Main.Cartwall.Picker is null && cell.HasContent, "le son est place et enregistre");
            applause = cell.Label;
            applause.Should().Be("Applaudissements");
            post.WaitUntil(() => cell.IsReady, "le fichier est pret a partir");
            post.WaitUntil(() => post.Toasts.Items.Any(t => t.Message.Contains("placé")), "le bandeau du geste");

            var saved = await OnServer();
            pageId = post.Main.Cartwall.Left.SelectedPage!.Id;
            saved.Pages.Single(p => p.Id == pageId).Cell(2).MediaItemId.Should().NotBeNull("c'est le serveur qui garde le contenu");
            saved.Pages.Single(p => p.Id == pageId).Cell(2).Label.Should().Be(applause);

            // Par le depot reel, sur l'autre volet.
            var other = await post.Session.Media.PageAsync(new MediaQueryDto(Text: "Top horaire", Take: 2));
            var target = CellButton(post.Window, "CartRight", 0);
            DropOn(post.Window, Center(post.Window, target), Rows(other.Items[0].Id));
            post.WaitUntil(() => Cell(target).HasContent, "le depot remplit la case");
            string rightId = post.Main.Cartwall.Right.SelectedPage!.Id;
            post.WaitUntil(() => !post.Main.Cartwall.IsDirty, "le depot est enregistre");
            (await OnServer()).Pages.Single(p => p.Id == rightId).Cell(0).HasContent.Should().BeTrue("le depot arrive au serveur");

            // Jouer reste possible en AUTO, le cart joue sur ce poste ; il ne se remplace pas tant qu'il joue.
            Press(post.Window, Key.F3);
            post.WaitUntil(() => cell.IsPlaying, "F3 joue la case, en AUTO aussi");
            cell.ChooseCommand.Execute(null);
            post.Tick(2);
            post.Main.Cartwall.Picker.Should().BeNull();
            post.WaitUntil(() => post.Toasts.Items.Any(t => t.Message.Contains("à l'antenne")), "le refus est ecrit");
            post.Main.Cartwall.StopAllCommand.Execute(null);
            post.WaitUntil(() => !cell.IsPlaying, "le cart s'arrete");
            post.Shot("live-cartoucheur-1600x900", AntenneRowsMeasure.Dir);
        }

        // Le poste redemarre : meme dossier, relu au serveur.
        var again = await LivePost.OpenAsync(LiveServer.Host, LiveServer.HostPassword, dir);
        await using (again)
        {
            again.Shell.Navigate("cartoucheur");
            again.Tick(5);
            var cell = Cell(CellButton(again.Window, "CartLeft", 2));
            cell.Label.Should().Be(applause, "relu apres redemarrage du poste");
            again.WaitUntil(() => cell.IsReady, "le fichier est pret a partir apres un redemarrage");
            Cell(CellButton(again.Window, "CartRight", 0)).HasContent.Should().BeTrue();

            // Retirer : confirme, relu au serveur.
            var removal = cell.RemoveCommand.ExecuteAsync(null);
            again.Tick(3);
            again.Dialogs.Current!.ConfirmCommand.Execute(null);
            again.WaitUntil(() => removal.IsCompleted && cell.IsEmpty, "la case se vide");
            (await OnServer()).Pages.Single(p => p.Id == pageId).Cell(2).HasContent.Should().BeFalse();
        }

        // Un autre poste, sans cache ni fichier : le contenu vient du serveur.
        string other2 = dir + "-autre";
        var third = await LivePost.OpenAsync(LiveServer.Host, LiveServer.HostPassword, other2);
        await using (third)
        {
            third.Shell.Navigate("cartoucheur");
            third.Tick(5);
            Cell(CellButton(third.Window, "CartRight", 0)).HasContent.Should().BeTrue("la meme disposition pour tous les postes");
        }
    }

    [AvaloniaFact]
    public async Task Live_an_observer_is_told_and_a_server_refusal_leaves_the_cell_as_it_was()
    {
        if (LiveServer.Url is null) return;
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", "live-" + Guid.NewGuid().ToString("N"));
        var post = await LivePost.OpenAsync(LiveServer.Observer, LiveServer.ObserverPassword, dir);
        await using (post)
        {
            post.Shell.Navigate("cartoucheur");
            post.Tick(5);
            post.Main.Cartwall.CanPrepare.Should().BeFalse();
            var button = CellButton(post.Window, "CartLeft", 7);
            var cell = Cell(button);
            cell.ShowsAddHint.Should().BeFalse();
            Click(post.Window, Center(post.Window, button));
            post.WaitUntil(() => post.Toasts.Items.Any(t => t.Message.Contains("lecture seule")), "le refus du poste est ecrit");
            post.Main.Cartwall.Picker.Should().BeNull();

            // Un poste qui se croirait autorise : c'est le serveur qui refuse, la case ne bouge pas, le cache non plus.
            post.Main.Cartwall.CanPrepare = true;
            var page = await post.Session.Media.PageAsync(new MediaQueryDto(Text: "Rire public", Take: 2));
            string? refusal = await post.Main.Cartwall.PlaceMediaAsync(cell, page.Items[0].Id);
            refusal.Should().Contain("Le serveur refuse");
            post.Tick(5);
            cell.HasContent.Should().BeFalse("la case n'a pas change");
            File.ReadAllText(Path.Combine(dir, "cartwall-" + post.Session.StationId + ".json")).Should().NotContain("Rire public", "le cache du poste non plus");
            post.Main.Cartwall.CanPrepare = false;

            // Le fichier d'un element se lit avec tous les comptes : un poste observateur joue et pre-ecoute ce qui existe.
            string local = Path.Combine(dir, "essai-telechargement.wav");
            await post.Session.Media.DetailAsync(page.Items[0].Id);
            using var api = new ApiClient(new Uri(LiveServer.Url), TimeSpan.FromSeconds(30));
            await api.LoginAsync(LiveServer.Host, LiveServer.HostPassword, "essai-telechargement");
            await api.DownloadMediaAsync(page.Items[0].Id, local);
            new FileInfo(local).Length.Should().BeGreaterThan(1000, "un poste sur une autre machine telecharge le fichier du cart");
        }
    }
}
