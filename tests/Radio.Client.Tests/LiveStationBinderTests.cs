using System.IO;
using System.Net.Http;
using System.Net;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// La liaison serveur -> fenetre se teste sans reseau : un HttpStationLink sur un ApiClient a handler bouchon (jamais
/// sollicite ici), une ClientSession non demarree, et des etats fabriques appliques directement.
/// </summary>
public class LiveStationBinderTests
{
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

    private static (MainViewModel vm, LiveStationBinder binder, ManualUiClock clock) Create(UserRole role, bool studioLocal = false)
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        var api = new ApiClient(new Uri("http://localhost:1"), handler: new DeadHandler());
        var link = new HttpStationLink(api, "RADIO1");
        var dir = Path.Combine(Path.GetTempPath(), "radio-binder-tests", Guid.NewGuid().ToString("N"));
        var session = new ClientSession(link, new ClientSessionOptions("poste-test", "Poste test", 1, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl")));
        var user = new UserDto(1, "julie", "Julie", role, true, new[] { "RADIO1" }, null);
        var station = new StationSummaryDto(1, "RADIO1", "Ma Radio", "Europe/Paris", true, 1200);
        var binder = new LiveStationBinder(vm, link, session, station, user, clock, a => a());
        vm.Air = new RemoteAirController(link);
        return (vm, binder, clock);
    }

    private static PlaylistEntryDto Entry(long id, string title, int status = 0, int durationMs = 180_000, int? introEnd = null, ItemKind kind = ItemKind.Music, DateTime? started = null)
        => new(id, 100 + id, kind, title, "Artiste " + id, $"/media/{id}.mp3", durationMs, new CuePointsDto(0, durationMs, introEnd, null, durationMs - 3000, null, null, 0),
            0, null, 0, status, null, started, null, null);

    private static StationStateDto State(IReadOnlyList<PlaylistEntryDto> playlist, long? currentId, int remainingMs = 60_000, int positionMs = 120_000, AirLockDto? lk = null, int mode = 0)
        => new(1, "RADIO1", DateTime.UtcNow, lk ?? new AirLockDto(1, LockHolderKind.Server, "server", "Serveur", DateTime.UtcNow.AddSeconds(5), false), mode, true, playlist, currentId, remainingMs, positionMs, 4000, Array.Empty<string>());

    [Fact]
    public void State_is_projected_on_playlist_decks_and_counters()
    {
        var (vm, binder, _) = Create(UserRole.Host);
        var list = new[] { Entry(1, "Déjà passé", status: 3, started: DateTime.UtcNow.AddMinutes(-4)), Entry(2, "À l'antenne", status: 2, introEnd: 12_000, started: DateTime.UtcNow.AddMinutes(-2)), Entry(3, "Suivant", introEnd: 8000), Entry(4, "Après", kind: ItemKind.Jingle) };
        binder.Apply(State(list, currentId: 2, remainingMs: 60_000, positionMs: 120_000, mode: 1));

        vm.StationName.Should().Be("MA RADIO");
        vm.Mode.Should().Be(PlayoutMode.Assist);
        vm.Playlist.Select(p => p.Id).Should().Equal(1, 2, 3, 4);
        vm.Playlist[0].Status.Should().Be(ItemStatus.Played);
        vm.Playlist[0].TimeIsReal.Should().BeTrue("un element joue affiche son heure reelle");
        vm.Playlist[1].Status.Should().Be(ItemStatus.Playing);
        vm.Playlist[1].Intro.Should().Be(TimeSpan.FromSeconds(12));
        vm.Playlist[1].MediaItemId.Should().Be(102);
        vm.Playlist[3].Type.Should().Be(ItemType.Jingle);
        vm.Current.Should().BeSameAs(vm.Playlist[1]);
        vm.Next.Should().BeSameAs(vm.Playlist[2]);
        vm.Remaining.Should().Be(TimeSpan.FromSeconds(60));
        vm.Offset.Should().Be(TimeSpan.FromSeconds(4));
        var onAir = vm.Decks.Single(d => d.IsOnAir);
        onAir.Item.Should().BeSameAs(vm.Current);
        onAir.Position.Should().Be(TimeSpan.FromSeconds(120));
        vm.Decks.Single(d => d.IsReady).Item.Should().BeSameAs(vm.Next);
        vm.HasControl.Should().BeTrue("un animateur telecommande le serveur");
        vm.ControlLabel.Should().Contain("télécommande");
    }

    [Fact]
    public void Rows_are_reconciled_by_id_and_selection_survives_a_reorder()
    {
        var (vm, binder, _) = Create(UserRole.Host);
        binder.Apply(State(new[] { Entry(1, "A", status: 2), Entry(2, "B"), Entry(3, "C"), Entry(4, "D") }, currentId: 1));
        var rowC = vm.Playlist[2];
        vm.SelectedItem = rowC;

        // Le serveur a fait passer C en suivant, retire D et ajoute E.
        binder.Apply(State(new[] { Entry(1, "A", status: 2), Entry(3, "C"), Entry(2, "B"), Entry(5, "E") }, currentId: 1));

        vm.Playlist.Select(p => p.Id).Should().Equal(1, 3, 2, 5);
        vm.Playlist[1].Should().BeSameAs(rowC, "la ligne existante est reutilisee, pas recreee");
        vm.SelectedItem.Should().BeSameAs(rowC);
        vm.Next.Should().BeSameAs(rowC);
    }

    [Fact]
    public void Observer_is_read_only_and_another_studio_holding_air_locks_the_remote()
    {
        var (observer, binderObs, _) = Create(UserRole.Observer);
        binderObs.Apply(State(new[] { Entry(1, "A", status: 2) }, currentId: 1));
        observer.HasControl.Should().BeFalse();
        observer.ControlLabel.Should().Contain("lecture seule").And.NotContain("observateur");
        observer.PlayNextCommand.CanExecute(null).Should().BeFalse();

        var (host, binderHost, _) = Create(UserRole.Host);
        var otherStudio = new AirLockDto(1, LockHolderKind.Client, "studio-b", "Studio B", DateTime.UtcNow.AddSeconds(10), false);
        binderHost.Apply(State(new[] { Entry(1, "A", status: 2) }, currentId: 1, lk: otherStudio));
        host.HasControl.Should().BeFalse();
        host.ControlLabel.Should().Contain("Studio B");

        // Bail expire : la telecommande redevient possible.
        var expired = otherStudio with { LeaseUntilUtc = DateTime.UtcNow.AddSeconds(-1) };
        binderHost.Apply(State(new[] { Entry(1, "A", status: 2) }, currentId: 1, lk: expired));
        host.HasControl.Should().BeTrue();
    }

    [Fact]
    public void Linked_window_smooths_counters_between_states_but_never_simulates_segues()
    {
        var (vm, binder, clock) = Create(UserRole.Host);
        binder.Apply(State(new[] { Entry(1, "A", status: 2), Entry(2, "B") }, currentId: 1, remainingMs: 2000, positionMs: 178_000));
        clock.Advance(TimeSpan.FromSeconds(5));
        vm.Remaining.Should().Be(TimeSpan.Zero);
        vm.Current.Should().NotBeNull("seul le serveur decide de la fin d'un element");
        vm.Decks.Single(d => d.IsOnAir).Item!.Id.Should().Be(1);
        vm.Playlist[1].Status.Should().Be(ItemStatus.Queued, "aucun enchainement simule cote client");
    }

    [Fact]
    public void Nothing_on_air_clears_current_and_decks()
    {
        var (vm, binder, _) = Create(UserRole.Host);
        binder.Apply(State(new[] { Entry(1, "A", status: 2), Entry(2, "B") }, currentId: 1));
        binder.Apply(State(new[] { Entry(1, "A", status: 3), Entry(2, "B") }, currentId: null, remainingMs: 0, positionMs: 0));
        vm.Current.Should().BeNull();
        vm.HasCurrent.Should().BeFalse();
        vm.Decks.Should().NotContain(d => d.IsOnAir);
        vm.Next!.Id.Should().Be(2);
        vm.Decks.Single(d => d.IsReady).Item!.Id.Should().Be(2);
    }

    [Fact]
    public void Alerts_are_labelled_and_toggled_once()
    {
        var (vm, _, _) = Create(UserRole.Host);
        vm.SetAlert(Radio.Client.Presentation.Messaging.AlertKind.Silence, "SILENCE", true);
        vm.SetAlert(Radio.Client.Presentation.Messaging.AlertKind.Silence, "SILENCE", true);
        vm.ActiveAlerts.Should().ContainSingle().Which.Should().Be("SILENCE");
        vm.HasAlerts.Should().BeTrue();
        vm.SetAlert(Radio.Client.Presentation.Messaging.AlertKind.Silence, "SILENCE", false);
        vm.ActiveAlerts.Should().BeEmpty();
    }

    [Fact]
    public void Sync_moves_existing_rows_instead_of_recreating_them()
    {
        var a = new PlaylistItemViewModel(1, ItemType.Music, "", "a", TimeSpan.FromSeconds(1), TimeSpan.Zero, TimeSpan.Zero, "");
        var b = new PlaylistItemViewModel(2, ItemType.Music, "", "b", TimeSpan.FromSeconds(1), TimeSpan.Zero, TimeSpan.Zero, "");
        var c = new PlaylistItemViewModel(3, ItemType.Music, "", "c", TimeSpan.FromSeconds(1), TimeSpan.Zero, TimeSpan.Zero, "");
        var target = new System.Collections.ObjectModel.ObservableCollection<PlaylistItemViewModel> { a, b, c };
        int replaced = 0;
        target.CollectionChanged += (_, e) => { if (e.Action == System.Collections.Specialized.NotifyCollectionChangedAction.Reset) replaced++; };
        LiveStationBinder.Sync(target, new List<PlaylistItemViewModel> { c, a });
        target.Should().Equal(c, a);
        replaced.Should().Be(0);
    }

    [Fact]
    public void Projection_counts_each_line_to_its_segue_and_waits_for_soft_markers_like_the_engine()
    {
        // Complement ADR-0011 du 2026-09-29 : le poste projetait « duree − 3 s » (point de mix par defaut) et ignorait les reperes
        // souples ; il suit maintenant la regle du moteur et du generateur (AirTime).
        var (vm, binder, _) = Create(UserRole.Host);
        static PlaylistEntryDto Line(long id, int durMs, int? segueMs, int status = 0, int timing = 0, DateTime? atUtc = null)
            => new(id, 100 + id, ItemKind.Music, "Ligne " + id, "Artiste", $"/media/{id}.mp3", durMs, new CuePointsDto(0, durMs, null, null, segueMs, null, null, 0),
                timing, atUtc, 3000, status, null, null, null, null);
        var onAir = Line(1, 200_000, 190_000, status: 2);
        var tail = Line(2, 200_000, 188_000);  // le suivant part 12 s avant la fin
        var noSegue = Line(3, 180_000, null);  // sans segue : le suivant part a la fin, pas 3 s avant
        binder.Apply(State(new[] { onAir, tail, noSegue }, currentId: 1, remainingMs: 60_000));
        var t0 = vm.Playlist[1].ScheduledAt;
        vm.Playlist[2].ScheduledAt.Should().Be(t0.AddMilliseconds(188_000));
        vm.Playlist[1].AirLength.Should().Be(TimeSpan.FromMilliseconds(188_000));
        vm.Playlist[2].AirLength.Should().Be(TimeSpan.FromMilliseconds(180_000));

        var soft = t0.AddMilliseconds(188_000 + 180_000 + 30_000).ToUniversalTime();
        var hard = soft.AddMilliseconds(8_000 + 20_000);
        binder.Apply(State(new[] { onAir, tail, noSegue, Line(4, 8_000, null, timing: 2, atUtc: soft), Line(5, 8_000, null, timing: 1, atUtc: hard) }, currentId: 1, remainingMs: 60_000));
        vm.Playlist[3].ScheduledAt.Should().Be(soft.ToLocalTime(), "un repere souple attend son heure");
        vm.HourBalance.Should().Be(TimeSpan.FromSeconds(-20), "trou de 20 s avant l'heure fixe, au temps d'antenne du moteur");
    }
}
