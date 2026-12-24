using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Desktop.Views.Antenne;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Gardes de l'edition en direct sur l'Antenne (regle partagee PlaylistEditRules) : la ligne qui part (depart dans moins de 20 s
/// en AUTO) porte « PART » et ses gestes sont grises avec leur raison (infobulle, bandeau a la touche) ; une ligne a heure fixe ne se deplace pas
/// et le dit ; un depot refuse s'ecrit sur la ligne visee et dans le bandeau au lacher. Relie (controleur d'antenne de test), comme face au serveur.
/// </summary>
public sealed class AntenneEditGuardTests
{
    /// <summary>Controleur d'antenne de test : note les commandes de playlist, accepte tout.</summary>
    internal sealed class RecordingAir : IAirController
    {
        public List<string> Sent { get; } = new();
        private Task<string?> Note(string what) { Sent.Add(what); return Task.FromResult<string?>(null); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode");
        public Task<string?> MakeNextAsync(long entryId) => Note($"MakeNext {entryId}");
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note($"Move {entryId} {newIndex}");
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow");
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle");
        public Task<string?> RemoveAsync(long entryId) => Note($"Remove {entryId}");
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note("Insert");
        public Task<string?> InsertAtAsync(long mediaItemId, int index) => Note($"InsertAt {index}");
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note("SetCues");
    }

    private static void Press(Window window, Key key, RawInputModifiers modifiers = RawInputModifiers.None)
    {
        var physical = key switch { Key.Up => PhysicalKey.ArrowUp, Key.Down => PhysicalKey.ArrowDown, Key.N => PhysicalKey.N, _ => Enum.Parse<PhysicalKey>(key.ToString()) };
        window.KeyPress(key, modifiers, physical, null);
    }

    private static T Named<T>(Visual root, string name) where T : Control => root.GetVisualDescendants().OfType<T>().First(c => c.Name == name);

    /// <summary>Poste relie (controleur de test), en AUTO, l'element a l'antenne a <paramref name="remaining"/> de l'enchainement.</summary>
    private static (DemoPost Post, RecordingAir Air) Linked(TimeSpan remaining, double width = 1600, double height = 900)
    {
        var post = new DemoPost(width, height);
        post.Main.Mode.Should().Be(PlayoutMode.Auto, "la demonstration tourne en AUTO");
        var air = new RecordingAir();
        post.Main.Air = air;
        post.Main.Current.Should().NotBeNull();
        post.Main.Remaining = remaining;
        post.Tick(26); // une seconde : les gardes sont recalculees
        return (post, air);
    }

    private static PlaylistItemViewModel FirstQueued(DemoPost post) => post.Main.Playlist.First(p => p.Status == ItemStatus.Queued);

    private static IEnumerable<string> Toasts(DemoPost post) => post.Toasts.Items.Select(t => t.Message);

    [AvaloniaFact]
    public async Task The_line_leaving_in_less_than_20_s_says_PART_and_its_greyed_gestures_say_why()
    {
        var (post, air) = Linked(TimeSpan.FromSeconds(10));
        await using var _ = post;
        var next = FirstQueued(post);
        next.AirStateLabel.Should().Be("PART", "la ligne part dans 10 s");
        next.AirStateTip.Should().Contain("moins de 20 secondes");

        post.Main.SelectedItem = next;
        post.Tick(2);
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeFalse("une ligne qui part ne se retire plus");
        post.Main.MoveSelectedDownCommand.CanExecute(null).Should().BeFalse();
        var remove = Named<Button>(post.Window, "RemoveSelectedButton");
        remove.IsEffectivelyEnabled.Should().BeFalse();
        ToolTip.GetTip(remove)!.ToString().Should().Contain(next.Title).And.Contain("moins de 20 secondes").And.Contain("retiré");
        ToolTip.GetShowOnDisabled(remove).Should().BeTrue("l'infobulle d'un bouton grise se lit");

        // Suppr : rien ne part, la raison s'ecrit dans le bandeau.
        Press(post.Window, Key.Delete);
        post.Tick(3);
        post.Dialogs.Current.Should().BeNull("aucune confirmation : le geste est refuse");
        air.Sent.Should().NotContain(s => s.StartsWith("Remove"));
        Toasts(post).Should().Contain(m => m.Contains(next.Title) && m.Contains("ne peut plus être retiré"));
        post.Toasts.Items.Last().Severity.Should().Be(Radio.Client.Presentation.Shell.Severity.Warning);
    }

    [AvaloniaFact]
    public async Task With_time_left_the_armed_line_says_PRET_and_can_still_be_removed()
    {
        var (post, _) = Linked(TimeSpan.FromMinutes(2));
        await using var __ = post;
        var next = FirstQueued(post);
        post.Main.Decks.Any(d => d.IsReady && ReferenceEquals(d.Item, next)).Should().BeTrue("le suivant est charge sur un deck");
        next.AirStateLabel.Should().Be("SUIVANT", "en telecommande, le poste ne sait pas ce que le serveur a vraiment charge");
        post.Main.HoldsAirProbe = () => true; // studio local : les decks sont ceux du moteur du poste
        post.Tick(26);
        next.AirStateLabel.Should().Be("PRÊT");
        post.Main.SelectedItem = next;
        post.Tick(2);
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        post.Main.RemoveToolTip.Should().StartWith("Retirer la ligne");
    }

    [AvaloniaFact]
    public async Task A_hard_time_line_does_not_move_and_says_why_on_ctrl_up()
    {
        var (post, air) = Linked(TimeSpan.FromMinutes(2));
        await using var _ = post;
        var hard = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Hard);
        post.Main.SelectedItem = hard;
        post.Tick(2);
        post.Main.MoveSelectedUpCommand.CanExecute(null).Should().BeFalse();
        post.Main.CanMoveItem(hard).Should().BeFalse("la ligne ne part pas a la souris non plus");
        post.Main.MoveToolTip.Should().Contain("heure fixe");
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeTrue("une heure fixe se retire");
        post.Main.PlaySelectedNextCommand.CanExecute(null).Should().BeFalse("« jouer ensuite » deplace la ligne : refuse a heure fixe");
        post.Main.PlaySelectedNextToolTip.Should().Contain("heure fixe");

        Press(post.Window, Key.Up, RawInputModifiers.Control);
        post.Tick(3);
        air.Sent.Should().NotContain(s => s.StartsWith("Move"));
        Toasts(post).Should().Contain(m => m.Contains(hard.Title) && m.Contains("heure fixe"));
    }

    [AvaloniaFact]
    public async Task A_drop_in_front_of_the_leaving_line_is_refused_on_the_target_and_said_on_release()
    {
        var (post, air) = Linked(TimeSpan.FromSeconds(10));
        await using var _ = post;
        var list = Named<ListBox>(post.Window, "PlaylistList");
        var view = post.Window.GetVisualDescendants().OfType<AntenneScreenView>().First();
        var next = FirstQueued(post);
        // Une ligne ordinaire plus bas, qu'on remonte devant la ligne qui part.
        var mover = post.Main.Playlist.Skip(post.Main.Playlist.IndexOf(next) + 1)
            .First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Normal && !p.IsInScreen && post.Main.CanMoveItem(p));
        list.ScrollIntoView(mover);
        post.Tick(3);
        ListBoxItem Row(PlaylistItemViewModel p) => list.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, p));
        Point Center(Control c, double dy = 0) => c.TranslatePoint(new Point(c.Bounds.Width / 2, c.Bounds.Height / 2 + dy), post.Window)!.Value;

        var from = Center(Row(mover));
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y - 12), RawInputModifiers.LeftMouseButton);
        list.ScrollIntoView(next);
        post.Tick(2);
        var target = Row(next);
        var over = Center(target, -target.Bounds.Height / 4); // moitie haute : avant la ligne qui part
        post.Window.MouseMove(over, RawInputModifiers.LeftMouseButton);
        post.Tick(2);
        view.RowDrag.IsDragging.Should().BeTrue();
        view.RowDrag.ShownRefusal.Should().Contain(next.Title).And.Contain("plus rien ne peut passer avant lui");
        target.Classes.Should().Contain("dropno", "la ligne visee porte l'etiquette « Dépôt refusé »");
        post.Shot("glisser-refuse-1600x900", Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_LIVEEDIT") ?? Path.Combine(Path.GetTempPath(), "radio-shots", "antenne-edition-directe"));

        post.Window.MouseUp(over, MouseButton.Left);
        post.Tick(3);
        air.Sent.Should().NotContain(s => s.StartsWith("Move"), "le depot est refuse");
        Toasts(post).Should().Contain(m => m.Contains("plus rien ne peut passer avant lui"));
        target.Classes.Should().NotContain("dropno");
    }

    [AvaloniaFact]
    public async Task A_hard_time_command_has_no_start_and_creates_no_false_refusal()
    {
        var (post, _) = Linked(TimeSpan.FromMinutes(2));
        await using var __ = post;
        var next = FirstQueued(post);
        // Une Commande a heure fixe dans 10 s, juste apres le suivant : elle ne prend jamais l'antenne.
        var command = new PlaylistItemViewModel(9001, ItemType.Command, "", "Commande de test", TimeSpan.Zero, TimeSpan.Zero, TimeSpan.Zero, "")
        {
            Status = ItemStatus.Queued,
            Timing = ItemTiming.Hard,
            FixedAt = DateTime.Now.AddSeconds(10),
            AirLength = TimeSpan.Zero,
        };
        int at = post.Main.Playlist.IndexOf(next) + 1;
        post.Main.Playlist.Insert(at, command);
        var after = post.Main.Playlist[at + 1];
        post.Tick(26);
        command.AirStateLabel.Should().BeNull("une commande n'a pas de depart estime : pas de PART");
        after.AirStateLabel.Should().NotBe("PART", "la commande ne relance pas l'estimation de la suite a son heure");
        post.Main.EditRefusal(command, Radio.Automation.PlaylistEdit.Remove).Should().BeNull();
        post.Main.EditRefusal(after, Radio.Automation.PlaylistEdit.Remove).Should().BeNull();
        // Une ligne ordinaire plus bas se glisse juste devant la commande : une commande a heure fixe ne fait pas barriere (garde de 45 s).
        var mover = post.Main.Playlist.Skip(at + 1).First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Normal && !p.IsInScreen);
        post.Main.DropRefusal(mover, at).Should().BeNull("rien ne fait barriere devant une commande");
        post.Main.DropIndexFor(mover, at).Should().Be(at);
    }

    [AvaloniaFact]
    public async Task In_assist_the_post_prejudges_hard_times_only_when_it_knows_they_fire()
    {
        var (post, air) = Linked(TimeSpan.FromMinutes(2));
        await using var _ = post;
        post.Main.Mode = PlayoutMode.Assist;
        var hard = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Hard);
        hard.FixedAt = DateTime.Now.AddSeconds(10);
        post.Main.SelectedItem = hard;

        // Relie au serveur : le poste ne sait pas si l'automation tire les heures fixes en ASSIST ; il ne pre-juge rien, le serveur tranche.
        post.Main.AssistHardTimesProbe = () => null;
        post.Tick(26);
        hard.AirStateLabel.Should().NotBe("PART");
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeTrue("aucun refus annonce sans savoir : la raison du serveur s'affichera");
        post.Main.PlaySelectedNextCommand.CanExecute(null).Should().BeTrue();

        // Studio local (ou demonstration) dont l'automation tire les heures fixes en ASSIST : l'heure fixe dans 10 s est gardee.
        post.Main.AssistHardTimesProbe = () => true;
        post.Tick(26);
        hard.AirStateLabel.Should().Be("PART");
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
        post.Main.RemoveToolTip.Should().Contain("moins de 20 secondes");

        // Automation qui ne les tire pas : rien n'est garde.
        post.Main.AssistHardTimesProbe = () => false;
        post.Tick(26);
        hard.AirStateLabel.Should().NotBe("PART");
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        air.Sent.Should().BeEmpty();
    }

    [AvaloniaFact]
    public async Task Adding_after_the_on_air_line_goes_after_the_leaving_line_and_says_so()
    {
        var (post, air) = Linked(TimeSpan.FromSeconds(10));
        await using var _ = post;
        var next = FirstQueued(post);
        next.AirStateLabel.Should().Be("PART");
        int nextIndex = post.Main.Playlist.IndexOf(next);
        post.Main.SelectedItem = post.Main.Current;
        post.Tick(2);
        Press(post.Window, Key.Insert);
        post.Tick(3);
        var picker = post.Shell.Antenne.AddPicker!;
        picker.SearchDelayMs = 0;
        post.Wait(picker.SearchTask);
        post.Tick(2);
        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        for (int i = 0; i < 200 && post.Shell.Antenne.AddPicker is not null; i++) { post.Tick(); Thread.Sleep(2); }
        post.Shell.Antenne.AddPicker.Should().BeNull("l'insertion n'est jamais refusee");
        int expected = nextIndex + 1;
        while (expected < post.Main.Playlist.Count && post.Main.Playlist[expected].Screen is { } sc && sc == post.Main.Playlist[expected - 1].Screen) expected++;
        air.Sent.Should().Contain($"InsertAt {expected}", "rien ne s'insere devant la ligne qui part : juste apres elle (et apres un ecran qui la suivrait)");
        Toasts(post).Should().Contain(m => m.Contains("ajouté") && m.Contains("placé après"));
    }

    [AvaloniaFact]
    public async Task Nothing_on_air_in_remote_control_gives_no_false_PART()
    {
        var (post, _) = Linked(TimeSpan.FromSeconds(10));
        await using var __ = post;
        // L'antenne du serveur s'est arretee : des lignes deja jouees, plus rien a l'antenne. Le moteur n'est pas « lance » : rien n'enchaine,
        // aucune heure fixe n'est tiree.
        post.Main.Current = null;
        var hard = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Hard);
        hard.FixedAt = DateTime.Now.AddSeconds(10);
        post.Tick(26);
        post.Main.Playlist.Should().Contain(p => p.Status == ItemStatus.Played);
        post.Main.Playlist.Where(p => p.Status == ItemStatus.Queued).Should().OnlyContain(p => p.AirStateLabel != "PART");
        post.Main.SelectedItem = FirstQueued(post);
        post.Tick(2);
        post.Main.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task Ctrl_up_that_would_fall_back_in_place_at_the_edge_of_a_started_screen_says_why()
    {
        var (post, air) = Linked(TimeSpan.FromMinutes(2));
        await using var _ = post;
        var main = post.Main;
        // L'ecran a commence (la ligne a l'antenne en fait partie) ; une ligne ordinaire juste apres lui ne peut pas y remonter.
        var next = FirstQueued(post);
        main.Current!.Screen = "Écran test";
        next.Screen = "Écran test";
        var line = new PlaylistItemViewModel(9002, ItemType.Music, "Artiste", "Ligne ordinaire", TimeSpan.FromMinutes(3), TimeSpan.Zero, TimeSpan.Zero, "") { Status = ItemStatus.Queued };
        main.Playlist.Insert(main.Playlist.IndexOf(next) + 1, line);
        main.SelectedItem = line;
        post.Tick(26);
        main.MoveSelectedUpCommand.CanExecute(null).Should().BeFalse("recalee au bord de l'ecran, elle retomberait a sa place");
        Press(post.Window, Key.Up, RawInputModifiers.Control);
        post.Tick(3);
        air.Sent.Should().NotContain(s => s.StartsWith("Move"));
        Toasts(post).Should().Contain(m => m.Contains("Ligne ordinaire") && m.Contains("ne se coupe pas"));
    }

    [AvaloniaFact]
    public async Task Trying_to_drag_a_hard_time_line_says_why()
    {
        var (post, _) = Linked(TimeSpan.FromMinutes(2));
        await using var __ = post;
        var list = Named<ListBox>(post.Window, "PlaylistList");
        var hard = post.Main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Timing == ItemTiming.Hard);
        list.ScrollIntoView(hard);
        post.Tick(3);
        var row = list.GetVisualDescendants().OfType<ListBoxItem>().First(i => ReferenceEquals(i.DataContext, hard));
        var from = row.TranslatePoint(new Point(row.Bounds.Width / 2, row.Bounds.Height - 6), post.Window)!.Value;
        post.Window.MouseDown(from, MouseButton.Left);
        post.Window.MouseMove(new Point(from.X, from.Y + 20), RawInputModifiers.LeftMouseButton);
        post.Window.MouseUp(new Point(from.X, from.Y + 20), MouseButton.Left);
        post.Tick(3);
        Toasts(post).Should().Contain(m => m.Contains(hard.Title) && m.Contains("heure fixe"));
    }
}
