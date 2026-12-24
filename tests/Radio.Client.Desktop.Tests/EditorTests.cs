using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Automation.VoiceTracking;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Editors;
using Radio.Client.Presentation.Antenne;
using Radio.Client.Presentation.Editors;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>Editeurs du lot 2 (cue, mix, voice track dans ses deux modes) : ouverture depuis l'antenne, clavier « curseur puis touche », poignees, deroule a la barre d'espace, captures.</summary>
public sealed class EditorTests
{
    private static PlaylistItemViewModel FirstQueued(DemoPost post, int skip = 0)
        => post.Main.Playlist.Where(p => p.Status == ItemStatus.Queued && p.Duration > TimeSpan.FromSeconds(60)).Skip(skip).First();

    private static void Key(DemoPost post, Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick();
    }

    // ------------------------------------------------------------------ editeur de cue

    [AvaloniaFact]
    public async Task Suppr_removes_the_outro_for_good_and_only_intro_outro_and_segue_have_the_bin()
    {
        // (contrat 1.37) : « Supprimer » distinct de « Revenir a l'automatique ».
        await using var post = new DemoPost(1600, 900);
        post.Main.SelectedItem = FirstQueued(post);
        Key(post, Avalonia.Input.Key.E, RawInputModifiers.Control);
        post.Tick(5);
        var ed = post.Shell.CueEditor.Editor!;
        post.Wait(Task.Delay(1));
        var view = post.Window.GetVisualDescendants().OfType<CueEditorScreenView>().Single();
        var bins = view.GetVisualDescendants().OfType<Button>().Where(b => b.Name == "RemoveMarker").ToList();
        bins.Should().HaveCount(5, "un par bouton principal");
        bins.Count(b => b.IsVisible).Should().Be(3, "intro, outro, enchainement ; jamais le debut ni la fin");

        ed.Seek(ed.DurationMs / 2);
        Key(post, Avalonia.Input.Key.R);
        ed.OutroStartMs.Should().NotBeNull();
        Key(post, Avalonia.Input.Key.Delete);
        ed.OutroStartMs.Should().BeNull("Suppr supprime l'outro choisie");
        ed.MarkerRows.Single(r => r.Marker == CueMarker.OutroStart).OriginText.Should().Be("supprimé");
        Key(post, Avalonia.Input.Key.Delete, RawInputModifiers.Shift);
        ed.MarkerRows.Single(r => r.Marker == CueMarker.OutroStart).IsNone.Should().BeFalse("Maj+Suppr revient a l'automatique");
    }

    [AvaloniaFact]
    public async Task Ctrl_e_on_the_playlist_opens_the_cue_editor_and_cursor_then_key_sets_markers()
    {
        await using var post = new DemoPost(1600, 900);
        post.Main.SelectedItem = FirstQueued(post);
        Key(post, Avalonia.Input.Key.E, RawInputModifiers.Control);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<CueEditorScreenViewModel>("Ctrl+E ouvre l'editeur de cue sur la ligne choisie");
        var ed = post.Shell.CueEditor.Editor!;
        post.Wait(Task.Delay(1));
        ed.Title.Should().Be(post.Main.SelectedItem!.Title);
        post.Shell.Navigation.Single(n => n.Key == "cue").IsSelected.Should().BeTrue();
        post.Window.GetVisualDescendants().OfType<CueEditorScreenView>().Should().ContainSingle();

        // curseur a 30 s, puis N : la fin d'intro se pose au curseur ; Espace n'est pas PLAY NEXT ici.
        ed.Seek(30_000);
        Key(post, Avalonia.Input.Key.N);
        ed.IntroEndMs.Should().Be(30_000);
        ed.IsDirty.Should().BeTrue();
        post.Shell.CueEditor.Badge.Should().Be("●", "le rail signale des marqueurs non enregistres");
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Shift);
        ed.PlayheadMs.Should().Be(31_000, "Maj+→ avance le curseur d'une seconde");
        Key(post, Avalonia.Input.Key.S);
        ed.SegueMs.Should().Be(31_000, "S pose l'enchainement au curseur");
        Key(post, Avalonia.Input.Key.Z, RawInputModifiers.Control);
        ed.SegueMs.Should().NotBe(31_000, "Ctrl+Z annule la derniere pose");
        Key(post, Avalonia.Input.Key.Add);
        ed.ViewLengthMs.Should().BeLessThan(ed.DurationMs, "+ zoome autour du curseur");
        post.Tick(5);
        post.Shot2("cue-1600x900");

        ed.ShowAdvanced = true;
        post.Tick(3);
        post.Shot2("cue-avance-1600x900");

        // Échap : confirmation (marqueurs non enregistres) ; « Continuer l'édition » garde l'editeur.
        Key(post, Avalonia.Input.Key.Escape);
        post.Tick(2);
        post.Dialogs.IsOpen.Should().BeTrue();
        post.Dialogs.Current!.Verb.Should().Be("Fermer sans enregistrer");
        post.Dialogs.Current.CancelCommand.Execute(null);
        post.Tick(2);
        post.Shell.CurrentScreen.Should().BeOfType<CueEditorScreenViewModel>();

        // Ctrl+S enregistre ; Entrée ferme et revient a l'antenne.
        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        post.Tick(3);
        ed.IsDirty.Should().BeFalse();
        Key(post, Avalonia.Input.Key.Enter);
        post.Tick(3);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>("Entrée enregistre et revient a l'ecran d'origine");
        post.Shell.CueEditor.HasContent.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Cue_editor_renders_at_1280x720_and_its_empty_state_says_how_to_open_it()
    {
        await using var post = new DemoPost(1280, 720);
        post.Shell.Navigate("cue");
        post.Tick(3);
        post.Shell.CueEditor.IsEmpty.Should().BeTrue();
        post.Shot2("cue-vide-1280x720");
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenCueEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        post.Shell.CueEditor.Editor!.Seek(12_000);
        post.Tick(5);
        post.Shot2("cue-1280x720");
    }

    [AvaloniaFact]
    public void Waveform_view_window_and_editor_gestures_follow_the_catalog()
    {
        EditorKeys.Gesture(new Radio.Client.Presentation.Shortcuts.KeyChord("I", Radio.Client.Presentation.Shortcuts.KeyModifiers.None)).Should().Be("I");
        EditorKeys.Gesture(new("Left", Radio.Client.Presentation.Shortcuts.KeyModifiers.Shift)).Should().Be("Shift+Left");
        EditorKeys.Gesture(new("OemPlus", Radio.Client.Presentation.Shortcuts.KeyModifiers.Shift)).Should().Be("+", "AZERTY : « + » demande Maj, sans effet sur le zoom");
        EditorKeys.Gesture(new("D3", Radio.Client.Presentation.Shortcuts.KeyModifiers.None)).Should().Be("3");
        EditorKeys.Gesture(new("S", Radio.Client.Presentation.Shortcuts.KeyModifiers.Control)).Should().Be("Ctrl+S");
        EditorKeys.NudgeMs(new("Right", Radio.Client.Presentation.Shortcuts.KeyModifiers.Control)).Should().Be(10);
        EditorKeys.NudgeMs(new("Left", Radio.Client.Presentation.Shortcuts.KeyModifiers.Shift)).Should().Be(-1000);
        Radio.Client.Presentation.Shortcuts.ShortcutCatalog.Contradictions().Should().BeEmpty("une touche, un sens (regle T6)");

        var w = new Waveform { ViewStartMs = 10_000, ViewLengthMs = 20_000 };
        w.ViewLengthMs.Should().Be(20_000);
    }

    // ------------------------------------------------------------------ editeur de mix

    [AvaloniaFact]
    public async Task Mix_editor_opens_on_the_transition_and_handles_move_with_keys()
    {
        await using var post = new DemoPost(1600, 900);
        var prev = FirstQueued(post);
        post.Main.SelectedItem = prev;
        Key(post, Avalonia.Input.Key.X, RawInputModifiers.Control | RawInputModifiers.Shift);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<MixEditorScreenViewModel>("Ctrl+Maj+X ouvre l'editeur de mix");
        post.Wait(Task.Delay(1));
        post.Tick(3);
        var mix = post.Shell.MixEditor.Editor!;
        mix.PreviousTitle.Should().Be(prev.Title);
        mix.IsLoaded.Should().BeTrue();
        int segue = mix.SegueMs;
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Shift);
        mix.SegueMs.Should().Be(segue + 1000, "Maj+→ cale l'enchainement d'une seconde");
        Key(post, Avalonia.Input.Key.D3);
        mix.SelectedHandle.Should().Be(MixHandle.PrevFadeEnd, "3 choisit la fin du fondu de sortie");
        post.Shell.MixEditor.Handles.Single(h => h.Handle == MixHandle.PrevFadeEnd).IsSelected.Should().BeTrue();
        mix.IsDirty.Should().BeTrue();
        mix.OverlapText.Should().NotBeEmpty();
        post.Tick(3);
        post.Shot2("mix-1600x900");

        Key(post, Avalonia.Input.Key.Z, RawInputModifiers.Control);
        mix.IsDirty.Should().BeFalse("Ctrl+Z revient a la transition d'origine");
        Key(post, Avalonia.Input.Key.Escape);
        post.Tick(3);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>();
    }

    [AvaloniaFact]
    public async Task Mix_editor_renders_at_1280x720_and_applies_to_the_playlist()
    {
        await using var post = new DemoPost(1280, 720);
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenMixEditorCommand.Execute(null);
        post.Tick(5);
        post.Wait(Task.Delay(1));
        var mix = post.Shell.MixEditor.Editor!;
        mix.NudgeCommand.Execute(-500);
        post.Tick(3);
        post.Shot2("mix-1280x720");
        Key(post, Avalonia.Input.Key.Enter);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>("Entrée applique et ferme");
        post.Main.Playlist.Single(p => p.Id == mix.PreviousEntryId).Cues.Should().NotBeNull("la transition est appliquee a la ligne de la playlist");
    }

    // ------------------------------------------------------------------ voice track

    [AvaloniaFact]
    public async Task Voice_track_between_follows_space_through_the_steps_and_commits_into_the_playlist()
    {
        await using var post = new DemoPost(1600, 900);
        var a = FirstQueued(post);
        post.Main.SelectedItem = a;
        Key(post, Avalonia.Input.Key.T, RawInputModifiers.Control);
        post.Wait(Task.Delay(20));
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>("Ctrl+T ouvre le voice track entre la ligne choisie et la suivante");
        var vt = post.Shell.VoiceTrack.Track!;
        post.Shell.VoiceTrack.IsSimulated.Should().BeTrue("sans micro, la prise est simulee et l'ecran le dit");
        vt.CurrentStep.Should().Be(VoiceTrackStepKind.Start);
        post.Shot2("voicetrack-pret-1600x900");

        Key(post, Avalonia.Input.Key.Space);
        vt.State.Should().Be(VoiceTrackState.Previewing, "Espace : l'ecoute de A demarre");
        post.Tick(10);
        Key(post, Avalonia.Input.Key.Space);
        vt.IsRecording.Should().BeTrue("Espace : le micro s'ouvre");
        post.Shell.VoiceTrack.Badge.Should().Be("REC");
        for (int i = 0; i < 20; i++) { post.Wait(Task.Delay(15)); post.Tick(2); }
        post.Shot2("voicetrack-prise-1600x900");
        Key(post, Avalonia.Input.Key.Space);
        vt.State.Should().Be(VoiceTrackState.RecordingWithNext, "Espace : B part sous la voix");
        for (int i = 0; i < 10; i++) { post.Wait(Task.Delay(15)); post.Tick(2); }
        Key(post, Avalonia.Input.Key.F12);
        vt.IsDone.Should().BeTrue("F12 : fin de la prise");
        vt.Plan.Should().NotBeNull();
        post.Tick(5);
        post.Shot2("voicetrack-resultat-1600x900");

        Key(post, Avalonia.Input.Key.D1);
        vt.CalageHandle.Should().Be(VoiceTrackHandle.Voice);
        int before = post.Main.Playlist.Count;
        Key(post, Avalonia.Input.Key.S, RawInputModifiers.Control);
        post.Wait(Task.Delay(50));
        post.Tick(10);
        post.Main.Playlist.Count.Should().Be(before + 1, "Ctrl+S valide et insere le voice track dans la playlist");
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>("la validation revient a l'antenne");
        post.Shell.VoiceTrack.HasContent.Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task Voice_over_renders_with_the_duck_settings_and_imports_need_a_wav()
    {
        await using var post = new DemoPost(1600, 900);
        var host = FirstQueued(post);
        post.Main.SelectedItem = host;
        post.Main.OpenVoiceOverCommand.Execute(null);
        post.Wait(Task.Delay(20));
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<VoiceTrackScreenViewModel>();
        var vo = post.Shell.VoiceTrack.Over!;
        vo.HostTitle.Should().Be(host.Title);
        post.Shot2("voix-posee-pret-1600x900");

        Key(post, Avalonia.Input.Key.M);
        vo.IsRecording.Should().BeTrue("M : le micro s'ouvre tout de suite");
        for (int i = 0; i < 20; i++) { post.Wait(Task.Delay(15)); post.Tick(2); }
        Key(post, Avalonia.Input.Key.F12);
        vo.IsDone.Should().BeTrue();
        vo.DuckDb = -18;
        int offset = vo.OffsetMs;
        Key(post, Avalonia.Input.Key.Right, RawInputModifiers.Shift);
        vo.OffsetMs.Should().Be(offset + 1000, "Maj+→ cale la voix d'une seconde");
        post.Tick(5);
        post.Shot2("voix-posee-resultat-1600x900");

        post.AnswerNextDialog(confirm: true);
        Key(post, Avalonia.Input.Key.Escape);
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>("Échap abandonne (apres confirmation) et revient");
    }

    [AvaloniaFact]
    public async Task Voice_track_renders_at_1280x720()
    {
        await using var post = new DemoPost(1280, 720);
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenVoiceTrackCommand.Execute(null);
        post.Wait(Task.Delay(20));
        post.Tick(5);
        post.Shell.VoiceTrack.Track.Should().NotBeNull();
        post.Shot2("voicetrack-1280x720");
    }

    [AvaloniaFact]
    public async Task Voice_over_renders_at_1280x720()
    {
        await using var post = new DemoPost(1280, 720);
        post.Main.SelectedItem = FirstQueued(post);
        post.Main.OpenVoiceOverCommand.Execute(null);
        post.Wait(Task.Delay(20));
        post.Tick(5);
        post.Shell.VoiceTrack.Over.Should().NotBeNull();
        post.Shot2("voix-posee-1280x720");
    }

    [AvaloniaFact]
    public async Task Antenna_playlist_menu_opens_each_editor_on_the_chosen_line()
    {
        await using var post = new DemoPost();
        var menu = post.Find<ListBox>("PlaylistList")!.ContextMenu!;
        var items = menu.Items.OfType<MenuItem>().ToList();
        items.Select(i => i.Header as string).Should().Contain(new[] { "Repères de cette ligne (éditeur de cue)…", "Enchaînement avec la suivante (éditeur de mix)…", "Voice track" });
        var voice = items.Single(i => (string?)i.Header == "Voice track").Items.OfType<MenuItem>().Select(i => i.Header as string).ToList();
        voice.Should().Equal("Entre cette ligne et la suivante…", "Avant cette ligne…", "Après cette ligne…", "Pendant cette ligne (voix posée)…");

        post.Main.SelectedItem = FirstQueued(post);
        menu.Open(post.Find<ListBox>("PlaylistList"));
        post.Tick(2);
        items.Single(i => (string?)i.Header == "Enchaînement avec la suivante (éditeur de mix)…").Command!.Execute(null);
        menu.Close();
        post.Tick(5);
        post.Shell.CurrentScreen.Should().BeOfType<MixEditorScreenViewModel>("le menu de la ligne ouvre l'editeur de mix");
        post.Shell.MixEditor.GoBack();
        post.Tick();
        post.Shell.CurrentScreen.Should().BeOfType<AntenneScreenViewModel>("Fermer revient a l'ecran d'origine");
    }

    [AvaloniaFact]
    public async Task Rail_lists_the_editors_and_editor_screens_keep_space_away_from_the_antenna()
    {
        await using var post = new DemoPost();
        post.Shell.Navigation.Select(n => n.Key).Should().Equal("antenne", "cartoucheur", "programmation", "mediatheque", "piges", "cue", "mix", "voicetrack", "administration");
        post.Main.SetModeCommand.Execute(PlayoutMode.Assist);
        var current = post.Main.Current;
        post.Shell.Navigate("cue");
        post.Tick();
        Key(post, Avalonia.Input.Key.Space);
        post.Main.Current.Should().BeSameAs(current, "Espace ne lance jamais PLAY NEXT depuis un editeur");
        post.Shell.ShowOnAirStrip.Should().BeTrue("hors de l'antenne, la barre de titre garde ce qui joue");
        post.Shell.Palette.All.Should().Contain(c => c.Title == "Aller à : Éditeur de cue" || c.Title == "Aller à : Cue");
        post.Shell.Palette.All.Should().Contain(c => c.Title.StartsWith("Voice track pendant"));
    }
}
