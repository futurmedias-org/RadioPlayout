using System.IO;
using System.Net;
using System.Net.Http;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Ecrans dans l'heure au poste (client 0.2.12, complement ADR-0011 du 2026-09-30) : dans l'onglet LOG et dans la playlist d'antenne, les
/// lignes d'un ecran sont groupees sous un en-tete « ÉCRAN PUB H15 · 1:35 » ; une ligne d'ecran se modifie dans la liste de l'ecran ;
/// l'editeur d'horloges ajoute, modifie et retire un creneau « Écran (liste séparée) ». Un serveur plus ancien (sans screen) : pas de groupe.
/// Fumee UI dans les trois themes, PNG 1600 x 900 (theme Colors) dans RADIO_UI_SHOTS.
/// </summary>
[Collection("Test collection for Radio.Client.Tests.VoiceTrackViewModelTests")]
public sealed class ScreenGroupsTests
{
    private static readonly DateTime H12 = FakeLogStore.Day.AddHours(12);

    private static LogEntryDto Line(long id, int pos, string title, int ms, ItemKind kind = ItemKind.Music, int? screen = null, string? name = null, string? source = "Musique", int timing = 0)
        => new(id, H12, pos, id, kind, title, kind == ItemKind.Music ? "Artiste " + id : "", "/m/" + id, ms, new CuePointsDto(0, ms, null, null, null, null, null, 0), timing,
            timing != 0 ? H12.AddMinutes(15) : null, H12, ms, source, null, 0, screen, name);

    /// <summary>Heure principale avec ses deux ecrans integres : PUB15 (95 s, a 15:00 en heure fixe) et PUB45 (80 s).</summary>
    private static LogHourDto HourWithScreens()
    {
        var lines = new List<LogEntryDto>
        {
            Line(1, 0, "Top horaire", 8_000, ItemKind.Id, source: "TOP HORAIRE AUTO"),
            Line(2, 1, "Bruxelles je t'aime", 290_000), Line(3, 2, "Alors on danse", 300_000), Line(4, 3, "Get Lucky", 302_000),
            Line(10, 4, "DECRO PUB BIP", 3_000, ItemKind.Jingle, 1, "Ecran pub H15", "DECRO PUB BIP", timing: 1),
            Line(11, 5, "Garage du centre", 30_000, ItemKind.Ad, 1, "Ecran pub H15", "PUB · Garage du centre"),
            Line(12, 6, "Festival de l'été", 25_000, ItemKind.Ad, 1, "Ecran pub H15", "PUB · Festival de l'été"),
            Line(13, 7, "Promo Ma Radio", 20_000, ItemKind.Jingle, 1, "Ecran pub H15", "PROMO"),
            Line(14, 8, "Medley comblage", 14_000, ItemKind.Ad, 1, "Ecran pub H15", "MEDLEYS COMBLAGES"),
            Line(15, 9, "RACCRO PUB BIP", 3_000, ItemKind.Jingle, 1, "Ecran pub H15", "RACCRO PUB BIP"),
            Line(5, 10, "Jingle court", 4_000, ItemKind.Jingle, source: "JINGLE COURTS"),
            Line(6, 11, "Levitating", 1_700_000),
            Line(20, 12, "DECRO PUB BIP", 3_000, ItemKind.Jingle, 2, "Ecran pub H45", "DECRO PUB BIP"),
            Line(21, 13, "Festival de l'été", 25_000, ItemKind.Ad, 2, "Ecran pub H45", "PUB · Festival de l'été"),
            Line(22, 14, "Garage du centre", 30_000, ItemKind.Ad, 2, "Ecran pub H45", "PUB · Garage du centre"),
            Line(23, 15, "Medley comblage", 19_000, ItemKind.Ad, 2, "Ecran pub H45", "MEDLEYS COMBLAGES"),
            Line(24, 16, "RACCRO PUB BIP", 3_000, ItemKind.Jingle, 2, "Ecran pub H45", "RACCRO PUB BIP"),
            Line(7, 17, "Blinding Lights", 800_000),
        };
        return new LogHourDto(1, H12, 1, "FLUX - General sans info", H12, 3_600_000, 0, 0, lines, Array.Empty<ScheduleConflictDto>());
    }

    [Fact]
    public void Screen_header_text_is_the_name_in_capitals_and_the_air_time_of_the_group()
    {
        ScreenGroupText.Header("Ecran pub H15", 95_000).Should().Be("ECRAN PUB H15 · 1:35");
        ScreenGroupText.Header("Écran pub H45", 79_600).Should().Be("ÉCRAN PUB H45 · 1:20", "arrondi a la seconde");
        ScreenGroupText.Header("", 5_000).Should().Be("ÉCRAN · 0:05");
        var headers = LogEntryViewModel.ScreenHeaders(HourWithScreens().Entries);
        headers.Count(h => h is not null).Should().Be(2);
    }

    // ------------------------------------------------------------------ playlist d'antenne

    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private sealed class DeadHandler : HttpMessageHandler
    {
        protected override Task<HttpResponseMessage> SendAsync(HttpRequestMessage request, CancellationToken ct)
            => Task.FromResult(new HttpResponseMessage(HttpStatusCode.ServiceUnavailable));
    }

    private static (MainViewModel Vm, LiveStationBinder Binder, ManualUiClock Clock) Linked()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        var api = new ApiClient(new Uri("http://localhost:1"), handler: new DeadHandler());
        var link = new HttpStationLink(api, "RADIO1");
        var dir = Path.Combine(Path.GetTempPath(), "radio-screen-tests", Guid.NewGuid().ToString("N"));
        var session = new ClientSession(link, new ClientSessionOptions("poste-test", "Poste test", 1, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl")));
        var user = new UserDto(1, "julie", "Julie", UserRole.Host, true, new[] { "RADIO1" }, null);
        var binder = new LiveStationBinder(vm, link, session, new StationSummaryDto(1, "RADIO1", "Ma Radio", "Europe/Paris", true, 1200), user, clock, a => a());
        vm.Air = new RemoteAirController(link);
        vm.StationName = "MA RADIO";
        return (vm, binder, clock);
    }

    /// <summary>Heure de log 10:00 UTC (12:00 a Paris) : titre a l'antenne a 12:10, deux titres, l'ecran H15 a venir (15:00 heure fixe), la suite.</summary>
    private static readonly DateTime HourUtc = new(2026, 9, 30, 10, 0, 0, DateTimeKind.Utc);

    private static PlaylistEntryDto P(long id, ItemKind kind, string artist, string title, int ms, string? screen, int status = 0, int timing = 0, DateTime? atUtc = null, DateTime? startedUtc = null, string? note = null)
        => new(id, 100 + id, kind, title, artist, $"/media/{id}.mp3", ms, new CuePointsDto(0, ms, null, null, null, null, null, 0), timing, atUtc, 0, status, null, startedUtc, null, note, 1, HourUtc, screen);

    private static void Apply(LiveStationBinder binder, ManualUiClock clock, bool withScreen = true)
    {
        clock.Advance(TimeSpan.Zero, HourUtc.AddMinutes(10).ToLocalTime());
        string? s = withScreen ? "Ecran pub H15" : null;
        var list = new[]
        {
            P(1, ItemKind.Music, "Dua Lipa", "Houdini", 185_000, null, status: 2, startedUtc: HourUtc.AddMinutes(9)),
            P(2, ItemKind.Music, "Stromae", "Alors on danse", 173_000, null),
            P(4, ItemKind.Jingle, "", "DECRO PUB BIP", 3_000, s, timing: 1, atUtc: HourUtc.AddMinutes(15), note: "PUB15"),
            P(5, ItemKind.Ad, "", "Garage du centre — révision", 30_000, s, note: "PUB15"),
            P(6, ItemKind.Ad, "", "Festival de l'été", 25_000, s, note: "PUB15"),
            P(7, ItemKind.Jingle, "", "Promo Ma Radio", 20_000, s, note: "PUB15"),
            P(8, ItemKind.Ad, "", "Medley comblage", 14_000, s, note: "PUB15"),
            P(9, ItemKind.Jingle, "", "RACCRO PUB BIP", 3_000, s, note: "PUB15"),
            P(10, ItemKind.Jingle, "", "Jingle court", 4_000, null),
            P(3, ItemKind.Music, "Angèle", "Bruxelles je t'aime", 203_000, null),
            P(11, ItemKind.Music, "Daft Punk", "Get Lucky", 248_000, null),
            P(12, ItemKind.Music, "The Weeknd", "Blinding Lights", 200_000, null),
        };
        binder.Apply(new StationStateDto(1, "RADIO1", DateTime.UtcNow, new AirLockDto(1, LockHolderKind.Server, "server", "Serveur", DateTime.UtcNow.AddSeconds(5), false),
            0, true, list, 1, 125_000, 60_000, 4000, Array.Empty<string>()));
    }

    [Fact]
    public void Playlist_groups_an_upcoming_screen_under_a_header_and_an_older_server_shows_plain_lines()
    {
        var (vm, binder, clock) = Linked();
        Apply(binder, clock);
        var decro = vm.Playlist.Single(p => p.Title == "DECRO PUB BIP");
        decro.ScreenHeaderText.Should().Be("ECRAN PUB H15 · 1:35", "en-tete du groupe sur sa premiere ligne, temps d'antenne des six lignes");
        decro.HasScreenHeader.Should().BeTrue();
        vm.Playlist.Count(p => p.IsInScreen).Should().Be(6);
        vm.Playlist.Where(p => !ReferenceEquals(p, decro)).Should().OnlyContain(p => p.ScreenHeaderText == null);
        decro.TimeText.Should().Be(HourUtc.AddMinutes(15).ToLocalTime().ToString("HH:mm:ss"), "l'ecran part a 15:00 (heure fixe)");

        // Serveur 0.x sans le champ screen (contrat 1.4) : lignes affichees sans groupe, sans erreur.
        var (old, oldBinder, oldClock) = Linked();
        Apply(oldBinder, oldClock, withScreen: false);
        old.Playlist.Should().HaveCount(12).And.OnlyContain(p => !p.IsInScreen && p.ScreenHeaderText == null);
    }

    // ------------------------------------------------------------------ editeur d'horloges

    [Fact]
    public async Task Clock_editor_adds_edits_saves_and_removes_a_screen_slot()
    {
        var store = new FakeProgrammingStore();
        store.Lists.Add(new LogListDto(8, 1, "PUB45", "Écran pub H45", 45, 2, 80_000));
        store.Lists[1] = store.Lists[1] with { TargetMs = 95_000 };
        var vm = new ClockEditorViewModel(store, new StubDialogService(), 1, null, searchDelayMs: 0);
        await vm.LoadAsync();
        vm.SelectClock(1);
        vm.ScreenLists.Select(l => l.Code).Should().Equal("PUB15", "PUB45");
        ClockPlanner.Kinds.Should().Contain(k => k.Kind == ClockSlotKind.ListInsert && k.Label == "Écran (liste séparée)" && k.BrushKey == "Brush.Type.Ad");

        vm.SelectedSlot = vm.Slots[3]; // Bloc 1
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.ListInsert));
        var s15 = vm.SelectedSlot!;
        s15.Kind.Should().Be(ClockSlotKind.ListInsert);
        s15.ShowsList.Should().BeTrue();
        s15.ShowsSource.Should().BeFalse();
        s15.ScreenList!.Code.Should().Be("PUB15", "la premiere liste d'ecran pas encore placee");
        s15.PlannedText.Should().Be("≈ 1:35", "estimation : la duree cible de l'ecran");
        s15.Summary.Should().Contain("l'écran « Écran pub H15 » (PUB15) recopié dans l'heure");
        s15.Timing = 1;
        s15.OffsetText = "15:00";
        vm.AddSlotCommand.Execute(ClockPlanner.Info(ClockSlotKind.ListInsert));
        var s45 = vm.SelectedSlot!;
        s45.ScreenList!.Code.Should().Be("PUB45");

        // Modifier : changer la liste, puis revenir.
        s45.ScreenList = vm.ScreenLists[0];
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("déjà placé", "un ecran une seule fois par horloge");
        vm.SelectedSlot!.ScreenList = vm.ScreenLists[1];
        await vm.SaveCommand.ExecuteAsync(null);
        vm.HasError.Should().BeFalse(vm.Status);
        var saved = store.Clocks.Single(c => c.Code == "STD").Slots.Where(s => s.Kind == ClockSlotKind.ListInsert).ToList();
        saved.Select(s => s.LogListId).Should().Equal(new int?[] { 7, 8 }, "la liste de chaque creneau Écran part au serveur (contrat 1.5)");
        (saved[0].Timing, saved[0].OffsetMs).Should().Be((1, 900_000));
        saved.Should().OnlyContain(s => s.Source.CategoryId == null && s.MediaItemId == null);

        // Retirer.
        vm.SelectedSlot = vm.Slots.First(s => s.Kind == ClockSlotKind.ListInsert && s.ScreenList?.Code == "PUB45");
        vm.RemoveSlotCommand.Execute(null);
        await vm.SaveCommand.ExecuteAsync(null);
        store.Clocks.Single(c => c.Code == "STD").Slots.Count(s => s.Kind == ClockSlotKind.ListInsert).Should().Be(1);

        // Sans liste (un titre tire change en creneau Ecran) : refuse ; dans une horloge d'ecran : refuse.
        var hit = vm.Slots.First(s => s.Kind == ClockSlotKind.Pick);
        hit.Kind = ClockSlotKind.ListInsert;
        hit.ScreenListText.Should().Be("Choisir l'écran…");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("choisir la liste de l'écran");
        hit.Kind = ClockSlotKind.Pick;
        vm.SelectedList = vm.Lists.Single(l => l.Code == "PUB15");
        await vm.SaveCommand.ExecuteAsync(null);
        vm.Status.Should().Contain("liste principale");
    }

    [Fact]
    public void Clock_planner_counts_a_screen_slot_and_aims_the_block_before_a_hard_screen_at_its_time()
    {
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var slots = new[]
        {
            new ClockSlotDto(1, 0, ClockSlotKind.Fill, "Bloc 1", 0, 0, null, null, FakeProgrammingStore.Cat(1), 870_000, null),
            new ClockSlotDto(2, 1, ClockSlotKind.ListInsert, "Ecran pub H15", 900_000, 1, null, null, none, null, null, 1, 7),
            new ClockSlotDto(3, 2, ClockSlotKind.Fill, "Bloc 3", 0, 0, null, null, FakeProgrammingStore.Cat(1), null, null),
        };
        var plan = ClockPlanner.Compute(slots, ClockPlanner.HourMs, new ClockPlanner.Context { ScreenList = id => id == 7 ? ("Écran pub H15", 95_000) : null });
        plan.Slots[0].EndMs.Should().Be(900_000, "le bloc vise l'heure fixe de l'ecran, comme le generateur");
        plan.Slots[1].GapMs.Should().Be(0, "pas de trou devant l'ecran");
        (plan.Slots[1].StartMs, plan.Slots[1].EndMs, plan.Slots[1].IsEstimated).Should().Be((900_000, 995_000, true));
        plan.Segments[1].Label.Should().Be("Écran pub H15", "la vue de l'heure nomme l'écran, la pastille dit la nature");
        plan.IsOnTime.Should().BeTrue();
    }

    // ------------------------------------------------------------------ fumee UI et PNG

    private static string ShotsDirectory()
    {
        string? env = Environment.GetEnvironmentVariable("RADIO_UI_SHOTS");
        return string.IsNullOrWhiteSpace(env) ? Path.Combine(Path.GetTempPath(), "radio-ui-shots") : env;
    }

}
