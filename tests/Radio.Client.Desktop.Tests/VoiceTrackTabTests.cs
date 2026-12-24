using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Programming;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Voix preparees a l'avance (contrat 1.13, complement ADR-0014 du 2026-11-02) dans le poste : onglet VOICE TRACK de la Programmation (liste
/// par heure, totaux, filtre, enregistrer, reenregistrer, vider, ouvrir dans le LOG, la suite avec « 3 / 12 », passer et arreter), droits
/// (animateur : cet onglet seulement ; observateur : lecture), creneau Voice track des horloges (cadran, refus dans une horloge d'ecran),
/// emplacements du LOG. Demonstration : demain porte 24 emplacements (de 7 h a 18 h, deux par heure), dont 4 deja enregistres (9 h, 12 h,
/// 15 h, 18 h). Captures 1600 × 900 et 1280 × 720 (dossier RADIO_SHOTS_DIR_VT).
/// </summary>
public sealed class VoiceTrackTabTests
{
    private static ProgrammingScreenViewModel OpenTomorrow(DemoPost post)
    {
        var prog = ProgrammingTests.Open(post, ProgrammingTab.VoiceTracks);
        post.Wait(prog.VoicePage.GoTomorrowCommand.ExecuteAsync(null));
        ProgrammingTests.Settle(post);
        return prog;
    }

    private static void Key(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick(2);
    }

    /// <summary>Une prise simulee (micro tout de suite, quelques instants, F12) validee par Ctrl+S.</summary>
    private static void TakeAndCommit(DemoPost post)
    {
        var vt = post.Shell.VoiceTrack.Track!;
        Key(post, Avalonia.Input.Key.M);
        vt.IsRecording.Should().BeTrue("M ouvre le micro");
        for (int i = 0; i < 15; i++) { post.Wait(Task.Delay(15)); post.Tick(2); }
        Key(post, Avalonia.Input.Key.F12);
        vt.IsDone.Should().BeTrue("F12 : fin de la prise");
        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        ProgrammingTests.Settle(post, 8);
    }

    private static List<VoiceTrackItemRow> Items(ProgrammingScreenViewModel prog) => prog.VoicePage.Rows.OfType<VoiceTrackItemRow>().ToList();

    // ================================================================== liste, totaux, filtre

    [AvaloniaFact]
    public async Task The_tab_lists_tomorrows_voices_by_hour_with_totals_states_and_context()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var prog = OpenTomorrow(post);
            var page = prog.VoicePage;
            prog.Tabs.Select(t => t.Label).Should().Equal("LOG", "GRILLE", "HORLOGES", "SÉQUENCES", "RÈGLES", "CAMPAGNES", "VOICE TRACK");
            var tab = prog.Tabs.Single(t => t.Tab == ProgrammingTab.VoiceTracks);
            tab.Gesture.Should().Be(ShortcutCatalog.Display("Alt+D7"));
            tab.CountText.Should().Be("20", "le compte des voix a enregistrer s'ecrit sur l'onglet");
            page.IsTomorrow.Should().BeTrue();
            page.TotalsText.Should().Be("20 à enregistrer · 28 enregistrées · 5:40 de voix", "4 emplacements deja remplis et la voix posee de chaque heure");

            var hours = page.Rows.OfType<VoiceTrackHourRow>().ToList();
            hours.Should().HaveCount(24, "chaque heure porte la voix posee de la demonstration ; de 7 h a 18 h, deux emplacements en plus");
            hours[0].CountText.Should().Be("1 voix · tout est enregistré");
            var seven = hours.Single(r => r.Label == "07:00");
            seven.ClockName.Should().Be("Standard musique + habillage");
            seven.CountText.Should().Be("3 voix · 2 à enregistrer");
            hours.Should().OnlyContain(r => !r.IsReadOnly, "demain se prepare");

            var items = Items(prog);
            items.Should().HaveCount(48);
            var first = page.SelectedItem!;
            first.StateText.Should().Be("À ENREGISTRER");
            first.Label.Should().Be("VT après l'ouverture");
            first.DurationText.Should().Be("0:20 prévues");
            first.ContextText.Should().StartWith("fin de « ").And.Contain(" → début de « ");
            first.HasPrevious.Should().BeTrue();
            first.HasNext.Should().BeTrue();
            first.TimeText.Should().StartWith("07:", "la premiere voix a faire est choisie");
            items.Count(i => i.IsOverlay).Should().Be(24);
            items.First(i => i.IsOverlay).ContextText.Should().StartWith("pendant « ");
            var recorded = items.First(i => i.IsRecorded && i.IsSlot);
            recorded.StateText.Should().Be("ENREGISTRÉE");
            recorded.RecordedText.Should().StartWith("par julie · ");
            recorded.DurationText.Should().Be("0:18 sur 0:20");
            page.RecordCommand.CanExecute(null).Should().BeTrue();
            page.RecordNextCommand.CanExecute(null).Should().BeTrue();
            post.ShotVt($"voice-track-demain-{w}x{h}").Should().NotBeNullOrEmpty();

            page.OnlyToRecord = true;
            post.Tick(3);
            Items(prog).Should().HaveCount(20).And.OnlyContain(i => i.IsToRecord, "« seulement à enregistrer »");
            page.Rows.OfType<VoiceTrackHourRow>().Should().HaveCount(12, "de 7 h a 18 h, chaque heure a encore sa voix de retour d'ecran a faire");
            page.ShowAllDone.Should().BeFalse();
            if (w == 1600) post.ShotVt("voice-track-a-enregistrer-1600x900");
        }
    }

    [AvaloniaFact]
    public async Task The_day_bar_moves_the_period_and_empty_days_say_what_to_do()
    {
        await using var post = new DemoPost();
        var prog = OpenTomorrow(post);
        var page = prog.VoicePage;
        var tomorrow = page.Date;
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Alt);
        ProgrammingTests.Settle(post);
        page.Date.Should().Be(tomorrow.AddDays(1), "Alt+→ : jour suivant");
        page.ShowEmpty.Should().BeTrue("rien n'est encore genere au-dela de demain en demonstration");
        page.EmptyMessage.Should().Contain("génération automatique");
        post.ShotVt("voice-track-vide-1600x900");
        Key(post, Avalonia.Input.Key.Home, RawInputModifiers.Alt);
        ProgrammingTests.Settle(post);
        page.IsToday.Should().BeTrue("Alt+Origine : aujourd'hui");
        page.Period = page.Periods[1];
        ProgrammingTests.Settle(post);
        page.Days.Should().Be(2);
        page.DateText.Should().StartWith("du ");
        page.Rows.OfType<VoiceTrackDayRow>().Should().HaveCount(2, "une periode de plusieurs jours ecrit ses jours");
        page.Schedule!.Days.Should().HaveCount(2);
        Key(post, Avalonia.Input.Key.Space);
        post.Shell.CurrentScreen.Should().BeSameAs(prog, "Espace ne joue rien dans une liste");
    }

    // ================================================================== enregistrer, reenregistrer, vider, ecouter, LOG

    [AvaloniaFact]
    public async Task Enter_records_the_chosen_voice_and_the_slot_is_filled_then_cleared()
    {
        await using var post = new DemoPost();
        var prog = OpenTomorrow(post);
        var page = prog.VoicePage;
        var first = page.SelectedItem!;
        long slot = first.LogEntryId;
        Key(post, Avalonia.Input.Key.Enter);
        ProgrammingTests.Settle(post);
        post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>("Entrée ouvre l'ecran Voice track sur la voix");
        var screen = post.Shell.VoiceTrack;
        screen.HasSlot.Should().BeTrue();
        screen.SlotText.Should().StartWith("Emplacement de ").And.Contain("« VT après l'ouverture »").And.Contain("0:20 prévues");
        screen.HasChain.Should().BeFalse();
        var vt = screen.Track!;
        vt.HasPrevious.Should().BeTrue("A vient du contexte de la voix");
        vt.HasNext.Should().BeTrue("B aussi");
        vt.PreviousTitle.Should().Be(first.PreviousTitle);
        vt.NextTitle.Should().Be(first.NextTitle);
        screen.ReturnText.Should().Be("Retour à Programmation");
        post.ShotVt("voice-track-prise-emplacement-1600x900");

        TakeAndCommit(post);
        post.Shell.CurrentScreen.Should().BeSameAs(prog, "la validation revient a la Programmation");
        var filled = Items(prog).Single(i => i.LogEntryId == slot);
        filled.IsRecorded.Should().BeTrue("l'emplacement est rempli");
        filled.RecordedText.Should().StartWith("par admin");
        page.Status.Should().StartWith("Voix enregistrée « VT après l'ouverture » à ");
        page.TotalsText.Should().StartWith("19 à enregistrer · 29 enregistrées");
        prog.Tabs.Single(t => t.Tab == ProgrammingTab.VoiceTracks).CountText.Should().Be("19");

        // Reenregistrer : la meme voix, le precedent repris tel qu'avant la prise.
        page.SelectedRow = filled;
        page.RecordLabel.Should().Be("Réenregistrer");
        page.ListenCommand.CanExecute(null).Should().BeTrue("une voix enregistree s'ecoute");
        Key(post, Avalonia.Input.Key.Enter);
        ProgrammingTests.Settle(post);
        post.Shell.VoiceTrack.SlotText.Should().StartWith("Reprise de l'emplacement de ");
        TakeAndCommit(post);
        page.Status.Should().StartWith("Voix réenregistrée");

        // Vider (Suppr, confirme) : l'emplacement redevient a enregistrer.
        page.SelectedRow = Items(prog).Single(i => i.LogEntryId == slot);
        post.AnswerNextDialog(confirm: true);
        Key(post, Avalonia.Input.Key.Delete);
        ProgrammingTests.Settle(post, 6);
        Items(prog).Single(i => i.LogEntryId == slot).IsToRecord.Should().BeTrue("vidée, la voix est de nouveau a enregistrer");
        page.TotalsText.Should().StartWith("20 à enregistrer · 28 enregistrées");
        page.Status.Should().StartWith("Voix de ").And.Contain("vidée");
    }

    [AvaloniaFact]
    public async Task Open_in_log_selects_the_slot_line_and_the_log_shows_slots_with_their_actions()
    {
        await using var post = new DemoPost();
        var prog = OpenTomorrow(post);
        var empty = prog.VoicePage.SelectedItem!;
        prog.VoicePage.OpenInLogCommand.Execute(empty);
        ProgrammingTests.Settle(post, 6);
        prog.SelectedTab.Should().Be(ProgrammingTab.Log);
        var line = prog.Log.SelectedEntry!;
        line.Id.Should().Be(empty.LogEntryId, "la ligne de la voix est choisie dans le LOG");
        line.IsEmptyVoiceSlot.Should().BeTrue();
        line.ShowsTitle.Should().BeFalse("un emplacement vide ecrit sa puce a la place du titre");
        line.SlotLabel.Should().Be("VT après l'ouverture");
        line.SlotDetail.Should().Contain("à enregistrer");
        prog.Log.IsSlotSelected.Should().BeTrue();
        prog.Log.RecordSlotLabel.Should().Be("Enregistrer la voix…");
        prog.Log.RecordSlotCommand.CanExecute(null).Should().BeTrue();
        prog.Log.ClearSlotCommand.CanExecute(null).Should().BeFalse("rien a vider");
        prog.Log.VoiceTrackBeforeCommand.CanExecute(null).Should().BeFalse("un emplacement vide se remplit, il ne sert pas d'appui a une voix libre");
        prog.Log.SelectedHour!.SummaryText.Should().EndWith("· 2 voix à enregistrer");
        var pill = post.Window.GetVisualDescendants().OfType<Radio.Client.Desktop.Controls.Pill>().FirstOrDefault(p => p.Text == LogEntryViewModel.EmptySlotChip && p.IsEffectivelyVisible);
        pill.Should().NotBeNull("la puce ambre « VOICE TRACK À ENREGISTRER » est dessinee");
        post.ShotVt("log-emplacement-vide-1600x900");

        // « Enregistrer la voix » depuis le LOG : le meme ecran, l'heure revient a jour dans le LOG.
        prog.Log.RecordSlotCommand.Execute(null);
        ProgrammingTests.Settle(post, 6);
        post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>();
        TakeAndCommit(post);
        post.Shell.CurrentScreen.Should().BeSameAs(prog);
        var filled = prog.Log.Entries.Single(e => e.Id == empty.LogEntryId);
        filled.IsFilledVoiceSlot.Should().BeTrue();
        prog.Log.SelectedEntry.Should().BeSameAs(filled);
        prog.Log.RecordSlotLabel.Should().Be("Réenregistrer…");
        prog.Log.Status.Should().StartWith("Voix enregistrée");
        post.ShotVt("log-emplacement-rempli-1600x900");

        post.AnswerNextDialog(confirm: true);
        await prog.Log.ClearSlotCommand.ExecuteAsync(null);
        ProgrammingTests.Settle(post);
        prog.Log.Entries.Single(e => e.Id == empty.LogEntryId).IsEmptyVoiceSlot.Should().BeTrue("vider depuis le LOG");
        prog.Log.Status.Should().Contain("vidé");
    }

    // ================================================================== la suite

    [AvaloniaFact]
    public async Task Ctrl_enter_chains_the_voices_with_a_position_skip_and_stop()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var prog = OpenTomorrow(post);
            Key(post, Avalonia.Input.Key.Enter, RawInputModifiers.Control);
            ProgrammingTests.Settle(post);
            post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>("Ctrl+Entrée : la premiere voix a faire");
            var screen = post.Shell.VoiceTrack;
            screen.HasChain.Should().BeTrue();
            screen.ChainText.Should().Be("Suite : 1 / 20 · 20 voix restantes");
            screen.Badge.Should().Be("20", "le rail ecrit le compte restant");
            post.ShotVt($"voice-track-suite-{w}x{h}");
            if (w != 1600) continue;

            TakeAndCommit(post);
            post.Shell.CurrentScreen.Should().BeSameAs(screen, "apres la validation, la voix suivante s'ouvre directement");
            screen.ChainText.Should().Be("Suite : 2 / 20 · 19 voix restantes");
            screen.Badge.Should().Be("19");
            screen.Track!.IsIdle.Should().BeTrue("la voix suivante attend sa prise");

            await screen.SkipInChainCommand.ExecuteAsync(null);
            ProgrammingTests.Settle(post);
            screen.ChainText.Should().StartWith("Suite : 3 / 20");

            await screen.StopChainCommand.ExecuteAsync(null);
            ProgrammingTests.Settle(post, 6);
            post.Shell.CurrentScreen.Should().BeSameAs(prog, "« Arrêter la suite » revient a la Programmation");
            screen.HasChain.Should().BeFalse();
            post.Toasts.Items.Should().Contain(t => t.Message == "Suite arrêtée : 1 voix enregistrée, 1 passée.");
            prog.VoicePage.TotalsText.Should().StartWith("19 à enregistrer · 29 enregistrées");
            prog.VoicePage.Status.Should().Be("Suite arrêtée : 1 voix enregistrée, 1 passée.");
        }
    }

    // ================================================================== droits

    [AvaloniaFact]
    public async Task A_host_has_only_the_voice_track_tab_and_an_observer_reads_it()
    {
        await using (var post = new DemoPost(1600, 900, UserRole.Host))
        {
            post.Shell.Navigate("programmation");
            var prog = post.Shell.Programming;
            post.Wait(prog.EnsureLoadedAsync());
            ProgrammingTests.Settle(post);
            prog.CanProgram.Should().BeFalse();
            prog.Tabs.Select(t => t.Tab).Should().Equal(ProgrammingTab.VoiceTracks);
            prog.SelectedTab.Should().Be(ProgrammingTab.VoiceTracks, "l'animateur arrive sur ses voix");
            Key(post, Avalonia.Input.Key.D1, RawInputModifiers.Alt);
            prog.SelectedTab.Should().Be(ProgrammingTab.VoiceTracks, "Alt+1 : le LOG n'est pas montre a l'animateur");
            prog.SelectedTab = ProgrammingTab.Grid;
            prog.SelectedTab.Should().Be(ProgrammingTab.VoiceTracks, "un onglet reserve ramene a VOICE TRACK");
            prog.VoicePage.CanRecordRole.Should().BeTrue("l'animateur enregistre et vide");
            prog.VoicePage.CanOpenLog.Should().BeFalse("le LOG n'est pas a lui");
            post.Shell.Palette.All.Should().NotContain(c => c.Title.StartsWith("Programmation : régénérer"));
            post.Shell.Palette.All.Should().Contain(c => c.Title == "Programmation : enregistrer la suite des voix");
            post.Wait(prog.VoicePage.GoTomorrowCommand.ExecuteAsync(null));
            ProgrammingTests.Settle(post);
            prog.VoicePage.RecordCommand.CanExecute(null).Should().BeTrue();
            post.ShotVt("voice-track-animateur-1600x900");
        }
        await using (var post = new DemoPost(1600, 900, UserRole.Observer))
        {
            post.Shell.Navigate("programmation");
            var prog = post.Shell.Programming;
            post.Wait(prog.EnsureLoadedAsync());
            post.Wait(prog.VoicePage.GoTomorrowCommand.ExecuteAsync(null));
            ProgrammingTests.Settle(post);
            prog.Tabs.Select(t => t.Tab).Should().Equal(ProgrammingTab.VoiceTracks);
            prog.VoicePage.Rows.Should().NotBeEmpty("l'observateur lit les voix");
            prog.VoicePage.ShowsRoleHint.Should().BeTrue();
            prog.VoicePage.RoleHint.Should().Contain("Enregistrer une voix");
            prog.VoicePage.RecordCommand.CanExecute(null).Should().BeFalse();
            prog.VoicePage.RecordNextCommand.CanExecute(null).Should().BeFalse();
            prog.VoicePage.ActionHint.Should().Contain("Enregistrer une voix");
        }
    }

    // ================================================================== horloges

    [AvaloniaFact]
    public async Task Clocks_offer_the_voice_track_slot_with_its_duration_and_colour_and_refuse_it_in_a_screen_clock()
    {
        await using var post = new DemoPost();
        var prog = ProgrammingTests.Open(post, ProgrammingTab.Clocks);
        var clocks = prog.Clocks;
        clocks.SelectClock(1);
        ProgrammingTests.Settle(post);
        var slot = clocks.Slots.First(s => s.Kind == ClockSlotKind.VoiceTrack);
        slot.Headline.Should().Be("VT après l'ouverture");
        slot.SourceText.Should().Be("voix de 0:20 prévue, enregistrée au poste");
        slot.KindShort.Should().Be("Voix");
        slot.BrushKey.Should().Be("Brush.Type.News");
        slot.PlannedText.Should().Be("0:20");
        clocks.Segments.Should().Contain(s => s.Kind == ClockSlotKind.VoiceTrack && s.BrushKey == "Brush.Type.News" && s.LengthMs == 20_000, "le cadran dessine l'emplacement");
        clocks.IsOnTime.Should().BeTrue("l'horloge de demonstration reste a l'heure, voix comprises");
        clocks.SelectedSlot = slot;
        ProgrammingTests.Settle(post);
        slot.ShowsDuration.Should().BeTrue();
        post.Find<TextBox>("VoiceDurationBox")!.IsEffectivelyVisible.Should().BeTrue("le volet du creneau montre la duree prevue");
        post.ShotVt("horloge-creneau-voice-track-1600x900");
        slot.DurationText = "25";
        slot.DurationMs.Should().Be(25_000, "un nombre seul se lit en secondes");
        slot.DurationText = "12:00";
        slot.DurationMs.Should().Be(VoiceSlotRules.MaxNominalMs, "ramenee a 10 min au plus");
        slot.DurationText = "";
        slot.DurationMs.Should().BeNull("vide = 20 s");
        slot.ToDto(0).DurationMs.Should().BeNull();

        clocks.RevertCommand.Execute(null); // la duree retouchee ci-dessus n'est pas gardee (sinon changer d'horloge demande confirmation)
        // Horloge d'ecran (liste PUB15) : le creneau est refuse, comme par le serveur.
        clocks.SelectClock(5);
        ProgrammingTests.Settle(post);
        clocks.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.VoiceTrack));
        clocks.HasError.Should().BeTrue();
        clocks.Status.Should().Contain("ne se place que dans une horloge de la liste principale");
        await clocks.SaveCommand.ExecuteAsync(null);
        clocks.Status.Should().Contain("voice track").And.Contain("liste principale");
        clocks.IsDirty.Should().BeTrue("l'horloge n'est pas enregistree");
    }
}
