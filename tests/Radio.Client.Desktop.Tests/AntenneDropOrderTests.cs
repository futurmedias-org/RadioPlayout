using System.Net;
using System.Net.Http.Json;
using Avalonia.Headless.XUnit;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Backends;
using Radio.Automation;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Gardes du direct (relecture finale) : deposer plusieurs elements de la mediatheque garde leur ordre meme quand le premier
/// est recale (au milieu d'un ecran : apres l'ecran) ; chacun se pose juste apres la ligne que le precedent a vraiment posee. Le recalage se dit
/// dans le bandeau. En telecommande (serveur simule qui applique la regle partagee) et en studio local (moteur reel du poste). En demonstration,
/// insertion, recyclage, « Jouer ensuite » et retrait passent par la meme regle, rejugee au moment du geste.
/// </summary>
public sealed class AntenneDropOrderTests
{
    private static readonly CuePointsDto Cues = new(0, 180_000, null, null, null, null, null, 0);

    /// <summary>Playlist du tenant de l'antenne : une ligne a l'antenne, A, l'ecran S1-S2-S3, B.</summary>
    private static readonly (string Title, EntryStatus Status, string? Screen)[] Lines =
    {
        ("Joue", EntryStatus.Playing, null), ("A", EntryStatus.Queued, null),
        ("S1", EntryStatus.Queued, "Écran"), ("S2", EntryStatus.Queued, "Écran"), ("S3", EntryStatus.Queued, "Écran"), ("B", EntryStatus.Queued, null),
    };

    private static PlaylistEntry Media(long mediaItemId) => new()
    {
        MediaItemId = mediaItemId,
        Title = mediaItemId == 501 ? "X" : "Y",
        Artist = "Artiste",
        FilePath = "silence:8000",
        DurationMs = 180_000,
        Cues = Cues,
    };

    /// <summary>Remplace la playlist affichee du poste par les lignes du tenant de l'antenne (memes identifiants, meme ordre).</summary>
    private static void Mirror(MainViewModel main, IReadOnlyList<PlaylistEntry> entries)
    {
        main.Playlist.Clear();
        foreach (var e in entries)
            main.Playlist.Add(new PlaylistItemViewModel(e.Id, e.Screen is null ? ItemType.Music : ItemType.Ad, "Artiste", e.Title, TimeSpan.FromMinutes(3), TimeSpan.Zero, TimeSpan.Zero, "Test")
            {
                Status = e.Status == EntryStatus.Playing ? ItemStatus.Playing : ItemStatus.Queued,
                Screen = e.Screen,
            });
    }

    /// <summary>Serveur simule : la commande Insert passe par la regle partagee (comme radio-server) et l'etat revient avec la reponse.</summary>
    private sealed class RuleServer : HttpMessageHandler
    {
        public Playlist Playlist { get; } = new();

        protected override async Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
        {
            if (request.Method != HttpMethod.Post || !request.RequestUri!.AbsolutePath.EndsWith("/air/commands", StringComparison.Ordinal))
                return new HttpResponseMessage(HttpStatusCode.NotFound);
            var cmd = (await request.Content!.ReadFromJsonAsync<AirCommandDto>(ApiClient.Json, ct))!;
            string? message = null;
            if (cmd.Kind == "Insert")
            {
                var entry = Media(cmd.MediaItemId!.Value);
                entry.Origin = EntryOrigin.Manual;
                message = PlaylistEditRules.ApplyInsert(Playlist, entry, cmd.Index ?? 0, PlaylistEditContext.Idle(DateTime.UtcNow)).Verdict.Moved;
            }
            var held = new AirLockDto(1, LockHolderKind.None, null, null, null, false);
            var playlist = Playlist.Snapshot().Select(e => new PlaylistEntryDto(e.Id, e.MediaItemId, e.Kind, e.Title, e.Artist, e.FilePath, e.DurationMs, e.Cues,
                (int)e.Timing, e.FixedTimeUtc, e.FadeOutMs, (int)e.Status, null, null, null, e.Note, (int)e.Origin, null, e.Screen)).ToList();
            var state = new StationStateDto(1, "RADIO", DateTime.UtcNow, held, 0, true, playlist, null, 0, 0, 0, Array.Empty<string>());
            return new HttpResponseMessage(HttpStatusCode.OK) { Content = JsonContent.Create(new AirCommandResultDto(true, message, state), options: ApiClient.Json) };
        }
    }

    [AvaloniaFact]
    public async Task Remote_dropping_two_items_in_the_middle_of_a_screen_keeps_their_order_and_says_where_they_went()
    {
        await using var post = new DemoPost();
        var main = post.Main;
        var server = new RuleServer();
        foreach (var (title, status, screen) in Lines)
            server.Playlist.Append(new PlaylistEntry { Title = title, Artist = "Artiste", FilePath = "/m/" + title + ".flac", DurationMs = 180_000, Cues = Cues, Status = status, Screen = screen });
        Mirror(main, server.Playlist.Snapshot());
        main.Air = new RemoteAirController(new HttpStationLink(new ApiClient(new Uri("http://radio.example.org/"), handler: server), "RADIO"));

        // X puis Y lâchés entre S1 et S2 : X passe après l'écran, Y juste après X (sans la correction : S3, Y, X).
        int s2 = main.Playlist.ToList().FindIndex(p => p.Title == "S2");
        (await main.DropMediaRangeAsync(new long[] { 501, 502 }, s2)).Should().Be(2);
        server.Playlist.Snapshot().Select(e => e.Title).Should().Equal("Joue", "A", "S1", "S2", "S3", "X", "Y", "B");
        main.LastInfo.Should().Be("2 éléments ajoutés, à la suite : le premier placé après l'écran « Écran » : un écran ne se coupe pas");
    }

    [AvaloniaFact]
    public async Task Studio_local_dropping_two_items_in_the_middle_of_a_screen_keeps_their_order()
    {
        var fmt = new AudioFormat(8000, 2);
        using var audio = new AudioEngine(fmt, new NullAudioBackend(), new LocalAirGuardTests.SilenceDecoders(), new AudioEngineOptions(PlayerRingSeconds: 1));
        var bus = audio.CreateBus("ON AIR");
        audio.OpenOutput(bus, new AudioOutputSettings(AudioApi.Null, null, fmt, 10));
        string dir = Path.Combine(Path.GetTempPath(), "radio-drop-order-tests", Guid.NewGuid().ToString("N"));
        try
        {
            await using var session = new ClientSession(new LocalAirGuardTests.GrantingLink(), new ClientSessionOptions("poste-test", "Studio test", 1, Path.Combine(dir, "cache"),
                Path.Combine(dir, "asrun.jsonl"), Automation: new AutomationOptions(CheckFilesExist: false)), audio, bus);
            (await session.TakeAirAsync()).Granted.Should().BeTrue();
            var engine = session.LocalEngine!;
            // Lignes en attente seulement : rien ne part tout seul ici (le sujet est l'ecran, pas la ligne qui part).
            foreach (var (title, _, screen) in Lines.Skip(1))
                engine.Playlist.Insert(int.MaxValue, new PlaylistEntry { Title = title, Artist = "Artiste", FilePath = "silence:8000", DurationMs = 180_000, Cues = Cues, Screen = screen });

            await using var post = new DemoPost();
            var main = post.Main;
            Mirror(main, engine.Playlist.Snapshot());
            var air = new LocalAirController(session) { EntryFactory = id => Task.FromResult<PlaylistEntry?>(Media(id)) };
            main.Air = air;

            int s2 = main.Playlist.ToList().FindIndex(p => p.Title == "S2");
            (await main.DropMediaRangeAsync(new long[] { 501, 502 }, s2)).Should().Be(2);
            engine.Playlist.Snapshot().Select(e => e.Title).Should().Equal("A", "S1", "S2", "S3", "X", "Y", "B");
            main.LastInfo.Should().Contain("placé après l'écran « Écran »");
        }
        finally { try { Directory.Delete(dir, true); } catch (Exception) { } }
    }

    /// <summary>Demonstration (aucun controleur d'antenne), en AUTO, l'element a l'antenne a <paramref name="remaining"/> de l'enchainement.</summary>
    private static DemoPost Demo(TimeSpan remaining)
    {
        var post = new DemoPost();
        post.Main.Air.Should().BeNull("demonstration : aucun controleur d'antenne");
        post.Main.Mode.Should().Be(Radio.Client.Presentation.ViewModels.PlayoutMode.Auto);
        post.Main.Current.Should().NotBeNull();
        OnAirLeft(post, remaining);
        post.Tick(26);
        return post;
    }

    /// <summary>Le deck a l'antenne de la demonstration avance jusqu'a <paramref name="left"/> de la fin (le reste se recalcule a chaque image).</summary>
    private static void OnAirLeft(DemoPost post, TimeSpan left)
    {
        var deck = post.Main.Decks.First(d => d.IsOnAir && d.Item is not null);
        deck.Position = deck.Item!.Duration - left;
        post.Tick(2);
    }

    [AvaloniaFact]
    public async Task Demo_insertion_and_recycling_go_after_the_line_leaving_within_20_s()
    {
        await using var post = Demo(TimeSpan.FromSeconds(10));
        var main = post.Main;
        var next = main.Playlist.First(p => p.Status == ItemStatus.Queued);
        var sample = main.Playlist.First(p => p.Status == ItemStatus.Queued && p.Type == ItemType.Music);

        main.InsertLocal(new PlaylistItemViewModel(main.NextLocalId(), ItemType.Music, "Artiste", "Insérée", sample.Duration, sample.Intro, sample.Outro, sample.Category), atEnd: false);
        int at = main.Playlist.ToList().FindIndex(p => p.Title == "Insérée");
        main.Playlist[at - 1].Should().BeSameAs(next, "jamais devant la ligne qui part");
        main.LastInfo.Should().Contain("ajouté, placé après").And.Contain(next.Title).And.Contain("moins de 20 secondes");

        var played = new PlaylistItemViewModel(main.NextLocalId(), ItemType.Music, "Artiste", "Ancien", sample.Duration, sample.Intro, sample.Outro, sample.Category) { Status = ItemStatus.Played };
        main.Playlist.Insert(0, played);
        main.SelectedItem = played;
        main.RecycleSelectedCommand.Execute(null);
        var titles = main.Playlist.Select(p => p.Title).ToList();
        titles.LastIndexOf("Ancien").Should().Be(titles.IndexOf(next.Title) + 1, "la copie passe juste apres la ligne qui part");
        main.LastInfo.Should().Contain("recyclé, placé après").And.Contain(next.Title);
    }

    [AvaloniaFact]
    public async Task Demo_gestures_are_judged_again_when_made_not_on_the_verdict_of_the_last_pass()
    {
        await using var post = Demo(TimeSpan.FromMinutes(2));
        var main = post.Main;
        var queued = main.Playlist.Where(p => p.Status == ItemStatus.Queued).ToList();
        var next = queued[0];
        var later = queued[2];

        // « Jouer ensuite » : permis a la derniere passe, mais le suivant part maintenant dans 10 s.
        main.SelectedItem = later;
        post.Tick(2);
        main.PlaySelectedNextCommand.CanExecute(null).Should().BeTrue();
        main.Remaining = TimeSpan.FromSeconds(10);
        main.PlaySelectedNextCommand.Execute(null);
        main.Playlist.IndexOf(later).Should().BeGreaterThan(main.Playlist.IndexOf(next), "rien ne passe devant la ligne qui part");
        main.LastInfo.Should().Contain(next.Title).And.Contain("plus rien ne peut passer avant lui");

        // Retrait : la confirmation est ouverte pendant que l'antenne avance ; le suivant part alors dans 10 s.
        OnAirLeft(post, TimeSpan.FromMinutes(2));
        main.SelectedItem = next;
        post.Tick(2);
        main.RemoveSelectedCommand.CanExecute(null).Should().BeTrue();
        string? asked = null;
        Avalonia.Threading.Dispatcher.UIThread.Post(() =>
        {
            var dialog = post.Dialogs.Current ?? throw new Xunit.Sdk.XunitException("aucune confirmation");
            asked = dialog.Question;
            main.Remaining = TimeSpan.FromSeconds(10);
            dialog.ConfirmCommand.Execute(null);
        });
        main.RemoveSelectedCommand.Execute(null);
        post.Tick(2);
        asked.Should().StartWith("Retirer ");
        main.Playlist.Should().Contain(next, "rejugee apres la confirmation : elle part dans moins de 20 s");
        main.LastInfo.Should().Contain(next.Title).And.Contain("ne peut plus être retiré");
    }
}
