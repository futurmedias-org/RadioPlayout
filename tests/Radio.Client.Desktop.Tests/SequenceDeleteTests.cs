using System.Net;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Supprimer une sequence depuis Programmation › SÉQUENCES (contrat 1.28, complement ADR-0025 du 2026-11-11) : « Supprimer… » grise
/// tant que la sequence sert quelque part, la raison du serveur en infobulle et ecrite sous le titre ; confirmation en rouge qui dit que les heures
/// deja generees ne changent pas ; la liste relue et la sequence voisine affichee ; refus arrive entre-temps (409) ecrit tel quel, jamais
/// « refusé » invente ; sans reponse du serveur, la liste est relue avant de conclure ; serveur de moins de 1.28 jamais sollicite. Le mode
/// demonstration sert de magasin en conditions reelles headless ; le magasin de l'API est joue devant un faux serveur HTTP.
/// </summary>
public sealed class SequenceDeleteTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_SEQUENCES") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "sequences");

    private static DemoLogStore Demo(DemoPost post) => (DemoLogStore)post.Session.Log;

    /// <summary>Un controle nomme de la page SÉQUENCES affichee (les autres onglets ont aussi leur « StatusLine »).</summary>
    private static T In<T>(DemoPost post, string name) where T : Control
        => post.Window.GetVisualDescendants().OfType<SequencesPage>().Single().GetVisualDescendants().OfType<T>().First(c => c.Name == name);

    private static void Select(DemoPost post, SequenceEditorViewModel seq, string code)
    {
        seq.Selected = seq.Sequences.First(t => t.Code == code);
        post.Wait(seq.PendingSelection);
        ProgrammingTests.Settle(post, 2);
        seq.Code.Should().Be(code);
    }

    /// <summary>Une sequence neuve que rien n'utilise, creee par l'onglet lui-meme : « Nouvelle », un code, un nom, une categorie, « Enregistrer ».</summary>
    private static MusicTemplateDto Create(DemoPost post, SequenceEditorViewModel seq, string code, string name)
    {
        post.Wait(seq.NewCommand.ExecuteAsync(null));
        seq.Code = code;
        seq.Name = name;
        var block = seq.Blocks[0];
        block.CategoryToAdd = seq.Categories.First(c => c.Code == "GOLD");
        seq.AddSlotCommand.Execute(block);
        post.Wait(seq.SaveCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 2);
        seq.Selected!.Code.Should().Be(code);
        seq.IsDirty.Should().BeFalse();
        return seq.Selected;
    }

    // ------------------------------------------------------------------ grise, avec la raison

    [AvaloniaFact]
    public async Task Delete_is_greyed_with_the_server_reason_while_the_sequence_is_used()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        Select(post, seq, "JOURNEE");

        // Ce que le serveur dit de la sequence : les cases de grille qui l'affectent, comptees toutes rotations confondues.
        var server = (await Demo(post).GetTemplatesAsync(1)).Single(t => t.Code == "JOURNEE").DeleteBlockers!;
        server.Should().ContainSingle().Which.Should().MatchRegex(@"^La séquence JOURNEE est affectée à \d+ case\(s\) de grille : affectez-leur une autre séquence \(ou aucune\) d'abord\.$");
        seq.DeleteBlockers.Should().Equal(server);
        seq.DeleteCommand.CanExecute(null).Should().BeFalse("elle sert dans la grille");
        seq.DeleteReason.Should().Be(server[0]);

        var button = In<Button>(post, "DeleteButton");
        button.IsEffectivelyVisible.Should().BeTrue();
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be(server[0], "la raison du serveur, telle quelle, en infobulle");
        ToolTip.GetShowOnDisabled(button).Should().BeTrue("l'infobulle d'un bouton grisé se lit");
        var written = In<TextBlock>(post, "DeleteReason");
        written.IsEffectivelyVisible.Should().BeTrue("la raison est aussi écrite, sans survol");
        written.Text.Should().Be("Ne peut pas être supprimée. " + server[0]);
        post.Shot("supprimer-grise-1600x900", ShotsDir);

        // Une horloge qui la cite dans un creneau et une exception de date s'ajoutent : trois raisons, dans l'ordre du serveur, une par ligne.
        var demo = Demo(post);
        var night = (await demo.GetClocksAsync(1)).Single(c => c.Code == "NUIT");
        await demo.SaveClockAsync(night with { Slots = night.Slots.Append(new ClockSlotDto(0, 9, ClockSlotKind.Template, "Bloc", 0, 0, null, seq.Selected!.Id, new PickSourceDto(null, null, null, null, null, null, null, null), null, null)).ToList() });
        await demo.AddExceptionAsync(1, new GridExceptionDto(0, new DateOnly(2099, 7, 14), null, night.Id, "Fête", 0, seq.Selected.Id));
        post.Wait(seq.RefreshUsageAsync());
        seq.DeleteBlockers.Should().HaveCount(3);
        seq.DeleteBlockers![0].Should().Be("La séquence JOURNEE sert dans les horloges NUIT : changez ces créneaux d'abord.");
        seq.DeleteBlockers[2].Should().Be("La séquence JOURNEE sert dans 1 exception(s) de date : supprimez-les ou changez-les d'abord.");
        post.Tick(3);
        ((string)ToolTip.GetTip(button)!).Split(Environment.NewLine).Should().Equal(seq.DeleteBlockers);
        button.IsEffectivelyEnabled.Should().BeFalse();
        demo.TemplateDeleteCalls.Should().Be(0, "rien n'est demandé au serveur pour une séquence retenue");
    }

    [AvaloniaFact]
    public async Task The_layout_holds_at_1280_with_the_button_and_the_written_reason()
    {
        await using var post = new DemoPost(1280, 720);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        Select(post, prog.Sequences, "JOURNEE");
        var button = In<Button>(post, "DeleteButton");
        var save = In<Button>(post, "SaveButton");
        var title = In<TextBlock>(post, "SequenceTitle");
        foreach (var control in new Control[] { button, save, title, In<TextBlock>(post, "DeleteReason") })
        {
            control.IsEffectivelyVisible.Should().BeTrue(control.Name);
            var at = control.TranslatePoint(default, post.Window)!.Value;
            at.X.Should().BeGreaterThanOrEqualTo(0, control.Name);
            (at.X + control.Bounds.Width).Should().BeLessThanOrEqualTo(post.Window.Bounds.Width, $"{control.Name} tient dans la fenêtre de 1280 px");
        }
        // La raison ecrite se replie dans la colonne du titre : elle ne passe jamais sous les boutons de l'en-tete.
        var reason = In<TextBlock>(post, "DeleteReason");
        var actions = (Control)button.Parent!;
        double reasonRight = reason.TranslatePoint(default, post.Window)!.Value.X + reason.Bounds.Width;
        reasonRight.Should().BeLessThanOrEqualTo(actions.TranslatePoint(default, post.Window)!.Value.X, "la raison écrite s'arrête avant les boutons");
        reason.Bounds.Height.Should().BeGreaterThan(18, "à 1280 px, la phrase du serveur se replie sur deux lignes au lieu d'être coupée");
        post.Shot("supprimer-grise-1280x720", ShotsDir);
    }

    // ------------------------------------------------------------------ supprimer

    [AvaloniaFact]
    public async Task An_unused_sequence_is_deleted_after_a_confirmation_and_the_neighbour_is_shown()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Grid);
        var demo = Demo(post);
        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        var seq = prog.Sequences;
        var midi = Create(post, seq, "MIDI", "Midi");
        seq.Sequences.Select(t => t.Code).Should().Equal("JOURNEE", "MIDI", "NUIT", "WEEKEND");
        prog.Grid.Sequences.Should().Contain(s => s.Code == "MIDI", "la grille la propose dès l'enregistrement");
        var hours = await demo.GetHoursAsync(1, DateTime.UtcNow.Date, DateTime.UtcNow.Date.AddDays(1));

        // Rien ne s'en sert : le bouton est la, rien n'est ecrit dessous.
        midi.DeleteBlockers.Should().NotBeNull().And.BeEmpty();
        seq.DeleteCommand.CanExecute(null).Should().BeTrue();
        seq.HasDeleteReason.Should().BeFalse();
        var button = In<Button>(post, "DeleteButton");
        button.IsEffectivelyEnabled.Should().BeTrue();
        In<Grid>(post, "DeleteReasonLine").IsVisible.Should().BeFalse();
        ((string)ToolTip.GetTip(button)!).Should().Contain("plus rien ne s'en sert").And.Contain("Les heures déjà générées ne changent pas");

        // « Garder la séquence » : rien ne part.
        var run = seq.DeleteCommand.ExecuteAsync(null);
        post.Tick(3);
        var d = post.Dialogs.Current!;
        d.Question.Should().Be("Supprimer la séquence MIDI ?");
        d.Verb.Should().Be("Supprimer la séquence");
        d.IsDestructive.Should().BeTrue("définitif : verbe en rouge, focus sur le choix sûr");
        d.SafeChoice.Should().Be("Garder la séquence");
        d.Detail.Should().Contain("« Midi »").And.Contain("Les heures déjà générées ne changent pas").And.Contain("définitif");
        d.Detail.Should().NotContain("non enregistrées", "rien n'est en cours de modification");
        post.Shot("supprimer-sequence-confirmation-1600x900", ShotsDir);
        d.CancelCommand.Execute(null);
        post.Wait(run);
        post.Tick(3);
        demo.TemplateDeleteCalls.Should().Be(0);
        seq.Sequences.Should().Contain(t => t.Code == "MIDI");
        seq.Selected!.Code.Should().Be("MIDI");

        // Confirmee : elle part, la liste est relue, la voisine (celle qui prend sa place) est affichee.
        var deletedIds = new List<int>();
        seq.Deleted += deletedIds.Add;
        post.AnswerNextDialog(confirm: true);
        post.Wait(seq.DeleteCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 3);
        demo.TemplateDeleteCalls.Should().Be(1);
        (await demo.GetTemplatesAsync(1)).Select(t => t.Code).Should().Equal("JOURNEE", "NUIT", "WEEKEND");
        seq.Sequences.Select(t => t.Code).Should().Equal("JOURNEE", "NUIT", "WEEKEND");
        seq.Selected!.Code.Should().Be("NUIT", "la séquence voisine prend la place");
        seq.Code.Should().Be("NUIT");
        seq.IsNew.Should().BeFalse();
        seq.IsDirty.Should().BeFalse();
        seq.Status.Should().Be("Séquence MIDI supprimée · les heures déjà générées ne changent pas");
        seq.HasError.Should().BeFalse();
        deletedIds.Should().Equal(midi.Id);
        In<ListBox>(post, "SequenceList").SelectedItem.Should().BeSameAs(seq.Selected, "la liste montre la séquence affichée");
        prog.Grid.Sequences.Should().NotContain(s => s.Code == "MIDI", "la grille ne la propose plus");
        prog.UnsavedText.Should().BeEmpty();
        post.Dialogs.Current.Should().BeNull();

        // Les heures deja generees sont les memes, ligne pour ligne.
        var after = await demo.GetHoursAsync(1, DateTime.UtcNow.Date, DateTime.UtcNow.Date.AddDays(1));
        after.Select(h => (h.HourStartUtc, h.MusicTemplateName, h.Entries.Count)).Should().Equal(hours.Select(h => (h.HourStartUtc, h.MusicTemplateName, h.Entries.Count)));
        after.SelectMany(h => h.Entries).Select(e => e.Id).Should().Equal(hours.SelectMany(h => h.Entries).Select(e => e.Id));
    }

    [AvaloniaFact]
    public async Task The_last_sequence_of_the_list_hands_over_to_the_one_before_and_an_empty_list_opens_a_new_sequence()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        Create(post, seq, "ZEN", "Zen");
        seq.Sequences.Last().Code.Should().Be("ZEN");
        post.AnswerNextDialog(confirm: true);
        post.Wait(seq.DeleteCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 2);
        seq.Selected!.Code.Should().Be("WEEKEND", "la dernière de la liste laisse la place à celle d'avant");

        // Plus aucune sequence : l'editeur ouvre une nouvelle sequence, « Supprimer… » n'a rien a supprimer.
        var solo = new SequenceEditorViewModel(new OneSequenceStore(), new StubDialogService(), 1);
        await solo.LoadAsync();
        solo.Selected!.Code.Should().Be("SEULE");
        await solo.DeleteCommand.ExecuteAsync(null);
        solo.Sequences.Should().BeEmpty();
        solo.IsNew.Should().BeTrue();
        solo.Selected.Should().BeNull();
        solo.DeleteCommand.CanExecute(null).Should().BeFalse();
        solo.Status.Should().Be("Séquence SEULE supprimée · les heures déjà générées ne changent pas");
    }

    // ------------------------------------------------------------------ jamais enregistree, modifiee : comme une horloge

    [AvaloniaFact]
    public async Task A_sequence_never_saved_has_nothing_to_delete_and_a_modified_one_is_deleted_with_its_changes_like_a_clock()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        var demo = Demo(post);
        var button = In<Button>(post, "DeleteButton");

        // Jamais enregistree : rien a supprimer (comme « Supprimer l'horloge… » sur une nouvelle horloge) ; « Annuler » abandonne la saisie.
        post.Wait(seq.NewCommand.ExecuteAsync(null));
        seq.Code = "BROUILLON";
        post.Tick(3);
        seq.IsNew.Should().BeTrue();
        seq.DeleteCommand.CanExecute(null).Should().BeFalse();
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be(SequenceEditorViewModel.DeleteNewHint);
        seq.HasDeleteReason.Should().BeFalse("rien ne la retient : elle n'existe pas encore");
        In<Grid>(post, "DeleteReasonLine").IsVisible.Should().BeFalse();
        seq.RevertCommand.Execute(null);

        // Enregistree puis modifiee sans enregistrer : elle se supprime quand meme, la confirmation dit que ses modifications partent avec elle.
        Create(post, seq, "MIDI", "Midi");
        seq.Name = "Midi retouché";
        seq.IsDirty.Should().BeTrue();
        seq.DeleteCommand.CanExecute(null).Should().BeTrue("comme une horloge modifiée");
        var run = seq.DeleteCommand.ExecuteAsync(null);
        post.Tick(3);
        post.Dialogs.Current!.Detail.Should().Contain("Ses modifications non enregistrées sont perdues avec elle.").And.Contain("Les heures déjà générées ne changent pas");
        post.Dialogs.Current.ConfirmCommand.Execute(null);
        post.Wait(run);
        ProgrammingTests.Settle(post, 2);
        demo.TemplateDeleteCalls.Should().Be(1);
        seq.Sequences.Should().NotContain(t => t.Code == "MIDI");
        seq.IsDirty.Should().BeFalse("ses modifications sont parties avec elle");
        seq.Selected!.Code.Should().Be("NUIT");
        prog.UnsavedText.Should().BeEmpty("plus rien n'est « non enregistré »");
    }

    // ------------------------------------------------------------------ refus arrive entre-temps

    [AvaloniaFact]
    public async Task A_refusal_arriving_after_the_list_was_read_is_written_as_the_server_says_it_and_greys_the_button()
    {
        await using var post = new DemoPost(1280, 720);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        var demo = Demo(post);
        var midi = Create(post, seq, "MIDI", "Midi");
        seq.DeleteCommand.CanExecute(null).Should().BeTrue();
        seq.Name = "Midi retouché"; // des modifications en cours : un refus ne doit pas les effacer

        // Entre la lecture et le geste, un autre poste l'a posee sur une case de la grille : le serveur refuse (409).
        var cell = (await demo.GetGridAsync(1)).First(g => g.DayOfWeek == 1 && g.Hour == 12 && g.Rotation == GridRotation.Default);
        await demo.SetGridAsync(1, new[] { cell with { MusicTemplateId = midi.Id } });
        const string Reason = "La séquence MIDI est affectée à 1 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.";

        post.AnswerNextDialog(confirm: true);
        var run = seq.DeleteCommand.ExecuteAsync(null);
        for (int i = 0; i < 50 && post.Dialogs.Current is not { IsInfo: true }; i++) post.Tick();
        // La reponse a la confirmation : la phrase du serveur en entier, dans la fenetre.
        var info = post.Dialogs.Current!;
        info.IsInfo.Should().BeTrue();
        info.Question.Should().Be("Séquence MIDI non supprimée");
        info.Detail.Should().Be(Reason);
        post.Shot("supprimer-sequence-refus-1280x720", ShotsDir);
        info.ConfirmCommand.Execute(null);
        post.Wait(run);
        ProgrammingTests.Settle(post, 2);

        demo.TemplateDeleteCalls.Should().Be(1);
        seq.Status.Should().Be("Séquence MIDI non supprimée : " + Reason, "la raison du serveur, telle quelle");
        seq.Status.ToLowerInvariant().Should().NotContain("refus", "le poste n'invente pas de « refusé »");
        seq.HasError.Should().BeTrue();
        seq.Sequences.Should().Contain(t => t.Code == "MIDI");
        seq.Selected!.Id.Should().Be(midi.Id, "elle reste affichée");
        seq.Name.Should().Be("Midi retouché", "les modifications en cours restent à l'écran");
        seq.IsDirty.Should().BeTrue();
        // La liste relue dit maintenant pourquoi : le bouton est grise avec la meme raison.
        seq.DeleteCommand.CanExecute(null).Should().BeFalse();
        seq.DeleteReason.Should().Be(Reason);
        var button = In<Button>(post, "DeleteButton");
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be(Reason);
        In<TextBlock>(post, "DeleteReason").Text.Should().Be("Ne peut pas être supprimée. " + Reason);
        In<TextBlock>(post, "StatusLine").Text.Should().Be(seq.Status);
    }

    // ------------------------------------------------------------------ la grille de ce poste libere ou retient une sequence

    [AvaloniaFact]
    public async Task Writing_the_grid_on_this_post_updates_the_button_without_waiting_for_a_reload()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        Create(post, seq, "MIDI", "Midi");
        seq.DeleteCommand.CanExecute(null).Should().BeTrue();

        // Posee sur une case dans l'onglet GRILLE et enregistree : de retour dans SÉQUENCES, le bouton est grise avec la raison.
        prog.SelectedTab = ProgrammingTab.Grid;
        ProgrammingTests.Settle(post);
        var grid = prog.Grid;
        grid.SelectOnlyCommand.Execute(grid.Cell(1, 12));
        grid.SelectedSequence = grid.Sequences.First(s => s.Code == "MIDI");
        grid.AssignSequenceCommand.Execute(null);
        post.Wait(grid.SaveCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 3);
        grid.DirtyCount.Should().Be(0);
        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        seq.Selected!.Code.Should().Be("MIDI");
        seq.DeleteCommand.CanExecute(null).Should().BeFalse("la grille de ce poste vient de la poser sur une case");
        seq.DeleteReason.Should().Be("La séquence MIDI est affectée à 1 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.");
        seq.UsageText.Should().Contain("1 case de la grille");

        // Retiree de la case et enregistree : elle peut partir.
        prog.SelectedTab = ProgrammingTab.Grid;
        ProgrammingTests.Settle(post);
        grid.SelectOnlyCommand.Execute(grid.Cell(1, 12));
        grid.SelectedSequence = SequenceChoice.None;
        grid.AssignSequenceCommand.Execute(null);
        post.Wait(grid.SaveCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 3);
        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        seq.DeleteCommand.CanExecute(null).Should().BeTrue("plus aucune case ne la cite");
        In<Button>(post, "DeleteButton").IsEffectivelyEnabled.Should().BeTrue();
        seq.HasDeleteReason.Should().BeFalse();
    }

    // ------------------------------------------------------------------ serveur plus ancien

    [AvaloniaFact]
    public async Task A_server_older_than_1_28_greys_the_button_says_it_is_too_old_and_is_never_asked()
    {
        await using var post = new DemoPost(1600, 900);
        var demo = Demo(post);
        demo.DeletesSequences = false; // comme un serveur 1.27 : pas de DeleteBlockers, pas de route
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        Create(post, seq, "MIDI", "Midi");
        seq.Selected!.DeleteBlockers.Should().BeNull();
        seq.DeleteBlockers.Should().BeNull();
        seq.DeleteCommand.CanExecute(null).Should().BeFalse("ce serveur ne sait pas supprimer une séquence");
        seq.DeleteReason.Should().Be(SequenceDeletion.TooOld);
        SequenceDeletion.TooOld.Should().Contain("trop ancien").And.Contain("1.28").And.Contain("mettez-le à jour");
        var button = In<Button>(post, "DeleteButton");
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be(SequenceDeletion.TooOld);
        In<TextBlock>(post, "DeleteReason").Text.Should().Be("Ne peut pas être supprimée. " + SequenceDeletion.TooOld);
        post.Shot("supprimer-serveur-ancien-1600x900", ShotsDir);
        // Enregistrer, dupliquer, creer restent possibles : seul ce geste demande le contrat 1.28.
        seq.DuplicateCommand.CanExecute(null).Should().BeTrue();
        seq.NewCommand.CanExecute(null).Should().BeTrue();
        await seq.DeleteCommand.ExecuteAsync(null);
        demo.TemplateDeleteCalls.Should().Be(0);
        (await Assert.ThrowsAsync<NotSupportedException>(() => demo.DeleteTemplateAsync(1, seq.Selected.Id))).Message.Should().Be(SequenceDeletion.TooOld);
        (await demo.GetTemplatesAsync(1)).Should().Contain(t => t.Code == "MIDI");
    }

    // ------------------------------------------------------------------ la demonstration applique la regle du serveur

    [Fact]
    public async Task The_demo_store_applies_the_server_rule_with_the_server_sentences()
    {
        var demo = new DemoLogStore();
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var free = await demo.SaveTemplateAsync(new MusicTemplateDto(0, 1, "libre", "Libre", null, new[] { new MusicTemplateSlotDto(0, 0, null, new PickSourceDto(4, null, null, null, null, null, null, null)) }));
        (free.Code, free.DeleteBlockers).Should().BeEquivalentTo(("LIBRE", Array.Empty<string>()), "l'enregistrement dit déjà qu'elle peut partir");

        // Chaque usage est nomme, dans l'ordre du serveur : horloges (codes tries), cases de grille (toutes listes et rotations), exceptions de date.
        var clocks = await demo.GetClocksAsync(1);
        foreach (string code in new[] { "WEEKEND", "MATIN" })
        {
            var clock = clocks.Single(c => c.Code == code);
            await demo.SaveClockAsync(clock with { Slots = clock.Slots.Append(new ClockSlotDto(0, 99, ClockSlotKind.Template, "Bloc", 0, 0, null, free.Id, none, null, null)).ToList() });
        }
        await demo.SetGridAsync(1, new[] { new GridAssignmentDto(2, 3, 3, GridRotation.Default, 0, free.Id), new GridAssignmentDto(2, 3, 3, "w1of2", 0, free.Id), new GridAssignmentDto(1, 7, 5, GridRotation.Default, 1, free.Id) });
        var exception = await demo.AddExceptionAsync(1, new GridExceptionDto(0, new DateOnly(2020, 1, 1), null, 3, "Passée", 0, free.Id));
        var expected = SequenceDeletion.Blockers("LIBRE", new[] { "MATIN", "WEEKEND" }, 3, 1);
        expected.Should().HaveCount(3);
        (await demo.GetTemplatesAsync(1)).Single(t => t.Id == free.Id).DeleteBlockers.Should().Equal(expected);

        // Le refus est la premiere raison ; liberee usage par usage, la raison suivante prend la tete, puis elle part.
        (await Assert.ThrowsAsync<InvalidOperationException>(() => demo.DeleteTemplateAsync(1, free.Id))).Message.Should().Be(expected[0]);
        foreach (var clock in (await demo.GetClocksAsync(1)).Where(c => c.Slots.Any(s => s.MusicTemplateId == free.Id)).ToList())
            await demo.SaveClockAsync(clock with { Slots = clock.Slots.Where(s => s.MusicTemplateId != free.Id).ToList() });
        (await Assert.ThrowsAsync<InvalidOperationException>(() => demo.DeleteTemplateAsync(1, free.Id))).Message.Should().Be(expected[1]);
        await demo.SetGridAsync(1, new[] { new GridAssignmentDto(2, 3, 3, GridRotation.Default, 0), new GridAssignmentDto(2, 3, 0, "w1of2", 0), new GridAssignmentDto(1, 7, 5, GridRotation.Default, 1) });
        (await Assert.ThrowsAsync<InvalidOperationException>(() => demo.DeleteTemplateAsync(1, free.Id))).Message.Should().Be(expected[2]);
        await demo.RemoveExceptionAsync(1, exception.Id);
        (await demo.GetTemplatesAsync(1)).Single(t => t.Id == free.Id).DeleteBlockers.Should().BeEmpty();
        (await demo.DeleteTemplateAsync(1, free.Id)).Code.Should().Be("LIBRE");
        (await demo.GetTemplatesAsync(1)).Should().NotContain(t => t.Id == free.Id);
        await Assert.ThrowsAsync<ArgumentException>(() => demo.DeleteTemplateAsync(1, free.Id));
        demo.TemplateDeleteCalls.Should().Be(5);
    }

    // ------------------------------------------------------------------ le magasin de l'API devant un faux serveur

    private const string Station = "/api/stations/RADIO";

    private static MusicTemplateDto Dto(int id, string code, params string[] blockers)
        => new(id, 1, code, "Séquence " + code, null, new[] { new MusicTemplateSlotDto(id * 10, 0, null, new PickSourceDto(1, null, null, null, null, null, null, null)) }, blockers);

    /// <summary>
    /// Un serveur de ce contrat : une station, une categorie et ses sequences (<paramref name="templates"/>, relues a chaque GET : le test les change comme
    /// le ferait le serveur) ; <paramref name="more"/> repond d'abord (la suppression, une panne).
    /// </summary>
    private static FakeApiServer Server(string contract, Func<object> templates, Func<HttpMethod, string, string?, HttpResponseMessage?>? more = null)
        => FakeApiServer.Modern((m, p, b) =>
        {
            if (more?.Invoke(m, p, b) is { } answer) return answer;
            if (m == HttpMethod.Get && p == Station + "/templates") return FakeApiServer.Ok(templates());
            if (m == HttpMethod.Get && p == Station + "/categories") return FakeApiServer.Ok(new[] { new CategoryDto(1, 1, "GOLD", "Gold", ItemKind.Music, null, null) });
            if (m == HttpMethod.Get && (p == Station + "/clocks" || p.StartsWith(Station + "/grid", StringComparison.Ordinal))) return FakeApiServer.Ok(Array.Empty<object>());
            return null;
        }, contract);

    private static async Task<(ApiLogStore Store, SequenceEditorViewModel Vm, StubDialogService Dialogs, ApiClient Api)> Connect(FakeApiServer server, string select, TimeSpan? timeout = null)
    {
        var api = new ApiClient(new Uri("http://serveur.test/"), handler: server, timeout: timeout);
        await api.LoginAsync("julie", "secret");
        var store = new ApiLogStore(api, "RADIO");
        var dialogs = new StubDialogService();
        var vm = new SequenceEditorViewModel(store, dialogs, 1);
        await vm.LoadAsync();
        vm.HasError.Should().BeFalse(vm.Status);
        vm.Selected = vm.Sequences.First(t => t.Code == select);
        await vm.PendingSelection;
        return (store, vm, dialogs, api);
    }

    private static bool IsDelete(FakeApiServer.Seen r, int id) => r.Method == HttpMethod.Delete && r.PathAndQuery == $"{Station}/templates/{id}";

    [Fact]
    public async Task Through_the_api_a_deleted_sequence_comes_back_as_the_server_returns_it_and_the_list_is_reread()
    {
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI"), Dto(3, "SOIR", "La séquence SOIR sert dans les horloges STD : changez ces créneaux d'abord.") };
        var server = Server("1.28", () => list, (m, p, _) =>
        {
            if (m != HttpMethod.Delete || p != Station + "/templates/2") return null;
            var gone = list.Single(t => t.Id == 2);
            list.Remove(gone);
            return FakeApiServer.Ok(gone);
        });
        var (store, vm, dialogs, api) = await Connect(server, "MIDI");
        using var _ = api;
        store.DeletesTemplates.Should().BeTrue();
        vm.DeleteCommand.CanExecute(null).Should().BeTrue();
        int reads = server.Requests.Count(r => r.Method == HttpMethod.Get && r.PathAndQuery == Station + "/templates");

        await vm.DeleteCommand.ExecuteAsync(null);
        server.Requests.Should().ContainSingle(r => IsDelete(r, 2));
        server.Requests.Count(r => r.Method == HttpMethod.Get && r.PathAndQuery == Station + "/templates").Should().Be(reads + 1, "la liste est relue après la suppression");
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Question == "Supprimer la séquence MIDI ?" && c.Severity == ConfirmSeverity.Destructive && c.SafeChoice == "Garder la séquence");
        vm.Sequences.Select(t => t.Code).Should().Equal("AUBE", "SOIR");
        vm.Selected!.Code.Should().Be("SOIR", "la voisine prend sa place");
        vm.DeleteCommand.CanExecute(null).Should().BeFalse("SOIR sert dans une horloge");
        vm.DeleteReason.Should().Contain("horloges STD");
        vm.Status.Should().Be("Séquence MIDI supprimée · les heures déjà générées ne changent pas");
        vm.HasError.Should().BeFalse();
    }

    [Fact]
    public async Task Through_the_api_a_409_is_written_with_the_server_detail_and_never_called_a_refusal_by_the_post()
    {
        const string Detail = "La séquence MIDI est affectée à 3 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.";
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI") };
        var server = Server("1.28", () => list, (m, p, _) =>
        {
            if (m != HttpMethod.Delete || p != Station + "/templates/2") return null;
            list[1] = Dto(2, "MIDI", Detail); // le serveur la voit maintenant sur la grille : sa liste le dira aussi
            return FakeApiServer.Error(HttpStatusCode.Conflict, "opération refusée", Detail);
        });
        var (store, vm, dialogs, api) = await Connect(server, "MIDI");
        using var _ = api;
        vm.DeleteCommand.CanExecute(null).Should().BeTrue("la liste lue disait qu'elle pouvait partir");

        await vm.DeleteCommand.ExecuteAsync(null);
        server.Requests.Should().ContainSingle(r => IsDelete(r, 2));
        vm.Status.Should().Be("Séquence MIDI non supprimée : " + Detail, "le détail du serveur, tel quel");
        vm.Status.Should().NotContain("refus", "ni « refusé », ni l'intitulé technique de l'erreur");
        vm.HasError.Should().BeTrue();
        dialogs.Asked.Should().Contain("Séquence MIDI non supprimée");
        vm.Selected!.Code.Should().Be("MIDI");
        vm.Sequences.Should().HaveCount(2);
        vm.DeleteCommand.CanExecute(null).Should().BeFalse("la liste relue grise le geste");
        vm.DeleteReason.Should().Be(Detail);
        (await Assert.ThrowsAsync<ApiException>(() => store.DeleteTemplateAsync(1, 2))).Status.Should().Be(HttpStatusCode.Conflict);
    }

    [Fact]
    public async Task Through_the_api_a_sequence_already_deleted_elsewhere_leaves_the_list_without_an_error()
    {
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI") };
        var server = Server("1.28", () => list, (m, p, _) =>
        {
            if (m != HttpMethod.Delete || p != Station + "/templates/2") return null;
            list.RemoveAll(t => t.Id == 2); // un autre poste l'a supprimee juste avant
            return FakeApiServer.Error(HttpStatusCode.NotFound, "séquence inconnue", "n° 2 n'est pas une séquence de RADIO");
        });
        var (_, vm, _, api) = await Connect(server, "MIDI");
        using var __ = api;
        await vm.DeleteCommand.ExecuteAsync(null);
        vm.Sequences.Select(t => t.Code).Should().Equal("AUBE");
        vm.Selected!.Code.Should().Be("AUBE");
        vm.Status.Should().Be("Séquence MIDI : déjà supprimée par ailleurs, la liste est relue");
        vm.HasError.Should().BeFalse();
    }

    /// <summary>Une confirmation pendant laquelle il se passe quelque chose (la liste relue par la synchronisation), puis « Supprimer la séquence ».</summary>
    private sealed class ConfirmAfter : IDialogService
    {
        public Func<Task>? Meanwhile;
        public bool Confirm(string title, string message) => true;
        public void Info(string title, string message) { }
        public string? PickFile(string filter, string? initialDirectory = null) => null;
        public async Task<bool> ConfirmAsync(string question, string detail, string verb, ConfirmSeverity severity, string safeChoice = ConfirmRequest.DefaultSafeChoice)
        {
            if (Meanwhile is { } run) await run();
            return true;
        }
    }

    [Fact]
    public async Task A_list_reloaded_while_the_confirmation_is_open_still_deletes_the_sequence_and_shows_its_neighbour()
    {
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI"), Dto(3, "NUIT"), Dto(4, "SOIR") };
        var server = Server("1.28", () => list.ToList(), (m, p, _) =>
        {
            if (m != HttpMethod.Delete || p != Station + "/templates/3") return null;
            var gone = list.Single(t => t.Id == 3);
            list.Remove(gone);
            return FakeApiServer.Ok(gone);
        });
        var api = new ApiClient(new Uri("http://serveur.test/"), handler: server);
        using var _ = api;
        await api.LoginAsync("julie", "secret");
        var dialogs = new ConfirmAfter();
        var vm = new SequenceEditorViewModel(new ApiLogStore(api, "RADIO"), dialogs, 1);
        await vm.LoadAsync();
        vm.Selected = vm.Sequences.Single(t => t.Code == "NUIT");
        await vm.PendingSelection;
        var before = vm.Selected;
        // Pendant la confirmation, un changement venu d'ailleurs fait relire l'onglet : la liste porte de nouveaux objets, la meme sequence reste affichee.
        dialogs.Meanwhile = vm.LoadAsync;

        await vm.DeleteCommand.ExecuteAsync(null);
        vm.Selected.Should().NotBeSameAs(before);
        server.Requests.Should().ContainSingle(r => IsDelete(r, 3));
        vm.Sequences.Select(t => t.Code).Should().Equal("AUBE", "MIDI", "SOIR");
        vm.Selected!.Code.Should().Be("SOIR", "la voisine est celle qui prend sa place, pas la première de la liste");
        vm.Status.Should().Be("Séquence NUIT supprimée · les heures déjà générées ne changent pas");
    }

    [Theory]
    [InlineData("coupure", true)]
    [InlineData("coupure", false)]
    [InlineData("mandataire", true)]
    [InlineData("mandataire", false)]
    [InlineData("erreur interne", true)]
    [InlineData("délai", false)]
    public async Task Without_an_answer_the_list_is_reread_before_anything_is_concluded(string failure, bool deletedAnyway)
    {
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI") };
        var server = Server("1.28", () => list, (m, p, _) =>
        {
            if (m != HttpMethod.Delete || p != Station + "/templates/2") return null;
            if (deletedAnyway) list.RemoveAll(t => t.Id == 2); // le serveur a supprime, sa reponse s'est perdue
            return failure switch
            {
                "coupure" => throw new HttpRequestException("liaison coupée"),
                "mandataire" => new HttpResponseMessage(HttpStatusCode.BadGateway),
                "erreur interne" => new HttpResponseMessage(HttpStatusCode.InternalServerError),
                _ => null,
            };
        });
        if (failure == "délai") server.Latency = p => p == Station + "/templates/2" ? TimeSpan.FromSeconds(30) : TimeSpan.Zero;
        var (store, vm, dialogs, api) = await Connect(server, "MIDI", failure == "délai" ? TimeSpan.FromMilliseconds(300) : null);
        using var _ = api;
        var deleted = new List<int>();
        vm.Deleted += deleted.Add;
        int reads = server.Requests.Count(r => r.Method == HttpMethod.Get && r.PathAndQuery == Station + "/templates");

        await vm.DeleteCommand.ExecuteAsync(null);
        server.Requests.Count(r => IsDelete(r, 2)).Should().Be(1, "le poste ne redemande pas de lui-même une suppression");
        server.Requests.Count(r => r.Method == HttpMethod.Get && r.PathAndQuery == Station + "/templates").Should().Be(reads + 1, "la liste est relue avant de conclure");
        vm.Status.ToLowerInvariant().Should().NotContain("refus").And.NotContain("non supprimée", "le serveur n'a rien dit : le poste ne conclut pas à sa place");
        if (deletedAnyway)
        {
            vm.Sequences.Select(t => t.Code).Should().Equal("AUBE");
            vm.Selected!.Code.Should().Be("AUBE");
            vm.Status.Should().Be("Séquence MIDI supprimée (la réponse du serveur s'était perdue, la liste relue le confirme)");
            vm.HasError.Should().BeFalse();
            deleted.Should().Equal(2);
        }
        else
        {
            vm.Sequences.Select(t => t.Code).Should().Equal("AUBE", "MIDI");
            vm.Selected!.Code.Should().Be("MIDI");
            vm.Status.Should().Be("Le serveur n'a pas répondu à temps. La séquence MIDI est toujours dans la liste relue : recommencez si elle doit partir.");
            vm.HasError.Should().BeTrue();
            dialogs.Asked.Should().Contain("Séquence MIDI : pas de réponse du serveur");
            vm.DeleteCommand.CanExecute(null).Should().BeTrue("elle peut toujours partir : l'opérateur recommence");
            deleted.Should().BeEmpty();
        }
        // Le magasin, lui, ne dit jamais qu'un silence est un refus.
        if (failure != "délai" && !deletedAnyway) await Assert.ThrowsAsync<SequenceDeleteUnknownException>(() => store.DeleteTemplateAsync(1, 2));
    }

    [Fact]
    public async Task When_the_server_stops_answering_altogether_the_post_says_it_does_not_know()
    {
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI") };
        var server = Server("1.28", () => list);
        var (_, vm, dialogs, api) = await Connect(server, "MIDI");
        using var __ = api;
        server.Fault = new HttpRequestException("serveur injoignable");

        await vm.DeleteCommand.ExecuteAsync(null);
        vm.Status.Should().Be("Le serveur ne répond pas : la séquence MIDI est peut-être supprimée. La liste n'a pas pu être relue ; vérifiez-la avant de recommencer.");
        vm.Status.ToLowerInvariant().Should().NotContain("refus");
        vm.HasError.Should().BeTrue();
        dialogs.Asked.Should().Contain("Séquence MIDI : pas de réponse du serveur");
        vm.Sequences.Select(t => t.Code).Should().Equal(new[] { "AUBE", "MIDI" }, "sans relecture, la liste reste telle quelle");
        vm.Selected!.Code.Should().Be("MIDI");
        vm.IsBusy.Should().BeFalse();
    }

    [Fact]
    public async Task A_server_older_than_1_28_is_never_asked_to_delete_and_the_post_says_why()
    {
        // Un serveur 1.27 ne connait pas DeleteBlockers : le champ est absent du JSON.
        object Old(int id, string code) => new { id, stationId = 1, code, name = "Séquence " + code, notes = (string?)null, slots = new[] { new { id = id * 10, position = 0, label = (string?)null, source = new { categoryId = 1 }, block = 1 } } };
        var server = Server("1.27", () => new[] { Old(1, "AUBE"), Old(2, "MIDI") });
        var (store, vm, _, api) = await Connect(server, "MIDI");
        using var __ = api;
        store.DeletesTemplates.Should().BeFalse();
        vm.Selected!.DeleteBlockers.Should().BeNull();
        vm.DeleteCommand.CanExecute(null).Should().BeFalse();
        vm.DeleteReason.Should().Be(SequenceDeletion.TooOld);
        vm.DeleteHint.Should().Be(SequenceDeletion.TooOld);
        vm.DeleteReasonLine.Should().Be("Ne peut pas être supprimée. " + SequenceDeletion.TooOld);
        await vm.DeleteCommand.ExecuteAsync(null);
        (await Assert.ThrowsAsync<NotSupportedException>(() => store.DeleteTemplateAsync(1, 2))).Message.Should().Be(SequenceDeletion.TooOld);
        server.Requests.Should().NotContain(r => r.Method == HttpMethod.Delete, "jamais de route inconnue d'un serveur ancien");
        // Le reste de l'onglet marche comme avant : la sequence se lit et s'enregistre.
        vm.Blocks.Should().ContainSingle().Which.Slots.Should().ContainSingle();
    }

    [Fact]
    public async Task A_server_that_announces_1_28_without_the_route_or_the_reasons_is_tolerated()
    {
        // La copie du serveur gardee dans ce depot : contrat 1.28 annonce, sequences sans DeleteBlockers, pas de route DELETE (404 du routage, sans corps).
        object Bare(int id, string code) => new { id, stationId = 1, code, name = "Séquence " + code, notes = (string?)null, slots = new[] { new { id = id * 10, position = 0, label = (string?)null, source = new { categoryId = 1 }, block = 1 } } };
        var server = Server("1.28", () => new[] { Bare(1, "AUBE"), Bare(2, "MIDI") });
        var (store, vm, _, api) = await Connect(server, "MIDI");
        using var __ = api;
        store.DeletesTemplates.Should().BeTrue("le contrat annoncé suffit au magasin");
        vm.DeleteBlockers.Should().BeNull("le serveur ne dit pas ce qui la retient");
        vm.DeleteCommand.CanExecute(null).Should().BeFalse("sans ses raisons, le poste ne demande rien");
        vm.DeleteReason.Should().Be(SequenceEditorViewModel.DeleteNotToldHint);
        server.Requests.Should().NotContain(r => r.Method == HttpMethod.Delete);

        // Les raisons sont la mais pas la route : le 404 sans corps n'est ni un refus ni une suppression.
        var list = new List<MusicTemplateDto> { Dto(1, "AUBE"), Dto(2, "MIDI") };
        var half = Server("1.28", () => list);
        var (store2, vm2, dialogs2, api2) = await Connect(half, "MIDI");
        using var ___ = api2;
        vm2.DeleteCommand.CanExecute(null).Should().BeTrue();
        await vm2.DeleteCommand.ExecuteAsync(null);
        half.Requests.Should().ContainSingle(r => IsDelete(r, 2));
        vm2.Status.Should().Be("Séquence MIDI non supprimée : " + ApiLogStore.TemplateDeleteRouteMissing);
        vm2.Status.ToLowerInvariant().Should().NotContain("refus");
        vm2.Sequences.Should().HaveCount(2);
        vm2.Selected!.Code.Should().Be("MIDI");
        dialogs2.Asked.Should().Contain("Séquence MIDI non supprimée");
        (await Assert.ThrowsAsync<NotSupportedException>(() => store2.DeleteTemplateAsync(1, 2))).Message.Should().Be(ApiLogStore.TemplateDeleteRouteMissing);
    }

    // ------------------------------------------------------------------ relecture : ce que ce poste n'a pas encore enregistre

    /// <summary>Le cas du relecteur : HORLOGES, la sequence choisie dans un creneau sans enregistrer, puis SÉQUENCES.</summary>
    [AvaloniaFact]
    public async Task An_unsaved_clock_citing_the_sequence_greys_delete_with_its_reason_until_it_is_saved_or_abandoned()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        var midi = Create(post, seq, "MIDI", "Midi");
        seq.DeleteCommand.CanExecute(null).Should().BeTrue();

        prog.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post);
        var clocks = prog.Clocks;
        clocks.SelectClock(1); // STD
        ProgrammingTests.Settle(post, 2);
        var slot = clocks.Slots.First(s => s.Kind == ClockSlotKind.Template);
        slot.Template = clocks.Sequences.Single(s => s.Code == "MIDI");
        clocks.IsDirty.Should().BeTrue();

        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        seq.Selected!.Id.Should().Be(midi.Id);
        var reason = SequenceEditorViewModel.UnsavedClockCites("STD");
        reason.Should().Be("L'horloge STD, non enregistrée, la cite : enregistrez-la ou annulez ses modifications d'abord (onglet HORLOGES).");
        seq.DeleteCommand.CanExecute(null).Should().BeFalse("le serveur ne le sait pas encore, ce poste si");
        seq.DeleteReason.Should().Be(reason);
        seq.DeleteBlockers.Should().Equal(reason);
        seq.IsUnused.Should().BeFalse("ce poste la cite : pas « INUTILISÉE »");
        seq.UsageText.Should().Contain("modification en cours");
        var button = In<Button>(post, "DeleteButton");
        button.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(button).Should().Be(reason);
        In<TextBlock>(post, "DeleteReason").Text.Should().Be("Ne peut pas être supprimée. " + reason);
        await seq.DeleteCommand.ExecuteAsync(null);
        Demo(post).TemplateDeleteCalls.Should().Be(0, "le geste grisé ne demande rien");
        post.Shot("supprimer-horloge-non-enregistree-1600x900", ShotsDir);

        // L'horloge abandonnee : le bouton revient.
        prog.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post);
        clocks.RevertCommand.Execute(null);
        clocks.IsDirty.Should().BeFalse();
        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        seq.DeleteCommand.CanExecute(null).Should().BeTrue();
        seq.HasDeleteReason.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Unsaved_grid_cells_citing_the_sequence_grey_delete_until_they_are_saved_or_abandoned()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        Create(post, seq, "MIDI", "Midi");
        prog.SelectedTab = ProgrammingTab.Grid;
        ProgrammingTests.Settle(post);
        var grid = prog.Grid;
        foreach (int hour in new[] { 12, 13 })
        {
            grid.SelectOnlyCommand.Execute(grid.Cell(1, hour));
            grid.SelectedSequence = grid.Sequences.First(s => s.Code == "MIDI");
            grid.AssignSequenceCommand.Execute(null);
        }
        grid.DirtyCount.Should().Be(2);

        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        seq.DeleteCommand.CanExecute(null).Should().BeFalse();
        seq.DeleteReason.Should().Be(SequenceEditorViewModel.UnsavedGridCites(2));
        // Abandonnees dans la grille : le bouton se relit tout seul (sans changer d'onglet).
        grid.RevertCommand.Execute(null);
        post.Tick(2);
        seq.DeleteCommand.CanExecute(null).Should().BeTrue();
        In<Button>(post, "DeleteButton").IsEffectivelyEnabled.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task After_a_deletion_the_clock_and_grid_choices_are_reread_and_a_modified_clock_keeps_its_changes()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var seq = prog.Sequences;
        Create(post, seq, "MIDI", "Midi");
        Create(post, seq, "ZEN", "Zen");
        // HORLOGES et GRILLE ouverts apres la creation : leurs listes proposent les deux.
        prog.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post);
        prog.SelectedTab = ProgrammingTab.Grid;
        ProgrammingTests.Settle(post);
        var clocks = prog.Clocks;
        clocks.Sequences.Select(s => s.Code).Should().Contain(new[] { "MIDI", "ZEN" });
        prog.Grid.Sequences.Select(s => s.Code).Should().Contain(new[] { "MIDI", "ZEN" });

        // Horloge propre : relue entiere.
        prog.SelectedTab = ProgrammingTab.Sequences;
        ProgrammingTests.Settle(post);
        Select(post, seq, "MIDI");
        post.AnswerNextDialog(confirm: true);
        post.Wait(seq.DeleteCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 3);
        clocks.Sequences.Select(s => s.Code).Should().NotContain("MIDI", "les horloges relisent leurs séquences");
        prog.Grid.Sequences.Select(s => s.Code).Should().NotContain("MIDI");

        // Horloge modifiee (sans rapport avec ZEN) : ses listes de choix sont relues, ses modifications restent.
        clocks.Name = "Standard retouché";
        clocks.IsDirty.Should().BeTrue();
        Select(post, seq, "ZEN");
        post.AnswerNextDialog(confirm: true);
        post.Wait(seq.DeleteCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post, 3);
        clocks.Sequences.Select(s => s.Code).Should().NotContain("ZEN");
        clocks.IsDirty.Should().BeTrue();
        clocks.Name.Should().Be("Standard retouché");
    }

    /// <summary>Supprimee par un autre poste pendant que celui-ci la cite dans une horloge et une case non enregistrees : elle se dit supprimee, jamais par son numero.</summary>
    [AvaloniaFact]
    public async Task A_sequence_deleted_elsewhere_is_named_deleted_in_the_clock_and_the_grid_never_by_its_number()
    {
        await using var post = new DemoPost(1600, 900);
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Sequences);
        var midi = Create(post, prog.Sequences, "MIDI", "Midi");
        prog.SelectedTab = ProgrammingTab.Clocks;
        ProgrammingTests.Settle(post);
        var clocks = prog.Clocks;
        clocks.SelectClock(1);
        ProgrammingTests.Settle(post, 2);
        var slot = clocks.Slots.First(s => s.Kind == ClockSlotKind.Template);
        slot.Template = clocks.Sequences.Single(s => s.Code == "MIDI");
        prog.SelectedTab = ProgrammingTab.Grid;
        ProgrammingTests.Settle(post);
        var grid = prog.Grid;
        grid.SelectOnlyCommand.Execute(grid.Cell(1, 12));
        grid.SelectedSequence = grid.Sequences.First(s => s.Code == "MIDI");
        grid.AssignSequenceCommand.Execute(null);

        await Demo(post).DeleteTemplateAsync(1, midi.Id); // un autre poste : rien d'enregistre ne la citait
        await clocks.RefreshSequencesAsync();
        await grid.RefreshSequencesAsync();
        slot.Template.IsDeleted.Should().BeTrue();
        slot.Template.Id.Should().Be(midi.Id, "l'horloge garde ce qu'elle citait : le serveur refusera de l'enregistrer, avec sa phrase");
        slot.SourceText.Should().Contain(SequenceChoice.DeletedCode);
        clocks.IsDirty.Should().BeTrue("les modifications restent");
        clocks.Sequences.Should().NotContain(s => s.Id == midi.Id);
        var cell = grid.Cell(1, 12);
        cell.SequenceCode.Should().Be("supprimée");
        cell.Tooltip.Should().Contain("séquence supprimée").And.NotContain($"#{midi.Id}");
    }

    // ------------------------------------------------------------------ relecture : la suppression en vol

    private static MusicTemplateDto Plain(int id, string code)
        => new(id, 1, code, "Séquence " + code, null, new[] { new MusicTemplateSlotDto(id * 10, 0, null, new PickSourceDto(1, null, null, null, null, null, null, null)) }, Array.Empty<string>());

    /// <summary>Magasin dont on retient la reponse de la suppression et certaines lectures de la liste (ordre des reponses force).</summary>
    private sealed class GatedStore : ILogStore
    {
        public readonly List<MusicTemplateDto> Templates = new() { Plain(1, "AUBE"), Plain(2, "MIDI"), Plain(3, "NUIT"), Plain(4, "SOIR") };
        /// <summary>Lecture de la liste numero n (a partir de 1) retenue par cette porte.</summary>
        public readonly Dictionary<int, TaskCompletionSource> ReadGates = new();
        public TaskCompletionSource? DeleteGate;
        public Exception? DeleteAnswer;
        public Action? OnDeleteCalled;
        public bool FailReads;
        public int Reads;
        public bool DeletesTemplates => true;

        public async Task<IReadOnlyList<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default)
        {
            int n = ++Reads;
            if (ReadGates.TryGetValue(n, out var gate)) await gate.Task;
            if (FailReads) throw new HttpRequestException("liaison coupée");
            return Templates.ToList();
        }

        public async Task<MusicTemplateDto> DeleteTemplateAsync(int stationId, int templateId, CancellationToken ct = default)
        {
            var gone = Templates.Single(t => t.Id == templateId);
            Templates.Remove(gone); // le serveur a supprime ; la reponse est en route
            OnDeleteCalled?.Invoke();
            if (DeleteGate is { } gate) await gate.Task;
            if (DeleteAnswer is { } ex) throw ex;
            return gone;
        }

        /// <summary>Numeros envoyes par « Enregistrer ».</summary>
        public readonly List<int> SavedIds = new();

        /// <summary>Comme le serveur : un numero qui n'existe plus est refuse (409), le numero 0 cree une sequence.</summary>
        public Task<MusicTemplateDto> SaveTemplateAsync(MusicTemplateDto template, CancellationToken ct = default)
        {
            SavedIds.Add(template.Id);
            if (template.Id > 0 && Templates.All(t => t.Id != template.Id))
                throw new ApiException(HttpStatusCode.Conflict, new ApiErrorDto("opération refusée", $"La séquence {template.Code} (n° {template.Id}) n'existe plus dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer)."), null);
            var saved = template with { Id = template.Id > 0 ? template.Id : Templates.Max(t => t.Id) + 1, DeleteBlockers = Array.Empty<string>() };
            Templates.RemoveAll(t => t.Id == saved.Id);
            Templates.Add(saved);
            return Task.FromResult(saved);
        }

        public Task<IReadOnlyList<CategoryDto>> GetCategoriesAsync(int stationId, CancellationToken ct = default)
            => Task.FromResult<IReadOnlyList<CategoryDto>>(new[] { new CategoryDto(1, 1, "GOLD", "Gold", ItemKind.Music, null, null) });
        public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<LogHourDto>>(Array.Empty<LogHourDto>());
        public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => throw new NotSupportedException();
    }

    private static async Task<(GatedStore Store, SequenceEditorViewModel Vm)> OpenGatedAsync(string select = "NUIT")
    {
        var store = new GatedStore();
        var vm = new SequenceEditorViewModel(store, new StubDialogService(), 1);
        await vm.LoadAsync();
        vm.Selected = vm.Sequences.Single(t => t.Code == select);
        await vm.PendingSelection;
        return (store, vm);
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task While_the_deletion_waits_for_the_server_the_tab_stays_busy_and_a_sync_reload_waits_for_it(bool answerLost)
    {
        var (store, vm) = await OpenGatedAsync();
        store.DeleteGate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        if (answerLost) store.DeleteAnswer = new SequenceDeleteUnknownException();
        Task? echo = null;
        store.OnDeleteCalled = () => echo = vm.LoadAsync(); // l'echo de synchronisation de sa propre suppression
        var delete = vm.DeleteCommand.ExecuteAsync(null);
        await echo!;
        // L'echo a fini, la suppression non : l'onglet reste occupe, la saisie inactive, la sequence affichee n'a pas change.
        vm.IsBusy.Should().BeTrue("la suppression attend toujours sa réponse");
        vm.IsDeleting.Should().BeTrue();
        vm.IsEditable.Should().BeFalse();
        vm.Code.Should().Be("NUIT");
        vm.Status.Should().Be("Suppression de la séquence NUIT…");
        foreach (var command in new System.Windows.Input.ICommand[] { vm.SaveCommand, vm.NewCommand, vm.DuplicateCommand, vm.DeleteCommand })
            command.CanExecute(null).Should().BeFalse();
        int readsBefore = store.Reads;

        store.DeleteGate.SetResult();
        await delete;
        vm.IsBusy.Should().BeFalse();
        vm.IsEditable.Should().BeTrue();
        vm.Sequences.Select(t => t.Code).Should().Equal("AUBE", "MIDI", "SOIR");
        vm.Selected!.Code.Should().Be("SOIR");
        vm.Code.Should().Be("SOIR");
        vm.Status.Should().StartWith("Séquence NUIT supprimée", "la relecture demandée pendant la suppression ne l'efface pas");
        store.Reads.Should().Be(readsBefore + 2, "la relecture de la suppression, puis celle demandée pendant qu'elle attendait");
    }

    [Theory]
    [InlineData(false)]
    [InlineData(true)]
    public async Task A_sequence_opened_and_edited_while_the_deletion_waits_stays_with_its_edits(bool answerLost)
    {
        var (store, vm) = await OpenGatedAsync();
        store.DeleteGate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        if (answerLost) store.DeleteAnswer = new SequenceDeleteUnknownException();
        var delete = vm.DeleteCommand.ExecuteAsync(null);
        // L'ecran rend la saisie inactive ; un modele pilote quand meme (ou un autre chemin) ouvre AUBE et la retouche pendant le vol.
        vm.Selected = vm.Sequences.Single(t => t.Code == "AUBE");
        await vm.PendingSelection;
        vm.Name = "Aube retouchée";
        vm.Notes = "dix secondes de travail";
        store.DeleteGate.SetResult();
        await delete;
        vm.Selected!.Code.Should().Be("AUBE", "la voisine ne remplace que la séquence supprimée");
        (vm.Name, vm.Notes, vm.IsDirty).Should().Be(("Aube retouchée", "dix secondes de travail", true), "rien n'est perdu en silence");
        vm.Sequences.Select(t => t.Code).Should().NotContain("NUIT");
    }

    [Fact]
    public async Task A_reload_that_finishes_after_the_operator_started_editing_keeps_the_edits()
    {
        var (store, vm) = await OpenGatedAsync("SOIR");
        var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        store.ReadGates[store.Reads + 1] = gate;
        var reload = vm.LoadAsync(); // changement venu d'ailleurs : relecture lente
        vm.Name = "Soir retouché";
        gate.SetResult();
        await reload;
        (vm.Code, vm.Name, vm.IsDirty).Should().Be(("SOIR", "Soir retouché", true));
        vm.Selected!.Code.Should().Be("SOIR");

        // « Recharger » du bandeau : l'operateur accepte de perdre ses modifications, la version du serveur les remplace.
        vm.DiscardEdits();
        await vm.LoadAsync();
        (vm.Name, vm.IsDirty).Should().Be(("Séquence SOIR", false));
    }

    [Fact]
    public async Task Two_reloads_at_once_never_double_the_list_and_the_latest_wins()
    {
        var (store, vm) = await OpenGatedAsync();
        var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        store.ReadGates[store.Reads + 1] = gate;
        var slow = vm.LoadAsync();
        store.Templates.Add(Plain(5, "ZEN"));
        await vm.LoadAsync(); // l'echo ordinaire de la synchronisation, pendant la premiere
        gate.SetResult();
        await slow;
        vm.Sequences.Select(t => t.Code).Should().Equal(new[] { "AUBE", "MIDI", "NUIT", "SOIR", "ZEN" }, "jamais « 9 séquences » : la relecture la plus récente fait foi");
        vm.Status.Should().StartWith("5 séquences");
        vm.IsBusy.Should().BeFalse();
    }

    /// <summary>
    /// Deuxieme relecture : un autre poste supprime la sequence que celui-ci est en train de modifier, puis la liste se relit (synchronisation, ou
    /// une grille enregistree ici). Le poste le dit tout de suite ; « Enregistrer » envoie toujours son numero (le serveur refuse : « n'existe
    /// plus… Dupliquer »), jamais 0 qui la recreerait en silence ; « Dupliquer » la garde comme nouvelle sequence, avec les modifications.
    /// </summary>
    [Theory]
    [InlineData("synchronisation")]
    [InlineData("grille enregistrée ici")]
    public async Task A_sequence_deleted_elsewhere_while_being_edited_is_never_recreated_silently(string reread)
    {
        var (store, vm) = await OpenGatedAsync();
        vm.Name = "Nuit retouchée";
        store.Templates.RemoveAll(t => t.Code == "NUIT"); // un autre poste l'a supprimee
        if (reread == "synchronisation") await vm.LoadAsync(); else await vm.RefreshUsageAsync();

        vm.EditedGone.Should().BeTrue();
        vm.Selected.Should().BeNull();
        (vm.Code, vm.Name, vm.IsDirty, vm.IsNew).Should().Be(("NUIT", "Nuit retouchée", true, false), "le formulaire reste, modifications comprises");
        vm.Status.Should().Be(SequenceEditorViewModel.EditedGoneText("NUIT"));
        vm.HasError.Should().BeTrue();
        vm.UsageText.Should().Be(SequenceEditorViewModel.EditedGoneText("NUIT"));
        vm.IsUnused.Should().BeFalse();

        // « Enregistrer » : le numero de la sequence editee, le serveur dit pourquoi ; rien n'est recree.
        await vm.SaveCommand.ExecuteAsync(null);
        store.SavedIds.Should().Equal(3);
        vm.Status.Should().Contain("n'existe plus").And.Contain("Dupliquer");
        vm.HasError.Should().BeTrue();
        store.Templates.Select(t => t.Code).Should().NotContain("NUIT");

        // « Dupliquer » : une nouvelle sequence, modifications et code gardes, puis enregistree pour de bon.
        vm.DuplicateCommand.CanExecute(null).Should().BeTrue();
        vm.DuplicateCommand.Execute(null);
        (vm.IsNew, vm.Code, vm.Name, vm.EditedGone).Should().Be((true, "NUIT", "Nuit retouchée", false));
        await vm.SaveCommand.ExecuteAsync(null);
        store.SavedIds.Should().Equal(3, 0);
        vm.Selected!.Code.Should().Be("NUIT");
        vm.Selected.Id.Should().NotBe(3, "une nouvelle séquence, sous un nouveau numéro, voulue par l'opérateur");
        vm.Status.Should().StartWith("Séquence NUIT enregistrée");
    }

    [Fact]
    public async Task Abandoning_the_edits_of_a_sequence_deleted_elsewhere_opens_a_new_sequence()
    {
        var (store, vm) = await OpenGatedAsync();
        vm.Name = "Nuit retouchée";
        store.Templates.RemoveAll(t => t.Code == "NUIT");
        await vm.LoadAsync();
        vm.EditedGone.Should().BeTrue();
        vm.RevertCommand.Execute(null);
        (vm.IsNew, vm.IsDirty, vm.EditedGone).Should().Be((true, false, false));
        store.SavedIds.Should().BeEmpty();
    }

    [Fact]
    public async Task Deleted_but_the_list_cannot_be_reread_it_leaves_the_list_and_the_neighbour_is_shown()
    {
        var (store, vm) = await OpenGatedAsync();
        store.OnDeleteCalled = () => store.FailReads = true; // la reponse arrive, la liaison tombe juste apres
        await vm.DeleteCommand.ExecuteAsync(null);
        vm.Sequences.Select(t => t.Code).Should().Equal("AUBE", "MIDI", "SOIR");
        vm.Selected!.Code.Should().Be("SOIR");
        vm.Status.Should().Be("Séquence NUIT supprimée · les heures déjà générées ne changent pas");
        vm.HasError.Should().BeFalse();
    }

    /// <summary>Un magasin a une seule sequence, que rien n'utilise.</summary>
    private sealed class OneSequenceStore : ILogStore
    {
        private readonly List<MusicTemplateDto> _templates = new() { Dto(1, "SEULE") };
        public bool DeletesTemplates => true;
        public Task<IReadOnlyList<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<MusicTemplateDto>>(_templates.ToList());
        public Task<MusicTemplateDto> DeleteTemplateAsync(int stationId, int templateId, CancellationToken ct = default)
        {
            var gone = _templates.Single(t => t.Id == templateId);
            _templates.Remove(gone);
            return Task.FromResult(gone);
        }
        public Task<IReadOnlyList<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default) => Task.FromResult<IReadOnlyList<LogHourDto>>(Array.Empty<LogHourDto>());
        public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool overwrite, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, CancellationToken ct = default) => throw new NotSupportedException();
    }
}
