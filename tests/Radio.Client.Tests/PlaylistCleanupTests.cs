using CommunityToolkit.Mvvm.Messaging;
using FluentAssertions;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Nettoyage de la playlist (retour staging du 2026-09-23 : « juste l'heure, et le clear ») : « Retirer les elements joues » et
/// « Vider la playlist… », relies a une antenne (le controleur recoit la commande) et en demonstration (applique localement).
/// </summary>
public class PlaylistCleanupTests
{
    private sealed class FakeSkins : ISkinManager
    {
        public IReadOnlyList<string> Skins { get; } = new[] { "A" };
        public string Current { get; private set; } = "A";
        public void Apply(string skin) => Current = skin;
    }

    /// <summary>Double d'IAirController : les membres obligatoires notent l'appel, les deux nouveaux aussi (les autres doubles gardent l'implementation par defaut).</summary>
    private sealed class RecordingAir : IAirController
    {
        public List<string> Calls { get; } = new();
        private Task<string?> Note(string s) { Calls.Add(s); return Task.FromResult<string?>(null); }
        public Task<string?> PlayNextAsync() => Note("PlayNext");
        public Task<string?> FadeAsync() => Note("Fade");
        public Task<string?> StopAsync() => Note("Stop");
        public Task<string?> SetModeAsync(PlayoutMode mode) => Note("SetMode:" + mode);
        public Task<string?> MakeNextAsync(long entryId) => Note("MakeNext:" + entryId);
        public Task<string?> MoveAsync(long entryId, int newIndex) => Note("Move:" + entryId + ":" + newIndex);
        public Task<string?> PlayNowAsync(long entryId) => Note("PlayNow:" + entryId);
        public Task<string?> RecycleAsync(long entryId) => Note("Recycle:" + entryId);
        public Task<string?> RemoveAsync(long entryId) => Note("Remove:" + entryId);
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Note("Insert:" + mediaItemId);
        public Task<string?> PauseAsync() => Note("Pause");
        public Task<string?> UnpauseAsync() => Note("Unpause");
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Note("SetCues:" + entryId);
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Note("Gain:" + entryId);
        public Task<string?> ClearPlayedAsync() => Note("ClearPlayed");
        public Task<string?> ClearPendingAsync() => Note("ClearPending");
        public Task<string?> LoadNextHourAsync() => Note("LoadNextHour");
        public Task<string?> LoadHourAsync(DateTime hourStartUtc, bool atCurrentTime) => Note($"LoadHour:{hourStartUtc:HH:mm}:{(atCurrentTime ? "calée" : "entière")}");
        public Task<string?> RemoveHourAsync(DateTime hourStartUtc) => Note($"RemoveHour:{hourStartUtc:HH:mm}");
    }

    /// <summary>Un double qui ne connait pas les nouvelles commandes garde l'implementation par defaut de l'interface (compile, repond « indisponible »).</summary>
    private sealed class LegacyAir : IAirController
    {
        public Task<string?> PlayNextAsync() => Task.FromResult<string?>(null);
        public Task<string?> FadeAsync() => Task.FromResult<string?>(null);
        public Task<string?> StopAsync() => Task.FromResult<string?>(null);
        public Task<string?> SetModeAsync(PlayoutMode mode) => Task.FromResult<string?>(null);
        public Task<string?> MakeNextAsync(long entryId) => Task.FromResult<string?>(null);
        public Task<string?> MoveAsync(long entryId, int newIndex) => Task.FromResult<string?>(null);
        public Task<string?> PlayNowAsync(long entryId) => Task.FromResult<string?>(null);
        public Task<string?> RecycleAsync(long entryId) => Task.FromResult<string?>(null);
        public Task<string?> RemoveAsync(long entryId) => Task.FromResult<string?>(null);
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd) => Task.FromResult<string?>(null);
        public Task<string?> PauseAsync() => Task.FromResult<string?>(null);
        public Task<string?> UnpauseAsync() => Task.FromResult<string?>(null);
        public Task<string?> SetCuesAsync(long entryId, CuePointsDto cues) => Task.FromResult<string?>(null);
        public bool CanSetGain => false;
        public Task<string?> SetGainAsync(long entryId, double gainDb) => Task.FromResult<string?>(null);
    }

    private static (MainViewModel vm, StubDialogService dialogs) Create()
    {
        var clock = new ManualUiClock();
        var dialogs = new StubDialogService { Answer = true };
        var cartwall = new CartwallViewModel(new FakeCartwallEngine(), new FakeCartwallStore(), clock, dialogs, stationId: 1);
        var vm = new MainViewModel(clock, new WeakReferenceMessenger(), dialogs, new FakeSkins(), cartwall);
        DesignData.Populate(vm);
        return (vm, dialogs);
    }

    [Fact]
    public void Linked_cleanup_commands_go_to_the_controller_and_nothing_is_simulated_locally()
    {
        var (vm, dialogs) = Create();
        var air = new RecordingAir();
        vm.Air = air;
        int played = vm.Playlist.Count(p => p.Status == ItemStatus.Played);
        int queued = vm.Playlist.Count(p => p.Status == ItemStatus.Queued);
        played.Should().BePositive();
        queued.Should().BePositive();

        vm.ClearPlayedCommand.Execute(null);
        air.Calls.Should().Equal("ClearPlayed");
        dialogs.Asked.Should().BeEmpty("retirer l'historique affiche ne se confirme pas : l'as-run garde tout");
        vm.Playlist.Count(p => p.Status == ItemStatus.Played).Should().Be(played, "la playlist revient par l'etat serveur");

        vm.ClearPendingCommand.Execute(null);
        dialogs.Asked.Should().Equal("Vider la playlist ?");
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Verb == "Vider la playlist" && c.Severity == ConfirmSeverity.Destructive, "la question nomme l'action, le verbe est sur le bouton rouge (T7)");
        air.Calls.Should().Equal("ClearPlayed", "ClearPending");
        vm.Playlist.Count(p => p.Status == ItemStatus.Queued).Should().Be(queued);

        dialogs.Answer = false;
        vm.ClearPendingCommand.Execute(null);
        air.Calls.Should().Equal(new[] { "ClearPlayed", "ClearPending" }, "annule : rien n'est envoye");
    }

    [Fact]
    public async Task Legacy_controller_answers_unavailable_through_the_default_interface_members()
    {
        IAirController air = new LegacyAir();
        (await air.ClearPlayedAsync()).Should().Contain("indisponible");
        (await air.ClearPendingAsync()).Should().Contain("indisponible");
    }

    [Fact]
    public void Demo_clear_played_removes_the_history_only()
    {
        var (vm, _) = Create();
        vm.Air.Should().BeNull("mode demonstration");
        int total = vm.Playlist.Count;
        int played = vm.Playlist.Count(p => p.Status == ItemStatus.Played);
        played.Should().BePositive();
        vm.SelectedItem = vm.Playlist.First(p => p.Status == ItemStatus.Played);

        vm.ClearPlayedCommand.Execute(null);

        vm.Playlist.Should().NotContain(p => p.Status == ItemStatus.Played);
        vm.Playlist.Should().HaveCount(total - played);
        vm.Playlist.Should().Contain(p => p.Status == ItemStatus.Playing, "la ligne a l'antenne reste");
        vm.Playlist.Should().Contain(p => p.Status == ItemStatus.Queued, "la suite reste");
        vm.SelectedItem.Should().BeNull("la selection portait sur une ligne retiree");
        vm.LastInfo.Should().Contain(played == 1 ? "1 élément joué retiré" : $"{played} éléments joués retirés");

        vm.ClearPlayedCommand.Execute(null);
        vm.LastInfo.Should().Contain("Aucun élément joué");
    }

    [Fact]
    public void Demo_clear_pending_empties_the_queue_after_confirmation_and_frees_the_ready_deck()
    {
        var (vm, dialogs) = Create();
        int total = vm.Playlist.Count;
        int pending = vm.Playlist.Count(p => p.Status is ItemStatus.Queued or ItemStatus.Missing);
        pending.Should().BePositive();
        vm.Decks.Should().Contain(d => d.IsReady, "un deck tient le suivant");

        dialogs.Answer = false;
        vm.ClearPendingCommand.Execute(null);
        dialogs.Asked.Should().Equal("Vider la playlist ?");
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Verb == "Vider la playlist" && c.Severity == ConfirmSeverity.Destructive, "la question nomme l'action, le verbe est sur le bouton rouge (T7)");
        vm.Playlist.Should().HaveCount(total, "annule : rien ne bouge");

        dialogs.Answer = true;
        vm.ClearPendingCommand.Execute(null);

        vm.Playlist.Should().NotContain(p => p.Status == ItemStatus.Queued || p.Status == ItemStatus.Missing);
        vm.Playlist.Should().HaveCount(total - pending);
        vm.Playlist.Should().Contain(p => p.Status == ItemStatus.Playing, "l'element a l'antenne va jusqu'au bout");
        vm.Playlist.Should().Contain(p => p.Status == ItemStatus.Played, "l'historique de l'heure reste");
        vm.Decks.Should().NotContain(d => d.IsReady, "le deck qui tenait un element retire est libere");
        vm.Decks.Should().Contain(d => d.IsOnAir, "le deck a l'antenne n'est pas touche");
        vm.Next.Should().BeNull();
        vm.QueuedCount.Should().Be(0);
        vm.LastInfo.Should().StartWith("Playlist vidée");
    }

    [Fact]
    public void Load_next_hour_is_asked_to_the_server()
    {
        var (vm, dialogs) = Create();
        var air = new RecordingAir();
        vm.Air = air;
        vm.LoadNextHourCommand.Execute(null);
        air.Calls.Should().Equal("LoadNextHour");
        dialogs.Asked.Should().BeEmpty("charger l'heure suivante ne se confirme pas");
        vm.LastInfo.Should().Be("Heure suivante chargée dans la playlist");
    }

    [Fact]
    public void Load_next_hour_without_server_only_informs()
    {
        var (vm, _) = Create();
        vm.LoadNextHourCommand.Execute(null);
        vm.LastInfo.Should().Contain("Sans serveur");
    }

    private static LogHourDto Hour(DateTime startUtc, int lines, int state = 0, string? clock = "FLUX") =>
        new(1, startUtc, 1, clock, startUtc, 3_600_000, 0, state,
            Enumerable.Range(0, lines).Select(i => new LogEntryDto(i, startUtc, i, i, ItemKind.Music, "T" + i, "A", "/m/x.flac", 180_000, new CuePointsDto(0, 180_000, null, null, null, null, null, 0), 0, null, startUtc.AddMinutes(3 * i), 180_000, null, null, 0)).ToList(),
            Array.Empty<ScheduleConflictDto>());

    [Fact]
    public void Hour_choices_cover_the_station_day_with_the_current_hour_aligned_first_then_whole()
    {
        var paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
        var now = new DateTime(2026, 11, 4, 21, 30, 0, DateTimeKind.Utc); // 22 h 30 a Paris (UTC+1)
        var (from, to) = LoadHourChoices.Window(now, paris);
        from.Should().Be(new DateTime(2026, 11, 3, 23, 0, 0, DateTimeKind.Utc), "minuit heure de la station");
        to.Should().Be(new DateTime(2026, 11, 4, 23, 0, 0, DateTimeKind.Utc));

        var hours = new[] { Hour(new DateTime(2026, 11, 4, 20, 0, 0, DateTimeKind.Utc), 41, state: 1), Hour(new DateTime(2026, 11, 4, 21, 0, 0, DateTimeKind.Utc), 43),
            Hour(new DateTime(2026, 11, 4, 22, 0, 0, DateTimeKind.Utc), 0) };
        var choices = LoadHourChoices.Build(hours, now, paris);
        choices.Should().HaveCount(25, "24 heures, l'heure en cours deux fois");
        choices[0].Hour.Should().Be("00h");
        var current = choices.Where(c => c.IsCurrent).ToList();
        current.Should().HaveCount(2);
        current[0].Should().Match<LoadHourSpec>(c => c.Hour == "22h" && c.AtCurrentTime && c.Label.Contains("calée sur l'heure") && c.Label.Contains("remplace ce qui est à venir"));
        current[1].Should().Match<LoadHourSpec>(c => c.Hour == "22h" && !c.AtCurrentTime && c.Label.Contains("en entier"));
        current[0].Detail.Should().Be("FLUX · 43 élément(s) · à charger");
        choices.Single(c => c.Hour == "21h").Detail.Should().Be("FLUX · 41 élément(s) · déjà chargée", "une heure déjà chargée se recharge");
        choices.Single(c => c.Hour == "23h").Should().Match<LoadHourSpec>(c => c.IsAvailable && c.Detail.Contains("vide"), "le serveur la regénère d'après la grille");
        choices.Single(c => c.Hour == "03h").Should().Match<LoadHourSpec>(c => !c.IsAvailable && c.Detail == "non générée");

        var late = LoadHourChoices.Window(new DateTime(2026, 11, 4, 22, 40, 0, DateTimeKind.Utc), paris);
        late.ToUtc.Should().Be(new DateTime(2026, 11, 5, 0, 0, 0, DateTimeKind.Utc), "à 23 h 40, l'heure suivante (minuit) est proposée aussi");
    }

    [Fact]
    public async Task Choosing_an_hour_sends_it_to_the_server_aligned_or_whole_and_without_server_the_menu_says_why()
    {
        var (vm, dialogs) = Create();
        await vm.RefreshHourChoicesCommand.ExecuteAsync(null);
        vm.HourChoices.Should().HaveCount(2);
        vm.HourChoices[0].Header.Should().StartWith("Vider la playlist");
        vm.HourChoices[0].Load.Should().BeSameAs(vm.ClearPendingCommand, "vider puis charger, dans le même menu");
        vm.HourChoices[1].Header.Should().Contain("Sans serveur");
        vm.HourChoices[1].Load.CanExecute(null).Should().BeFalse();

        var air = new RecordingAir();
        vm.Air = air;
        vm.StationTimeZone = TimeZoneInfo.Utc;
        DateTime? askedFrom = null;
        vm.LogHoursSource = (from, to, _) =>
        {
            askedFrom = from;
            IReadOnlyList<LogHourDto> list = Enumerable.Range(0, 24).Select(h => Hour(from.AddHours(h), 10)).ToList();
            return Task.FromResult(list);
        };
        await vm.RefreshHourChoicesCommand.ExecuteAsync(null);
        askedFrom!.Value.TimeOfDay.Should().Be(TimeSpan.Zero, "minuit heure de la station");
        var aligned = vm.HourChoices.First(c => c.IsCurrent);
        aligned.Header.Should().Contain("remplace ce qui est à venir");
        vm.Playlist.Should().Contain(p => p.Status == ItemStatus.Queued, "la démo a une suite");

        // L'heure en cours remplace la suite : confirmation (le verbe sur le bouton rouge), refusee = rien n'est envoye.
        dialogs.Answer = false;
        aligned.Load.Execute(null);
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Verb == $"Charger {aligned.Spec.Hour}" && c.Severity == ConfirmSeverity.Destructive);
        air.Calls.Should().BeEmpty();
        dialogs.Answer = true;
        aligned.Load.Execute(null);
        air.Calls.Should().Equal($"LoadHour:{aligned.Spec.HourStartUtc:HH:mm}:calée");
        vm.LastInfo.Should().Contain("calée sur l'heure à la place de ce qui était à venir");

        // Une autre heure part en suivant, sans confirmation : rien de ce qui est a venir n'est retire.
        var other = vm.HourChoices.First(c => !c.IsCurrent && c.Spec.HourStartUtc != default);
        other.Load.Execute(null);
        air.Calls.Last().Should().Be($"LoadHour:{other.Spec.HourStartUtc:HH:mm}:entière");
        vm.LastInfo.Should().Contain("en entier, en suivant");
        dialogs.Confirmations.Should().HaveCount(2, "seule l'heure en cours se confirme");
    }

    [Fact]
    public void Removing_an_hour_asks_first_then_goes_to_the_server_and_the_hour_headers_follow_the_lines()
    {
        var (vm, dialogs) = Create();
        var air = new RecordingAir();
        vm.Air = air;
        vm.StationTimeZone = TimeZoneInfo.Utc;
        var hour = new DateTime(2026, 11, 5, 22, 0, 0, DateTimeKind.Utc);
        var queued = vm.Playlist.Where(p => p.Status == ItemStatus.Queued).ToList();
        queued.Count.Should().BeGreaterThan(3);
        foreach (var p in queued.Take(3)) p.LogHourUtc = hour;
        vm.RecomputeBacktiming();

        var head = queued[0];
        head.HourHeaderText.Should().Be("22H · 3 À VENIR");
        head.CanRemoveHour.Should().BeTrue();
        queued[1].HasHourHeader.Should().BeFalse("un seul en-tête par heure");
        vm.RemoveHourCommand.CanExecute(queued[2]).Should().BeTrue();
        vm.RemoveHourCommand.CanExecute(queued[3]).Should().BeFalse("une ligne sans heure de log : rien à retirer en bloc");

        dialogs.Answer = false;
        vm.RemoveHourCommand.Execute(queued[1]);
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Verb == "Retirer 22h" && c.Severity == ConfirmSeverity.Destructive);
        air.Calls.Should().BeEmpty("annulé : rien n'est envoyé");

        dialogs.Answer = true;
        vm.RemoveHourCommand.Execute(queued[1]);
        air.Calls.Should().Equal("RemoveHour:22:00");
        vm.LastInfo.Should().Be("Heure 22h retirée de la playlist");
        vm.Playlist.Should().Contain(queued, "la playlist revient par l'état serveur");

        // Plus rien a venir pour cette heure : l'en-tete reste, sans bouton.
        foreach (var p in queued.Take(3)) p.Status = ItemStatus.Played;
        vm.RecomputeBacktiming();
        head.HourHeaderText.Should().Be("22H");
        head.CanRemoveHour.Should().BeFalse();
    }

    [Fact]
    public async Task The_hours_menu_offers_to_remove_each_hour_with_upcoming_lines()
    {
        var (vm, _) = Create();
        vm.Air = new RecordingAir();
        vm.StationTimeZone = TimeZoneInfo.Utc;
        var queued = vm.Playlist.Where(p => p.Status == ItemStatus.Queued).ToList();
        queued[0].LogHourUtc = queued[1].LogHourUtc = new DateTime(2026, 11, 5, 23, 0, 0, DateTimeKind.Utc);
        queued[2].LogHourUtc = new DateTime(2026, 11, 5, 22, 0, 0, DateTimeKind.Utc);
        await vm.RefreshHourChoicesCommand.ExecuteAsync(null);
        vm.HourChoices.Select(c => c.Header).Take(3).Should().Equal("Vider la playlist (ce qui reste à venir)…",
            "Retirer 22h de la playlist (1 élément)…", "Retirer 23h de la playlist (2 éléments)…");
    }

    [Fact]
    public async Task Load_hour_goes_to_the_server_as_a_contract_command()
    {
        IAirController legacy = new LegacyAir();
        (await legacy.LoadHourAsync(DateTime.UtcNow, true)).Should().Contain("indisponible");
        (await legacy.RemoveHourAsync(DateTime.UtcNow)).Should().Contain("indisponible");
        var cmd = new AirCommandDto("LoadHour", HourUtc: new DateTime(2026, 11, 4, 21, 0, 0, DateTimeKind.Utc), AtCurrentTime: true);
        var json = System.Text.Json.JsonSerializer.Serialize(cmd, new System.Text.Json.JsonSerializerOptions(System.Text.Json.JsonSerializerDefaults.Web));
        json.Should().Contain("\"hourUtc\":\"2026-11-04T21:00:00Z\"").And.Contain("\"atCurrentTime\":true");
        ContractVersion.Full.Should().Be("1.39");
    }
}
