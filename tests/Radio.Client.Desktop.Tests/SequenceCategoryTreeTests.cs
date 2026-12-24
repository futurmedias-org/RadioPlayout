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
/// Programmation › SÉQUENCES, categories rangees par dossier. Sur une station importee, plus de cent categories a plat dans la
/// liste d'ajout d'un bloc ne se lisaient pas. Le volet des categories montre l'arbre (categorie parente, nature, tri de la mediatheque), d'ou l'on
/// glisse une categorie dans un bloc, a la place du trait, ou sur « Ajouter un bloc » ; « Ajouter une catégorie… » et Inser ouvrent la fenetre
/// d'ajout : le meme arbre, avec recherche (qui deplie les dossiers ou elle trouve), filtre Musique / Toutes, Entrée ou double-clic. Le meme
/// selecteur choisit la source d'un « titre tiré » et la categorie d'un cas Condition dans l'onglet HORLOGES. L'enregistrement reste le meme.
/// </summary>
public sealed class SequenceCategoryTreeTests
{
    private static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_CATEGORIES") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "categories-par-dossier");

    private static (ProgrammingScreenViewModel Prog, SequenceEditorViewModel Seq, SequencesPage Page) OpenSequences(DemoPost post)
    {
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        ProgrammingTests.Settle(post, 3);
        var page = post.Window.GetVisualDescendants().OfType<SequencesPage>().Single();
        return (prog, prog.Sequences, page);
    }

    private static Point Center(DemoPost post, Visual v) => v.TranslatePoint(new Point(v.Bounds.Width / 2, v.Bounds.Height / 2), post.Window)!.Value;

    private static void Click(DemoPost post, Control v, int clicks = 1)
    {
        v.BringIntoView();
        ProgrammingTests.Settle(post, 2);
        var at = Center(post, v);
        post.Window.MouseMove(at);
        for (int i = 0; i < clicks; i++)
        {
            post.Window.MouseDown(at, MouseButton.Left);
            post.Window.MouseUp(at, MouseButton.Left);
        }
        ProgrammingTests.Settle(post, 2);
    }

    private static void Press(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        var physical = key switch
        {
            Key.Down => PhysicalKey.ArrowDown,
            Key.Up => PhysicalKey.ArrowUp,
            Key.Left => PhysicalKey.ArrowLeft,
            Key.Right => PhysicalKey.ArrowRight,
            Key.Enter => PhysicalKey.Enter,
            Key.Escape => PhysicalKey.Escape,
            Key.Insert => PhysicalKey.Insert,
            Key.Delete => PhysicalKey.Delete,
            _ => PhysicalKey.None,
        };
        post.Window.KeyPress(key, mods, physical, null);
        ProgrammingTests.Settle(post, 2);
    }

    private static void Type(DemoPost post, string text)
    {
        foreach (char ch in text) { post.Window.KeyTextInput(ch.ToString()); ProgrammingTests.Settle(post, 1); }
        ProgrammingTests.Settle(post, 1);
    }

    private static CategoryTreePicker Panel(SequencesPage page) => page.FindControl<CategoryTreePicker>("CategoryPanel")!;
    private static CategoryTreePicker AddWindow(SequencesPage page) => page.FindControl<CategoryTreePicker>("AddPickerView")!;

    private static ListBoxItem Row(CategoryTreePicker picker, string name)
    {
        var vm = (CategoryTreePickerViewModel)picker.DataContext!;
        var row = vm.Rows.Single(r => r.Name == name);
        picker.TreeList.ScrollIntoView(row);
        return (ListBoxItem)picker.TreeList.ContainerFromItem(row)!;
    }

    private static Border BlockCard(SequencesPage page, SequenceBlockViewModel block)
        => page.GetVisualDescendants().OfType<Border>().Single(b => b.Classes.Contains("block") && ReferenceEquals(b.DataContext, block));

    private static ListBox SlotList(SequencesPage page, SequenceBlockViewModel block)
        => page.GetVisualDescendants().OfType<ListBox>().Single(l => l.Classes.Contains("blockslots") && ReferenceEquals(l.DataContext, block));

    /// <summary>Glisse de <paramref name="from"/> vers un point de la fenetre, en plusieurs pas (seuil depasse), et lache ; <paramref name="whileOver"/> regarde pendant le survol.</summary>
    private static void Drag(DemoPost post, Point from, Point to, Action? whileOver = null)
    {
        post.Window.MouseMove(from);
        post.Window.MouseDown(from, MouseButton.Left);
        ProgrammingTests.Settle(post, 1);
        for (int i = 1; i <= 6; i++)
        {
            post.Window.MouseMove(new Point(from.X + (to.X - from.X) * i / 6, from.Y + (to.Y - from.Y) * i / 6), RawInputModifiers.LeftMouseButton);
            ProgrammingTests.Settle(post, 1);
        }
        whileOver?.Invoke();
        post.Window.MouseUp(to, MouseButton.Left);
        ProgrammingTests.Settle(post, 2);
    }

    /// <summary>Le point entre la case <paramref name="index"/>-1 et la case <paramref name="index"/> d'un bloc (haut de la case visee).</summary>
    private static Point SlotGap(DemoPost post, SequencesPage page, SequenceBlockViewModel block, int index)
    {
        var list = SlotList(page, block);
        var c = list.ContainerFromIndex(index)!;
        return c.TranslatePoint(new Point(c.Bounds.Width / 2, c.Bounds.Height * 0.25), post.Window)!.Value;
    }

    private static async Task<MusicTemplateDto> Stored(DemoPost post, string code) => (await post.Session.Log.GetTemplatesAsync(1)).Single(t => t.Code == code);

    // ================================================================== l'arbre

    [AvaloniaFact]
    public async Task The_panel_ranks_categories_by_parent_shows_music_first_and_the_other_kinds_on_demand()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        var tree = seq.CategoryPanel;

        // Racine, musique seulement : tri de la mediatheque (« _Corbeille », mise a part, en dernier), dossiers replies.
        tree.Rows.Select(r => r.Name).Should().Equal("Décennies", "Genres", "Gold", "Hits", "Nouveautés", "Récurrents", "Super hits", "_Corbeille");
        tree.Rows.Should().OnlyContain(r => r.Level == 0 && r.IsMusic);
        tree.Rows.Single(r => r.Name == "Genres").IsExpandable.Should().BeTrue("ses sous-catégories se déplient");
        tree.Summary.Should().Be("15 catégories de musique · 5 autres avec « Toutes »");
        Panel(page).TreeList.ItemCount.Should().Be(8, "la vue montre l'arbre du modèle");

        // Le chevron deplie Genres, puis Électro : enfants indentes sous leur parent.
        var genres = tree.Rows.Single(r => r.Name == "Genres");
        var chevron = Row(Panel(page), "Genres").GetVisualDescendants().OfType<Button>().Single(b => b.Classes.Contains("chevron"));
        Click(post, chevron);
        genres.IsExpanded.Should().BeTrue();
        tree.ToggleExpandCommand.Execute(tree.Rows.Single(r => r.Name == "Électro"));
        tree.Rows.Select(r => (r.Name, r.Level)).Should().ContainInOrder(("Genres", 0), ("Électro", 1), ("Club", 2), ("Deep house", 2), ("Pop française", 1), ("Gold", 0));

        // « Toutes » : les jingles, bruitages et pubs, avec leur nature.
        Click(post, Panel(page).FindControl<RadioButton>("AllKinds")!);
        tree.ShowAll.Should().BeTrue();
        tree.Rows.Select(r => r.Name).Should().Contain(new[] { "Bruitages", "Jingles", "Pubs" });
        tree.Rows.Single(r => r.Name == "Pubs").TypeLabel.Should().Be("PUB");
        tree.Rows.Single(r => r.Name == "Bruitages").TypeLabel.Should().Be("JIN");
        tree.Rows.Single(r => r.Name == "Gold").TypeLabel.Should().Be("MUS");
        Click(post, Panel(page).FindControl<RadioButton>("MusicOnly")!);
        tree.Rows.Should().OnlyContain(r => r.IsMusic, "retour à la musique seule");
    }

    // ================================================================== fenetre d'ajout : arbre, recherche, filtre, Entrée

    [AvaloniaFact]
    public async Task The_add_window_searches_unfolds_the_folders_with_a_result_and_enter_takes_it()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        var block = seq.Blocks[0];
        int count = block.Slots.Count;
        var add = BlockCard(page, block).GetVisualDescendants().OfType<Button>().Single(b => b.Classes.Contains("addslot"));
        Click(post, add);
        seq.AddPicker.IsOpen.Should().BeTrue("« Ajouter une catégorie… » ouvre la fenêtre d'ajout");
        seq.AddTitle.Should().Be("Ajouter une catégorie au bloc 1");
        seq.AddWhereText.Should().Be($"En fin de bloc, en {count + 1}e position.");
        var window = AddWindow(page);
        window.FindControl<TextBox>("SearchBox")!.IsFocused.Should().BeTrue("le clavier va à la recherche");
        window.TreeList.ItemCount.Should().Be(8, "les dossiers de musique, repliés : pas une liste à plat de 20 catégories");

        // La recherche deplie Genres › Électro pour montrer Club ; les parents restent, attenues ; Club est actif.
        Type(post, "club");
        var picker = seq.AddPicker;
        picker.Rows.Select(r => r.Name).Should().Equal("Genres", "Électro", "Club");
        picker.Rows.Where(r => r.Name != "Club").Should().OnlyContain(r => r.IsDimmed, "les parents situent le résultat");
        picker.Selected!.Name.Should().Be("Club");
        picker.Summary.Should().Be("1 catégorie trouvée");

        Press(post, Key.Enter);
        picker.IsOpen.Should().BeFalse("Entrée prend la catégorie et ferme la fenêtre");
        block.Slots.Should().HaveCount(count + 1);
        block.Slots[^1].Label.Should().Be("CLUB");
        seq.IsDirty.Should().BeTrue();
        seq.Status.Should().Be($"CLUB ajouté au bloc 1, en {count + 1}e position");
        SlotList(page, block).SelectedItem.Should().BeSameAs(block.Slots[^1], "la catégorie ajoutée est choisie");
        post.Window.FocusManager!.GetFocusedElement().Should().BeOfType<ListBoxItem>().Which.DataContext.Should().BeSameAs(block.Slots[^1], "le clavier revient sur elle");
    }

    [AvaloniaFact]
    public async Task Down_then_enter_takes_the_active_result_and_the_music_filter_points_to_all()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        var block = seq.Blocks[^1];
        seq.OpenAddCommand.Execute(block);
        ProgrammingTests.Settle(post, 3);
        var picker = seq.AddPicker;

        Type(post, "annees");
        picker.Rows.Select(r => r.Name).Should().Equal("Décennies", "Années 80", "Années 90", "Années 2000");
        Press(post, Key.Down);
        picker.Selected!.Name.Should().Be("Années 80", "↓ descend de la recherche sur le premier résultat");
        AddWindow(page).TreeList.ContainerFromItem(picker.Selected)!.IsFocused.Should().BeTrue();
        Press(post, Key.Down);
        picker.Selected!.Name.Should().Be("Années 90");
        Press(post, Key.Enter);
        block.Slots[^1].Label.Should().Be("ANNEES90", "↓ ↓ Entrée prend le résultat actif");

        // Une recherche hors musique : rien en musique, le selecteur dit ou regarder ; « Toutes » montre le resultat.
        seq.OpenAddCommand.Execute(block);
        ProgrammingTests.Settle(post, 3);
        Type(post, "impact");
        picker.HasNoMatch.Should().BeTrue();
        picker.OthersHaveMatches.Should().BeTrue();
        picker.NoMatchText.Should().Be("Rien en musique pour « impact » : 1 catégorie dans les autres natures (« Toutes »).");
        AddWindow(page).FindControl<TextBlock>("NoMatch")!.IsEffectivelyVisible.Should().BeTrue();
        Click(post, AddWindow(page).FindControl<RadioButton>("AllKinds")!);
        picker.Rows.Select(r => r.Name).Should().Equal("Bruitages", "Impacts");
        picker.Selected!.Name.Should().Be("Impacts");
        // Le bouton du bas fait comme Entrée.
        Click(post, AddWindow(page).FindControl<Button>("AcceptButton")!);
        block.Slots[^1].Label.Should().Be("IMPACTS");

        // Échap : efface la recherche, puis ferme sans rien ajouter.
        int n = block.Slots.Count;
        seq.OpenAddCommand.Execute(block);
        ProgrammingTests.Settle(post, 3);
        Type(post, "gold");
        Press(post, Key.Escape);
        picker.Search.Should().BeEmpty();
        picker.IsOpen.Should().BeTrue();
        Press(post, Key.Escape);
        picker.IsOpen.Should().BeFalse();
        block.Slots.Should().HaveCount(n, "rien n'est ajouté");
    }

    [AvaloniaFact]
    public async Task A_double_click_in_the_tree_takes_the_category_and_arrows_fold_and_unfold()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        var block = seq.Blocks[0];
        seq.OpenAddAt(block, 0);
        ProgrammingTests.Settle(post, 3);
        seq.AddWhereText.Should().Be("En tête du bloc.");
        var window = AddWindow(page);
        var picker = seq.AddPicker;

        // → deplie le dossier actif, → encore passe au premier enfant, ← remonte au parent, ← replie.
        Press(post, Key.Down);
        picker.Selected!.Name.Should().Be("Décennies");
        Press(post, Key.Right);
        picker.Selected!.IsExpanded.Should().BeTrue();
        Press(post, Key.Right);
        picker.Selected!.Name.Should().Be("Années 80");
        Press(post, Key.Left);
        picker.Selected!.Name.Should().Be("Décennies");
        Press(post, Key.Left);
        picker.Selected!.IsExpanded.Should().BeFalse();
        picker.Rows.Should().NotContain(r => r.Name == "Années 80");

        Click(post, Row(window, "Gold"), clicks: 2);
        picker.IsOpen.Should().BeFalse("le double-clic prend la catégorie");
        block.Slots[0].Label.Should().Be("GOLD", "en tête du bloc, comme annoncé");
    }

    // ================================================================== glisser-deposer

    [AvaloniaFact]
    public async Task A_category_dragged_from_the_panel_lands_in_the_block_at_the_line()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        var block = seq.Blocks[0];
        var labels = block.Slots.Select(s => s.Label).ToList();
        labels.Count.Should().BeGreaterThan(2);

        // Gold, glisse entre la premiere et la deuxieme case du bloc 1 : il tombe au rang 2, le trait le montrait la.
        var from = Center(post, Row(Panel(page), "Gold"));
        var to = SlotGap(post, page, block, 1);
        (SequenceBlockViewModel? Block, int Index)? shown = null;
        bool lineVisible = false, cardMarked = false;
        Drag(post, from, to, () =>
        {
            shown = page.ShownTarget;
            lineVisible = page.FindControl<Border>("DropLine")!.IsVisible;
            cardMarked = BlockCard(page, block).Classes.Contains("droptarget");
            post.Shot("glisser-categorie-1600", ShotsDir);
        });
        shown.Should().Be((block, 1), "le trait est entre la première et la deuxième case");
        lineVisible.Should().BeTrue("un trait de dépôt");
        cardMarked.Should().BeTrue("le bloc visé est souligné");
        block.Slots.Select(s => s.Label).Should().Equal(new[] { labels[0], "GOLD" }.Concat(labels.Skip(1)));
        seq.IsDirty.Should().BeTrue();
        seq.Status.Should().Be("GOLD ajouté au bloc 1, en 2e position");
        page.FindControl<Border>("DropLine")!.IsVisible.Should().BeFalse("le trait disparaît au lâcher");

        // Sous la derniere case d'un autre bloc : en fin de bloc.
        var second = seq.Blocks[1];
        var list = SlotList(page, second);
        var last = list.ContainerFromIndex(second.Slots.Count - 1)!;
        Drag(post, Center(post, Row(Panel(page), "Nouveautés")), last.TranslatePoint(new Point(last.Bounds.Width / 2, last.Bounds.Height * 0.8), post.Window)!.Value);
        second.Slots[^1].Label.Should().Be("NEW");

        // Sur « Ajouter un bloc » : un bloc de plus, qui commence par la categorie.
        int blocks = seq.Blocks.Count;
        var addBlock = page.FindControl<Button>("AddBlockButton")!;
        addBlock.BringIntoView();
        ProgrammingTests.Settle(post, 2);
        Drag(post, Center(post, Row(Panel(page), "Récurrents")), Center(post, addBlock));
        seq.Blocks.Should().HaveCount(blocks + 1);
        seq.Blocks[^1].Slots.Select(s => s.Label).Should().Equal("RECURRENT");

        // Un lacher hors des blocs ne change rien.
        int total = seq.SlotCount;
        Drag(post, Center(post, Row(Panel(page), "Gold")), Center(post, page.FindControl<ListBox>("SequenceList")!));
        seq.SlotCount.Should().Be(total);
    }

    [AvaloniaFact]
    public async Task A_category_of_a_block_is_dragged_by_its_grip_to_another_block()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        var (b1, b2) = (seq.Blocks[0], seq.Blocks[1]);
        var moving = b1.Slots[0];
        string label = moving.Label;
        int n1 = b1.Slots.Count, n2 = b2.Slots.Count;
        var grip = SlotList(page, b1).ContainerFromIndex(0)!.GetVisualDescendants().OfType<Border>().First(b => b.Classes.Contains("grip"));
        Drag(post, Center(post, grip), SlotGap(post, page, b2, 1));
        b1.Slots.Should().HaveCount(n1 - 1);
        b2.Slots.Should().HaveCount(n2 + 1);
        b2.Slots[1].Label.Should().Be(label, "la case tombe au trait, dans l'autre bloc");
        seq.IsDirty.Should().BeTrue();
    }

    // ================================================================== clavier complet, puis enregistrement

    [AvaloniaFact]
    public async Task The_keyboard_adds_moves_and_removes_and_the_sequence_saves_the_same_way()
    {
        await using var post = new DemoPost(1600, 900);
        var (prog, seq, page) = OpenSequences(post);
        string code = seq.Code;
        var block = seq.Blocks[0];
        var first = block.Slots[0];
        var list = SlotList(page, block);

        // Une case choisie, Inser : la fenetre d'ajout place la categorie juste apres elle.
        Click(post, list.ContainerFromIndex(0)!);
        prog.SelectedSequenceSlot.Should().BeSameAs(first);
        Press(post, Key.Insert);
        seq.AddPicker.IsOpen.Should().BeTrue("Inser ouvre la fenêtre d'ajout");
        seq.AddWhereText.Should().Be($"Après {first.Label}, en 2e position.");
        // Suppr dans la recherche ne retire rien du bloc derriere.
        int before = block.Slots.Count;
        Press(post, Key.Delete);
        block.Slots.Should().HaveCount(before);
        Type(post, "pop fr");
        Press(post, Key.Down);
        Press(post, Key.Enter);
        block.Slots[1].Label.Should().Be("POPFR");
        var added = block.Slots[1];
        prog.SelectedSequenceSlot.Should().BeSameAs(added, "la catégorie ajoutée reçoit le clavier");

        // Ctrl+↓ la descend, Ctrl+↑ la remonte, Suppr la retire.
        Press(post, Key.Down, RawInputModifiers.Control);
        block.Slots.IndexOf(added).Should().Be(2);
        Press(post, Key.Up, RawInputModifiers.Control);
        Press(post, Key.Up, RawInputModifiers.Control);
        block.Slots.IndexOf(added).Should().Be(0);
        Press(post, Key.Insert);
        Type(post, "deep");
        Press(post, Key.Enter);
        block.Slots[1].Label.Should().Be("DEEP");
        prog.SelectedSequenceSlot = added;
        Press(post, Key.Delete);
        block.Slots.Should().NotContain(added);

        // Les touches de l'arbre du volet ne visent pas la case choisie : Suppr dans le volet ne retire rien.
        var deep = block.Slots[0];
        prog.SelectedSequenceSlot = deep;
        Click(post, Row(Panel(page), "Gold"));
        int count = block.Slots.Count;
        Press(post, Key.Delete);
        block.Slots.Should().HaveCount(count, "Suppr dans l'arbre ne retire pas la catégorie du bloc");
        // Entrée dans le volet : apres la categorie choisie d'un bloc.
        Press(post, Key.Enter);
        block.Slots[1].Label.Should().Be("GOLD");

        // Enregistrement : memes positions, memes categories, meme bloc.
        var expected = seq.Blocks.SelectMany(b => b.Slots.Select(s => (b.Number, s.Source.CategoryId))).ToList();
        Press(post, Key.S, RawInputModifiers.Control);
        ProgrammingTests.Settle(post, 3);
        seq.HasError.Should().BeFalse(seq.Status);
        seq.IsDirty.Should().BeFalse();
        var stored = await Stored(post, code);
        stored.Slots.OrderBy(s => s.Position).Select(s => (s.Block, s.Source.CategoryId)).Should().Equal(expected);
        stored.Slots.Select(s => s.Position).Should().Equal(Enumerable.Range(0, stored.Slots.Count), "positions renumérotées");
        seq.Blocks[0].Slots.Select(s => s.Label).Take(2).Should().Equal("DEEP", "GOLD");
    }

    [AvaloniaFact]
    public async Task A_new_sequence_built_by_dragging_saves_its_blocks()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        seq.NewCommand.Execute(null);
        ProgrammingTests.Settle(post, 3);
        seq.Code = "TEST17";
        seq.Name = "Par dossier";
        var b1 = seq.Blocks.Single();
        b1.IsEmpty.Should().BeTrue();
        var gap = SlotList(page, b1).TranslatePoint(new Point(40, 10), post.Window)!.Value;
        Drag(post, Center(post, Row(Panel(page), "Hits")), gap);
        b1.Slots.Select(s => s.Label).Should().Equal("HIT");
        var addBlock = page.FindControl<Button>("AddBlockButton")!;
        Drag(post, Center(post, Row(Panel(page), "Gold")), Center(post, addBlock));
        await seq.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 3);
        seq.HasError.Should().BeFalse(seq.Status);
        var stored = await Stored(post, "TEST17");
        stored.Slots.Select(s => (s.Block, s.Position, s.Source.CategoryId)).Should().Equal((1, 0, (int?)2), (2, 1, (int?)4));
    }

    // ================================================================== le meme selecteur dans les horloges

    [AvaloniaFact]
    public async Task The_clock_editor_chooses_the_source_of_a_drawn_title_in_the_same_tree()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2); // MATIN
        ProgrammingTests.Settle(post, 2);
        var slot = clocks.Slots.First(s => s.Kind == ClockSlotKind.Pick && s.Category is not null);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var page = post.Window.GetVisualDescendants().OfType<ClocksPage>().Single();
        page.GetVisualDescendants().OfType<ComboBox>().Should().NotContain(c => ReferenceEquals(c.ItemsSource, clocks.Categories), "plus de liste à plat des catégories");
        var button = page.FindControl<Button>("SlotCategoryButton")!;
        var old = slot.Category!;

        Click(post, button);
        var picker = slot.CategoryPicker;
        picker.IsOpen.Should().BeTrue();
        picker.Selected!.Category.Should().BeSameAs(old, "la catégorie actuelle est active, dossiers dépliés");
        picker.Selected.IsCurrent.Should().BeTrue();
        page.FindControl<Border>("SlotCategoryPicker")!.IsEffectivelyVisible.Should().BeTrue();
        post.Shot("horloge-source-1600", ShotsDir);

        Type(post, "electro");
        picker.Rows.Select(r => r.Name).Should().Equal("Genres", "Électro", "Club", "Deep house");
        Press(post, Key.Down);
        Press(post, Key.Enter);
        slot.Category!.Code.Should().Be("ELECTRO");
        slot.Category.Should().BeSameAs(clocks.Categories.Single(c => c.Code == "ELECTRO"));
        picker.IsOpen.Should().BeFalse();
        clocks.IsDirty.Should().BeTrue();
        button.GetVisualDescendants().OfType<TextBlock>().First().Text.Should().Be("ELECTRO · Genres › Électro");
        button.IsFocused.Should().BeTrue("le clavier revient au bouton du choix");

        // Échap referme sans rien changer.
        Click(post, button);
        Press(post, Key.Escape);
        picker.IsOpen.Should().BeFalse();
        slot.Category!.Code.Should().Be("ELECTRO");

        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 3);
        clocks.HasError.Should().BeFalse(clocks.Status);
        (await post.Session.Log.GetClocksAsync(1)).Single(c => c.Id == 2).Slots.Should().Contain(s => s.Source.CategoryId == slot.Category.Id);
    }

    // ================================================================== lisibilite : repere, contraste, captures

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
    public async Task The_active_row_stands_out_and_every_text_of_the_tree_is_readable()
    {
        await using var post = new DemoPost(1600, 900);
        var (_, seq, page) = OpenSequences(post);
        seq.OpenAddCommand.Execute(seq.Blocks[0]);
        ProgrammingTests.Settle(post, 3);
        Type(post, "club");
        Press(post, Key.Down);
        var window = AddWindow(page);
        var active = Row(window, "Club");
        var context = Row(window, "Genres");
        active.IsSelected.Should().BeTrue();
        ProgrammingTests.Settle(post, 2);

        // Repere de la ligne active : filet a gauche, au moins 3:1 contre le fond d'une ligne inactive (WCAG 1.4.11).
        var idleBg = DominantPixel(post, context);
        var mark = DominantPixel(post, active, new Rect(0, 2, 3, Math.Max(1, active.Bounds.Height - 4)));
        Contrast(mark, idleBg).Should().BeGreaterThanOrEqualTo(3.0, $"le repère de la ligne active ({mark}) se voit sur le fond ({idleBg})");
        // Textes : AA sur le fond vu, ligne active comme ligne de contexte attenuee.
        foreach (var item in new[] { active, context })
        {
            var bg = DominantPixel(post, item);
            foreach (var text in item.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible && !string.IsNullOrEmpty(t.Text)))
            {
                var fg = ((ISolidColorBrush)text.Foreground!).Color;
                // La pastille de nature a son propre fond (Layer3) : son libelle se juge sur lui.
                var under = text.FindAncestorOfType<Border>() is { } chip && chip.Classes.Contains("typechip") ? DominantPixel(post, chip, new Rect(2, 2, chip.Bounds.Width - 4, chip.Bounds.Height - 4)) : bg;
                Contrast(fg, under).Should().BeGreaterThanOrEqualTo(4.5, $"« {text.Text} » ({fg}) sur {under}");
            }
        }
        // Le resume et la phrase d'aide du selecteur, sur la carte.
        foreach (var name in new[] { "SummaryText", "HintLine" })
        {
            var t = window.FindControl<TextBlock>(name)!;
            var bg = DominantPixel(post, page.FindControl<Border>("AddCard")!, new Rect(4, 4, 30, 30));
            Contrast(((ISolidColorBrush)t.Foreground!).Color, bg).Should().BeGreaterThanOrEqualTo(4.5, name);
        }
    }

    [AvaloniaTheory]
    [InlineData(1280, 720)]
    [InlineData(1600, 900)]
    public async Task Shots(int width, int height)
    {
        await using var post = new DemoPost(width, height);
        var (_, seq, page) = OpenSequences(post);
        string size = $"{width}";
        var tree = seq.CategoryPanel;
        tree.SetExpanded(tree.Rows.Single(r => r.Name == "Genres"), true);
        tree.SetExpanded(tree.Rows.Single(r => r.Name == "Décennies"), true);
        ProgrammingTests.Settle(post, 3);
        post.Shot($"sequences-volet-{size}", ShotsDir);

        // Rien ne deborde : le volet, les blocs visibles et les boutons de l'en-tete tiennent dans la page.
        var host = page.FindControl<Border>("CategoryPanelHost")!;
        var hostAt = host.TranslatePoint(default, post.Window)!.Value;
        (hostAt.X + host.Bounds.Width).Should().BeLessThanOrEqualTo(width + 0.5, "le volet tient dans la fenêtre");
        host.Bounds.Width.Should().BeGreaterThanOrEqualTo(250, "le volet garde de quoi lire les noms");
        var save = page.FindControl<Button>("SaveButton")!;
        (save.TranslatePoint(default, post.Window)!.Value.X + save.Bounds.Width).Should().BeLessThanOrEqualTo(width + 0.5);
        page.FindControl<ScrollViewer>("BlocksScroll")!.Bounds.Width.Should().BeGreaterThanOrEqualTo(2 * 250, "deux blocs au moins se voient");

        seq.OpenAddCommand.Execute(seq.Blocks[0]);
        ProgrammingTests.Settle(post, 3);
        post.Shot($"ajout-arbre-{size}", ShotsDir);
        var card = page.FindControl<Border>("AddCard")!;
        var cardAt = card.TranslatePoint(default, post.Window)!.Value;
        (cardAt.Y >= 0 && cardAt.Y + card.Bounds.Height <= height).Should().BeTrue("la fenêtre d'ajout tient dans la hauteur");
        Type(post, "e");
        Press(post, Key.Down);
        post.Shot($"ajout-recherche-{size}", ShotsDir);
        seq.CloseAddCommand.Execute(null);
        ProgrammingTests.Settle(post, 2);

        var block = seq.Blocks[1];
        Drag(post, Center(post, Row(Panel(page), "Gold")), SlotGap(post, page, block, 1), () => post.Shot($"glisser-{size}", ShotsDir));

        // Horloges : la source d'un titre tire, et un cas Condition.
        post.Shell.Programming.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post, 3);
        var clocks = post.Shell.Programming.Clocks;
        clocks.SelectClock(2);
        ProgrammingTests.Settle(post, 2);
        var slot = clocks.Slots.First(s => s.Kind == ClockSlotKind.Pick && s.Category is not null);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        slot.CategoryPicker.Open();
        ProgrammingTests.Settle(post, 3);
        var clocksPage = post.Window.GetVisualDescendants().OfType<ClocksPage>().Single();
        clocksPage.FindControl<Border>("SlotCategoryPicker")!.BringIntoView();
        ProgrammingTests.Settle(post, 2);
        post.Shot($"horloge-source-{size}", ShotsDir);
    }
}
