using Avalonia;
using Avalonia.Controls;
using Avalonia.Controls.Documents;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Automation.Cartwall;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Presentation.Shell;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Ecran Antenne « moins dense » (complement 2026-11), rendu headless en 1280 × 720, 1600 × 900 et 2560 × 1440 : deux cartwalls en haut a la
/// place des blocs « reste a l'antenne » et « suivant » (page 1 a gauche, page 2 a droite), plus de colonne cartwall a droite ; le deck a
/// l'antenne en haut des decks, seule grande heure de l'ecran, avec fin et progression ; l'autre deck avec depart, duree et intro ; aucun
/// libelle de cart coupe ; lignes de playlist plus hautes, colonne FIN repliee en 1280. Touches des deux cartwalls, station d'une seule page.
/// </summary>
public sealed class AntenneScreenTests
{
    private static Rect BoundsIn(Visual v, Visual root) => v.TranslatePoint(new Point(0, 0), root) is { } p ? new Rect(p, v.Bounds.Size) : default;

    private static void ShouldFitIn(Visual inner, Visual outer, Visual root, string what)
    {
        var a = BoundsIn(inner, root);
        var b = BoundsIn(outer, root);
        (a.X >= b.X - 0.5 && a.Y >= b.Y - 0.5 && a.Right <= b.Right + 0.5 && a.Bottom <= b.Bottom + 0.5).Should().BeTrue($"{what} : {a} doit tenir dans {b}");
    }

    private static IEnumerable<T> Shown<T>(Visual root) where T : Control
        => root.GetVisualDescendants().OfType<T>().Where(c => c.IsEffectivelyVisible && c.Bounds.Width > 0 && c.Bounds.Height > 0);

    private static string TextOf(TextBlock t) => t.Inlines is { Count: > 0 } inlines ? string.Concat(inlines.OfType<Run>().Select(r => r.Text)) : t.Text ?? "";

    private static List<string> Texts(Visual root) => Shown<TextBlock>(root).Select(TextOf).ToList();

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    [InlineData(2560, 1440)]
    public async Task The_playlist_takes_the_height_and_the_deck_on_air_stays_the_main_reference_without_cutting(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(25);
        var root = post.Window;

        // Le cartoucheur a son ecran : sa place revient a la playlist, sur toute la hauteur, a gauche des decks.
        root.GetVisualDescendants().OfType<CartwallPaneView>().Should().BeEmpty("le cartoucheur a son propre ecran");
        var decks = post.Find<Grid>("Decks")!;
        var playlist = post.Find<Border>("PlaylistPane")!;
        var view = post.Find<AntenneScreenView>("Root")!;
        BoundsIn(playlist, root).Right.Should().BeLessThan(BoundsIn(decks, root).X, "la playlist a gauche des decks");
        playlist.Bounds.Height.Should().BeGreaterThan(view.Bounds.Height - 40, "la playlist sur toute la hauteur");

        // Rien d'autre n'a disparu : heure fixe et alertes, dans la colonne des decks ; actions de la playlist en toutes lettres, separees du transport par les decks.
        var column = post.Find<DockPanel>("DeckColumn")!;
        var hardTime = root.GetVisualDescendants().OfType<Border>().Single(b => b.Classes.Contains("hardtime"));
        hardTime.IsEffectivelyVisible.Should().BeTrue();
        ShouldFitIn(hardTime, column, root, "heure fixe");
        Texts(hardTime).Should().Contain("PROCHAINE HEURE FIXE");
        var actions = post.Find<Grid>("AntenneActions")!;
        ShouldFitIn(actions, column, root, "actions");
        foreach (var b in Shown<Button>(actions)) { ShouldFitIn(Shown<TextBlock>(b).Single(), b, root, "libelle d'une action"); b.Bounds.Height.Should().BeGreaterThanOrEqualTo(40, "un grand bouton"); }
        var transport = root.GetVisualDescendants().OfType<Border>().Single(b => b.Classes.Contains("transport"));
        ShouldFitIn(transport, column, root, "barre d'antenne");
        (BoundsIn(transport, root).Y - BoundsIn(actions, root).Bottom).Should().BeGreaterThan(100, "aucun bouton d'action colle au transport");
        ShouldFitIn(post.Find<Button>("PlayNextButton")!, transport, root, "PLAY NEXT");
        BoundsIn(transport, root).Y.Should().BeGreaterThan(BoundsIn(decks, root).Bottom, "la barre d'antenne reste sous les decks");

        // Les deux blocs du haut ont disparu : une seule grande heure, dans le deck a l'antenne.
        Texts(root).Should().NotContain("RESTE À L'ANTENNE");
        Shown<BigTime>(root).Should().ContainSingle("une seule tres grande heure par ecran");
        var primary = post.Find<DeckCard>("PrimaryDeckCard")!;
        primary.DataContext.Should().BeSameAs(post.Shell.Antenne.OnAirDeck);
        var card = primary.GetVisualDescendants().OfType<Border>().First(b => b.Name == "Card");
        var hero = Shown<BigTime>(primary).Single();
        hero.FontSize.Should().BeGreaterThanOrEqualTo(54, "plus grand que l'ancien compteur du deck (30, 22 en 720)");
        ShouldFitIn(hero, card, root, "grand reste");
        var onAir = post.Shell.Antenne.OnAirDeck!;
        Texts(primary).Should().Contain(onAir.EndTimeText, "heure de fin").And.Contain(onAir.Title);
        var progress = Shown<ProgressBar>(primary).Single();
        ShouldFitIn(progress, card, root, "progression");

        // L'autre deck : depart prevu, duree, intro (ce que montrait le bloc SUIVANT).
        var secondary = post.Find<DeckCard>("SecondaryDeckCard")!;
        var next = post.Shell.Antenne.NextDeck!;
        secondary.DataContext.Should().BeSameAs(next);
        var nextTexts = Texts(secondary);
        nextTexts.Should().Contain(new[] { "DÉPART", next.StartText, "DURÉE", next.TimeText, "INTRO", next.IntroLengthText });
        nextTexts.Should().Contain(t => t.Contains(next.Title));
        var secondaryCard = secondary.GetVisualDescendants().OfType<Border>().First(b => b.Name == "Card");
        foreach (var t in Shown<TextBlock>(secondary)) ShouldFitIn(t, secondaryCard, root, $"« {TextOf(t)} » du deck suivant");

        new FileInfo(post.Shot($"antenne-{width}x{height}")).Length.Should().BeGreaterThan(20_000);

        // Playlist compacte : 28 px en 1280 × 720, 29 px en 1600 × 900, 35 px en 2560 × 1440 ; FIN repliee sous 1360 px de large.
        var row = Shown<Grid>(root).First(g => g.Classes.Contains("row"));
        row.Bounds.Height.Should().BeInRange(28, 36);
        row.Bounds.Height.Should().Be(AntenneMetrics.RowHeight(AntenneMetrics.Factor(post.Find<AntenneScreenView>("Root")!.Bounds.Width, post.Find<AntenneScreenView>("Root")!.Bounds.Height)));
        var end = root.GetVisualDescendants().OfType<TextBlock>().Single(t => t.Text == "FIN");
        end.IsEffectivelyVisible.Should().Be(width >= AntenneScreenView.CompactWidth);
    }

    [AvaloniaFact]
    public async Task Function_keys_play_the_left_cartwall_and_shift_function_keys_the_right_one()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("cartoucheur");
        post.Tick(10);
        var cart = post.Main.Cartwall;
        cart.SetMixCommand.Execute(null);
        try
        {
            post.Window.KeyPress(Key.F1, RawInputModifiers.Shift, PhysicalKey.F1, null);
            post.Window.KeyPress(Key.F2, RawInputModifiers.None, PhysicalKey.F2, null);
            post.Tick(2);
            cart.Right.SelectedPage!.Cells[0].IsPlaying.Should().BeTrue("Maj+F1 : premiere case du cartwall de droite");
            cart.Left.SelectedPage!.Cells[1].IsPlaying.Should().BeTrue("F2 : deuxieme case du cartwall de gauche");
            cart.Left.SelectedPage.Cells[0].IsPlaying.Should().BeFalse();
            cart.Right.SelectedPage.Cells[1].IsPlaying.Should().BeFalse();

            // Les touches sont ecrites sur les cases ; F10 et F12 restent FADE et STOP, aucune case ne les porte.
            Texts(post.Find<CartwallPaneView>("CartRight")!).Should().Contain(new[] { "Maj+F1", "Maj+F5" });
            var leftKeys = Texts(post.Find<CartwallPaneView>("CartLeft")!);
            leftKeys.Should().Contain(new[] { "F1", "F9", "F11" }).And.NotContain("F10").And.NotContain("F12");
            post.Shell.Palette.All.Should().Contain(c => c.Title == "Déclencher le cart 1 à droite" && c.Gesture == "Maj+F1");
        }
        finally
        {
            cart.StopAllCommand.Execute(null);
            cart.SetSoloCommand.Execute(null);
        }
    }

    [AvaloniaFact]
    public async Task Choosing_in_one_cartwall_the_page_of_the_other_swaps_them_on_screen()
    {
        await using var post = new DemoPost(1600, 900);
        post.Shell.Navigate("cartoucheur");
        post.Tick(10);
        var cart = post.Main.Cartwall;
        ListBox Tabs(string pane) => post.Find<CartwallPaneView>(pane)!.GetVisualDescendants().OfType<ListBox>().Single(l => l.Classes.Contains("pages"));
        var (first, second) = (cart.Pages[0], cart.Pages[1]);
        Tabs("CartLeft").SelectedItem.Should().BeSameAs(first);
        Tabs("CartRight").SelectedItem.Should().BeSameAs(second);

        Tabs("CartRight").SelectedItem = first;
        post.Tick(3);
        cart.Right.SelectedPage.Should().BeSameAs(first);
        cart.Left.SelectedPage.Should().BeSameAs(second, "la page de droite passe a gauche");
        Tabs("CartLeft").SelectedItem.Should().BeSameAs(second, "l'onglet de gauche suit l'echange");
        Texts(post.Find<CartwallPaneView>("CartLeft")!).Should().Contain(second.Cells.First(c => c.HasContent).Label);
        Texts(post.Find<CartwallPaneView>("CartRight")!).Should().Contain(first.Cells.First(c => c.HasContent).Label);
        Texts(post.Find<CartwallPaneView>("CartLeft")!).Should().Contain("F1", "les touches suivent les cartwalls, pas les pages");
        Texts(post.Find<CartwallPaneView>("CartRight")!).Should().Contain("Maj+F1");
    }

    [AvaloniaFact]
    public async Task A_station_with_a_single_page_shows_it_over_both_cartwall_places()
    {
        await using var post = new DemoPost(1600, 900);
        string path = Path.Combine(post.DataDir, "demo", "cartwall-1.json");
        var layout = CartwallLayout.FromJson(File.ReadAllText(path));
        layout.Pages.RemoveAt(1);
        File.WriteAllText(path, layout.ToJson());
        post.Shell.Navigate("cartoucheur");
        post.Wait(post.Main.Cartwall.LoadAsync());
        post.Tick(10);

        var cart = post.Main.Cartwall;
        cart.HasTwoPanes.Should().BeFalse();
        var left = post.Find<CartwallPaneView>("CartLeft")!;
        post.Find<CartwallPaneView>("CartRight")!.IsEffectivelyVisible.Should().BeFalse();
        Grid.GetColumnSpan(left).Should().Be(2, "la page prend la place des deux cartwalls");
        left.Bounds.Width.Should().BeGreaterThan(post.Find<CartwallScreenView>("Root")!.Bounds.Width - 40, "toute la largeur de l'ecran");
        Binding(post, "Shift+F1").Label.Should().Be("Cart 13", "une seule page : Maj+F1 a Maj+F12 jouent ses cases 13 a 24");
        Binding(post, "F1").Label.Should().Be("Cart 1");
        foreach (var label in Shown<FitTextBlock>(left).Where(t => !string.IsNullOrEmpty(t.Text))) label.Fits.Should().BeTrue(label.Text);
        new FileInfo(post.Shot("cartoucheur-une-page-1600x900")).Length.Should().BeGreaterThan(20_000);
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Written_actions_load_the_next_hour_and_clear_what_was_played_and_the_bar_keeps_what_acts_on_the_line(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(25);
        var root = post.Window;
        Button ButtonWith(string text) => Shown<Button>(root).Single(b => b.GetVisualDescendants().OfType<TextBlock>().Any(t => TextOf(t) == text));
        var next = ButtonWith("Heure suivante");
        var clear = ButtonWith("Retirer joués");
        ButtonWith("Recycler").Command.Should().BeSameAs(post.Main.RecycleSelectedCommand);
        next.Command.Should().BeSameAs(post.Main.LoadNextHourCommand);
        clear.Command.Should().BeSameAs(post.Main.ClearPlayedCommand);
        // Dans la colonne des decks, sans debordement ; la barre de la playlist garde ce qui vaut pour la ligne choisie, et la pastille de volume.
        var column = post.Find<DockPanel>("DeckColumn")!;
        ShouldFitIn(next, column, root, "Heure suivante");
        ShouldFitIn(clear, column, root, "Retirer joués");
        var bar = post.Find<StackPanel>("PlaylistBar")!;
        var pane = post.Find<Border>("PlaylistPane")!;
        ShouldFitIn(bar, pane, root, "barre de la playlist");
        Shown<Button>(bar).Select(b => b.Command).Should().Contain(new System.Windows.Input.ICommand[] { post.Main.PflSelectedCommand, post.Main.PlaySelectedNextCommand, post.Main.PlaySelectedNowCommand, post.Main.RemoveSelectedCommand });
        post.Find<ListenVolumeSlider>("PflVolume")!.IsEffectivelyVisible.Should().BeTrue();

        post.Main.Playlist.Should().Contain(p => p.Status == Radio.Client.Presentation.ViewModels.ItemStatus.Played, "la demo a deja joue des elements");
        int upcoming = post.Main.Playlist.Count(p => p.Status != Radio.Client.Presentation.ViewModels.ItemStatus.Played);
        clear.Command!.Execute(null);
        post.Tick(2);
        post.Main.Playlist.Should().NotContain(p => p.Status == Radio.Client.Presentation.ViewModels.ItemStatus.Played, "l'historique affiche part");
        post.Main.Playlist.Count.Should().Be(upcoming, "la ligne a l'antenne et ce qui est a venir restent");

        next.Command!.Execute(null);
        post.Tick(2);
        post.Main.LastInfo.Should().NotBeNullOrEmpty("le poste dit ce qu'il a fait, ou pourquoi il ne peut pas");
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task The_hours_action_empties_what_is_upcoming_and_loads_a_chosen_hour_from_one_menu(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(25);
        var root = post.Window;
        Button ButtonWith(string text) => Shown<Button>(root).Single(b => b.GetVisualDescendants().OfType<TextBlock>().Any(t => TextOf(t) == text));
        var hours = ButtonWith("Heures…");
        hours.Command.Should().BeSameAs(post.Main.RefreshHourChoicesCommand, "le clic relit les heures du jour, le menu s'ouvre avec");
        hours.Flyout.Should().BeOfType<MenuFlyout>().Which.ItemsSource.Should().BeSameAs(post.Main.HourChoices);
        ShouldFitIn(hours, post.Find<DockPanel>("DeckColumn")!, root, "Heures");

        // Demonstration : « Vider la playlist… » en tete, puis le menu dit qu'il n'y a pas de programmation sans serveur.
        await post.Main.RefreshHourChoicesCommand.ExecuteAsync(null);
        post.Main.HourChoices[0].Load.Should().BeSameAs(post.Main.ClearPendingCommand);
        post.Main.HourChoices.Should().Contain(c => c.Header.StartsWith("Retirer ") && c.Header.Contains("de la playlist"), "les heures présentes se retirent aussi d'ici");
        post.Main.HourChoices[^1].Header.Should().Contain("Sans serveur");
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1920, 1040)]
    public async Task Each_hour_has_a_compact_header_and_removing_it_takes_only_its_upcoming_lines_after_confirmation(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        post.Tick(25);
        var main = post.Main;
        main.Playlist.Select(p => p.LogHourUtc).Distinct().Should().HaveCount(2, "la démo a deux heures de log");
        var headers = main.Playlist.Where(p => p.HasHourHeader).ToList();
        headers.Should().HaveCount(2, "un en-tête par heure");
        headers[0].HourHeaderText.Should().EndWith("À VENIR");
        new FileInfo(post.Shot($"antenne-heures-{width}x{height}")).Length.Should().BeGreaterThan(20_000);

        // Le bouton de l'en-tete est dans la liste, sur la commande d'antenne, avec la ligne pour parametre.
        var button = Shown<Button>(post.Window).First(b => b.Classes.Contains("hourremove"));
        button.Command.Should().BeSameAs(main.RemoveHourCommand);
        button.Bounds.Height.Should().BeLessThanOrEqualTo(20, "l'en-tête reste compact");
        var first = (Radio.Client.Presentation.ViewModels.PlaylistItemViewModel)button.CommandParameter!;
        first.Should().BeSameAs(headers[0]);

        var second = headers[1];
        var nextHour = main.Playlist.Where(p => p.LogHourUtc == second.LogHourUtc).ToList();
        var thisHour = main.Playlist.Where(p => p.LogHourUtc == first.LogHourUtc).ToList();

        // Annule : rien ne bouge. Accepte : seules les lignes a venir de l'heure partent.
        string? asked = null;
        void Answer(bool yes, object line)
        {
            // La confirmation attend dans une boucle imbriquee : la reponse est posee d'avance, comme un clic.
            Avalonia.Threading.Dispatcher.UIThread.Post(() =>
            {
                var dialog = post.Dialogs.Current ?? throw new Xunit.Sdk.XunitException("aucune confirmation");
                asked = dialog.Question;
                if (yes) dialog.ConfirmCommand.Execute(null); else dialog.CancelCommand.Execute(null);
            });
            main.RemoveHourCommand.Execute(line);
            post.Tick(2);
        }
        Answer(false, second);
        asked.Should().StartWith("Retirer l'heure ");
        main.Playlist.Should().Contain(nextHour);
        Answer(true, second);
        main.Playlist.Should().NotContain(nextHour, "toute l'heure quitte la playlist");
        main.Playlist.Should().Contain(thisHour, "l'autre heure ne bouge pas");
        main.LastInfo.Should().Contain("retirée de la playlist");
        main.Playlist.Count(p => p.HasHourHeader).Should().Be(1);

        // L'heure en cours : la ligne a l'antenne et l'historique restent, l'en-tete ne propose plus de la retirer.
        Answer(true, first);
        main.Playlist.Should().Contain(p => p.Status == Radio.Client.Presentation.ViewModels.ItemStatus.Playing, "l'élément à l'antenne va au bout");
        main.Playlist.Should().Contain(p => p.Status == Radio.Client.Presentation.ViewModels.ItemStatus.Played, "l'historique reste");
        main.Playlist.Should().NotContain(p => p.Status == Radio.Client.Presentation.ViewModels.ItemStatus.Queued);
        first.CanRemoveHour.Should().BeFalse();
    }

    [Theory]
    [InlineData(1196, 646, 28)]
    [InlineData(1516, 826, 29)]
    [InlineData(1836, 966, 30)]
    [InlineData(2476, 1326, 34)]
    public void Row_height_follows_the_room_continuously_and_grows_less_than_the_rest(double width, double height, double row)
    {
        double k = AntenneMetrics.Factor(width, height);
        AntenneMetrics.RowHeight(k).Should().Be(row);
        var values = AntenneMetrics.For(width, height);
        values.Should().ContainKey("Antenne.Deck.HeroTime");
        ((double)values["Antenne.Deck.HeroTime"]).Should().BeGreaterThan((double)values["Antenne.Row.Height"]);
    }

    [Fact]
    public void Sizes_never_jump_when_the_window_grows_pixel_by_pixel()
    {
        double previousRow = 0, previousTime = 0;
        for (double w = 1196; w <= 2476; w += 8)
        {
            double h = w * 646 / 1196;
            var values = AntenneMetrics.For(w, h);
            double row = (double)values["Antenne.Row.Height"], time = (double)values["Antenne.Deck.HeroTime"];
            if (previousRow > 0)
            {
                (row - previousRow).Should().BeInRange(0, 1, $"ligne en {w} px");
                (time - previousTime).Should().BeInRange(0, 3, $"grande heure en {w} px");
            }
            (previousRow, previousTime) = (row, time);
        }
    }

    private static ShortcutBinding Binding(DemoPost post, string gesture)
        => ShortcutMap.Find(post.Shell.Shortcuts, Radio.Client.Presentation.Shortcuts.ShortcutCatalog.ParseKeys(gesture)!.Value) ?? throw new Xunit.Sdk.XunitException($"aucun raccourci pour {gesture}");

    // ================================================================== glisser une ligne a la souris

    private static Point In(DemoPost post, Control c, double y) => c.TranslatePoint(new Point(c.Bounds.Width / 2, y), post.Window) ?? default;

    [AvaloniaFact]
    public async Task A_line_still_to_come_is_dragged_with_the_mouse_to_its_new_place_and_the_bar_drops_the_up_and_down_buttons()
    {
        await using var post = new DemoPost(1600, 900);
        post.Tick(25);
        var main = post.Main;
        Shown<Button>(post.Window).Should().NotContain(b => ReferenceEquals(b.Command, main.MoveSelectedUpCommand) || ReferenceEquals(b.Command, main.MoveSelectedDownCommand),
            "la souris remplace les boutons ; Ctrl+↑ / ↓ et le menu de la ligne restent");
        var list = post.Find<ListBox>("PlaylistList")!;
        var queued = main.Playlist.Where(main.CanMoveItem).ToList();
        queued.Count.Should().BeGreaterThan(3);
        var item = queued[0];
        var target = queued[3];
        int expected = main.Playlist.IndexOf(target) - 1;
        int start = main.Playlist.IndexOf(item);
        var from = (ListBoxItem)list.ContainerFromItem(item)!;
        var onto = (ListBoxItem)list.ContainerFromItem(target)!;

        // Un clic sans bouger ne deplace rien (la ligne a heure fixe qui suit ne se deplace pas : elle n'est pas dans queued).
        post.Window.MouseDown(In(post, from, from.Bounds.Height / 2), MouseButton.Left);
        post.Window.MouseUp(In(post, from, from.Bounds.Height / 2), MouseButton.Left);
        post.Tick(2);
        main.Playlist.IndexOf(item).Should().Be(start);

        // Glisser sur le haut d'une ligne : trait au-dessus d'elle, la ligne prend sa place au lacher.
        post.Window.MouseDown(In(post, from, from.Bounds.Height / 2), MouseButton.Left);
        post.Window.MouseMove(In(post, from, from.Bounds.Height / 2 + 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(In(post, onto, 3), RawInputModifiers.LeftMouseButton);
        post.Tick();
        onto.Classes.Should().Contain("dropbefore");
        post.Shot("playlist-glisser-1600x900");
        post.Window.MouseUp(In(post, onto, 3), MouseButton.Left);
        for (int i = 0; i < 40 && main.Playlist.IndexOf(item) != expected; i++) post.Tick();
        main.Playlist.IndexOf(item).Should().Be(expected);
        main.SelectedItem.Should().BeSameAs(item, "la ligne deplacee reste choisie");
        onto.Classes.Should().NotContain("dropbefore", "le trait disparait au lacher");

        // Une ligne deja passee ou a l'antenne n'est pas une cible : pas de trait, rien ne bouge.
        var fixedLine = main.Playlist.First(p => !main.CanMoveItem(p));
        int before = main.Playlist.IndexOf(item);
        list.ScrollIntoView(fixedLine);
        post.Tick(2);
        var fixedRow = (ListBoxItem)list.ContainerFromItem(fixedLine)!;
        from = (ListBoxItem)list.ContainerFromItem(item)!;
        post.Window.MouseDown(In(post, from, from.Bounds.Height / 2), MouseButton.Left);
        post.Window.MouseMove(In(post, from, from.Bounds.Height / 2 - 12), RawInputModifiers.LeftMouseButton);
        post.Window.MouseMove(In(post, fixedRow, 3), RawInputModifiers.LeftMouseButton);
        post.Tick();
        fixedRow.Classes.Should().NotContain("dropbefore");
        post.Window.MouseUp(In(post, fixedRow, 3), MouseButton.Left);
        post.Tick(5);
        main.Playlist.IndexOf(item).Should().Be(before);
    }
}
