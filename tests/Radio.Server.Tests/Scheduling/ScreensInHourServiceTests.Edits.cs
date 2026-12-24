using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17) : retirer un spot de l'ecran depuis l'heure
/// (meme rang dans l'heure d'ecran, doublons compris, rapprochement du chargeur intact), deplacer l'ecran entier (heure fixe au meme instant, jamais
/// au milieu d'un autre ecran, a sa place apres une retouche), ecriture d'un seul tenant face au chargeur, « Monter » la ligne qui suit un ecran.
/// </summary>
public sealed partial class ScreensInHourServiceTests
{
    private static readonly DateTime Before = T0.AddHours(-1);

    private async Task<List<LogEntryRow>> RowsAsync(int listId, DateTime hour)
    {
        using var db = Db();
        return await db.LogEntries.AsNoTracking().Where(e => e.StationId == _stationId && e.LogHour!.LogListId == listId && e.LogHour.HourStartUtc == hour).OrderBy(e => e.Position).ToListAsync();
    }

    private async Task<(DurableWriter Writer, PlaylistStore Store)> StoreAsync()
    {
        var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        return (writer, store);
    }

    /// <summary>Chaque ligne d'ecran chargee est reliee a une ligne de playlist du meme element (facturation : as-run → liste de l'ecran).</summary>
    private async Task ScreenLinksMatchAsync(PlaylistStore store, int listId, DateTime hour)
    {
        var rows = await RowsAsync(listId, hour);
        var byId = store.Playlist.Snapshot().ToDictionary(e => e.Id);
        rows.Should().NotBeEmpty();
        foreach (var r in rows)
        {
            r.PlaylistEntryId.Should().NotBeNull($"la ligne « {r.Title} » de l'ecran est reliee a sa ligne de playlist");
            byId[r.PlaylistEntryId!.Value].MediaItemId.Should().Be(r.MediaItemId, $"la ligne « {r.Title} » est reliee a la ligne de playlist du meme element");
        }
        rows.Select(r => r.PlaylistEntryId).Should().OnlyHaveUniqueItems();
    }

    [Fact]
    public async Task Removing_a_spot_from_the_hour_removes_the_same_rank_in_the_screen_and_keeps_the_booking_and_the_loader_links()
    {
        await SetupAsync();
        var svc = Service();
        long spot;
        using (var db = Db()) spot = await db.MediaItems.Where(m => m.Kind == ItemKind.Ad).OrderBy(m => m.Id).Select(m => m.Id).FirstAsync();
        var monday = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(T0, Paris));
        var campaign = await svc.SaveCampaignAsync(new AdCampaignDto(0, _stationId, "Garage", null, spot, monday, monday.AddDays(6), 5, true, null, new[] { new AdCampaignSlotDto(1, 13, _pub15) }));
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1); // 13 h a Paris : le passage reserve
        // Le creneau de l'ecran tire dans la categorie : la ligne d'un passage reserve (libelle « PUB · campagne ») est posee ici, dans l'ecran et sa copie.
        const int k = 2;
        var copies = (await RowsAsync(LogListDto.MainId, hour)).Where(r => r.ScreenListId == _pub15).ToList();
        var screenBefore = await RowsAsync(_pub15, hour);
        using (var db = Db())
            await db.LogEntries.Where(e => e.Id == copies[k].Id || e.Id == screenBefore[k].Id).ExecuteUpdateAsync(u => u.SetProperty(e => e.SourceLabel, "PUB · Garage"));
        copies = (await RowsAsync(LogListDto.MainId, hour)).Where(r => r.ScreenListId == _pub15).ToList();
        copies.Count.Should().BeGreaterThan(k + 1, "le spot est au milieu de l'ecran");
        var bookedBefore = (await svc.CampaignReportAsync(_stationId, campaign.Id, T0, T0.AddHours(3))).Booked;
        var others = (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true)).Where(h => h.HourStartUtc != hour).Select(h => h.Entries.Select(e => e.Id).ToList()).ToList();
        int mainVersion = (await svc.GetHourAsync(_stationId, hour))!.Version;

        var done = await svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copies[k].Id, Before, "steven", "poste-1");

        done.ScreenName.Should().Be("Ecran pub H15");
        done.Campaign.Should().Be("Garage");
        done.Removed.Should().Be(MediaDeleteRules.Label(copies[k].Artist, copies[k].Title));
        done.ScreenEmptied.Should().BeFalse();
        var screenAfter = await RowsAsync(_pub15, hour);
        screenAfter.Select(r => r.Id).Should().Equal(screenBefore.Where((_, i) => i != k).Select(r => r.Id), "le meme rang est retire, les autres lignes gardent ordre et identifiants");
        var copiesAfter = done.Hour.Entries.Where(e => e.ScreenListId == _pub15).ToList();
        copiesAfter.Select(e => e.MediaItemId).Should().Equal(screenAfter.Select(r => r.MediaItemId), "les copies suivent l'ecran, dans le meme ordre");
        copiesAfter[0].Timing.Should().Be(1, "l'heure fixe de l'ecran reste sur sa premiere copie");
        var screenHour = (await svc.GetHourAsync(_stationId, hour, _pub15))!;
        screenHour.IsManuallyEdited.Should().BeTrue();
        screenHour.EditedBy.Should().Be("steven");
        screenHour.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Severity == ConflictSeverity.Info
            && c.Message.Contains("campagne « Garage »") && c.Message.Contains("la réservation de la campagne reste"));
        done.Hour.Version.Should().BeGreaterThan(mainVersion, "l'heure principale a change (une copie de moins)");
        (await StateOf(_pub15, hour)).Should().Be(ScreenIntegration.IntegratedState);
        (await svc.CampaignReportAsync(_stationId, campaign.Id, T0, T0.AddHours(3))).Booked.Should().Be(bookedBefore, "la reservation reste");
        (await svc.GetHoursAsync(_stationId, T0, T0.AddHours(3), true)).Where(h => h.HourStartUtc != hour).Select(h => h.Entries.Select(e => e.Id).ToList()).ToList()
            .Should().BeEquivalentTo(others, o => o.WithStrictOrdering(), "les autres heures ne changent pas");

        // La note reste apres une autre retouche de l'ecran.
        await svc.MoveEntryAsync(_stationId, screenAfter[^1].Id, screenAfter.Count - 2, editedBy: "steven");
        (await svc.GetHourAsync(_stationId, hour, _pub15))!.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Message.Contains("« Garage »"));

        // Chargement : chaque ligne de l'ecran est reliee a la ligne de playlist du meme element ; le spot retire ne part pas.
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, hour.AddMinutes(-10), TimeSpan.FromMinutes(20));
            await ScreenLinksMatchAsync(store, _pub15, hour);
            store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour && e.Note == "PUB15").Select(e => e.MediaItemId).Should().Equal((await RowsAsync(_pub15, hour)).Select(r => r.MediaItemId));
        }
    }

    [Fact]
    public async Task Removing_a_spot_present_twice_removes_the_copy_of_the_requested_rank()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        var screen = await RowsAsync(_pub15, hour);
        // Le meme spot deux fois dans l'ecran : la deuxieme ligne est reprise juste avant le raccord de sortie.
        long twice = screen[1].MediaItemId!.Value;
        await svc.InsertEntryAsync(_stationId, hour, screen.Count - 1, twice, _pub15, editedBy: "test");
        screen = await RowsAsync(_pub15, hour);
        var copies = (await RowsAsync(LogListDto.MainId, hour)).Where(r => r.ScreenListId == _pub15).ToList();
        copies.Count(c => c.MediaItemId == twice).Should().Be(2);
        int second = copies.FindLastIndex(c => c.MediaItemId == twice);

        await svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copies[second].Id, Before, "test");
        (await RowsAsync(_pub15, hour)).Select(r => r.Id).Should().Equal(screen.Where((_, i) => i != second).Select(r => r.Id), "le rang demande, pas la premiere occurrence");

        // Premier rang (habillage d'entree, porteur de rien) puis dernier : les bords marchent aussi.
        copies = (await RowsAsync(LogListDto.MainId, hour)).Where(r => r.ScreenListId == _pub15).ToList();
        screen = await RowsAsync(_pub15, hour);
        await svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copies[^1].Id, Before, "test");
        (await RowsAsync(_pub15, hour)).Select(r => r.Id).Should().Equal(screen.Take(screen.Count - 1).Select(r => r.Id));
        copies = (await RowsAsync(LogListDto.MainId, hour)).Where(r => r.ScreenListId == _pub15).ToList();
        var dto = (await svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copies[0].Id, Before, "test")).Hour;
        var first = dto.Entries.First(e => e.ScreenListId == _pub15);
        first.Timing.Should().Be(1, "l'heure fixe de l'ecran passe a la copie qui devient la premiere");
        first.FixedTimeUtc.Should().Be(hour.AddMinutes(15));
    }

    [Fact]
    public async Task Removing_the_last_line_empties_the_screen_and_the_warning_becomes_an_information()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        SchedulingService.ScreenLineRemoval? last = null;
        while ((await RowsAsync(LogListDto.MainId, hour)).FirstOrDefault(r => r.ScreenListId == _pub15) is { } copy)
            last = await svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copy.Id, Before, "steven");
        last!.ScreenEmptied.Should().BeTrue();
        (await StateOf(_pub15, hour)).Should().Be(0, "l'ecran vide n'est plus integre ; son evenement le trouvera vide");
        var miss = last.Hour.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.ScreenMissing).Which;
        miss.Severity.Should().Be(ConflictSeverity.Info, "retrait voulu : une information");
        miss.Message.Should().StartWith("Écran « Ecran pub H15 » retiré de l'heure à la main par steven");

        // « Retirer l'écran de cette heure » : meme information.
        var done = await svc.RemoveScreenFromHourAsync(_stationId, hour, _pub45, Before, "steven");
        done.Hour.Conflicts.Where(c => c.Kind == ScheduleConflictKind.ScreenMissing).Should().OnlyContain(c => c.Severity == ConflictSeverity.Info).And.HaveCount(2);
    }

    [Fact]
    public async Task Removing_a_spot_is_refused_with_a_reason_and_nothing_changes()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        var copies = (await RowsAsync(LogListDto.MainId, hour)).Where(r => r.ScreenListId == _pub15).ToList();
        var other = (await RowsAsync(LogListDto.MainId, hour)).First(r => r.ScreenListId == _pub45);
        var music = (await RowsAsync(LogListDto.MainId, hour)).First(r => r.ScreenListId is null);

        var absent = () => svc.RemoveScreenLineFromHourAsync(_stationId, T0.AddHours(10), _pub15, copies[1].Id, Before);
        (await absent.Should().ThrowAsync<ArgumentException>()).WithMessage("*pas encore générée*");
        var past = () => svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copies[1].Id, T0.AddHours(3));
        (await past.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*passée*");
        var wrongScreen = () => svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, other.Id, Before);
        (await wrongScreen.Should().ThrowAsync<KeyNotFoundException>()).WithMessage("*relisez l'heure*");
        var notScreen = () => svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, music.Id, Before);
        await notScreen.Should().ThrowAsync<KeyNotFoundException>();
        var mainList = () => svc.RemoveScreenLineFromHourAsync(_stationId, hour, LogListDto.MainId, copies[1].Id, Before);
        await mainList.Should().ThrowAsync<ArgumentException>();

        // Copies en retard sur l'ecran (ecran retouche, recalcul pas encore fait) : refus, rien n'est retire au mauvais rang.
        using (var db = Db())
            await db.LogEntries.Where(e => e.Id == copies[1].Id).ExecuteUpdateAsync(u => u.SetProperty(e => e.Title, "autre chose"));
        var stale = () => svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copies[2].Id, Before);
        (await stale.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*a changé*");
        (await RowsAsync(_pub15, hour)).Should().HaveCount(copies.Count, "rien n'est retire");

        // Ecran deja insere par son evenement (etat 1) : refus.
        using (var db = Db()) await db.LogHours.Where(h => h.LogListId == _pub45 && h.HourStartUtc == hour).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        var inserted = () => svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub45, other.Id, Before);
        (await inserted.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*déjà passé*");

        // Heure chargee : refus.
        var (writer, store) = await StoreAsync();
        await using (writer) await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
        var t0Copy = (await RowsAsync(LogListDto.MainId, T0)).First(r => r.ScreenListId == _pub15);
        var loaded = () => svc.RemoveScreenLineFromHourAsync(_stationId, T0, _pub15, t0Copy.Id, T0.AddMinutes(-10));
        (await loaded.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*déjà chargée*");
    }

    /// <summary>
    /// Le chargeur charge l'heure entre la lecture et l'ecriture d'un retrait (point d'injection) : la prise conditionnelle sur l'etat refuse, rien
    /// n'est ecrit, et le rapprochement de l'ecran charge reste juste (aucune copie perimee a l'antenne, aucun spot qui disparait sans rien dire).
    /// </summary>
    [Fact]
    public async Task An_hour_loaded_between_the_read_and_the_write_refuses_the_removal_and_the_loaded_screen_stays_consistent()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var screen = await RowsAsync(_pub15, T0);
        var copy = (await RowsAsync(LogListDto.MainId, T0)).Where(r => r.ScreenListId == _pub15).ElementAt(1);
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            svc.BeforeWriteForTests = () => new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
            var removal = () => svc.RemoveScreenLineFromHourAsync(_stationId, T0, _pub15, copy.Id, T0.AddMinutes(-10), "test");
            (await removal.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*vient d'être chargée*");
            svc.BeforeWriteForTests = null;

            (await RowsAsync(_pub15, T0)).Select(r => (r.Id, r.MediaItemId)).Should().Equal(screen.Select(r => (r.Id, r.MediaItemId)), "rien n'est retire");
            (await StateOf(_pub15, T0)).Should().Be(1);
            await ScreenLinksMatchAsync(store, _pub15, T0);
            store.Playlist.Snapshot().Count(e => e.Note == "PUB15" && e.LogHourUtc == T0).Should().Be(screen.Count, "l'ecran est a l'antenne une seule fois, en entier");

            // Meme chose pour le deplacement d'un ecran.
            var before = (await RowsAsync(LogListDto.MainId, T0.AddHours(1))).Select(r => r.Id).ToList();
            svc.BeforeWriteForTests = () => new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(50), TimeSpan.FromMinutes(20));
            var move = () => svc.MoveScreenInHourAsync(_stationId, T0.AddHours(1), _pub15, 0, null, T0.AddMinutes(50), "test");
            (await move.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*vient d'être chargée*");
            (await RowsAsync(LogListDto.MainId, T0.AddHours(1))).Select(r => r.Id).Should().Equal(before, "rien n'a bouge");
        }
    }

    /// <summary>
    /// Le chargeur charge l'heure entre la lecture et l'ecriture d'une edition (point d'injection) : la prise conditionnelle sur l'etat refuse, rien
    /// n'est ecrit. Un ecran retire de l'heure (deux heures ecrites) fait de meme, d'un seul tenant.
    /// </summary>
    [Fact]
    public async Task An_hour_loaded_between_the_read_and_the_write_refuses_the_edit_and_nothing_is_written()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var screen = await RowsAsync(_pub15, T0);
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            svc.BeforeWriteForTests = () => new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
            var removal = () => svc.RemoveScreenFromHourAsync(_stationId, T0, _pub15, T0.AddMinutes(-10), "test");
            (await removal.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*vient d'être chargée*");
            svc.BeforeWriteForTests = null;
            (await RowsAsync(_pub15, T0)).Select(r => r.Id).Should().Equal(screen.Select(r => r.Id), "l'ecran n'est pas vide");
            await ScreenLinksMatchAsync(store, _pub15, T0);

            var music = (await RowsAsync(LogListDto.MainId, T0.AddHours(1))).First(r => r.ScreenListId is null && r.Timing == 0);
            svc.BeforeWriteForTests = () => new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(50), TimeSpan.FromMinutes(20));
            var remove = () => svc.RemoveEntryAsync(_stationId, music.Id, editedBy: "test");
            (await remove.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*vient d'être chargée*");
            (await RowsAsync(LogListDto.MainId, T0.AddHours(1))).Should().Contain(r => r.Id == music.Id);
        }
    }

    /// <summary>
    /// Lance une action juste avant que le chargeur n'ouvre la transaction qui passe l'heure a l'etat 1 et ecrit ses lignes : il a deja lu l'heure, il
    /// n'a encore rien ecrit, et l'action (une edition du LOG, sur une autre connexion) passe entre les deux.
    /// </summary>
    private sealed class BeforeTakingTheHour : Microsoft.EntityFrameworkCore.Diagnostics.DbTransactionInterceptor
    {
        private Func<Task>? _action;
        public BeforeTakingTheHour(Func<Task> action) => _action = action;

        public override async ValueTask<Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<System.Data.Common.DbTransaction>> TransactionStartingAsync(System.Data.Common.DbConnection connection,
            Microsoft.EntityFrameworkCore.Diagnostics.TransactionStartingEventData eventData, Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<System.Data.Common.DbTransaction> result,
            CancellationToken cancellationToken = default)
        {
            if (Interlocked.Exchange(ref _action, null) is { } a) await a();
            return result;
        }
    }

    private LogLoader RacingLoader(Func<Task> edit)
    {
        var options = new DbContextOptionsBuilder<RadioDbContext>(_options).AddInterceptors(new BeforeTakingTheHour(edit)).Options;
        return new LogLoader(() => new RadioDbContext(options));
    }

    /// <summary>
    /// L'autre ordre : le chargeur a lu l'heure AVANT un retrait de spot et l'ecrirait APRES. Il ne passe l'heure a l'etat 1 que si sa version est celle
    /// qu'il a lue : rien n'entre dans la playlist ; au tour suivant, l'heure est chargee a jour, le spot retire absent,
    /// le rapprochement juste.
    /// </summary>
    [Fact]
    public async Task A_loader_that_read_the_hour_before_a_removal_loads_nothing_and_loads_the_fresh_hour_next_time()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var copy = (await RowsAsync(LogListDto.MainId, T0)).Where(r => r.ScreenListId == _pub15).ElementAt(1);
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            var racing = RacingLoader(() => svc.RemoveScreenLineFromHourAsync(_stationId, T0, _pub15, copy.Id, T0.AddMinutes(-10), "test"));
            (await racing.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20))).Should().Be(0);
            store.Playlist.Snapshot().Should().NotContain(e => e.LogHourUtc == T0, "rien n'est entre dans la playlist");
            (await svc.GetHourAsync(_stationId, T0))!.State.Should().Be(0);
            (await RowsAsync(_pub15, T0)).Should().NotContain(r => r.MediaItemId == copy.MediaItemId && r.Position == 1, "le retrait a eu lieu");

            await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
            var screen = await RowsAsync(_pub15, T0);
            store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.Note == "PUB15").Select(e => e.MediaItemId).Should().Equal(screen.Select(r => r.MediaItemId));
            await ScreenLinksMatchAsync(store, _pub15, T0);
        }
    }

    /// <summary>
    /// Meme course pour un deplacement (relecture : sans la condition sur la version, l'antenne jouait l'ancien ordre alors que le poste
    /// avait annonce « déplacé ») : chargement automatique, puis « Charger une heure » a la main, qui ne retire rien de la playlist avant d'avoir pris l'heure.
    /// </summary>
    [Fact]
    public async Task A_loader_that_read_the_hour_before_a_move_never_plays_the_old_order_automatic_or_by_hand()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            // Automatique : une ligne ordinaire remonte pendant le chargement.
            var lines = await RowsAsync(LogListDto.MainId, T0);
            var music = lines.Last(r => r.ScreenListId is null && r.Timing == 0);
            int to = lines.IndexOf(music) - 2;
            var racing = RacingLoader(() => svc.MoveEntryAsync(_stationId, music.Id, to, editedBy: "test"));
            (await racing.LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20))).Should().Be(0, "lue avant le deplacement : pas chargee");
            await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
            store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0).Select(e => e.Title).Should().Equal((await RowsAsync(LogListDto.MainId, T0)).Select(r => r.Title),
                "l'antenne joue l'ordre du LOG apres le deplacement");

            // A la main : « Charger une heure » (13 h, en suivant) pendant qu'un ecran bouge ; la playlist n'est pas touchee.
            var hour = T0.AddHours(1);
            var before = store.Playlist.Snapshot().Select(e => e.Id).ToList();
            int s = (await RowsAsync(LogListDto.MainId, hour)).FindIndex(r => r.ScreenListId == _pub15);
            var byHand = RacingLoader(() => svc.MoveScreenInHourAsync(_stationId, hour, _pub15, s + 2, null, T0.AddMinutes(-10), "test", timing: ScreenMoveTiming.KeepFixed));
            var load = await byHand.LoadHourAsync(_stationId, store, hour, T0.AddMinutes(-10), atCurrentTime: false);
            load.Ok.Should().BeFalse();
            load.Refusal.Should().Contain("vient d'être modifiée");
            store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before, "rien n'est retire ni ajoute");
            (await svc.GetHourAsync(_stationId, hour))!.State.Should().Be(0);
            (await new LogLoader(Db).LoadHourAsync(_stationId, store, hour, T0.AddMinutes(-10), atCurrentTime: false)).Ok.Should().BeTrue();
            store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour).Select(e => e.Title).Should().Equal((await RowsAsync(LogListDto.MainId, hour)).Select(r => r.Title));
        }
    }

    /// <summary>
    /// Edition d'un ecran depuis sa liste pendant que son heure principale est chargee (etat 1, l'heure d'ecran encore marquee integree : le chargeur
    /// n'a pas encore relie les lignes) : refus, l'ecran ne change plus sous le rapprochement.
    /// </summary>
    [Fact]
    public async Task Editing_an_integrated_screen_whose_main_hour_is_loaded_is_refused()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        using (var db = Db()) await db.LogHours.Where(h => h.LogListId == LogListDto.MainId && h.HourStartUtc == hour).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        var line = (await RowsAsync(_pub15, hour))[1];
        var edit = () => svc.RemoveEntryAsync(_stationId, line.Id, editedBy: "test");
        (await edit.Should().ThrowAsync<InvalidOperationException>()).WithMessage("L'heure principale qui intègre cet écran vient d'être chargée*");
        (await RowsAsync(_pub15, hour)).Should().Contain(r => r.Id == line.Id);
    }

    [Fact]
    public async Task Moving_a_screen_moves_its_whole_block_and_its_fixed_time_stays_at_the_same_instant()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        var before = (await svc.GetHourAsync(_stationId, hour))!;
        var lines = before.Entries.ToList();
        var (s, e) = ScreenBlocks.Range(lines, lines.FindIndex(x => x.ScreenListId == _pub15), x => x.ScreenListId);
        var block = lines.Skip(s).Take(e - s).Select(x => x.Id).ToList();
        var follower = lines[e];
        follower.Timing.Should().Be(0);
        var screenRows = await RowsAsync(_pub15, hour);

        // Trois lignes plus haut (indice dans l'heure sans l'ecran) : l'heure fixe heritee couperait la ligne d'avant. Sans choix, refus, rien n'est ecrit ;
        // l'apercu dit la coupure.
        var preview = await svc.PreviewScreenMoveAsync(_stationId, hour, _pub15, s - 3, Before);
        preview.Position.Should().Be(s - 3);
        preview.FixedTimeUtc.Should().Be(hour.AddMinutes(15));
        preview.Heir.Should().Be(MediaDeleteRules.Label(follower.Artist, follower.Title));
        preview.CutTitle.Should().Be(MediaDeleteRules.Label(lines[s - 1].Artist, lines[s - 1].Title), "la ligne qui precede l'heritiere apres le deplacement");
        preview.CutMs.Should().BeGreaterThan(0);
        var ask = () => svc.MoveScreenInHourAsync(_stationId, hour, _pub15, s - 3, before.Version, Before, "steven");
        (await ask.Should().ThrowAsync<ScreenMoveCutException>()).WithMessage("*couperait*");
        (await svc.GetHourAsync(_stationId, hour))!.Version.Should().Be(before.Version, "rien n'est ecrit");
        var moved = await svc.MoveScreenInHourAsync(_stationId, hour, _pub15, s - 3, before.Version, Before, "steven", "poste-1", timing: ScreenMoveTiming.KeepFixed);
        var after = moved.Entries.ToList();
        var copies = after.Where(x => x.ScreenListId == _pub15).ToList();
        copies.Select(x => x.Id).Should().Equal(block, "le bloc entier, habillage compris, dans le meme ordre et avec les memes lignes");
        after.FindIndex(x => x.ScreenListId == _pub15).Should().Be(s - 3);
        ScreenBlocks.IsContiguous(after, _pub15, x => x.ScreenListId).Should().BeTrue();
        copies[0].Timing.Should().Be(0, "l'heure fixe ne suit pas l'ecran");
        var heir = after.Single(x => x.Id == follower.Id);
        heir.Timing.Should().Be(1, "la ligne qui prend la place de l'ecran herite de son heure fixe (Q1)");
        heir.FixedTimeUtc.Should().Be(hour.AddMinutes(15));
        heir.ScheduledAtUtc.Should().Be(hour.AddMinutes(15), "meme instant");
        moved.IsManuallyEdited.Should().BeTrue();
        (await RowsAsync(_pub15, hour)).Select(r => (r.Id, r.Position)).Should().Equal(screenRows.Select(r => (r.Id, r.Position)), "l'heure de l'ecran ne change pas");

        // Version perimee : refus.
        var stale = () => svc.MoveScreenInHourAsync(_stationId, hour, _pub15, 0, before.Version, Before, "steven");
        (await stale.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*modifiée entre-temps*");

        // Jamais au milieu d'un autre ecran : ramene a son bord.
        after = (await svc.GetHourAsync(_stationId, hour))!.Entries.ToList();
        var rest = after.Where(x => x.ScreenListId != _pub15).ToList();
        var (o1, o2) = ScreenBlocks.Range(rest, rest.FindIndex(x => x.ScreenListId == _pub45), x => x.ScreenListId);
        var into = await svc.MoveScreenInHourAsync(_stationId, hour, _pub15, o1 + 1, null, Before, "steven", timing: ScreenMoveTiming.KeepFixed);
        var list = into.Entries.ToList();
        ScreenBlocks.IsContiguous(list, _pub45, x => x.ScreenListId).Should().BeTrue("l'autre ecran n'est pas coupe");
        ScreenBlocks.IsContiguous(list, _pub15, x => x.ScreenListId).Should().BeTrue();
        list.FindIndex(x => x.ScreenListId == _pub15).Should().Be(list.FindLastIndex(x => x.ScreenListId == _pub45) + 1, "en descendant : apres l'autre ecran");

        // Retouche de l'ecran dans sa liste : la copie est refaite a la nouvelle place.
        int at = list.FindIndex(x => x.ScreenListId == _pub15);
        await svc.RemoveEntryAsync(_stationId, (await RowsAsync(_pub15, hour))[1].Id, editedBy: "test");
        var retouched = (await svc.GetHourAsync(_stationId, hour))!.Entries.ToList();
        retouched.FindIndex(x => x.ScreenListId == _pub15).Should().Be(at, "le bloc reste a sa nouvelle place");
        retouched.Count(x => x.ScreenListId == _pub15).Should().Be(screenRows.Count - 1);

        // Chargement : rapprochement de l'ecran deplace juste, lignes groupees a leur nouvelle place.
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, hour.AddMinutes(-10), TimeSpan.FromMinutes(20));
            await ScreenLinksMatchAsync(store, _pub15, hour);
            await ScreenLinksMatchAsync(store, _pub45, hour);
            var loaded = store.Playlist.Snapshot().Where(x => x.LogHourUtc == hour).ToList();
            loaded.FindIndex(x => x.Note == "PUB15").Should().Be(at);
        }
        var refused = () => svc.MoveScreenInHourAsync(_stationId, hour, _pub15, 0, null, Before, "steven");
        (await refused.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*déjà chargée*");
    }

    [Fact]
    public async Task Moving_a_screen_to_the_end_without_a_line_to_take_its_place_drops_its_fixed_time_and_a_missing_screen_is_not_found()
    {
        await SetupAsync(pub45Slot: false);
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        // La ligne qui suit l'ecran a deja une heure : elle ne la perd pas, l'ecran perd la sienne (jamais un repere au mauvais endroit).
        var lines = (await svc.GetHourAsync(_stationId, hour))!.Entries.ToList();
        int end = ScreenBlocks.Range(lines, lines.FindIndex(x => x.ScreenListId == _pub15), x => x.ScreenListId).End;
        using (var db = Db())
            await db.LogEntries.Where(x => x.Id == lines[end].Id).ExecuteUpdateAsync(u => u.SetProperty(x => x.Timing, 2).SetProperty(x => x.FixedTimeUtc, hour.AddMinutes(16)));
        var moved = await svc.MoveScreenInHourAsync(_stationId, hour, _pub15, int.MaxValue, null, Before, "test");
        var after = moved.Entries.ToList();
        after[^1].ScreenListId.Should().Be(_pub15, "a la fin de l'heure");
        after.Where(x => x.ScreenListId == _pub15).Should().OnlyContain(x => x.Timing == 0, "plus d'heure fixe sur l'ecran deplace");
        after.Single(x => x.Id == lines[end].Id).FixedTimeUtc.Should().Be(hour.AddMinutes(16), "la ligne garde son heure");

        var missing = () => svc.MoveScreenInHourAsync(_stationId, hour, _pub45, 0, null, Before, "test");
        await missing.Should().ThrowAsync<KeyNotFoundException>("PUB45 passe par son evenement : il n'est pas dans l'heure");
    }

    /// <summary>Defaut releve a l'etude de « Monter » la ligne qui suit un ecran la laissait sur place (le poste disait « Déplacé »).</summary>
    [Fact]
    public async Task Moving_up_the_line_after_a_screen_puts_it_before_the_screen_and_moving_down_the_line_before_skips_it()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        var lines = (await svc.GetHourAsync(_stationId, hour))!.Entries.ToList();
        var (s, e) = ScreenBlocks.Range(lines, lines.FindIndex(x => x.ScreenListId == _pub15), x => x.ScreenListId);
        var after = lines[e];

        var up = (await svc.MoveEntryAsync(_stationId, after.Id, e - 1, editedBy: "test")).Entries.ToList();
        up.FindIndex(x => x.Id == after.Id).Should().Be(s, "la ligne passe devant l'ecran entier");
        ScreenBlocks.IsContiguous(up, _pub15, x => x.ScreenListId).Should().BeTrue();

        var down = (await svc.MoveEntryAsync(_stationId, after.Id, s + 1, editedBy: "test")).Entries.ToList();
        down.FindIndex(x => x.Id == after.Id).Should().Be(e, "en descendant, elle saute l'ecran entier");
    }

    [Fact]
    public async Task Removing_a_screen_from_its_hour_leaves_an_information_not_a_warning()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var done = await svc.RemoveScreenFromHourAsync(_stationId, T0.AddHours(1), _pub45, Before, "steven");
        var miss = done.Hour.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.ScreenMissing).Which;
        miss.Severity.Should().Be(ConflictSeverity.Info, "retrait voulu : une information");
        miss.Message.Should().StartWith("Écran « Ecran pub H45 » retiré de l'heure à la main par steven");
    }

    /// <summary>
    /// Relecture de l'information « retiré de l'heure à la main » est reservee aux deux gestes de retrait (note dediee dans l'heure de
    /// l'ecran). Un ecran vide autrement (lignes retirees une a une dans la liste de l'ecran, suppression de medias) garde l'avertissement.
    /// </summary>
    [Fact]
    public async Task A_screen_emptied_otherwise_than_by_a_removal_gesture_keeps_the_warning()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        foreach (var r in await RowsAsync(_pub15, hour)) await svc.RemoveEntryAsync(_stationId, r.Id, editedBy: "steven");
        var main = (await svc.GetHourAsync(_stationId, hour))!;
        main.Entries.Should().NotContain(e => e.ScreenListId == _pub15);
        main.Conflicts.Should().ContainSingle(c => c.Kind == ScheduleConflictKind.ScreenMissing).Which.Severity.Should().Be(ConflictSeverity.Warning);
        main.IsManuallyEdited.Should().BeFalse("retouche dans la liste de l'ecran : l'heure principale reste regenerable (passe 2 de relecture)");
        (await svc.GetHourAsync(_stationId, hour, _pub15))!.Conflicts.Should().NotContain(c => c.Detail != null && c.Detail.StartsWith("écran retiré de l'heure à la main"));
    }

    /// <summary>Les deux formes de la prise (point d'accroche) : heure planifiee, ou heure chargee a la version lue, liste principale, pas libre.</summary>
    [Fact]
    public async Task The_claim_takes_a_planned_hour_or_a_loaded_one_at_its_read_version_only()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        using var db = Db();
        var main = await db.LogHours.AsNoTracking().SingleAsync(h => h.LogListId == LogListDto.MainId && h.HourStartUtc == T0);
        var screen = await db.LogHours.AsNoTracking().SingleAsync(h => h.LogListId == _pub15 && h.HourStartUtc == T0);
        await using (var tx = await db.Database.BeginTransactionAsync())
        {
            (await SchedulingService.ClaimHourAsync(db, main.Id, null, default)).Should().BeTrue();
            (await SchedulingService.ClaimHourAsync(db, screen.Id, null, default)).Should().BeTrue("heure d'ecran integree (etat 2)");
            (await SchedulingService.ClaimHourAsync(db, main.Id, main.Version, default, SchedulingService.HourClaim.Loaded)).Should().BeFalse("pas chargee");
            await tx.RollbackAsync();
        }
        await db.LogHours.Where(h => h.Id == main.Id).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        (await SchedulingService.ClaimHourAsync(db, main.Id, null, default)).Should().BeFalse("une heure chargee n'est jamais prise comme planifiee");
        (await SchedulingService.ClaimHourAsync(db, main.Id, main.Version + 1, default, SchedulingService.HourClaim.Loaded)).Should().BeFalse("version lue perimee");
        (await SchedulingService.ClaimHourAsync(db, screen.Id, screen.Version, default, SchedulingService.HourClaim.Loaded)).Should().BeFalse("liste principale seulement");
        await db.LogHours.Where(h => h.Id == main.Id).ExecuteUpdateAsync(u => u.SetProperty(h => h.IsFree, true));
        (await SchedulingService.ClaimHourAsync(db, main.Id, main.Version, default, SchedulingService.HourClaim.Loaded)).Should().BeFalse("jamais une heure libre");
        await db.LogHours.Where(h => h.Id == main.Id).ExecuteUpdateAsync(u => u.SetProperty(h => h.IsFree, false));
        (await SchedulingService.ClaimHourAsync(db, main.Id, main.Version, default, SchedulingService.HourClaim.Loaded)).Should().BeTrue();
        var loaded = () => SchedulingService.ClaimHourAsync(db, main.Id, null, default, SchedulingService.HourClaim.Loaded);
        await loaded.Should().ThrowAsync<ArgumentException>("une heure chargee ne se prend qu'a la version lue");
    }

    /// <summary>
    /// Passe 2 de relecture : seuls les gestes faits depuis l'heure (retirer un spot, retirer l'ecran, deplacer l'ecran) marquent
    /// l'heure principale « modifiée à la main ». Un spot remplace dans la liste de l'ecran (trafic) met la copie a jour sans la figer.
    /// </summary>
    [Fact]
    public async Task Replacing_a_spot_in_the_screen_list_does_not_freeze_the_main_hour_but_a_gesture_from_the_hour_does()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 5, AllLists: true));
        var hour = T0.AddHours(1);
        var spot = (await RowsAsync(_pub15, hour)).First(r => r.Kind == ItemKind.Ad);
        await svc.ReplaceEntryAsync(_stationId, spot.Id, editedBy: "trafic");
        var main = (await svc.GetHourAsync(_stationId, hour))!;
        main.IsManuallyEdited.Should().BeFalse("la principale reste regenerable");
        main.Entries.Where(e => e.ScreenListId == _pub15).Select(e => e.MediaItemId).Should().Equal((await RowsAsync(_pub15, hour)).Select(r => r.MediaItemId), "la copie suit");

        var copy = main.Entries.Where(e => e.ScreenListId == _pub15).ElementAt(1);
        var done = await svc.RemoveScreenLineFromHourAsync(_stationId, hour, _pub15, copy.Id, Before, "steven");
        done.Hour.IsManuallyEdited.Should().BeTrue("geste fait depuis l'heure");
        done.Hour.EditedBy.Should().Be("steven");
    }

    /// <summary>Echoue une fois a l'ecriture des lignes d'une heure par le chargeur (SaveChanges qui touche des lignes de log).</summary>
    private sealed class FailOnceOnRows : Microsoft.EntityFrameworkCore.Diagnostics.SaveChangesInterceptor
    {
        private int _armed = 1;
        public override ValueTask<Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int>> SavingChangesAsync(Microsoft.EntityFrameworkCore.Diagnostics.DbContextEventData eventData,
            Microsoft.EntityFrameworkCore.Diagnostics.InterceptionResult<int> result, CancellationToken cancellationToken = default)
        {
            if (eventData.Context!.ChangeTracker.Entries<LogEntryRow>().Any(e => e.State == EntityState.Modified) && Interlocked.Exchange(ref _armed, 0) == 1)
                throw new DbUpdateException("panne simulée à l'écriture des lignes");
            return ValueTask.FromResult(result);
        }
    }

    /// <summary>
    /// Passe 2 de relecture : la prise de l'heure et l'ecriture de ses lignes sont d'un seul tenant. Si l'ecriture des lignes echoue,
    /// l'heure reste planifiee (etat 0, jamais « chargée » sans rien dans la playlist) et se charge au tour suivant ; « Charger une heure » laisse alors
    /// la playlist intacte.
    /// </summary>
    [Fact]
    public async Task A_failed_write_of_the_lines_leaves_the_hour_planned_and_the_playlist_intact_automatic_or_by_hand()
    {
        await SetupAsync();
        var svc = Service();
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5, AllLists: true));
        var (writer, store) = await StoreAsync();
        await using (writer)
        {
            LogLoader Failing() => new(() => new RadioDbContext(new DbContextOptionsBuilder<RadioDbContext>(_options).AddInterceptors(new FailOnceOnRows()).Options));
            var auto = () => Failing().LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20));
            await auto.Should().ThrowAsync<DbUpdateException>();
            (await svc.GetHourAsync(_stationId, T0))!.State.Should().Be(0, "rien n'est ecrit : la prise est annulee avec les lignes");
            store.Playlist.Snapshot().Should().NotContain(e => e.LogHourUtc == T0);
            (await new LogLoader(Db).LoadDueHoursAsync(_stationId, store, T0.AddMinutes(-10), TimeSpan.FromMinutes(20))).Should().BeGreaterThan(0, "chargee au tour suivant");
            (await svc.GetHourAsync(_stationId, T0))!.State.Should().Be(1);

            var hour = T0.AddHours(1);
            var before = store.Playlist.Snapshot().Select(e => (e.Id, e.Status)).ToList();
            // Heure en cours : « Charger une heure » remplacerait tout ce qui reste a venir ; l'ecriture echoue, rien n'est retire.
            var hand2 = () => Failing().LoadHourAsync(_stationId, store, hour, hour.AddMinutes(1), atCurrentTime: false);
            await hand2.Should().ThrowAsync<DbUpdateException>();
            store.Playlist.Snapshot().Select(e => (e.Id, e.Status)).Should().Equal(before, "la playlist reste intacte");
            (await svc.GetHourAsync(_stationId, hour))!.State.Should().Be(0);
            (await new LogLoader(Db).LoadHourAsync(_stationId, store, hour, hour.AddMinutes(1), atCurrentTime: false)).Ok.Should().BeTrue();
        }
    }
}
