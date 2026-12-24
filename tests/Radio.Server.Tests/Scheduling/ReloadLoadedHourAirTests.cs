using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using Xunit.Abstractions;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// « Recharger l'heure » (contrat 1.34) avec le vrai moteur d'antenne (<see cref="AirSimulation"/>) sur la playlist du serveur et son
/// as-run (evenements du moteur) : heure qui joue, ecran pub integre, juste avant une heure fixe, apres une heure libre, coupure entre la playlist et le
/// log, deux rechargements de suite. Ce qui joue, ce qui est precharge et ce qui part bientot passent tels quels ; ce qui sort du log ne part jamais ; ce
/// qui y entre part a sa place ; jamais de silence ; le top suivant part a l'heure. Sans geste de l'operateur, rien ne change.
/// Horloge par defaut : heure fixe :00, jingle, remplissage ; repere souple :20, jingle, remplissage ; repere souple :40, jingle, remplissage.
/// </summary>
public sealed class ReloadLoadedHourAirTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime H = T0, Y = T0.AddHours(1), Z = T0.AddHours(2);

    public ReloadLoadedHourAirTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    private sealed record Setup(SchedulingService Svc, DurableWriter Writer, PlaylistStore Store, LogLoader Loader) : IAsyncDisposable
    {
        public ValueTask DisposeAsync() => Writer.DisposeAsync();
    }

    private async Task<Setup> PrepareAsync(Func<RadioDbContext>? loaderDb = null, bool screens = false, string? freeShowXml = null)
    {
        var svc = new SchedulingService(_st.Db);
        if (screens) await ScreenProgrammingAsync(svc);
        else await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3, AllLists: screens));
        if (freeShowXml is not null)
        {
            await svc.ImportHourAsync(_st.StationId, H, freeShowXml);
            await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-1), "test");
        }
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(loaderDb ?? _st.Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        return new Setup(svc, writer, store, loader);
    }

    /// <summary>Ecran pub PUB15 (jingle, spots, jingle) integre a l'heure par un creneau Ecran en heure fixe a 15:00 ; musique autour.</summary>
    private async Task ScreenProgrammingAsync(SchedulingService svc)
    {
        static ClockSlotDto S(int pos, ClockSlotKind kind, string? label = null, int offset = 0, int timing = 0, long? item = null, PickSourceDto? src = null, int? until = null, int? list = null)
            => new(0, pos, kind, label, offset, timing, item, null, src ?? new PickSourceDto(null, null, null, null, null, null, null, null), until, null, 1, list);
        var screen = await svc.SaveListAsync(new LogListDto(0, _st.StationId, "PUB15", "Écran pub H15", 15, 15, 76_000));
        var screenClock = await svc.SaveClockAsync(new ClockDto(0, _st.StationId, "EPUB15", "Écran PUB15", "#E74C3C", null, new[]
        {
            S(0, ClockSlotKind.Item, "DECRO", item: _st.TopId),
            S(1, ClockSlotKind.Fill, "Spots", src: new PickSourceDto(_st.AdCategoryId, null, null, null, null, null, null, null)),
            S(2, ClockSlotKind.Item, "RACCRO", item: _st.TopId),
        }, screen.Id));
        await svc.SetGridAsync(_st.StationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, screenClock.Id, "default", screen.Id))).ToList());
        var music = new PickSourceDto(_st.MusicCategoryId, null, null, null, null, null, null, null);
        var main = await svc.SaveClockAsync(new ClockDto(0, _st.StationId, "FLUX", "Flux", "#4A90E2", null, new[]
        {
            S(0, ClockSlotKind.Item, "TOP", item: _st.TopId),
            S(1, ClockSlotKind.Fill, "Bloc 1", src: music, until: 870_000),
            S(2, ClockSlotKind.ListInsert, "Écran pub H15", 900_000, 1, list: screen.Id),
            S(3, ClockSlotKind.Fill, "Bloc 2", src: music),
            S(4, ClockSlotKind.Marker, "Fin de l'heure", 3_600_000, 1),
        }));
        await svc.SetGridAsync(_st.StationId, Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, main.Id))).ToList());
    }

    private static SchedulingService.LoadedHourEdit Live(PlaylistStore store, DateTime now) => new(store.Playlist.Snapshot(), now);

    /// <summary>Lignes de log de l'heure liees a une ligne de playlist encore en attente, non prechargee, qui part dans plus de <paramref name="margin"/>.</summary>
    private List<LogEntryRow> Movable(PlaylistStore store, DateTime hour, DateTime now, TimeSpan margin)
    {
        var snap = store.Playlist.Snapshot();
        var starts = LoadedHourTail.ProjectStarts(snap, now);
        var queued = snap.Where(e => e.Status == EntryStatus.Queued && starts.TryGetValue(e.Id, out var at) && at > now + margin).Select(e => e.Id).ToHashSet();
        return _st.Rows(hour).Where(r => r.State == 1 && r.ScreenListId is null && r.Kind == ItemKind.Music && r.PlaylistEntryId is { } p && queued.Contains(p)).ToList();
    }

    /// <summary>
    /// Remplace dans le log la ligne <paramref name="row"/> par un titre absent du log de meme duree (retrait puis insertion a sa place, deux gestes) : la
    /// duree des blocs ne change pas, un silence ou une coupure a l'antenne serait un defaut du rechargement, pas du geste. Rend l'element insere.
    /// </summary>
    private async Task<long> SwapAsync(Setup s, PlaylistStore store, DateTime hour, LogEntryRow row, DateTime now)
    {
        long id;
        using (var db = _st.Db())
        {
            var used = db.LogEntries.AsNoTracking().Where(e => e.MediaItemId != null).Select(e => e.MediaItemId!.Value).ToHashSet();
            id = db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Music && m.DurationMs == row.DurationMs).OrderBy(m => m.Id)
                .Select(m => m.Id).AsEnumerable().First(m => !used.Contains(m));
        }
        await s.Svc.RemoveEntryAsync(_st.StationId, row.Id, loaded: Live(store, now));
        await s.Svc.InsertEntryAsync(_st.StationId, hour, row.Position, id, loaded: Live(store, now));
        return id;
    }

    /// <summary>Quatre lignes de musique consecutives du log, toutes deplacables (aucune heure imposee entre elles).</summary>
    private static List<LogEntryRow> Window(List<LogEntryRow> movable)
    {
        for (int k = 0; k + 3 < movable.Count; k++)
            if (movable[k + 3].Position - movable[k].Position == 3 && movable[k + 1].Timing == 0 && movable[k + 2].Timing == 0 && movable[k + 3].Timing == 0) return movable.Skip(k).Take(4).ToList();
        throw new InvalidOperationException("pas de fenetre de quatre titres consecutifs");
    }

    private long FreshMusic(int k, int? durationMs = null)
    {
        using var db = _st.Db();
        var used = db.LogEntries.AsNoTracking().Where(e => e.MediaItemId != null).Select(e => e.MediaItemId!.Value).ToHashSet();
        return db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Music && (durationMs == null || m.DurationMs == durationMs)).OrderBy(m => m.Id).Select(m => m.Id).AsEnumerable().Where(id => !used.Contains(id)).Skip(k).First();
    }

    private static async Task<LoadedHourReloadDto> ReloadAsync(Setup s, int station, DateTime hour, DateTime now, Func<CancellationToken, Task<string?>>? airHeldBy = null)
    {
        var preview = await s.Loader.ReloadLoadedHourAsync(station, s.Store, hour, () => now, confirmed: false);
        preview.Refusal.Should().BeNull();
        var res = await s.Loader.ReloadLoadedHourAsync(station, s.Store, hour, () => now, confirmed: true, preview.PreviewToken, requestedBy: "steven", airHeldBy: airHeldBy);
        res.Applied.Should().BeTrue(res.Refusal);
        return res;
    }

    private List<long> Started(AirSimulation sim) => sim.Events.Where(e => e.Kind == EntryEventKind.Started).Select(e => e.Entry.Id).ToList();

    private void Report(AirSimulation sim)
    {
        foreach (var i in sim.Incidents) _out.WriteLine($"incident moteur : {i.Message}");
        foreach (var b in sim.SilentBlocks.Take(5)) _out.WriteLine($"silence a {b:HH:mm:ss.fff}");
    }

    [Theory]
    [InlineData(12)]
    [InlineData(33)]
    public async Task On_air_the_reloaded_hour_follows_the_log_frozen_lines_pass_as_they_were_and_a_second_reload_changes_nothing(int minute)
    {
        await using var s = await PrepareAsync();
        (await s.Loader.LoadNextHourAsync(_st.StationId, s.Store, H.AddMinutes(10))).HourStartUtc.Should().Be(Y);
        long top = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y).Id;
        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(minute));

        var frozen = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H && (e.Status is EntryStatus.Playing or EntryStatus.Loaded)).Select(e => e.Id).ToList();
        var movable = Movable(s.Store, H, sim.Now, TimeSpan.FromMinutes(2));
        var w = Window(movable);
        var gone = w[0];
        long added = await SwapAsync(s, s.Store, H, gone, sim.Now);
        int to = _st.Rows(H).Single(r => r.Id == w[1].Id).Position;
        await s.Svc.MoveEntryAsync(_st.StationId, w[3].Id, to, loaded: Live(s.Store, sim.Now));

        // Sans geste : la playlist ne bouge pas.
        sim.RunUntil(sim.Now.AddSeconds(5));
        s.Store.Playlist.Snapshot().Should().Contain(e => e.Id == gone.PlaylistEntryId);

        var res = await ReloadAsync(s, _st.StationId, H, sim.Now);
        _out.WriteLine($"{sim.Now:HH:mm:ss} : {res.Message} ; figees {res.Frozen}");
        long addedLine = res.Added.Single().PlaylistEntryId!.Value;
        res.Removed.Select(r => r.PlaylistEntryId).Should().Equal(gone.PlaylistEntryId);
        var again = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => sim.Now, confirmed: false);
        again.Refusal.Should().StartWith("rien à recharger", "recharger deux fois de suite ne change rien");

        var expected = _st.Rows(H).Where(r => r.State == 1).Select(r => r.PlaylistEntryId!.Value).ToList();
        sim.RunUntil(Y.AddSeconds(30));
        Report(sim);
        var started = Started(sim);
        started.Should().NotContain(gone.PlaylistEntryId!.Value, "la ligne retiree du log ne part jamais");
        started.Should().Contain(addedLine, "la ligne ajoutee au log part");
        frozen.Should().OnlyContain(id => started.Contains(id), "ce qui jouait ou etait precharge passe tel quel");
        started.Where(id => expected.Contains(id)).Should().Equal(expected.Where(started.Contains), "l'heure passe dans l'ordre du log");
        sim.SilentBlocks.Should().BeEmpty("jamais de silence");
        (sim.StartOf(top)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top suivant part a l'heure");
    }

    [Fact]
    public async Task With_a_screen_in_the_hour_the_screen_lines_are_reused_keep_their_billing_link_and_the_screen_starts_on_time()
    {
        await using var s = await PrepareAsync(screens: true);
        int screenList;
        using (var db = _st.Db()) screenList = db.LogLists.Single(l => l.Code == "PUB15").Id;
        var screenRows = _st.Rows(H).Where(r => r.ScreenListId == screenList).ToList();
        screenRows.Should().NotBeEmpty();
        var screenLines = screenRows.Select(r => r.PlaylistEntryId!.Value).ToList();
        List<long?> Billing()
        {
            using var db = _st.Db();
            return db.LogEntries.AsNoTracking().Where(e => e.LogHour!.LogListId == screenList && e.LogHour.HourStartUtc == H).OrderBy(e => e.Position).Select(e => e.PlaylistEntryId).ToList();
        }
        var billing = Billing();
        billing.Should().Equal(screenLines.Cast<long?>(), "chaque ligne de l'ecran est reliee a sa copie dans la playlist");

        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(4));
        var movable = Movable(s.Store, H, sim.Now, TimeSpan.FromMinutes(2));
        var before = movable.First(r => r.Position < screenRows[0].Position);
        var after = movable.First(r => r.Position > screenRows[^1].Position);
        await SwapAsync(s, s.Store, H, before, sim.Now);
        await SwapAsync(s, s.Store, H, _st.Rows(H).Single(r => r.Id == after.Id), sim.Now);
        // Les lignes d'un ecran ne se modifient pas d'ici.
        await FluentActions.Awaiting(() => s.Svc.RemoveEntryAsync(_st.StationId, screenRows[1].Id, loaded: Live(s.Store, sim.Now))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*écran*");

        var res = await ReloadAsync(s, _st.StationId, H, sim.Now);
        res.Removed.Should().NotContain(r => screenLines.Contains(r.PlaylistEntryId!.Value));
        Billing().Should().Equal(billing, "le lien de facturation des ecrans ne change pas");
        _st.Rows(H).Where(r => r.ScreenListId == screenList).Select(r => r.PlaylistEntryId!.Value).Should().Equal(screenLines);

        sim.RunUntil(H.AddMinutes(25));
        Report(sim);
        var started = Started(sim);
        screenLines.Should().OnlyContain(id => started.Contains(id), "l'ecran passe en entier");
        started.Where(screenLines.Contains).Should().Equal(screenLines, "dans son ordre");
        (sim.StartOf(screenLines[0])!.Value - H.AddMinutes(15)).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "l'ecran part a son heure fixe");
        started.Should().NotContain(before.PlaylistEntryId!.Value);
        res.Added.Should().HaveCount(2);
        res.Added.Should().OnlyContain(a => started.Contains(a.PlaylistEntryId!.Value));
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task Just_before_the_hard_top_of_the_next_hour_the_top_is_untouched_and_leaves_on_time()
    {
        await using var s = await PrepareAsync();
        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(45).AddSeconds(10));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));
        var top = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y);
        top.Timing.Should().Be(EntryTiming.Hard);
        var rows = _st.Rows(Y);
        var gone = rows[3];
        await SwapAsync(s, s.Store, Y, gone, sim.Now);

        sim.RunUntil(Y.AddSeconds(-25));
        var res = await ReloadAsync(s, _st.StationId, Y, sim.Now);
        res.Frozen.Should().BeGreaterThanOrEqualTo(1, "le top a moins de 45 s, deja precharge, ne bouge pas");
        res.Removed.Should().NotContain(r => r.PlaylistEntryId == top.Id);
        sim.RunUntil(Y.AddMinutes(25));
        Report(sim);
        (sim.StartOf(top.Id)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50), "le top part a l'heure");
        var started = Started(sim);
        started.Should().NotContain(gone.PlaylistEntryId!.Value);
        started.Should().Contain(res.Added.Single().PlaylistEntryId!.Value);
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task After_a_free_hour_the_next_hour_reloads_only_once_the_free_hour_is_over_and_the_lines_skipped_by_it_never_return()
    {
        var show = TimeSpan.FromSeconds(3555); // 59:15, fin a +63:20
        await using var s = await PrepareAsync(freeShowXml: _st.ShowHourXml(show));
        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(45).AddSeconds(10));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));
        var skipped = _st.Rows(Y).Where(r => r.State == 3).Select(r => r.Id).ToList();
        skipped.Should().NotBeEmpty("l'heure libre deborde : le debut de l'heure suivante ne passe pas");

        var rows = _st.Rows(Y).Where(r => r.State == 1).ToList();
        // Tant que l'heure libre est a l'antenne : ni edition du log de l'heure suivante (la garde de recalage lit ses heures prevues), ni rechargement.
        await FluentActions.Awaiting(() => s.Svc.RemoveEntryAsync(_st.StationId, rows[4].Id, loaded: Live(s.Store, sim.Now))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*heure libre*");
        (await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, Y, () => sim.Now, confirmed: false)).Refusal.Should().Contain("heure libre", "pas tant que l'heure libre est a l'antenne");

        sim.RunUntil(Y.AddMinutes(6));
        await s.Svc.RemoveEntryAsync(_st.StationId, rows[4].Id, loaded: Live(s.Store, sim.Now));
        long added = FreshMusic(0, rows[4].DurationMs);
        await s.Svc.InsertEntryAsync(_st.StationId, Y, rows[4].Position, added, loaded: Live(s.Store, sim.Now));
        var res = await ReloadAsync(s, _st.StationId, Y, sim.Now);
        res.Added.Should().ContainSingle();
        res.Added.Should().NotContain(a => skipped.Contains(a.PlaylistEntryId ?? 0));
        _st.Rows(Y).Where(r => skipped.Contains(r.Id)).Should().OnlyContain(r => r.State == 3, "les lignes que l'heure libre a sautees ne reviennent pas");
        sim.RunUntil(Y.AddMinutes(45).AddSeconds(10));
        await s.Loader.LoadDueHoursAsync(_st.StationId, s.Store, sim.Now, TimeSpan.FromMinutes(15));
        sim.RunUntil(Z.AddSeconds(30));
        Report(sim);
        var started = Started(sim);
        started.Should().NotContain(rows[4].PlaylistEntryId!.Value);
        started.Should().Contain(res.Added.Single().PlaylistEntryId!.Value);
        sim.SilentBlocks.Should().BeEmpty("jamais de silence");
    }

    [Fact]
    public async Task A_cut_during_the_reload_never_airs_a_line_twice_and_the_next_reload_catches_the_log_up()
    {
        // Coupure de la base apres le dernier controle (relecture de la version) : pendant l'ecriture du log.
        int? allowed = null;
        bool fail = false;
        await using var s = await PrepareAsync(loaderDb: () => fail && (allowed = allowed - 1) < 0 ? throw new InvalidOperationException("base injoignable") : _st.Db());
        using var sim = new AirSimulation(H, playlist: s.Store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(8));
        var movable = Movable(s.Store, H, sim.Now, TimeSpan.FromMinutes(2));
        long added = FreshMusic(4);
        await s.Svc.InsertEntryAsync(_st.StationId, H, movable[1].Position, added, loaded: Live(s.Store, sim.Now));
        var res = await ReloadAsync(s, _st.StationId, H, sim.Now, airHeldBy: _ => { fail = true; allowed = 2; return Task.FromResult<string?>(null); });
        fail = false;
        res.Message.Should().Contain("n'a pas pu être enregistré");
        sim.RunUntil(sim.Now.AddMinutes(1));

        var again = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => sim.Now, confirmed: false);
        again.Added.Should().BeEmpty("la ligne est deja dans la playlist : adoptee");
        var caught = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => sim.Now, confirmed: true, again.PreviewToken);
        caught.Applied.Should().BeTrue(caught.Refusal);
        _st.Rows(H).Single(r => r.MediaItemId == added).State.Should().Be(1);
        sim.RunUntil(Y.AddSeconds(30));
        Report(sim);
        sim.Events.Count(e => e.Kind == EntryEventKind.Started && e.Entry.MediaItemId == added).Should().Be(1, "jamais deux fois");
        sim.SilentBlocks.Should().BeEmpty();
    }
}
