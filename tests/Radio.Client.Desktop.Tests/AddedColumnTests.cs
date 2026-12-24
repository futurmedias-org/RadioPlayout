using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Library;
using Radio.Client.Presentation.Library;
using Radio.Client.Presentation.Services;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// la colonne « Ajouté » se voit par defaut, pour que le tri par date d'ajout (clic sur l'en-tete) soit trouvable. Elle se
/// retirait la premiere des que la grille manquait de largeur, c'est-a-dire sur tous les ecrans courants.
/// </summary>
public sealed class AddedColumnTests
{
    private static MediaLibraryScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        var lib = post.Shell.Library;
        post.Wait(lib.EnsureLoadedAsync());
        post.Tick(5);
        return lib;
    }

    private static DataGridColumn Column(DemoPost post, string key) => post.Find<DataGrid>("Grid")!.Columns.Single(c => (string?)c.Tag == key);

    [AvaloniaTheory]
    [InlineData(1600, 900)]
    [InlineData(1920, 1080)]
    public async Task A_post_that_never_touched_its_columns_shows_added(double width, double height)
    {
        await using var post = new DemoPost(width, height);
        var lib = Open(post);
        lib.Settings.Columns.Should().BeEmpty("poste neuf : aucune disposition memorisee");
        Column(post, "added").IsVisible.Should().BeTrue("la colonne « Ajouté » se voit par defaut");
        Column(post, "added").ActualWidth.Should().BeGreaterThanOrEqualTo(Column(post, "added").Width.Value - 2, "lisible, pas ecrasee");
        Column(post, "category").IsVisible.Should().BeTrue("la categorie (marque AUSSI ICI) reste visible aussi");
        Column(post, "title").IsVisible.Should().BeTrue();
        Column(post, "artist").IsVisible.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task Clicking_the_added_header_sorts_by_date_added()
    {
        await using var post = new DemoPost();
        var lib = Open(post);
        var header = Column(post, "added");
        header.IsVisible.Should().BeTrue();
        lib.Browser.SortCommand.Execute("added"); // ce que fait le clic sur l'en-tete (OnSorting)
        post.Tick(5);
        lib.Browser.SortKey.Should().Be("added");
        ((string)header.Header!).Should().StartWith("Ajouté").And.MatchRegex("[▲▼]$", "la fleche dit le tri sur l'en-tete visible");
    }

    /// <summary>
    /// Poste qui a deja enregistre sa disposition (ordre et largeurs de toutes les colonnes, comme l'ecrit la vue) : la disposition est gardee
    /// telle quelle (ordre, largeurs), et « Ajouté » se voit aussi, car la visibilite n'est pas memorisee : elle se recalcule sur la largeur.
    /// </summary>
    [AvaloniaFact]
    public async Task A_post_with_a_saved_layout_keeps_it_and_shows_added_too()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var saved = new MediaBrowserSettings();
            foreach (var (key, w) in new[] { ("kind", 74d), ("artist", 190d), ("title", 260d), ("duration", 84d), ("intro", 76d), ("year", 80d), ("category", 140d),
                         ("lastplayed", 140d), ("playcount", 96d), ("added", 104d), ("album", 140d), ("state", 124d) })
                saved.Columns.Add(new MediaColumnLayout { Key = key, Width = w });
            saved.Save(Path.Combine(dir, "media-browser.json"));

            await using var post = new DemoPost(1600, 900, dataDir: dir);
            Open(post);
            var grid = post.Find<DataGrid>("Grid")!;
            grid.Columns.OrderBy(c => c.DisplayIndex).Select(c => c.Tag as string).Should().Equal(saved.Columns.Select(c => c.Key), "l'ordre memorise est garde");
            Column(post, "added").IsVisible.Should().BeTrue("« Ajouté » se voit aussi sur un poste qui avait deja enregistre ses colonnes");
            Column(post, "added").Width.Value.Should().Be(92, "l'ancienne largeur par defaut, jamais choisie, cede la place a la nouvelle");
            (Column(post, "artist").ActualWidth / Column(post, "title").ActualWidth).Should().BeApproximately(190d / 260, 0.03, "la repartition memorisee artiste / titre est gardee");
            Column(post, "category").IsVisible.Should().BeTrue();
        }
        finally { try { Directory.Delete(dir, true); } catch (IOException) { } }
    }

    [AvaloniaFact]
    public async Task On_a_small_screen_added_gives_way_after_the_less_useful_columns()
    {
        await using var post = new DemoPost(1280, 720);
        Open(post);
        var hidden = post.Find<DataGrid>("Grid")!.Columns.Where(c => !c.IsVisible).Select(c => (string)c.Tag!).ToList();
        hidden.Should().NotBeEmpty("a 1280 px la place manque");
        int addedRank = MediaLibraryScreenView.DropOrder.ToList().IndexOf("added");
        foreach (var key in MediaLibraryScreenView.DropOrder.Take(addedRank))
            hidden.Should().Contain(key, "les colonnes moins utiles que « Ajouté » se retirent avant elle");
        Column(post, "title").IsVisible.Should().BeTrue();
        Column(post, "intro").IsVisible.Should().BeTrue("l'intro, utile a l'antenne, reste la derniere");
        Column(post, "intro").ActualWidth.Should().BeGreaterThanOrEqualTo(Column(post, "intro").Width.Value - 2, "l'intro est lisible, pas ecrasee par les colonnes etoilees");
    }

    private static string Visible(DemoPost post) => string.Join(",", post.Find<DataGrid>("Grid")!.Columns.Where(c => c.IsVisible).OrderBy(c => c.DisplayIndex).Select(c => (string)c.Tag!));

    /// <summary>Retrecir puis agrandir la fenetre ramene les memes colonnes, avec la meme repartition (« elles reviennent dans l'ordre inverse »).</summary>
    [AvaloniaFact]
    public async Task Shrinking_then_widening_the_window_brings_the_same_columns_back()
    {
        await using var post = new DemoPost(1920, 1080);
        Open(post);
        string wide = Visible(post);
        double artist = Column(post, "artist").ActualWidth, title = Column(post, "title").ActualWidth;
        foreach (double w in new[] { 1280d, 1600d, 1366d, 1920d })
        {
            post.Window.Width = w;
            post.Tick(8);
        }
        Visible(post).Should().Be(wide, "le meme redimensionnement donne le meme resultat");
        Column(post, "artist").ActualWidth.Should().BeApproximately(artist, 2);
        Column(post, "title").ActualWidth.Should().BeApproximately(title, 2);
        Column(post, "title").ActualWidth.Should().BeGreaterThan(Column(post, "artist").ActualWidth, "1,5* contre 1,1* : le titre reste le plus large");
    }

    /// <summary>Disposition memorisee avec un titre tres elargi : a 1280 px, les parts etoilees se reduisent, l'intro reste.</summary>
    [AvaloniaFact]
    public async Task A_wide_saved_title_never_pushes_the_intro_out()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var saved = new MediaBrowserSettings();
            saved.Columns.Add(new MediaColumnLayout { Key = "artist", Width = 300 });
            saved.Columns.Add(new MediaColumnLayout { Key = "title", Width = 700 });
            saved.Save(Path.Combine(dir, "media-browser.json"));
            await using var post = new DemoPost(1280, 720, dataDir: dir);
            Open(post);
            Column(post, "intro").IsVisible.Should().BeTrue("l'intro ne part jamais parce qu'une colonne est ecrasee");
            Column(post, "intro").ActualWidth.Should().BeGreaterThanOrEqualTo(Column(post, "intro").Width.Value - 2);
            Column(post, "duration").IsVisible.Should().BeTrue();
        }
        finally { try { Directory.Delete(dir, true); } catch (IOException) { } }
    }

    [AvaloniaFact]
    public async Task A_width_chosen_by_hand_for_added_is_kept()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-avalonia-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var saved = new MediaBrowserSettings();
            saved.Columns.Add(new MediaColumnLayout { Key = "added", Width = 130 });
            saved.Save(Path.Combine(dir, "media-browser.json"));
            await using var post = new DemoPost(1920, 1080, dataDir: dir);
            Open(post);
            Column(post, "added").Width.Value.Should().Be(130);
            Column(post, "added").IsVisible.Should().BeTrue();
        }
        finally { try { Directory.Delete(dir, true); } catch (IOException) { } }
    }

    /// <summary>
    /// Seconde relecture : un titre elargi a la main (poignee de l'en-tete) garde sa largeur quand la grille change de largeur ; sur main, ce reglage
    /// tenait toute la session. Le geste est le vrai : appui sur le bord droit de l'en-tete, glisser, relacher.
    /// </summary>
    [AvaloniaFact]
    public async Task A_title_widened_by_hand_keeps_its_width_when_the_window_changes()
    {
        await using var post = new DemoPost(1920, 1080);
        Open(post);
        var title = Column(post, "title");
        var header = post.Find<DataGrid>("Grid")!.GetVisualDescendants().OfType<DataGridColumnHeader>().First(h => Equals(h.Content, title.Header));
        double before = title.ActualWidth;
        var edge = header.TranslatePoint(new Avalonia.Point(header.Bounds.Width - 2, header.Bounds.Height / 2), post.Window)!.Value;
        post.Window.MouseMove(edge, Avalonia.Input.RawInputModifiers.None);
        post.Window.MouseDown(edge, Avalonia.Input.MouseButton.Left, Avalonia.Input.RawInputModifiers.None);
        for (int dx = 20; dx <= 200; dx += 20) post.Window.MouseMove(edge + new Avalonia.Point(dx, 0), Avalonia.Input.RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(edge + new Avalonia.Point(200, 0), Avalonia.Input.MouseButton.Left, Avalonia.Input.RawInputModifiers.None);
        post.Tick(8);
        double widened = title.ActualWidth;
        widened.Should().BeGreaterThan(before + 100, "le geste a elargi le titre");

        post.Window.Width = 1900;
        post.Tick(8);
        title.ActualWidth.Should().BeGreaterThan(widened - 40, "le reglage fait a la main tient quand la fenetre change un peu de largeur");
        post.Window.Width = 1920;
        post.Tick(8);
        title.ActualWidth.Should().BeGreaterThanOrEqualTo(widened - 6, "et tient encore au retour (des colonnes secondaires partent plutot)");
        Column(post, "intro").IsVisible.Should().BeTrue();
    }
}
