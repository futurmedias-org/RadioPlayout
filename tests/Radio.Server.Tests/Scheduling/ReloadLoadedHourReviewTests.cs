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
/// Relecture de « Recharger l'heure » (2026-11-17). B1 : une ligne figee a l'antenne (prechargee, imminente, heure fixe proche) ne se
/// modifie plus dans le log, et si elle en sort quand meme, la ligne qui la remplace arrive trop tard (jamais les deux titres) ; C2 : « Régénérer la suite »
/// refusee sur un LOG modifie ; C3 : une ligne de l'heure inconnue du log sort au rechargement ; C4 : un element supprime n'entre pas, la suppression dans la
/// mediatheque traite les lignes non chargees d'une heure chargee ; C5 : regeneration qui garde la version jouee, ecran fige en entier, garde des 20 s ;
/// R3 : liste des lignes sorties sans borne.
/// </summary>
public sealed class ReloadLoadedHourReviewTests : IDisposable
{
    private readonly ITestOutputHelper _out;
    private readonly FreeHourStation _st = new();
    private static readonly DateTime H = T0, Y = T0.AddHours(1);

    public ReloadLoadedHourReviewTests(ITestOutputHelper output) => _out = output;

    public void Dispose() => _st.Dispose();

    private sealed record Setup(SchedulingService Svc, DurableWriter Writer, PlaylistStore Store, LogLoader Loader) : IAsyncDisposable
    {
        public ValueTask DisposeAsync() => Writer.DisposeAsync();
    }

    private async Task<Setup> LoadedAsync(bool next = false)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(_st.Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        if (next) (await loader.LoadNextHourAsync(_st.StationId, store, H.AddMinutes(10))).HourStartUtc.Should().Be(Y);
        return new Setup(svc, writer, store, loader);
    }

    private static SchedulingService.LoadedHourEdit Live(PlaylistStore store, DateTime now) => new(store.Playlist.Snapshot(), now);

    private LogHourRow Hour(DateTime hour)
    {
        using var db = _st.Db();
        return db.LogHours.AsNoTracking().Single(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == hour);
    }

    private long FreshMusic(int? durationMs = null)
    {
        using var db = _st.Db();
        var used = db.LogEntries.AsNoTracking().Where(e => e.MediaItemId != null).Select(e => e.MediaItemId!.Value).ToHashSet();
        return db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Music && (durationMs == null || m.DurationMs == durationMs)).OrderBy(m => m.Id)
            .Select(m => m.Id).AsEnumerable().First(id => !used.Contains(id));
    }

    /// <summary>
    /// Ce que la garde empeche, fait directement en base : la ligne de log d'une ligne de playlist figee est remplacee par un autre titre (ligne retiree,
    /// identifiant de playlist note comme sorti, nouvelle ligne non chargee a sa place, version augmentee).
    /// </summary>
    private void ReplaceBehindTheGuard(DateTime hour, long playlistEntryId, long mediaId)
    {
        using var db = _st.Db();
        var h = db.LogHours.Include(x => x.Entries).Single(x => x.StationId == _st.StationId && x.LogListId == 0 && x.HourStartUtc == hour);
        var old = h.Entries.Single(e => e.PlaylistEntryId == playlistEntryId);
        var m = db.MediaItems.Single(x => x.Id == mediaId);
        h.Entries.Remove(old);
        db.LogEntries.Remove(old);
        h.Entries.Add(new LogEntryRow
        {
            StationId = _st.StationId,
            Position = old.Position,
            MediaItemId = m.Id,
            Kind = m.Kind,
            Title = m.Title,
            Artist = m.Artist,
            FilePath = m.FilePath,
            DurationMs = m.DurationMs,
            CueOutMs = m.DurationMs,
            SegueMs = m.DurationMs - 4000,
            AirLengthMs = m.DurationMs - 4000,
            ScheduledAtUtc = old.ScheduledAtUtc,
            State = 0,
            Note = "remplacé à la main",
        });
        h.DroppedEntryIds = DroppedIds.Write(DroppedIds.Read(h.DroppedEntryIds).Append(playlistEntryId));
        h.LoadedVersion ??= h.Version;
        h.Version++;
        db.SaveChanges();
    }

    [Theory]
    [InlineData(0)]
    [InlineData(1)]
    public async Task On_air_a_preloaded_line_is_read_only_in_the_log_and_replaced_behind_the_guard_only_the_old_title_airs(int which)
    {
        await using var s = await LoadedAsync(next: true);
        using var sim = new AirSimulation(H, playlist: s.Store.Playlist, players: 3);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(12));
        var preloaded = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == H && e.Status == EntryStatus.Loaded).ToList();
        _out.WriteLine($"prechargees : {preloaded.Count}");
        preloaded.Count.Should().BeGreaterThan(which, "le moteur precharge la ou les lignes suivantes");
        var line = preloaded[which];
        var row = _st.Rows(H).Single(r => r.PlaylistEntryId == line.Id);

        // B1 / C1 : la garde refuse remplacer, retirer et deplacer une ligne figee, et le dit.
        await FluentActions.Awaiting(() => s.Svc.ReplaceEntryAsync(_st.StationId, row.Id, FreshMusic(), loaded: Live(s.Store, sim.Now)))
            .Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà préparée à l'antenne*playlist*");
        await FluentActions.Awaiting(() => s.Svc.RemoveEntryAsync(_st.StationId, row.Id, loaded: Live(s.Store, sim.Now))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà préparée*");
        await FluentActions.Awaiting(() => s.Svc.MoveEntryAsync(_st.StationId, row.Id, row.Position + 3, loaded: Live(s.Store, sim.Now))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà préparée*");

        // Defense : remplacee quand meme (course, ancien poste), la nouvelle ligne arrive trop tard ; l'apercu dit que l'ancienne passe quand meme.
        long other = FreshMusic(row.DurationMs);
        ReplaceBehindTheGuard(H, line.Id, other);
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => sim.Now, confirmed: false);
        preview.Refusal.Should().BeNull();
        preview.Added.Should().BeEmpty("le remplaçant d'une ligne figée n'entre jamais");
        preview.TooLate.Should().ContainSingle(t => t.Title == _st.Rows(H).Single(r => r.MediaItemId == other).Title);
        preview.Warnings.Should().Contain(w => w.Contains("déjà préparé à l'antenne") && w.Contains(line.Title));
        preview.ConfirmDetail.Should().Contain("passe quand même");
        var done = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => sim.Now, confirmed: true, preview.PreviewToken);
        done.Applied.Should().BeTrue(done.Refusal);
        sim.RunUntil(Y.AddSeconds(30));
        var started = sim.Events.Where(e => e.Kind == EntryEventKind.Started).ToList();
        started.Should().Contain(e => e.Entry.Id == line.Id, "l'ancien titre, déjà préparé, passe");
        started.Should().NotContain(e => e.Entry.MediaItemId == other, "jamais les deux titres");
        _st.Rows(H).Single(r => r.MediaItemId == other).State.Should().Be(3);
        sim.SilentBlocks.Should().BeEmpty();
    }

    [Fact]
    public async Task Regenerating_the_rest_is_refused_while_the_log_is_modified_and_keeps_the_played_version_otherwise()
    {
        await using var s = await LoadedAsync();
        var now = H.AddMinutes(1);
        // C5 : la regeneration d'une heure qui suivait son log la laisse « à jour ».
        var preview = await s.Loader.RegenerateLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Refusal.Should().BeNull();
        var regen = await s.Loader.RegenerateLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: true, preview.PreviewToken);
        regen.Applied.Should().BeTrue(regen.Refusal);
        var after = Hour(H);
        after.LoadedVersion.Should().Be(after.Version, "la playlist suit la suite régénérée");
        LoadedHourReload.ChangedSinceLoad((await s.Svc.GetHourAsync(_st.StationId, H))!).Should().BeFalse();

        // C2 : LOG modifie depuis : « Régénérer la suite » refuse, la retouche n'est pas perdue.
        var rows = _st.Rows(H);
        long added = FreshMusic();
        await s.Svc.InsertEntryAsync(_st.StationId, H, rows.Count - 2, added, loaded: Live(s.Store, now));
        var refused = await s.Loader.RegenerateLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        refused.Refusal.Should().Be(LoadedHourReload.RegenerateAfterEdit);
        _st.Rows(H).Single(r => r.MediaItemId == added).State.Should().Be(0, "l'ajout attend toujours « Recharger l'heure »");
    }

    [Fact]
    public async Task A_line_of_the_hour_the_log_does_not_know_stays_unless_the_log_dropped_its_id()
    {
        await using var s = await LoadedAsync();
        var now = H.AddMinutes(1);
        // Une ligne de l'heure venue du log, sans ligne de log (playlist ecrite avant le log : « Régénérer la suite », redemarrage) : elle reste.
        var rows = _st.Rows(H);
        var lost = rows[8];
        using (var db = _st.Db())
        {
            db.LogEntries.Remove(db.LogEntries.Single(e => e.Id == lost.Id));
            db.LogHours.Single(x => x.Id == lost.LogHourId).Version++;
            db.SaveChanges();
        }
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Refusal.Should().BeNull();
        preview.Removed.Should().BeEmpty("une ligne légitime n'est jamais retirée");
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == lost.PlaylistEntryId && k.Reason == LoadedHourReload.KeptUnknown);

        // Le log a retenu son identifiant (ligne retiree, lien en attente compris) : elle sort, et elle seule.
        using (var db = _st.Db())
        {
            var h = db.LogHours.Single(x => x.Id == lost.LogHourId);
            h.DroppedEntryIds = DroppedIds.Write(new[] { lost.PlaylistEntryId!.Value });
            h.Version++;
            db.SaveChanges();
        }
        preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Removed.Select(r => r.PlaylistEntryId).Should().Equal(lost.PlaylistEntryId);
        (await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: true, preview.PreviewToken)).Applied.Should().BeTrue();
        s.Store.Playlist.Snapshot().Should().NotContain(e => e.Id == lost.PlaylistEntryId);
        Hour(H).DroppedEntryIds.Should().BeNull("la playlist est écrite en base : ce qui est retiré s'oublie");
    }

    [Fact]
    public async Task On_air_a_rest_regenerated_without_its_log_survives_a_reload_and_the_air_never_falls_silent()
    {
        bool fail = false;
        int? allowed = null;
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(() => fail && (allowed = allowed - 1) < 0 ? throw new InvalidOperationException("base injoignable") : _st.Db(), scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        (await loader.LoadNextHourAsync(_st.StationId, store, H.AddMinutes(10))).HourStartUtc.Should().Be(Y);
        long top = store.Playlist.Snapshot().First(e => e.LogHourUtc == Y).Id;
        using var sim = new AirSimulation(H, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(12));

        // « Régénérer la suite » ecrit la playlist, puis le log tombe : les lignes tirees n'ont pas de ligne de log.
        var preview = await loader.RegenerateLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: false);
        int calls = 0;
        var regen = await loader.RegenerateLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: true, preview.PreviewToken,
            airHeldBy: _ => { if (++calls == 2) { fail = true; allowed = 0; } return Task.FromResult<string?>(null); });
        fail = false;
        regen.Applied.Should().BeTrue(regen.Refusal);
        regen.Message.Should().Contain("n'a pas pu être enregistré");
        var drawn = regen.Added.Select(a => a.PlaylistEntryId!.Value).ToList();
        drawn.Should().NotBeEmpty();

        // L'operateur ajoute un titre au log, puis recharge : rien de ce qui a ete tire ne sort.
        var rows = _st.Rows(H);
        await svc.InsertEntryAsync(_st.StationId, H, rows.Count - 1, FreshMusic(), loaded: Live(store, sim.Now));
        var reload = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: false);
        reload.Refusal.Should().BeNull();
        reload.Removed.Should().BeEmpty();
        var done = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: true, reload.PreviewToken);
        done.Applied.Should().BeTrue(done.Refusal);
        store.Playlist.Snapshot().Select(e => e.Id).Should().Contain(drawn);
        sim.RunUntil(Y.AddSeconds(30));
        foreach (var b in sim.SilentBlocks.Take(3)) _out.WriteLine($"silence a {b:HH:mm:ss.fff}");
        sim.SilentBlocks.Should().BeEmpty("la fin de l'heure n'est jamais vidée");
        (sim.StartOf(top)!.Value - Y).Duration().Should().BeLessThan(TimeSpan.FromMilliseconds(50));
    }

    [Fact]
    public async Task On_air_after_a_cut_a_line_removed_from_the_log_still_never_airs()
    {
        int? allowed = null;
        bool fail = false;
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(() => fail && (allowed = allowed - 1) < 0 ? throw new InvalidOperationException("base injoignable") : _st.Db(), scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        (await loader.LoadNextHourAsync(_st.StationId, store, H.AddMinutes(10))).HourStartUtc.Should().Be(Y);
        using var sim = new AirSimulation(H, playlist: store.Playlist);
        sim.Engine.PlayNext();
        sim.RunUntil(H.AddMinutes(8));
        var rows = _st.Rows(H);
        long added = FreshMusic();
        await svc.InsertEntryAsync(_st.StationId, H, rows.Count - 3, added, loaded: Live(store, sim.Now));
        var preview = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: false);
        // Coupure apres le dernier controle : la playlist recoit la ligne, le log ne la lie pas.
        var cut = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: true, preview.PreviewToken,
            airHeldBy: _ => { fail = true; allowed = 2; return Task.FromResult<string?>(null); });
        fail = false;
        cut.Applied.Should().BeTrue(cut.Refusal);
        var row = _st.Rows(H).Single(r => r.MediaItemId == added);
        row.State.Should().Be(0);
        // L'operateur retire la ligne du log : son empreinte est retenue, la ligne orpheline sort au rechargement suivant.
        await svc.RemoveEntryAsync(_st.StationId, row.Id, loaded: Live(store, sim.Now));
        var again = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: false);
        again.Removed.Should().ContainSingle(r => r.Title == row.Title);
        (await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => sim.Now, confirmed: true, again.PreviewToken)).Applied.Should().BeTrue();
        sim.RunUntil(Y.AddSeconds(30));
        sim.Events.Should().NotContain(e => e.Kind == EntryEventKind.Started && e.Entry.MediaItemId == added, "la ligne retirée du LOG ne passe pas");
    }

    [Fact]
    public async Task Adding_then_removing_in_the_log_a_title_already_drawn_without_its_log_never_takes_the_drawn_one_out()
    {
        bool fail = false;
        int? allowed = null;
        var incidents = new List<IncidentDto>();
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(() => fail && (allowed = allowed - 1) < 0 ? throw new InvalidOperationException("base injoignable") : _st.Db(), raiseIncident: incidents.Add, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        var now = H.AddMinutes(1);
        var preview = await loader.RegenerateLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: false);
        int calls = 0;
        var regen = await loader.RegenerateLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: true, preview.PreviewToken,
            airHeldBy: _ => { if (++calls == 2) { fail = true; allowed = 0; } return Task.FromResult<string?>(null); });
        fail = false;
        regen.Applied.Should().BeTrue(regen.Refusal);
        // Remarque 2 : l'exploitation est prevenue que le LOG ne dit plus ce qui passe.
        incidents.Should().ContainSingle(i => i.Message.Contains("son LOG n'a pas pu être enregistré"));

        // C8 : l'operateur ajoute au LOG un titre que la regeneration a deja tire, puis retire son ajout : le titre tire reste.
        var drawn = store.Playlist.Snapshot().Single(e => e.Id == regen.Added[3].PlaylistEntryId);
        var rows = _st.Rows(H);
        await svc.InsertEntryAsync(_st.StationId, H, rows.Count - 1, drawn.MediaItemId!.Value, loaded: Live(store, now));
        var mine = _st.Rows(H).Single(r => r.MediaItemId == drawn.MediaItemId && r.State == 0);
        await svc.RemoveEntryAsync(_st.StationId, mine.Id, loaded: Live(store, now));
        var reload = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: false);
        reload.Removed.Should().BeEmpty("seul l'identifiant d'une ligne de playlist la fait sortir, jamais son élément");
        if (reload.Refusal is null)
            (await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: true, reload.PreviewToken)).Applied.Should().BeTrue();
        store.Playlist.Snapshot().Should().Contain(e => e.Id == drawn.Id);
    }

    [Fact]
    public async Task A_playlist_not_yet_written_in_the_database_keeps_the_hour_modified_and_the_links_pending()
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        // Ecriture differee de la playlist qui n'aboutit pas (base injoignable pour elle).
        await using var writer = new DurableWriter(() => throw new InvalidOperationException("base injoignable"));
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(_st.Db, scheduling: svc) { PersistTimeout = TimeSpan.FromMilliseconds(200) };
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        var now = H.AddMinutes(1);
        var rows = _st.Rows(H);
        await svc.RemoveEntryAsync(_st.StationId, rows[9].Id, loaded: Live(store, now));
        long added = FreshMusic();
        await svc.InsertEntryAsync(_st.StationId, H, rows.Count - 2, added, loaded: Live(store, now));
        var before = Hour(H);
        var preview = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: false);
        var res = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: true, preview.PreviewToken);
        res.Applied.Should().BeTrue(res.Refusal);
        res.Message.Should().Contain("pas encore écrite en base");
        var after = Hour(H);
        after.LoadedVersion.Should().Be(before.LoadedVersion, "l'heure reste « LOG modifié »");
        after.DroppedEntryIds.Should().Be(before.DroppedEntryIds, "les retraits ne s'oublient pas");
        var row = _st.Rows(H).Single(r => r.MediaItemId == added);
        row.State.Should().Be(0, "la ligne n'est pas liée tant que la playlist n'est pas écrite");
        row.PlaylistEntryId.Should().Be(store.Playlist.Snapshot().Single(e => e.MediaItemId == added).Id, "son lien attend : jamais de doublon");
        // Sans redemarrage, le rechargement suivant l'adopte par cet identifiant : rien n'entre une seconde fois.
        var again = await loader.ReloadLoadedHourAsync(_st.StationId, store, H, () => now, confirmed: false);
        again.Added.Should().BeEmpty();
    }

    [Fact]
    public async Task A_stale_pending_link_never_adopts_a_line_of_another_hour_and_new_ids_skip_pending_links()
    {
        await using var s = await LoadedAsync(next: true);
        var now = H.AddMinutes(1);
        long added = FreshMusic();
        var rows = _st.Rows(H);
        await s.Svc.InsertEntryAsync(_st.StationId, H, rows.Count - 2, added, loaded: Live(s.Store, now));
        // Lien en attente perime : l'identifiant pre-attribue a ete redonne apres un redemarrage, a une ligne de l'heure suivante.
        var other = s.Store.Playlist.Snapshot().First(e => e.LogHourUtc == Y && e.Kind == ItemKind.Music);
        using (var db = _st.Db())
        {
            db.LogEntries.Single(e => e.StationId == _st.StationId && e.MediaItemId == added).PlaylistEntryId = other.Id;
            db.SaveChanges();
        }
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Refusal.Should().BeNull();
        preview.Added.Should().ContainSingle("le lien périmé est ignoré : l'ajout entre");
        var res = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: true, preview.PreviewToken);
        res.Applied.Should().BeTrue(res.Refusal);
        var snap = s.Store.Playlist.Snapshot();
        snap.Should().Contain(e => e.MediaItemId == added && e.LogHourUtc == H);
        snap.Single(e => e.Id == other.Id).LogHourUtc.Should().Be(Y, "la ligne de l'heure suivante n'est pas touchée");

        // Un identifiant pre-attribue (lien en attente) n'est jamais redonne apres un redemarrage.
        using (var db = _st.Db())
        {
            var r = db.LogEntries.First(e => e.StationId == _st.StationId && e.LogHour!.HourStartUtc == H && e.State == 1);
            db.LogEntries.Add(new LogEntryRow { StationId = _st.StationId, LogHourId = r.LogHourId, Position = 99, Title = "x", FilePath = "x", State = 0, PlaylistEntryId = 9_000_000 });
            db.SaveChanges();
        }
        await using var writer2 = new DurableWriter(_st.Db);
        var restarted = new PlaylistStore(_st.StationId, _st.Db, writer2);
        await restarted.LoadAsync();
        restarted.Playlist.NewId().Should().BeGreaterThan(9_000_000);
    }

    [Fact]
    public async Task A_line_removed_from_the_log_between_the_reading_and_its_pending_link_never_enters()
    {
        await using var s = await LoadedAsync();
        var now = H.AddMinutes(1);
        long added = FreshMusic();
        var rows = _st.Rows(H);
        await s.Svc.InsertEntryAsync(_st.StationId, H, rows.Count - 2, added, loaded: Live(s.Store, now));
        var row = _st.Rows(H).Single(r => r.MediaItemId == added);
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Added.Should().ContainSingle();
        var before = s.Store.Playlist.Snapshot().Select(e => e.Id).ToList();
        // L'operateur retire la ligne du LOG apres la relecture de la version, juste avant l'ecriture du lien en attente.
        s.Loader.BeforeLinksForTests = () => s.Svc.RemoveEntryAsync(_st.StationId, row.Id, loaded: Live(s.Store, now));
        var res = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: true, preview.PreviewToken);
        s.Loader.BeforeLinksForTests = null;
        res.Applied.Should().BeFalse();
        res.Refusal.Should().Be(LogLoader.ReloadLogChanged);
        s.Store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before, "rien n'a bougé à l'antenne");
        s.Store.Playlist.Snapshot().Should().NotContain(e => e.MediaItemId == added);
        var again = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        again.Added.Should().BeEmpty("la ligne retirée du LOG ne passe pas");
    }

    [Fact]
    public async Task The_preview_warns_of_a_hole_before_a_hard_time()
    {
        await using var s = await LoadedAsync(next: true);
        var now = H.AddMinutes(1);
        var last = _st.Rows(H).Last(r => r.Kind == ItemKind.Music);
        await s.Svc.RemoveEntryAsync(_st.StationId, last.Id, loaded: Live(s.Store, now));
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Warnings.Should().Contain(w => w.StartsWith("Trou d'environ") && w.Contains("heure fixe de 13:00:00"), string.Join(" / ", preview.Warnings));
        preview.ConfirmDetail.Should().Contain("Trou d'environ");
    }

    [Fact]
    public async Task The_preview_warns_when_the_hour_ends_before_the_top_and_nothing_follows()
    {
        await using var s = await LoadedAsync();
        var now = H.AddMinutes(1);
        var last = _st.Rows(H).Last(r => r.Kind == ItemKind.Music);
        await s.Svc.RemoveEntryAsync(_st.StationId, last.Id, loaded: Live(s.Store, now));
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Warnings.Should().Contain(w => w.StartsWith("L'heure finit vers") && w.Contains("avant le top de 13:00:00"), string.Join(" / ", preview.Warnings));
    }

    [Fact]
    public async Task A_log_edited_between_the_reading_and_the_playlist_stops_the_reload()
    {
        await using var s = await LoadedAsync();
        var now = H.AddMinutes(1);
        var rows = _st.Rows(H);
        await s.Svc.RemoveEntryAsync(_st.StationId, rows[9].Id, loaded: Live(s.Store, now));
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        var before = s.Store.Playlist.Snapshot().Select(e => e.Id).ToList();
        // L'edition arrive pendant le rechargement, apres sa lecture (ici : quand il demande qui tient l'antenne).
        var res = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: true, preview.PreviewToken,
            airHeldBy: async ct => { await s.Svc.RemoveEntryAsync(_st.StationId, rows[11].Id, loaded: Live(s.Store, now), ct: ct); return null; });
        res.Applied.Should().BeFalse();
        res.Refusal.Should().Contain("a changé pendant le rechargement");
        s.Store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before);
    }

    [Fact]
    public async Task An_item_deleted_from_the_library_never_enters_and_the_deletion_handles_the_lines_added_to_a_loaded_hour()
    {
        await using var s = await LoadedAsync();
        var now = H.AddMinutes(1);
        var rows = _st.Rows(H);
        long gone = FreshMusic();
        await s.Svc.InsertEntryAsync(_st.StationId, H, rows.Count - 2, gone, loaded: Live(s.Store, now));
        using (var db = _st.Db())
        {
            db.MediaItems.Single(m => m.Id == gone).IsMissing = true;
            db.SaveChanges();
        }
        var preview = await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: false);
        preview.Added.Should().BeEmpty();
        preview.TooLate.Should().ContainSingle(t => t.Reason == LoadedHourReload.MissingReason);
        preview.ConfirmDetail.Should().Contain("N'entre pas (élément absent de la médiathèque)");
        (await s.Loader.ReloadLoadedHourAsync(_st.StationId, s.Store, H, () => now, confirmed: true, preview.PreviewToken)).Applied.Should().BeTrue();
        var row = _st.Rows(H).Single(r => r.MediaItemId == gone);
        row.State.Should().Be(3);
        row.Note.Should().StartWith(LoadedHourReload.MissingNote);
        s.Store.Playlist.Snapshot().Should().NotContain(e => e.MediaItemId == gone);

        // Suppression dans la mediatheque : la ligne ajoutee au log d'une heure chargee (etat 0) suit ; ce que la playlist joue deja ne bouge pas.
        long kept = FreshMusic();
        await s.Svc.InsertEntryAsync(_st.StationId, H, rows.Count - 2, kept, loaded: Live(s.Store, now));
        var loadedRows = _st.Rows(H).Where(r => r.State == 1).Select(r => (r.Id, r.MediaItemId)).ToList();
        var report = await s.Svc.ReplaceDeletedItemsAsync(_st.StationId, new Dictionary<long, int?> { [kept] = _st.MusicCategoryId, [loadedRows[5].MediaItemId!.Value] = _st.MusicCategoryId }, now);
        report.Problems.Should().BeEmpty();
        _st.Rows(H).Should().NotContain(r => r.MediaItemId == kept, "la ligne non chargée est remplacée ou retirée");
        _st.Rows(H).Where(r => r.State == 1).Select(r => (r.Id, r.MediaItemId)).Should().Equal(loadedRows, "les lignes chargées ne bougent pas");
    }

    // ------------------------------------------------------------------ C5 : ancre (pur)

    private static PlaylistEntry E(long id, int seconds, EntryStatus status = EntryStatus.Queued, string? screen = null) => new()
    {
        Id = id,
        Title = $"L{id}",
        FilePath = $"/x/{id}.wav",
        DurationMs = seconds * 1000,
        Cues = new CuePointsDto(0, seconds * 1000, null, null, null, null, null, 0),
        Status = status,
        Origin = EntryOrigin.Log,
        LogHourUtc = H,
        Screen = screen,
    };

    [Fact]
    public void The_anchor_keeps_lines_leaving_within_20_seconds_and_a_whole_screen_once_one_of_its_lines_is_frozen()
    {
        var playing = E(1, 60, EntryStatus.Playing);
        playing.StartedAtUtc = H; playing.AirAnchorUtc = H;
        var list = new List<PlaylistEntry> { playing, E(2, 30), E(3, 30), E(4, 30), E(5, 30) };
        var rows = new List<LogEntryRow>();
        // Le titre a l'antenne finit a H+60 s : la ligne 2 part a +60 s.
        LoadedHourReconciliation.FrozenIds(list, H, rows, H.AddSeconds(45)).Should().BeEquivalentTo(new long[] { 1, 2 }, "la ligne 2 part dans 15 s");
        LoadedHourReconciliation.FrozenIds(list, H, rows, H.AddSeconds(35)).Should().BeEquivalentTo(new long[] { 1 }, "la ligne 2 part dans 25 s");

        // Un ecran integre (lignes 3 et 4) dont la premiere ligne est prechargee : il reste entier.
        list[2].Status = EntryStatus.Loaded;
        rows.Add(new LogEntryRow { Id = 30, Position = 2, ScreenListId = 7, State = 1, PlaylistEntryId = 3 });
        rows.Add(new LogEntryRow { Id = 40, Position = 3, ScreenListId = 7, State = 1, PlaylistEntryId = 4 });
        LoadedHourReconciliation.FrozenIds(list, H, rows, H.AddSeconds(5)).Should().BeEquivalentTo(new long[] { 1, 2, 3, 4 }, "l'écran commencé ou préchargé ne se coupe pas");
    }

    [Fact]
    public void The_list_of_dropped_lines_has_no_bound()
    {
        var ids = Enumerable.Range(1, 2000).Select(i => 1_000_000_000L + i).ToList();
        var text = DroppedIds.Write(ids);
        text!.Length.Should().BeGreaterThan(2048);
        DroppedIds.Read(text).Should().BeEquivalentTo(ids);
    }
}
