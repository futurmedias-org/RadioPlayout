using System.IO;
using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Voice track libre (complement ADR-0014 du 2026-10-01) : menus « Voice track avant… / après… / pendant… » de la Programmation et de la
/// playlist, badge de la voix posee, retrait confirme, et l'ouvreur qui depose la voix puis l'insere ou la pose dans l'heure.
/// </summary>
public sealed class FreeVoiceTrackTests : IDisposable
{
    private readonly string _dir = Path.Combine(Path.GetTempPath(), $"radio-vtlibre-{Guid.NewGuid():N}");
    public FreeVoiceTrackTests() => Directory.CreateDirectory(_dir);
    public void Dispose() { try { Directory.Delete(_dir, recursive: true); } catch (IOException) { } }

    private sealed class FakeOpener : ILogVoiceTrackOpener
    {
        public readonly List<LogVoiceTrackRequest> Requests = new();
        public Action<LogHourDto, string>? Applied;
        public Action<string>? Failed;
        public void Open(LogVoiceTrackRequest request, Action<LogHourDto, string> applied, Action<string>? failed = null)
        {
            Requests.Add(request);
            Applied = applied;
            Failed = failed;
        }
    }

    private static async Task<(LogEditorViewModel Vm, DemoLogStore Store, StubDialogService Dialogs)> LoadDemoAsync()
    {
        var store = new DemoLogStore();
        var dialogs = new StubDialogService();
        var vm = new LogEditorViewModel(store, dialogs, 1, "RADIO1", TimeZoneInfo.Utc);
        await vm.LoadAsync();
        vm.SelectedHour = vm.Hours.First(h => h.IsEditable && h.Dto!.Entries.Any(e => e.Overlay is not null));
        return (vm, store, dialogs);
    }

    [Fact]
    public async Task A_placed_voice_shows_its_badge_and_detail_under_the_host_line()
    {
        var (vm, _, _) = await LoadDemoAsync();
        var host = vm.Entries.Single(e => e.HasOverlay);
        host.OverlayText.Should().Be("🎙 voix 0:12 à 1:30 · −12 dB");
        host.OverlayDetail.Should().Contain("de 1:30.0 à 1:42.0 dans l'élément").And.Contain("élément baissé de −12 dB")
            .And.Contain("descente 0,4 s").And.Contain("remontée 0,8 s").And.Contain("gain de la voix 0 dB");
        Wording.FindBanned(host.OverlayText + " " + host.OverlayDetail).Should().BeEmpty();
        vm.Entries.Where(e => !e.HasOverlay).Should().OnlyContain(e => e.OverlayText == "");
    }

    [Fact]
    public async Task Voice_track_menus_need_an_opener_a_planned_hour_and_a_line_that_can_carry_a_voice()
    {
        var (vm, _, _) = await LoadDemoAsync();
        var music = vm.Entries.First(e => e.Dto.Kind == ItemKind.Music && !e.IsInScreen);
        vm.SelectedEntry = music;
        vm.VoiceTrackBeforeCommand.CanExecute(null).Should().BeFalse("aucun ouvreur fourni (fenetre de test)");

        var opener = new FakeOpener();
        vm.VoiceTracks = opener;
        vm.VoiceTrackBeforeCommand.CanExecute(null).Should().BeTrue();
        vm.VoiceTrackAfterCommand.CanExecute(null).Should().BeTrue();
        vm.VoiceTrackOverCommand.CanExecute(null).Should().BeTrue();

        vm.SelectedEntry = vm.Entries.First(e => e.IsInScreen);
        vm.VoiceTrackBeforeCommand.CanExecute(null).Should().BeFalse("une ligne d'ecran se modifie dans sa liste");
        vm.VoiceTrackOverCommand.CanExecute(null).Should().BeFalse();

        vm.SelectedEntry = music;
        vm.VoiceTrackOverCommand.Execute(null);
        vm.VoiceTrackAfterCommand.Execute(music);
        opener.Requests.Select(r => r.Placement).Should().Equal(LogVoicePlacement.Over, LogVoicePlacement.After);
        opener.Requests[0].Line.Id.Should().Be(music.Id);
        opener.Requests[0].HourLabel.Should().Be(vm.SelectedHour!.Label);

        opener.Failed!("micro absent");
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Be("Voice track impossible : micro absent");
    }

    [Fact]
    public async Task Removing_a_voice_is_confirmed_by_naming_the_line_and_keeps_the_line()
    {
        var (vm, _, dialogs) = await LoadDemoAsync();
        var host = vm.Entries.Single(e => e.HasOverlay);
        long id = host.Id;
        vm.RemoveOverlayCommand.CanExecute(host).Should().BeTrue();

        dialogs.Answer = false;
        await vm.RemoveOverlayCommand.ExecuteAsync(host);
        vm.Entries.Single(e => e.Id == id).HasOverlay.Should().BeTrue();
        var c = dialogs.Confirmations.Single();
        c.Question.Should().Be($"Retirer la voix posée pendant {TimeText.ItemQuoted(host.Artist, host.Title)} ?");
        c.Severity.Should().Be(ConfirmSeverity.Destructive);
        c.Verb.Should().Be("Retirer la voix");
        c.Detail.Should().Contain("0:12 à 1:30").And.Contain("reste dans la médiathèque");

        dialogs.Answer = true;
        await vm.RemoveOverlayCommand.ExecuteAsync(host);
        var after = vm.Entries.Single(e => e.Id == id);
        after.HasOverlay.Should().BeFalse();
        vm.SelectedEntry.Should().BeSameAs(after);
        vm.Status.Should().StartWith("Voix retirée de ");
        vm.SelectedHour!.Dto!.IsManuallyEdited.Should().BeTrue();
        vm.RemoveOverlayCommand.CanExecute(after).Should().BeFalse();
    }

    private string TempWav()
    {
        string path = Path.Combine(_dir, $"prise-{Guid.NewGuid():N}.wav");
        File.WriteAllBytes(path, new byte[64]);
        return path;
    }

    private sealed class CountingVoiceTrackStore : IVoiceTrackStore
    {
        public int Uploads;
        public Task<long> CommitAsync(int stationId, long previousEntryId, VoiceTrackPlanResult plan, CancellationToken ct = default) => Task.FromResult(1L);
        public Task<VoiceOverlayDto> CommitOverlayAsync(int stationId, VoiceOverlayDto overlay, CancellationToken ct = default)
        {
            Uploads++;
            return Task.FromResult(overlay with { MediaItemId = 500 + Uploads, FilePath = "/srv/vt/voix-" + Uploads + ".wav" });
        }
    }

    // ------------------------------------------------------------------ playlist d'antenne

    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current => "A";
        public void Apply(string skin) { }
    }

    private static MainViewModel Antenna()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService();
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        return vm;
    }

    [Fact]
    public async Task Playlist_voice_over_opens_on_a_queued_audio_line_and_the_placed_voice_shows_under_it()
    {
        var vm = Antenna();
        var requests = new List<PlaylistItemViewModel>();
        vm.VoiceOverRequested += requests.Add;
        var queued = vm.Playlist.First(p => p.Status == ItemStatus.Queued && p.Type == ItemType.Music);
        vm.SelectedItem = queued;
        vm.OpenVoiceOverCommand.CanExecute(null).Should().BeTrue();
        vm.OpenVoiceOverCommand.Execute(null);
        requests.Should().Equal(queued);

        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Played);
        vm.OpenVoiceOverCommand.CanExecute(null).Should().BeFalse("un element passe ne recoit plus de voix");

        var overlay = new VoiceOverlayDto(7, "/vt/v.wav", "VT", 8000, 0, 8000, 20_000);
        (await vm.ApplyLineOverlayAsync(queued.Id, overlay)).Should().BeNull();
        queued.HasOverlay.Should().BeTrue();
        queued.OverlayText.Should().Be("🎙 voix 0:08 à 0:20 · −12 dB");
        vm.LastInfo.Should().Be("Voix posée pendant " + queued.ItemQuoted);

        (await vm.ApplyLineOverlayAsync(queued.Id, null)).Should().BeNull();
        queued.HasOverlay.Should().BeFalse();
        vm.LastInfo.Should().Be("Voix retirée de " + queued.ItemQuoted);
    }

    [Fact]
    public void Live_binder_carries_the_voice_of_a_playlist_line()
    {
        var item = new PlaylistItemViewModel(1, ItemType.Music, "Dua Lipa", "Houdini", TimeSpan.FromMinutes(3), TimeSpan.Zero, TimeSpan.Zero, "")
        {
            AirLength = TimeSpan.FromSeconds(100),
            Overlay = new VoiceOverlayDto(7, "/vt/v.wav", "VT", 12_000, 0, 12_000, 95_000),
        };
        item.OverlayDetail.Should().Contain("la voix dépasse la fin de l'élément de 7 s").And.Contain("qui n'est pas baissé");
        item.CanHostVoice.Should().BeTrue();
        new PlaylistItemViewModel(2, ItemType.Voicetrack, "", "VT", TimeSpan.FromSeconds(5), TimeSpan.Zero, TimeSpan.Zero, "").CanHostVoice.Should().BeFalse();
    }
}
