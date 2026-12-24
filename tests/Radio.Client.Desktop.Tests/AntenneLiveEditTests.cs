using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Edition en direct de la playlist depuis l'ecran Antenne : « Ajouter un élément… » (Inser, ↓ puis Entrée, clic, Échap), les reperes de
/// la ligne dans l'editeur de cue (Ctrl+E : commande SetCues, la mediatheque seulement si la case est cochee), par les gestes reels du poste (clavier de la
/// fenetre, headless).
/// </summary>
public sealed class AntenneLiveEditTests
{
    private static void Press(Window window, Key key, RawInputModifiers modifiers = RawInputModifiers.None, string? text = null)
    {
        var physical = key switch
        {
            Key.Down => PhysicalKey.ArrowDown,
            Key.Up => PhysicalKey.ArrowUp,
            Key.Enter => PhysicalKey.Enter,
            Key.Space => PhysicalKey.Space,
            _ => Enum.Parse<PhysicalKey>(key.ToString()),
        };
        window.KeyPress(key, modifiers, physical, text);
    }

    private static void Click(Window window, Visual visual)
    {
        var at = visual.TranslatePoint(new Point(visual.Bounds.Width / 2, visual.Bounds.Height / 2), window)!.Value;
        window.MouseMove(at);
        window.MouseDown(at, MouseButton.Left);
        window.MouseUp(at, MouseButton.Left);
    }

    private static T Named<T>(Visual root, string name) where T : Control => root.GetVisualDescendants().OfType<T>().First(c => c.Name == name);

    private static AntenneScreenViewModel Antenne(DemoPost post) => post.Shell.Antenne;

    /// <summary>Ligne a venir, au milieu de la playlist : on insere apres elle.</summary>
    private static PlaylistItemViewModel QueuedAnchor(DemoPost post)
        => post.Main.Playlist.Where(p => p.Status == ItemStatus.Queued && !p.IsInScreen).Skip(1).First();

    private static void WaitUntil(DemoPost post, Func<bool> condition, string what, int frames = 300)
    {
        for (int i = 0; i < frames && !condition(); i++) { post.Tick(); Thread.Sleep(2); }
        condition().Should().BeTrue(what);
    }

    private static PlaylistAddPickerViewModel OpenWithInsert(DemoPost post)
    {
        Press(post.Window, Key.Insert);
        post.Tick(3);
        var picker = Antenne(post).AddPicker;
        picker.Should().NotBeNull("Inser ouvre « Ajouter un élément… » sur l'Antenne");
        picker!.SearchDelayMs = 0;
        post.Wait(picker.SearchTask);
        post.Tick(3);
        return picker;
    }

    // ------------------------------------------------------------------ Inser : ajouter un element

    [AvaloniaFact]
    public async Task Insert_opens_the_search_down_then_enter_inserts_after_the_selected_line()
    {
        await using var post = new DemoPost();
        var anchor = QueuedAnchor(post);
        post.Main.SelectedItem = anchor;
        post.Tick(3);
        int count = post.Main.Playlist.Count;

        var picker = OpenWithInsert(post);
        Named<Grid>(post.Window, "AddPickerOverlay").IsEffectivelyVisible.Should().BeTrue();
        Named<TextBox>(post.Window, "AddSearchBox").IsFocused.Should().BeTrue("la frappe va tout de suite a la recherche");
        picker.Anchor.Should().BeSameAs(anchor);
        picker.WhereText.Should().Contain(anchor.Title, "la recherche dit ou l'element ira");
        picker.Results.Count.Should().BeGreaterThan(1);

        Press(post.Window, Key.Down);
        post.Tick(2);
        picker.Selected.Should().BeSameAs(picker.Results[1], "↓ choisit la ligne suivante, le focus reste au champ");
        Named<TextBox>(post.Window, "AddSearchBox").IsFocused.Should().BeTrue();
        string chosen = picker.Selected!.Headline;

        Press(post.Window, Key.Enter);
        WaitUntil(post, () => Antenne(post).AddPicker is null, "Entrée insere et referme la recherche");

        post.Main.Playlist.Count.Should().Be(count + 1);
        var inserted = post.Main.Playlist[post.Main.Playlist.IndexOf(anchor) + 1];
        chosen.Should().Contain(inserted.Title, "l'element choisi est insere juste apres la ligne choisie");
        inserted.Status.Should().Be(ItemStatus.Queued);
        inserted.MediaItemId.Should().NotBeNull("l'element vient de la mediatheque");
        post.Toasts.Items.Select(t => t.Message).Should().Contain(m => m.Contains("ajouté après") && m.Contains(anchor.Title));
    }

    [AvaloniaFact]
    public async Task Escape_closes_the_search_without_adding_and_space_under_it_does_not_play_next()
    {
        await using var post = new DemoPost();
        post.Main.SelectedItem = QueuedAnchor(post);
        int count = post.Main.Playlist.Count;
        var picker = OpenWithInsert(post);

        // Le focus sur la liste (clic a cote du champ) : Espace ne lance pas PLAY NEXT sous la recherche, Suppr ne retire pas la ligne.
        Named<ListBox>(post.Window, "AddResults").Focus();
        post.Tick();
        var next = post.Main.Next;
        Press(post.Window, Key.Space, text: " ");
        Press(post.Window, Key.Delete);
        post.Tick(3);
        post.Dialogs.Current.Should().BeNull("Suppr ne demande pas de retirer la ligne de la playlist sous la recherche");
        post.Main.Next.Should().BeSameAs(next);

        Press(post.Window, Key.Escape);
        post.Tick(2);
        Antenne(post).AddPicker.Should().BeNull("Échap ferme la recherche");
        Named<Grid>(post.Window, "AddPickerOverlay").IsEffectivelyVisible.Should().BeFalse();
        post.Main.Playlist.Count.Should().Be(count, "rien n'est ajoute");
        picker.Results.Should().NotBeEmpty();
    }

    [AvaloniaFact]
    public async Task A_click_on_a_result_inserts_it_and_without_selection_the_plus_button_adds_at_the_end()
    {
        await using var post = new DemoPost();
        post.Main.SelectedItem = null;
        post.Tick(2);
        int count = post.Main.Playlist.Count;

        var plus = Named<Button>(post.Window, "AddItemButton");
        plus.IsEffectivelyEnabled.Should().BeTrue();
        ToolTip.GetTip(plus)!.ToString().Should().Contain("Inser");
        Click(post.Window, plus);
        post.Tick(3);
        var picker = Antenne(post).AddPicker;
        picker.Should().NotBeNull("le bouton « + » de la barre ouvre la recherche");
        picker!.Anchor.Should().BeNull();
        picker.WhereText.Should().Contain("fin de playlist");
        post.Wait(picker.SearchTask);
        post.Tick(3);

        var row = picker.Results[2];
        var item = Named<ListBox>(post.Window, "AddResults").GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, row));
        Click(post.Window, item);
        WaitUntil(post, () => Antenne(post).AddPicker is null, "un clic sur un resultat l'insere et referme");
        post.Main.Playlist.Count.Should().Be(count + 1);
        row.Headline.Should().Contain(post.Main.Playlist[^1].Title, "sans ligne choisie, l'element va en fin de playlist");
    }

    [AvaloniaFact]
    public async Task Adding_after_a_screen_line_goes_after_the_whole_screen_and_after_a_played_line_as_next()
    {
        await using var post = new DemoPost();
        var main = post.Main;
        var spot = main.Playlist.First(p => p.Status == ItemStatus.Queued && p.IsInScreen);
        int end = main.Playlist.IndexOf(spot);
        while (end < main.Playlist.Count && main.Playlist[end].Screen == spot.Screen) end++;
        main.InsertIndexAfter(spot).Should().Be(end, "un ecran pub ne se coupe jamais : l'element va apres l'ecran entier");

        var played = main.Playlist.First(p => p.Status == ItemStatus.Played);
        int firstQueued = main.Playlist.IndexOf(main.Playlist.First(p => p.Status == ItemStatus.Queued));
        main.InsertIndexAfter(played).Should().Be(firstQueued, "apres une ligne deja passee : en suivant, pas en fin de playlist");
        var gone = new PlaylistItemViewModel(987_654, ItemType.Music, "", "Partie", TimeSpan.FromMinutes(3), TimeSpan.Zero, TimeSpan.Zero, "");
        main.InsertIndexAfter(gone).Should().Be(firstQueued, "une ligne qui a quitte la playlist : en suivant");
        main.InsertIndexAfter(null).Should().Be(main.Playlist.Count);

        main.SelectedItem = spot;
        post.Tick(2);
        var picker = OpenWithInsert(post);
        picker.WhereText.Should().Contain("après l'écran").And.Contain(spot.Screen!);
        int count = main.Playlist.Count;
        Press(post.Window, Key.Enter);
        WaitUntil(post, () => Antenne(post).AddPicker is null, "Entrée insere");
        main.Playlist.Count.Should().Be(count + 1);
        main.Playlist[end].IsInScreen.Should().BeFalse("l'element insere est hors de l'ecran, juste apres lui");
        main.Playlist[end - 1].Screen.Should().Be(spot.Screen);
    }

    [AvaloniaFact]
    public async Task The_library_box_is_unchecked_at_each_opening_even_on_the_same_line()
    {
        await using var post = new DemoPost();
        await LibraryLine(post, new RecordingAir());
        OpenWithCtrlE(post);
        var screen = post.Shell.CueEditor;
        screen.AlsoSaveToLibrary = true;

        // Retour a l'Antenne, Ctrl+E sur la meme ligne : la meme edition, la case decochee.
        post.Shell.Navigate("antenne");
        post.Tick(3);
        screen.AlsoSaveToLibrary.Should().BeFalse("quitter l'ecran la decoche");
        screen.AlsoSaveToLibrary = true;
        OpenWithCtrlE(post);
        screen.AlsoSaveToLibrary.Should().BeFalse("chaque ouverture repart decochee");
        Named<CheckBox>(post.Window, "AlsoLibraryCheck").IsChecked.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task The_line_menu_offers_add_item_and_puts_the_mix_editor_forward()
    {
        await using var post = new DemoPost();
        var menu = Named<ListBox>(post.Window, "PlaylistList").ContextMenu!;
        var headers = menu.Items.OfType<MenuItem>().Select(m => m.Header?.ToString()).ToList();
        headers.Should().Contain("Ajouter un élément après…");
        int mix = headers.FindIndex(h => h!.StartsWith("Enchaînement avec la suivante"));
        int cue = headers.FindIndex(h => h!.StartsWith("Repères de cette ligne"));
        mix.Should().BeGreaterThanOrEqualTo(0, "l'editeur de mix est nomme par ce qu'il regle : l'enchainement");
        cue.Should().BeGreaterThan(mix);
    }

    // ------------------------------------------------------------------ Ctrl+E : les reperes de la ligne

    /// <summary>Controleur d'antenne de test : note les SetCues, accepte tout.</summary>
    private sealed class RecordingAir : IAirController
    {
        public List<(long EntryId, CuePointsDto Cues)> SetCues { get; } = new();
        public string? CuesRefusal { get; set; }
        private static Task<string?> Ok() => Task.FromResult<string?>(null);
        public Task<string?> PlayNextAsync() => Ok();
        public Task<string?> FadeAsync() => Ok();
        public Task<string?> StopAsync() => Ok();
        public Task<string?> SetModeAsync(PlayoutMode mode) => Ok();
        public Task<string?> MakeNextAsync(long entryId) => Ok();
        public Task<string?> MoveAsync(long entryId, int newIndex) => Ok();
        public Task<string?> PlayNowAsync(long entryId) => Ok();
        public Task<string?> RecycleAsync(long entryId) => Ok();
        public Task<string?> RemoveAsync(long entryId) => Ok();
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Ok();
        public Task<string?> PauseAsync() => Ok();
        public Task<string?> UnpauseAsync() => Ok();
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Ok();
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues)
        {
            SetCues.Add((entryId, cues));
            return Task.FromResult(CuesRefusal);
        }
    }

    /// <summary>Magasin de la mediatheque de test : note les enregistrements (PUT /api/media/{id}/cues relie a un serveur).</summary>
    private sealed class RecordingCueStore : ICueStore
    {
        private readonly ICueStore _inner;
        public RecordingCueStore(ICueStore inner) => _inner = inner;
        public List<long> Saved { get; } = new();
        public Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default) => _inner.GetAsync(mediaItemId, ct);
        public Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default)
        {
            Saved.Add(mediaItemId);
            return _inner.SaveAsync(mediaItemId, manual, ct);
        }
    }

    /// <summary>Une ligne issue de la mediatheque, inseree apres une ligne a venir, choisie ; l'antenne passe par <paramref name="air"/>.</summary>
    private static async Task<(PlaylistItemViewModel Line, RecordingCueStore Library)> LibraryLine(DemoPost post, RecordingAir air)
    {
        var page = await post.Session.Media.PageAsync(new MediaQueryDto(Kind: ItemKind.Music, Take: 5));
        var media = page.Items.First(i => !i.IsMissing);
        var anchor = QueuedAnchor(post);
        (await post.Main.InsertMediaAfterAsync(media.Id, anchor)).Refusal.Should().BeNull();
        var line = post.Main.Playlist[post.Main.Playlist.IndexOf(anchor) + 1];
        line.MediaItemId.Should().Be(media.Id);
        var library = new RecordingCueStore(post.Session.MediaCues);
        post.Session.MediaCues = library;
        post.Main.Air = air;
        post.Main.SelectedItem = line;
        post.Tick(3);
        return (line, library);
    }

    private static CueEditorViewModel OpenWithCtrlE(DemoPost post)
    {
        Press(post.Window, Key.E, RawInputModifiers.Control, "e");
        WaitUntil(post, () => post.Shell.CueEditor.Editor?.Item is not null, "Ctrl+E ouvre l'editeur de cue sur la ligne");
        post.Tick(3);
        return post.Shell.CueEditor.Editor!;
    }

    [AvaloniaFact]
    public async Task Ctrl_E_on_a_line_edits_its_cues_with_SetCues_and_leaves_the_library_alone_unless_the_box_is_checked()
    {
        await using var post = new DemoPost();
        var air = new RecordingAir();
        var (line, library) = await LibraryLine(post, air);

        var editor = OpenWithCtrlE(post);
        var screen = post.Shell.CueEditor;
        screen.IsPlaylistLine.Should().BeTrue("ouvert depuis l'Antenne, l'editeur montre les reperes de la ligne");
        screen.CanSaveToLibrary.Should().BeTrue();
        screen.AlsoSaveToLibrary.Should().BeFalse("la case est decochee par defaut");
        Named<Border>(post.Window, "PlaylistLineBanner").IsEffectivelyVisible.Should().BeTrue();
        var check = Named<CheckBox>(post.Window, "AlsoLibraryCheck");
        check.IsEffectivelyVisible.Should().BeTrue();
        check.IsChecked.Should().BeFalse();
        editor.Item!.MediaItemId.Should().Be(line.Id, "la cle de l'editeur est la ligne");

        // Cue-in au curseur, puis Enregistrer : la ligne seule.
        int cueIn = editor.CueInMs + 1500;
        editor.SeekToCommand.Execute(cueIn);
        editor.HandleKey("I").Should().BeTrue();
        editor.IsDirty.Should().BeTrue();
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        post.Tick(3);
        editor.Status.Should().Be("Marqueurs enregistrés");
        air.SetCues.Should().ContainSingle(c => c.EntryId == line.Id && c.Cues.CueInMs == editor.CueInMs, "les reperes partent sur la ligne (commande SetCues)");
        library.Saved.Should().BeEmpty("case decochee : la fiche de la mediatheque ne change pas");
        line.Cues!.CueInMs.Should().Be(editor.CueInMs);

        // Case cochee (par la vue) : la mediatheque aussi.
        check.IsChecked = true;
        post.Tick(2);
        screen.AlsoSaveToLibrary.Should().BeTrue();
        editor.SeekToCommand.Execute(editor.CueInMs + 500);
        editor.HandleKey("I").Should().BeTrue();
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        post.Tick(3);
        air.SetCues.Should().HaveCount(2);
        library.Saved.Should().Equal(new[] { line.MediaItemId!.Value }, "case cochee : PUT /api/media/{id}/cues une fois");
    }

    [AvaloniaFact]
    public async Task A_refused_SetCues_writes_nothing_to_the_library_and_keeps_the_edit()
    {
        await using var post = new DemoPost();
        var air = new RecordingAir { CuesRefusal = "Cet élément n'est plus en attente." };
        var (line, library) = await LibraryLine(post, air);
        var editor = OpenWithCtrlE(post);
        post.Shell.CueEditor.AlsoSaveToLibrary = true;

        editor.SeekToCommand.Execute(editor.CueInMs + 1500);
        editor.HandleKey("I");
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        post.Tick(3);
        editor.Status.Should().Contain("n'est plus en attente", "le refus du serveur est dit tel quel");
        editor.IsDirty.Should().BeTrue("rien n'est perdu");
        library.Saved.Should().BeEmpty("la ligne refusee, la mediatheque n'est pas ecrite");
    }

    // ------------------------------------------------------------------ marqueur « aucun » et ligne de playlist

    /// <summary>
    /// Fiche d'un serveur 1.37 (ou plus ancien : drapeaux null, « Supprimer » non offert) dont l'analyse donne une outro et un enchainement, alors que
    /// la ligne generee avant l'analyse n'en a pas. Note ce que la mediatheque recoit.
    /// </summary>
    private sealed class AnalyzedLibrary : ICueStore
    {
        private readonly ICueStore _inner;
        private readonly bool _older;
        public List<ManualCuesDto> Saved { get; } = new();
        public AnalyzedLibrary(ICueStore inner, bool older) { _inner = inner; _older = older; }
        public string? NoneUnavailableReason => _older ? CueNoneRules.TooOld : null;

        public async Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default)
        {
            var d = await _inner.GetAsync(mediaItemId, ct);
            if (d is null) return null;
            int cueOut = d.Auto.CueOutMs ?? d.DurationMs;
            var auto = d.Auto with { OutroStartMs = cueOut - 9000, SegueMs = cueOut - 4000 };
            var manual = _older ? ManualCuesDto.Empty : ManualCuesDto.Empty with { NoIntro = false, NoOutro = false, NoSegue = false };
            return d with { Auto = auto, Manual = manual, Effective = CueRules.Effective(auto, manual, d.DurationMs) };
        }

        public async Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default)
        {
            Saved.Add(manual);
            var d = (await GetAsync(mediaItemId, ct))!;
            return d with { Manual = manual, Effective = CueRules.Effective(d.Auto, manual, d.DurationMs) };
        }
    }

    private static async Task<(PlaylistItemViewModel Line, AnalyzedLibrary Library, CueEditorViewModel Editor)> LineWithoutOutroNorSegue(DemoPost post, RecordingAir air, bool older)
    {
        var (line, _) = await LibraryLine(post, air);
        var library = new AnalyzedLibrary(post.Session.MediaCues, older);
        post.Session.MediaCues = library;
        var media = (await library.GetAsync(line.MediaItemId!.Value))!;
        line.Cues = media.Effective with { OutroStartMs = null, SegueMs = null }; // ligne generee avant l'analyse
        var editor = OpenWithCtrlE(post);
        return (line, library, editor);
    }

    [AvaloniaFact]
    public async Task A_line_without_outro_nor_segue_is_shown_as_not_set_and_saving_its_start_writes_no_removal_to_the_library()
    {
        await using var post = new DemoPost();
        var air = new RecordingAir();
        var (line, library, editor) = await LineWithoutOutroNorSegue(post, air, older: false);

        var outro = editor.MarkerRows.Single(r => r.Marker == CueMarker.OutroStart);
        var segue = editor.MarkerRows.Single(r => r.Marker == CueMarker.Segue);
        outro.OriginText.Should().Be("non posé", "personne ne l'a supprimée : la ligne n'en a simplement pas");
        segue.OriginText.Should().Be("non posé");
        segue.CanRemove.Should().BeFalse("rien à supprimer");
        segue.CanReset.Should().BeTrue("« Auto » remet l'enchaînement de l'analyse");

        post.Shell.CueEditor.AlsoSaveToLibrary = true;
        editor.SeekToCommand.Execute(editor.CueInMs + 1500);
        editor.HandleKey("I").Should().BeTrue();
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        post.Tick(3);

        library.Saved.Should().ContainSingle();
        library.Saved[0].NoOutro.Should().BeNull("la fiche ne reçoit « aucun » que pour un marqueur supprimé dans l'éditeur");
        library.Saved[0].NoSegue.Should().BeNull();
        air.SetCues.Last().Cues.SegueMs.Should().BeNull("la ligne garde ce qu'elle avait : pas d'enchaînement");
        air.SetCues.Last().Cues.OutroStartMs.Should().BeNull();
        air.SetCues.Last().Cues.CueInMs.Should().Be(editor.CueInMs);
    }

    [AvaloniaFact]
    public async Task Against_an_older_server_a_line_without_segue_keeps_it_absent_and_never_says_removed()
    {
        await using var post = new DemoPost();
        var air = new RecordingAir();
        var (line, library, editor) = await LineWithoutOutroNorSegue(post, air, older: true);
        var segue = editor.MarkerRows.Single(r => r.Marker == CueMarker.Segue);
        segue.OriginText.Should().NotBe("supprimé", "le drapeau ne pourrait pas partir : l'écran ne le promet pas");
        segue.CanRemove.Should().BeFalse();

        editor.SeekToCommand.Execute(editor.CueInMs + 1500);
        editor.HandleKey("I").Should().BeTrue();
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        post.Tick(3);
        air.SetCues.Last().Cues.SegueMs.Should().BeNull("l'analyse ne revient pas sur la ligne sans qu'on l'ait demandé");

        // « Auto » demandé : l'enchaînement de l'analyse revient sur la ligne.
        segue.ResetCommand.Execute(null);
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        post.Tick(3);
        air.SetCues.Last().Cues.SegueMs.Should().NotBeNull();
        library.Saved.Should().BeEmpty("case décochée");
    }

    [AvaloniaFact]
    public async Task The_deck_shows_the_markers_the_line_plays_not_those_of_the_library()
    {
        await using var post = new DemoPost();
        var air = new RecordingAir();
        var (line, _, editor) = await LineWithoutOutroNorSegue(post, air, older: false);
        var deck = post.Main.Decks.First();
        deck.Item = line;
        WaitUntil(post, () => deck.CueOutMs > 0, "le deck charge les reperes");
        post.Tick(3);
        deck.SegueMs.Should().BeNull("la ligne n'a pas d'enchaînement, le moteur ira jusqu'à la fin");

        // Retouche de la ligne seule : le deck suit.
        editor.MarkerRows.Single(r => r.Marker == CueMarker.Segue).ResetCommand.Execute(null);
        post.Wait(editor.SaveCommand.ExecuteAsync(null));
        WaitUntil(post, () => deck.SegueMs is not null, "le deck relit les reperes de sa ligne");
        deck.SegueMs.Should().Be(line.Cues!.SegueMs);
    }

    [AvaloniaFact]
    public async Task The_deck_keeps_the_extra_intro_points_of_the_library_and_rereads_a_line_changed_elsewhere()
    {
        // Seconde relecture de #11 : les lignes du serveur n'ont jamais Intro 2 / Intro 3 (CuePointsDto a 8 arguments) ; le deck les prend de la fiche.
        await using var post = new DemoPost();
        var (line, _) = await LibraryLine(post, new RecordingAir());
        var media = (await post.Session.MediaCues.GetAsync(line.MediaItemId!.Value))!;
        int cueIn = media.Effective.CueInMs, cueOut = media.Effective.CueOutMs ?? media.DurationMs;
        var library = media.Effective with { IntroEndMs = cueIn + 8000, Intro2Ms = cueIn + 12_000, Intro3Ms = cueIn + 16_000, SegueMs = cueOut - 4000 };
        post.Main.CueLoader = _ => Task.FromResult<MediaCueDto?>(media with { Effective = library });
        var c = library;
        line.Cues = new CuePointsDto(c.CueInMs, c.CueOutMs, c.IntroEndMs, c.OutroStartMs, cueOut - 6000, c.FadeInMs, c.FadeOutMs, c.GainDb); // comme le serveur

        var deck = post.Main.Decks.First();
        deck.Item = line;
        WaitUntil(post, () => deck.IntroPointsMs.Length > 0, "le deck charge les reperes");
        deck.IntroPointsMs.Should().Equal(new[] { 8000, 12_000, 16_000 }, "INTRO 2 et INTRO 3 viennent de la fiche");
        deck.SegueMs.Should().Be(cueOut - 6000, "l'enchainement est celui que la ligne joue");

        // Retouche venue d'ailleurs (autre poste, voix posee) : le deck la relit sans attendre l'element suivant.
        line.Cues = line.Cues with { SegueMs = null, IntroEndMs = null };
        post.Main.OnLineCuesChanged(line);
        WaitUntil(post, () => deck.SegueMs is null, "le deck relit les reperes de sa ligne");
        deck.IntroPointsMs.Should().BeEmpty("une ligne sans fin d'intro n'a pas de points de parole");
    }
}
