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
/// Fin de l'heure a l'antenne (complement ADR-0011 du 2026-09-30, client 0.2.11) : colonne « Fin » (depart + temps d'antenne, la mesure du
/// moteur) et ligne de synthese sous la derniere ligne de l'heure, « Fin de l'heure 01:59:54 · top 02:00:00 », avec le trou comble par le
/// bouche-trou ou le debordement coupe en fondu. Le cas du staging : « Freeze » (Kygo, 7:54) part a 01:52:00 — l'heure ne s'arrete pas a 52.
/// </summary>
[Collection("Test collection for Radio.Client.Tests.VoiceTrackViewModelTests")]
public sealed class HourEndTests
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

    /// <summary>Fenetre d'antenne reliee a un serveur (etats fabriques appliques directement, jamais de reseau).</summary>
    private static (MainViewModel Vm, LiveStationBinder Binder, ManualUiClock Clock) Linked()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        var api = new ApiClient(new Uri("http://localhost:1"), handler: new DeadHandler());
        var link = new HttpStationLink(api, "RADIO1");
        var dir = Path.Combine(Path.GetTempPath(), "radio-hour-end-tests", Guid.NewGuid().ToString("N"));
        var session = new ClientSession(link, new ClientSessionOptions("poste-test", "Poste test", 1, Path.Combine(dir, "cache"), Path.Combine(dir, "asrun.jsonl")));
        var user = new UserDto(1, "julie", "Julie", UserRole.Host, true, new[] { "RADIO1" }, null);
        var binder = new LiveStationBinder(vm, link, session, new StationSummaryDto(1, "RADIO1", "Ma Radio", "Europe/Paris", true, 1200), user, clock, a => a());
        vm.Air = new RemoteAirController(link);
        vm.StationName = "MA RADIO";
        return (vm, binder, clock);
    }

    /// <summary>Top de 02:00 a Paris (mercredi 30/09) : l'heure de log 01:00 et ses dernieres lignes, puis le debut de l'heure suivante.</summary>
    private static readonly DateTime TopUtc = new(2026, 9, 30, 0, 0, 0, DateTimeKind.Utc);

    private static PlaylistEntryDto Line(long id, ItemKind kind, string artist, string title, int durMs, DateTime? logHourUtc, int status = 0, int timing = 0, DateTime? atUtc = null, DateTime? startedUtc = null)
        => new(id, 100 + id, kind, title, artist, $"/media/{id}.mp3", durMs, new CuePointsDto(0, durMs, null, null, null, null, null, 0), timing, atUtc, 0, status, null, startedUtc, null, null, 1, logHourUtc);

    /// <summary>
    /// 01:40:00 : « Houdini » a l'antenne (reste 5:00), « Alors on danse » 6:55, un jingle de 5 s, « Freeze » (Kygo) de <paramref name="freezeMs"/>
    /// a 01:52:00, puis le top de 02:00:00 (heure fixe) et deux titres de l'heure suivante.
    /// </summary>
    private static void Apply(LiveStationBinder binder, ManualUiClock clock, int freezeMs = 474_000, int mode = 0)
    {
        var hour = TopUtc.AddHours(-1);
        clock.Advance(TimeSpan.Zero, TopUtc.AddMinutes(-20).ToLocalTime());
        var list = new[]
        {
            Line(1, ItemKind.Music, "Zaho de Sagazan", "La symphonie des éclairs", 231_000, hour, status: 3, startedUtc: TopUtc.AddMinutes(-28)),
            Line(2, ItemKind.Music, "Dua Lipa", "Houdini", 185_000, hour, status: 2, startedUtc: TopUtc.AddMinutes(-23)),
            Line(3, ItemKind.Music, "Stromae", "Alors on danse", 415_000, hour),
            Line(4, ItemKind.Jingle, "", "Ma Radio — Jingle court", 5_000, hour),
            Line(5, ItemKind.Music, "Kygo", "Freeze", freezeMs, hour),
            Line(6, ItemKind.Id, "", "Ma Radio — Top horaire", 8_000, TopUtc, timing: 1, atUtc: TopUtc),
            Line(7, ItemKind.Music, "Angèle", "Bruxelles je t'aime", 194_000, TopUtc),
            Line(8, ItemKind.Music, "The Weeknd", "Blinding Lights", 200_000, TopUtc),
        };
        binder.Apply(new StationStateDto(1, "RADIO1", DateTime.UtcNow, new AirLockDto(1, LockHolderKind.Server, "server", "Serveur", DateTime.UtcNow.AddSeconds(5), false),
            mode, true, list, 2, 300_000, 3_000, 4000, Array.Empty<string>()));
    }

    private static string L(DateTime utc) => utc.ToLocalTime().ToString("HH:mm:ss");

    [Fact]
    public void End_column_projects_each_line_like_the_engine_and_the_last_line_of_the_hour_says_where_the_hour_ends()
    {
        var (vm, binder, clock) = Linked();
        Apply(binder, clock);
        var freeze = vm.Playlist.Single(p => p.Title == "Freeze");

        vm.Playlist[0].EndText.Should().BeEmpty("ligne passee : pas de fin projetee");
        vm.Playlist[1].EndText.Should().Be(L(TopUtc.AddMinutes(-15)), "a l'antenne : maintenant + reste");
        vm.Playlist[2].EndText.Should().Be(L(TopUtc.AddMinutes(-8).AddSeconds(-5)));
        freeze.TimeText.Should().Be(L(TopUtc.AddMinutes(-8)), "« Freeze » part a 01:52:00…");
        freeze.EndText.Should().Be(L(TopUtc.AddSeconds(-6)), "… et finit a 01:59:54 : l'heure ne s'arrete pas a 52");
        freeze.HourEndText.Should().Be($"Fin de l'heure {L(TopUtc.AddSeconds(-6))} · top {L(TopUtc)} · trou de 0:06 comblé par le bouche-trou");
        freeze.HasHourEnd.Should().BeTrue();
        freeze.IsHourEndAlert.Should().BeTrue("plus de 5 s de trou : hors de la fenetre du top");
        vm.Playlist.Where(p => !ReferenceEquals(p, freeze)).Should().OnlyContain(p => p.HourEndText == null, "une seule fin d'heure : l'heure suivante n'est pas complete (fin a plus de 15 min de son top)");
        vm.Playlist.Single(p => p.Title == "Ma Radio — Top horaire").EndText.Should().Be(L(TopUtc.AddSeconds(8)));
        vm.HourBalance.Should().Be(TimeSpan.FromSeconds(-6), "meme mesure que le badge ÉCART de l'en-tete");
    }

    [Theory]
    [InlineData(492_000, "déborde de 0:12, coupé en fondu", true)]  // 8:12 : finit a 02:00:12
    [InlineData(481_000, "déborde de 0:01, coupé en fondu", false)] // 8:01 : dans la fenetre (+10 s)
    [InlineData(478_000, null, false)]                             // 7:58 : 2 s avant le top, sous le seuil du bouche-trou
    [InlineData(430_000, "trou de 0:50 comblé par le bouche-trou", true)]
    public void Hour_end_line_tells_the_gap_or_the_overflow(int freezeMs, string? tail, bool alert)
    {
        var (vm, binder, clock) = Linked();
        Apply(binder, clock, freezeMs);
        var freeze = vm.Playlist.Single(p => p.Title == "Freeze");
        var end = TopUtc.AddMinutes(-8).AddMilliseconds(freezeMs);
        freeze.HourEndText.Should().Be($"Fin de l'heure {L(end)} · top {L(TopUtc)}" + (tail is null ? "" : " · " + tail));
        freeze.IsHourEndAlert.Should().Be(alert);
    }

    [Fact]
    public void Without_the_server_gap_filler_the_hour_end_line_says_there_is_a_hole()
    {
        var (vm, binder, clock) = Linked();
        Apply(binder, clock, mode: 1); // ASSIST : le moteur ne comble pas
        vm.Playlist.Single(p => p.Title == "Freeze").HourEndText.Should().EndWith("· trou de 0:06 avant le top");
        var summary = MainViewModel.HourEndSummary(new DateTime(2026, 9, 30, 1, 59, 15), new DateTime(2026, 9, 30, 2, 0, 0), new DateTime(2026, 9, 30, 1, 59, 58), gapFilled: false);
        summary.Should().Be(("Fin de l'heure 01:59:15 · top 02:00:00 · trou de 0:43 avant le top", true), "le top part a son ancre (1:59:58) : le trou se mesure jusqu'a son depart reel");
        MainViewModel.HourEndSummary(new DateTime(2026, 9, 30, 1, 59, 58), new DateTime(2026, 9, 30, 2, 0, 0), new DateTime(2026, 9, 30, 2, 0, 0), true)
            .Should().Be(("Fin de l'heure 01:59:58 · top 02:00:00", false));
    }

    // ------------------------------------------------------------------ fumee UI : colonne Fin et bande de fin d'heure, chaque skin, PNG

    private static string ShotsDirectory()
    {
        string? env = Environment.GetEnvironmentVariable("RADIO_UI_SHOTS");
        return string.IsNullOrWhiteSpace(env) ? Path.Combine(Path.GetTempPath(), "radio-ui-shots") : env;
    }

}
