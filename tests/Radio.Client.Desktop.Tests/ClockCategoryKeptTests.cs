using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// « Détection modification » : quitter la Programmation (Médiathèque, puis retour) effacait la categorie du creneau affiche
/// dans le volet des horloges (et sa sequence), marquait l'horloge « NON ENREGISTRÉE » et decalait tous les departs. Cause : les listes
/// deroulantes du volet prenaient leur liste sur la page (ancetre de la vue) ; au detachement de la vue, la page perd son DataContext avant le
/// volet, la liste se vide sous un creneau encore affiche et la liste deroulante ecrit « rien » dans le creneau. Un aller-retour, une liste de
/// choix relue (synchronisation) ou un serveur 1.24 / 1.25 ne doivent jamais modifier la donnee editee ni marquer un editeur modifie.
/// </summary>
public sealed class ClockCategoryKeptTests
{
    private static List<ClockSlotDto> Snapshot(ClockEditorViewModel clocks) => clocks.Slots.Select((s, i) => s.ToDto(i)).ToList();

    /// <summary>La liste deroulante du volet qui propose cette liste de choix (dans la vue affichee, neuve apres un aller-retour).</summary>
    private static ComboBox Box(DemoPost post, System.Collections.IEnumerable choices)
        => post.Window.GetVisualDescendants().OfType<ClocksPage>().Single().GetVisualDescendants().OfType<ComboBox>().Single(c => ReferenceEquals(c.ItemsSource, choices));

    /// <summary>
    /// Ce que dit le bouton du choix de categorie du volet (l'arbre a remplace la liste deroulante ; il ne rend jamais « aucune »,
    /// la categorie se lit sur le bouton de la vue affichee, neuve apres un aller-retour).
    /// </summary>
    private static string? ShownCategory(DemoPost post)
        => post.Window.GetVisualDescendants().OfType<ClocksPage>().Single().FindControl<Button>("SlotCategoryButton")!.GetVisualDescendants().OfType<TextBlock>().First().Text;

    private static void RoundTrip(DemoPost post)
    {
        post.Shell.Navigate("mediatheque");
        ProgrammingTests.Settle(post, 4);
        post.Shell.CurrentScreen.Should().NotBeSameAs(post.Shell.Programming);
        post.Shell.Navigate("programmation");
        ProgrammingTests.Settle(post, 4);
        post.Shell.CurrentScreen.Should().BeSameAs(post.Shell.Programming);
    }

    /// <summary>Le cas signale par un animateur : un titre tire sur une categorie, choisi dans la liste des creneaux ; Médiathèque, puis retour, deux fois.</summary>
    [AvaloniaTheory]
    [InlineData(true)]
    [InlineData(false)]
    public async Task A_round_trip_to_the_library_keeps_the_category_of_the_shown_slot_and_the_clock_unmodified(bool server125)
    {
        await using var post = new DemoPost(1600, 900);
        // Serveur 1.25 (les categories de la mediatheque disent ce qui les retient : DeleteBlockers) ou 1.24 (rien) : le defaut n'en depend pas.
        ((DemoMediaStore)post.Session.Media).DeletesCategories = server125;
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2); // MATIN
        ProgrammingTests.Settle(post, 2);
        var slot = clocks.Slots.First(s => s.Kind == ClockSlotKind.Pick && s.Category is not null);
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post, 2);
        var category = slot.Category!;
        var before = Snapshot(clocks);
        var starts = clocks.Slots.Select(s => s.StartText).ToList();
        int planned = clocks.PlannedMs;
        ShownCategory(post).Should().Be(CategoryTreePickerViewModel.ChoiceText(category, clocks.Categories), "le volet montre la categorie du creneau");
        clocks.IsDirty.Should().BeFalse();

        for (int trip = 1; trip <= 2; trip++)
        {
            RoundTrip(post);
            slot.Category.Should().BeSameAs(category, $"aller-retour {trip} : la categorie du creneau reste la sienne");
            Snapshot(clocks).Should().Equal(before, "rien de l'horloge n'a change (categorie, filtres, sequence, timing)");
            clocks.IsDirty.Should().BeFalse("l'horloge n'a pas ete modifiee");
            clocks.PlannedMs.Should().Be(planned, "la duree prevue ne retombe pas a celle d'un creneau sans categorie");
            clocks.Slots.Select(s => s.StartText).Should().Equal(starts, "aucun depart ne glisse");
            prog.UnsavedText.Should().BeEmpty("la barre d'etat ne dit pas « Non enregistré : l'horloge MATIN »");
            prog.Tabs[(int)ProgrammingTab.Clocks].HasUnsaved.Should().BeFalse("pas de point « non enregistré » sur l'onglet");
            prog.Badge.Should().BeEmpty("ni sur le rail");
            clocks.SelectedSlot.Should().BeSameAs(slot);
            ShownCategory(post).Should().Be(CategoryTreePickerViewModel.ChoiceText(category, clocks.Categories), "le volet de la vue neuve montre la categorie");
        }
    }

    /// <summary>Chaque liste deroulante du volet (nature, categorie, sequence, ecran) : un creneau de chaque sorte, un aller-retour chacun.</summary>
    [AvaloniaFact]
    public async Task Every_list_of_the_slot_panel_survives_a_round_trip()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(1); // STD : repere, element, bloc de sequence, voice track, remplissage, ecran, extraits, titre tire
        ProgrammingTests.Settle(post, 2);
        var kinds = new[] { ClockSlotKind.Template, ClockSlotKind.Fill, ClockSlotKind.ListInsert, ClockSlotKind.Pick, ClockSlotKind.Marker };
        // Une sequence imposee sur le bloc d'ouverture (la liste n'a pas que « Aucune séquence ») : enregistree, l'horloge redevient propre.
        clocks.Slots.First(s => s.Kind == ClockSlotKind.Template).Template = clocks.Sequences.First(s => s.Id is not null);
        await clocks.SaveCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post, 2);
        clocks.IsDirty.Should().BeFalse();
        foreach (var kind in kinds)
        {
            var slot = clocks.Slots.First(s => s.Kind == kind);
            clocks.SelectedSlot = slot;
            ProgrammingTests.Settle(post, 2);
            var before = Snapshot(clocks);
            var (category, template, screen) = (slot.Category, slot.Template, slot.ScreenList);
            RoundTrip(post);
            Snapshot(clocks).Should().Equal(before, $"creneau {kind} affiche : l'horloge reste la meme");
            slot.Category.Should().BeSameAs(category);
            slot.Template.Should().BeSameAs(template, "la sequence n'est jamais remise a « rien »");
            slot.ScreenList.Should().BeSameAs(screen);
            clocks.IsDirty.Should().BeFalse($"creneau {kind} affiche : l'horloge n'est pas modifiee");
            Box(post, clocks.Choices.Kinds).SelectedItem.Should().Be(slot.KindChoice);
            Box(post, clocks.Sequences).SelectedItem.Should().Be(slot.Template);
            if (slot.ScreenList is { } list) Box(post, clocks.ScreenLists).SelectedItem.Should().Be(list);
        }
        prog.UnsavedText.Should().BeEmpty();
    }

    /// <summary>Les autres editeurs de la Programmation : un aller-retour ne touche a rien (sequences, campagnes, regles, grille, LOG).</summary>
    [AvaloniaFact]
    public async Task Leaving_programming_leaves_every_editor_untouched()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        prog.Clocks.SelectedSlot = prog.Clocks.Slots.FirstOrDefault(s => s.Category is not null) ?? prog.Clocks.Slots.First();
        foreach (var tab in new[] { ProgrammingTab.Sequences, ProgrammingTab.Rules, ProgrammingTab.Campaigns, ProgrammingTab.Grid, ProgrammingTab.Log })
        {
            prog.SelectedTab = tab;
            ProgrammingTests.Settle(post, 3);
        }
        var seq = prog.Sequences;
        seq.Blocks.Should().NotBeEmpty();
        var gold = seq.Categories.First(c => c.Code == "GOLD");
        foreach (var b in seq.Blocks) b.CategoryToAdd = gold; // un choix en attente dans chaque bloc, pas le premier de la liste
        var campaign = prog.Campaigns;
        var (spot, screen) = (campaign.SelectedSpot, campaign.SelectedList);
        spot.Should().NotBeNull("la demonstration a une campagne avec son spot");
        var (clockSlot, clockCategory) = (prog.Clocks.SelectedSlot, prog.Clocks.SelectedSlot!.Category);

        foreach (var tab in new[] { ProgrammingTab.Log, ProgrammingTab.Sequences, ProgrammingTab.Campaigns })
        {
            prog.SelectedTab = tab; // quel que soit l'onglet affiche en partant : toutes les pages sont dans la vue
            ProgrammingTests.Settle(post, 2);
            RoundTrip(post);
            prog.Clocks.IsDirty.Should().BeFalse($"onglet {tab} en partant : l'horloge n'est pas modifiee");
            prog.Clocks.SelectedSlot.Should().BeSameAs(clockSlot);
            clockSlot!.Category.Should().BeSameAs(clockCategory);
            seq.IsDirty.Should().BeFalse("la sequence n'est pas modifiee");
            seq.Blocks.Should().OnlyContain(b => ReferenceEquals(b.CategoryToAdd, gold), "le choix en attente de chaque bloc est garde");
            campaign.IsDirty.Should().BeFalse("la campagne n'est pas modifiee");
            campaign.SelectedSpot.Should().Be(spot, "le spot de la campagne est garde");
            campaign.SelectedList.Should().Be(screen);
            prog.Rules.IsDirty.Should().BeFalse();
            prog.Grid.DirtyCount.Should().Be(0);
            prog.HasUnsavedChanges.Should().BeFalse();
            prog.UnsavedText.Should().BeEmpty();
            prog.Tabs.Should().OnlyContain(t => !t.HasUnsaved);
        }
    }

    /// <summary>
    /// Listes de choix relues (synchronisation, contrat 1.14) pendant que le volet montre un creneau : une liste identique n'est pas videe, une
    /// liste qui change (sequence et ecran ajoutes ailleurs) ne marque jamais l'horloge modifiee, meme un instant, et le creneau garde ses choix.
    /// </summary>
    [AvaloniaFact]
    public async Task Reloading_the_choice_lists_never_marks_the_clock_modified()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(2); // MATIN
        ProgrammingTests.Settle(post, 2);
        clocks.SelectedSlot = clocks.Slots.First(s => s.Kind == ClockSlotKind.Pick && s.Category is not null);
        ProgrammingTests.Settle(post, 2);
        int index = clocks.SelectedSlotIndex;
        var before = Snapshot(clocks);
        var category = clocks.SelectedSlot!.Category!;
        var dirty = new List<bool>();
        clocks.PropertyChanged += (_, e) => { if (e.PropertyName == nameof(ClockEditorViewModel.IsDirty)) dirty.Add(clocks.IsDirty); };
        var categoriesBefore = clocks.Categories.ToList();

        // Rien n'a change : la liste des categories n'est meme pas videe (memes instances, la liste deroulante garde son choix).
        post.Session.Sync.Notify(new[] { SyncDomains.Categories, SyncDomains.Sequences, SyncDomains.Lists });
        ProgrammingTests.Settle(post, 3);
        clocks.Categories.Should().Equal(categoriesBefore);
        clocks.Categories.Zip(categoriesBefore).Should().OnlyContain(p => ReferenceEquals(p.First, p.Second));
        Snapshot(clocks).Should().Equal(before);
        dirty.Should().NotContain(true, "relire des listes inchangees ne marque pas l'horloge modifiee");

        // Ailleurs : une sequence et un ecran de plus ; les listes changent, l'horloge non.
        await post.Session.Log.SaveTemplateAsync(new MusicTemplateDto(0, 1, "SOIR", "Soirée", null, new[] { new MusicTemplateSlotDto(0, 0, null, new PickSourceDto(4, null, null, null, null, null, null, null)) }));
        await post.Session.Log.SaveListAsync(new LogListDto(0, 1, "PUB50", "Écran pub H50", 50, 3, 60_000));
        post.Session.Sync.Notify(new[] { SyncDomains.Sequences, SyncDomains.Lists });
        ProgrammingTests.Settle(post, 3);
        clocks.Sequences.Should().Contain(s => s.Code == "SOIR");
        clocks.ScreenLists.Should().Contain(l => l.Code == "PUB50");
        Snapshot(clocks).Should().Equal(before, "l'horloge relue est la meme");
        dirty.Should().NotContain(true, "une liste de choix qui change ne marque jamais l'horloge modifiee");
        clocks.IsDirty.Should().BeFalse();
        clocks.SelectedSlotIndex.Should().Be(index);
        clocks.SelectedSlot!.Category.Should().Be(category);
        ShownCategory(post).Should().Be(CategoryTreePickerViewModel.ChoiceText(category, clocks.Categories), "le volet montre toujours la categorie");
        prog.UnsavedText.Should().BeEmpty();
    }
}
