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
/// Log modifiable sur une heure chargee et « Recharger l'heure » (contrat 1.34, complement ADR-0011 du 2026-11-17), sur SQLite avec une
/// vraie playlist (sans moteur : voir <see cref="ReloadLoadedHourAirTests"/>). Le log d'une heure chargee se modifie par les routes du log seulement, la
/// playlist ne bouge pas ; « Recharger l'heure » la rapproche du log : lignes inchangees reutilisees, rien ne bouge avant ce qui joue ou est precharge,
/// ajouts a la main gardes, retraits a la main jamais remis, lignes trop tardives notees, coupure sans doublon, deux rechargements de suite = un seul.
/// Horloge par defaut : heure fixe :00, jingle, remplissage ; repere souple :20, jingle, remplissage ; repere souple :40, jingle, remplissage.
/// </summary>
public sealed class ReloadLoadedHourTests : IDisposable
{
    private readonly FreeHourStation _st = new();

    public void Dispose() => _st.Dispose();

    private sealed record Setup(SchedulingService Svc, DurableWriter Writer, PlaylistStore Store, LogLoader Loader) : IAsyncDisposable
    {
        public ValueTask DisposeAsync() => Writer.DisposeAsync();
    }

    /// <summary>Programmation par defaut sur trois heures, l'heure T0 chargee (et la suivante pour <paramref name="next"/>).</summary>
    private async Task<Setup> LoadedAsync(bool next = false, Func<RadioDbContext>? loaderDb = null)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 5));
        var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(loaderDb ?? _st.Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, T0, TimeSpan.FromMinutes(5));
        if (next) (await loader.LoadNextHourAsync(_st.StationId, store, T0.AddMinutes(50))).HourStartUtc.Should().Be(T0.AddHours(1));
        return new Setup(svc, writer, store, loader);
    }

    /// <summary>Les <paramref name="played"/> premieres lignes de l'heure T0 sont passees, la suivante joue depuis <paramref name="into"/> : « maintenant ».</summary>
    private (DateTime Now, PlaylistEntry Playing) Air(PlaylistStore store, int played, TimeSpan into)
    {
        PlaylistEntry? playing = null;
        DateTime now = default;
        store.Playlist.Mutate(list =>
        {
            var hour = list.Where(e => e.LogHourUtc == T0).ToList();
            for (int i = 0; i < played; i++)
            {
                hour[i].Status = EntryStatus.Played;
                hour[i].StartedAtUtc = hour[i].ScheduledAtUtc;
                hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength;
            }
            playing = hour[played];
            playing.Status = EntryStatus.Playing;
            playing.StartedAtUtc = playing.ScheduledAtUtc;
            playing.AirAnchorUtc = playing.ScheduledAtUtc;
            now = playing.ScheduledAtUtc!.Value + into;
        });
        _now = now;
        return (now, playing!);
    }

    /// <summary>Ce que la route du log donne : l'etat des lignes de la playlist de ce serveur.</summary>
    private SchedulingService.LoadedHourEdit Live(PlaylistStore store) => new(store.Playlist.Snapshot(), _now);

    /// <summary>« Maintenant » des editions : celui de la derniere mise a l'antenne (<see cref="Air"/>), le debut de l'heure sinon.</summary>
    private DateTime _now = T0;

    private static Task<LoadedHourReloadDto> Reload(Setup s, int station, DateTime now, bool confirmed, string? token = null, bool keepManual = true,
        Func<CancellationToken, Task<string?>>? airHeldBy = null, DateTime? hour = null)
        => s.Loader.ReloadLoadedHourAsync(station, s.Store, hour ?? T0, () => now, confirmed, token, keepManual, "steven", "poste 1", airHeldBy);

    private LogHourRow Hour(DateTime hour)
    {
        using var db = _st.Db();
        return db.LogHours.AsNoTracking().Single(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == hour);
    }

    private long MusicId(int k)
    {
        using var db = _st.Db();
        var used = db.LogEntries.AsNoTracking().Where(e => e.MediaItemId != null).Select(e => e.MediaItemId!.Value).ToHashSet();
        return db.MediaItems.AsNoTracking().Where(m => m.StationId == _st.StationId && m.Kind == ItemKind.Music).OrderBy(m => m.Id).Select(m => m.Id).AsEnumerable().Where(id => !used.Contains(id)).Skip(k).First();
    }

    private static List<long> HourIds(PlaylistStore store, DateTime hour) => store.Playlist.Snapshot().Where(e => e.LogHourUtc == hour && e.IsPending).Select(e => e.Id).ToList();

    [Fact]
    public async Task The_log_of_a_loaded_hour_is_edited_only_by_the_log_routes_and_the_playlist_does_not_move()
    {
        await using var s = await LoadedAsync();
        var loaded = Hour(T0);
        loaded.State.Should().Be(1);
        loaded.LoadedVersion.Should().Be(loaded.Version, "la playlist joue la version du log chargee");
        (await s.Svc.GetHourAsync(_st.StationId, T0))!.LoadedVersion.Should().Be(loaded.Version);
        var rows = _st.Rows(T0);
        var before = s.Store.Playlist.Snapshot().Select(e => (e.Id, e.Title, e.Timing, e.FixedTimeUtc)).ToList();

        // Sans les routes du log (agent, import, suppression dans la mediatheque) : refus, comme avant.
        await FluentActions.Awaiting(() => s.Svc.RemoveEntryAsync(_st.StationId, rows[5].Id)).Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà chargée*");

        var dto = await s.Svc.RemoveEntryAsync(_st.StationId, rows[5].Id, loaded: Live(s.Store));
        dto = await s.Svc.InsertEntryAsync(_st.StationId, T0, 8, MusicId(0), loaded: Live(s.Store));
        dto.State.Should().Be(1);
        dto.Version.Should().Be(loaded.Version + 2);
        dto.LoadedVersion.Should().Be(loaded.Version);
        LoadedHourReload.ChangedSinceLoad(dto).Should().BeTrue();
        dto.Conflicts.Count(c => c.Message == LoadedHourReload.EditedWhileLoaded).Should().Be(1, "une seule note, recalculee a chaque edition");
        dto.Entries.Single(e => e.Position == 8).State.Should().Be(0, "pas encore dans la playlist");
        s.Store.Playlist.Snapshot().Select(e => (e.Id, e.Title, e.Timing, e.FixedTimeUtc)).Should().Equal(before, "rien ne bouge a l'antenne sans « Recharger l'heure »");
        DroppedIds.Read(Hour(T0).DroppedEntryIds).Should().Equal(rows[5].PlaylistEntryId!.Value);
    }

    [Fact]
    public async Task A_line_already_aired_or_on_air_a_voice_or_a_free_hour_stays_read_only()
    {
        await using var s = await LoadedAsync();
        var (_, playing) = Air(s.Store, 2, TimeSpan.FromSeconds(30));
        var rows = _st.Rows(T0);
        await FluentActions.Awaiting(() => s.Svc.MoveEntryAsync(_st.StationId, rows[0].Id, 6, loaded: Live(s.Store))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*déjà passée*");
        await FluentActions.Awaiting(() => s.Svc.ReplaceEntryAsync(_st.StationId, rows.Single(r => r.PlaylistEntryId == playing.Id).Id, loaded: Live(s.Store)))
            .Should().ThrowAsync<InvalidOperationException>().WithMessage("*à l'antenne*");
        using (var db = _st.Db())
        {
            var r = db.LogEntries.Single(e => e.Id == rows[9].Id);
            r.State = 3;
            db.SaveChanges();
        }
        await FluentActions.Awaiting(() => s.Svc.RemoveEntryAsync(_st.StationId, rows[9].Id, loaded: Live(s.Store))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*sautée*");
        long voice;
        using (var db = _st.Db())
        {
            var vt = new MediaItem { StationId = _st.StationId, Kind = ItemKind.Voicetrack, FilePath = "sim:5000/vt", FilePathHash = RadioDbContext.HashPath("sim:5000/vt"), Title = "Voix", Artist = "Voice track", DurationMs = 5000, SearchText = "v" };
            db.MediaItems.Add(vt);
            db.SaveChanges();
            voice = vt.Id;
        }
        await FluentActions.Awaiting(() => s.Svc.InsertEntryAsync(_st.StationId, T0, 7, voice, loaded: Live(s.Store))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*voix*");
        Hour(T0).Version.Should().Be(Hour(T0).LoadedVersion!.Value, "aucun refus n'a ecrit");
    }

    [Fact]
    public async Task Reload_applies_the_log_reusing_unchanged_lines_and_a_second_reload_changes_nothing()
    {
        await using var s = await LoadedAsync();
        var (now, playing) = Air(s.Store, 2, TimeSpan.FromSeconds(30));
        var rows = _st.Rows(T0);
        var lineOf = rows.ToDictionary(r => r.Id, r => r.PlaylistEntryId!.Value);
        await s.Svc.RemoveEntryAsync(_st.StationId, rows[6].Id, loaded: Live(s.Store));
        long added = MusicId(0);
        await s.Svc.InsertEntryAsync(_st.StationId, T0, 9, added, loaded: Live(s.Store));
        await s.Svc.MoveEntryAsync(_st.StationId, rows[11].Id, 7, loaded: Live(s.Store));
        var playlistBefore = s.Store.Playlist.Snapshot().Select(e => e.Id).ToList();
        var logBefore = Hour(T0);

        var preview = await Reload(s, _st.StationId, now, confirmed: false);
        preview.Refusal.Should().BeNull();
        preview.Applied.Should().BeFalse();
        preview.Added.Should().ContainSingle(a => a.Title == _st.Rows(T0).Single(r => r.MediaItemId == added).Title);
        preview.Removed.Select(r => r.PlaylistEntryId).Should().Equal(lineOf[rows[6].Id]);
        preview.Moved.Select(m => m.PlaylistEntryId).Should().Contain(lineOf[rows[11].Id]);
        preview.Frozen.Should().Be(3, "deux lignes passees et celle a l'antenne (la suivante n'est ni prechargee ni imminente)");
        preview.ConfirmQuestion.Should().Be("Recharger l'heure 12:00 ?");
        preview.ConfirmDetail.Should().Contain("Entre").And.Contain("Sort").And.Contain("Change");
        preview.PreviewToken.Should().NotBeNullOrEmpty();
        s.Store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(playlistBefore, "l'apercu n'ecrit rien");
        Hour(T0).Version.Should().Be(logBefore.Version);

        var res = await Reload(s, _st.StationId, now, confirmed: true, preview.PreviewToken);
        res.Applied.Should().BeTrue(res.Refusal);
        res.Message.Should().Contain("rechargée");
        var after = Hour(T0);
        after.LoadedVersion.Should().Be(after.Version, "la playlist suit le log");
        after.DroppedEntryIds.Should().BeNull();
        var logRows = _st.Rows(T0);
        var addedRow = logRows.Single(r => r.MediaItemId == added);
        addedRow.State.Should().Be(1);
        addedRow.PlaylistEntryId.Should().Be(res.Added.Single().PlaylistEntryId);
        SchedulingMapping.ConflictsFromJson(after.ConflictsJson).Should().NotContain(c => c.Message == LoadedHourReload.EditedWhileLoaded)
            .And.Contain(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Message.StartsWith("Heure rechargée"));

        // La playlist suit l'ordre du log ; les lignes inchangees gardent leur identifiant ; la ligne retiree est sortie.
        var hourLines = s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0).ToList();
        hourLines.Select(e => e.Id).Should().Equal(logRows.Where(r => r.State == 1).Select(r => r.PlaylistEntryId!.Value), "l'ordre du log, lignes inchangees reutilisees");
        hourLines.Should().NotContain(e => e.Id == lineOf[rows[6].Id]);
        hourLines.Single(e => e.Id == playing.Id).Status.Should().Be(EntryStatus.Playing);

        // Recharger une seconde fois : rien a faire.
        var again = await Reload(s, _st.StationId, now, confirmed: false);
        again.Refusal.Should().StartWith("rien à recharger");
        s.Store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0).Select(e => e.Id).Should().Equal(hourLines.Select(e => e.Id));
    }

    [Fact]
    public async Task The_preview_says_when_the_reload_leaves_a_silence_before_a_soft_marker()
    {
        await using var s = await LoadedAsync();
        var (now, _) = Air(s.Store, 2, TimeSpan.FromSeconds(30));
        var rows = _st.Rows(T0);
        var soft = rows.First(r => r.Timing == (int)EntryTiming.Soft);
        var beforeSoft = rows.Last(r => r.Position < soft.Position && r.Kind == ItemKind.Music);
        await s.Svc.RemoveEntryAsync(_st.StationId, beforeSoft.Id, loaded: Live(s.Store));
        var preview = await Reload(s, _st.StationId, now, confirmed: false);
        preview.Warnings.Should().ContainSingle(w => w.StartsWith("Silence d'environ") && w.Contains("repère souple de 12:20:00"), $"{preview.Refusal} | {string.Join(" / ", preview.Warnings)} | {preview.ConfirmDetail}");
        preview.ConfirmDetail.Should().Contain("Silence d'environ");
    }

    [Fact]
    public async Task A_line_added_to_the_log_before_what_is_frozen_does_not_air_and_the_log_says_so()
    {
        await using var s = await LoadedAsync();
        var (now, _) = Air(s.Store, 3, TimeSpan.FromSeconds(30));
        long added = MusicId(1);
        await s.Svc.InsertEntryAsync(_st.StationId, T0, 1, added, loaded: Live(s.Store));
        var before = s.Store.Playlist.Snapshot().Select(e => e.Id).ToList();
        var preview = await Reload(s, _st.StationId, now, confirmed: false);
        preview.TooLate.Should().ContainSingle();
        preview.Added.Should().BeEmpty();
        preview.ConfirmDetail.Should().Contain("Ne passe pas");
        var res = await Reload(s, _st.StationId, now, confirmed: true, preview.PreviewToken);
        res.Applied.Should().BeTrue(res.Refusal);
        s.Store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before, "rien n'entre devant ce qui est deja parti");
        var row = _st.Rows(T0).Single(r => r.MediaItemId == added);
        row.State.Should().Be(3);
        row.Note.Should().StartWith(LoadedHourReload.TooLateNote);
        LoadedHourReload.ChangedSinceLoad((await s.Svc.GetHourAsync(_st.StationId, T0))!).Should().BeFalse();
    }

    [Fact]
    public async Task Lines_added_by_hand_stay_after_their_line_and_lines_removed_by_hand_never_come_back()
    {
        await using var s = await LoadedAsync();
        var (now, _) = Air(s.Store, 2, TimeSpan.FromSeconds(30));
        var rows = _st.Rows(T0);
        long p5 = rows[5].PlaylistEntryId!.Value, p8 = rows[8].PlaylistEntryId!.Value;
        int at = s.Store.Playlist.Snapshot().ToList().FindIndex(e => e.Id == p5) + 1;
        var manual = s.Store.Playlist.Insert(at, new PlaylistEntry
        {
            Title = "Annonce",
            Artist = "Animateur",
            FilePath = "sim:20000/annonce",
            DurationMs = 20000,
            Cues = new CuePointsDto(0, 20000, null, null, null, null, null, 0),
            Origin = EntryOrigin.Manual,
        });
        s.Store.Playlist.Remove(p8).Should().BeTrue();
        await s.Svc.MoveEntryAsync(_st.StationId, rows[5].Id, 12, loaded: Live(s.Store));

        var preview = await Reload(s, _st.StationId, now, confirmed: false);
        preview.Kept.Should().ContainSingle(k => k.PlaylistEntryId == manual.Id && k.Reason == LoadedHourReload.KeptManual);
        preview.Added.Should().BeEmpty("une ligne retiree a la main ne revient pas");
        var res = await Reload(s, _st.StationId, now, confirmed: true, preview.PreviewToken);
        res.Applied.Should().BeTrue(res.Refusal);
        var list = s.Store.Playlist.Snapshot().ToList();
        list.Should().NotContain(e => e.Id == p8);
        list.FindIndex(e => e.Id == manual.Id).Should().Be(list.FindIndex(e => e.Id == p5) + 1, "l'ajout a la main suit sa ligne");

        // Sans « garder les ajouts » : l'ajout a la main sort avec le reste.
        await s.Svc.MoveEntryAsync(_st.StationId, rows[5].Id, 6, loaded: Live(s.Store));
        var strict = await Reload(s, _st.StationId, now, confirmed: false, keepManual: false);
        strict.Removed.Should().Contain(r => r.PlaylistEntryId == manual.Id);
        (await Reload(s, _st.StationId, now, confirmed: true, strict.PreviewToken, keepManual: false)).Applied.Should().BeTrue();
        s.Store.Playlist.Snapshot().Should().NotContain(e => e.Id == manual.Id);
    }

    [Fact]
    public async Task A_stale_preview_a_studio_holding_the_air_or_a_free_hour_change_nothing()
    {
        await using var s = await LoadedAsync();
        var (now, _) = Air(s.Store, 2, TimeSpan.FromSeconds(30));
        var rows = _st.Rows(T0);
        await s.Svc.RemoveEntryAsync(_st.StationId, rows[7].Id, loaded: Live(s.Store));
        var preview = await Reload(s, _st.StationId, now, confirmed: false);
        await s.Svc.RemoveEntryAsync(_st.StationId, rows[9].Id, loaded: Live(s.Store));
        var before = s.Store.Playlist.Snapshot().Select(e => e.Id).ToList();
        (await Reload(s, _st.StationId, now, confirmed: true, preview.PreviewToken)).Refusal.Should().Be(LoadedHourReload.PreviewChanged);
        var fresh = await Reload(s, _st.StationId, now, confirmed: false);
        (await Reload(s, _st.StationId, now, confirmed: true, fresh.PreviewToken, airHeldBy: _ => Task.FromResult<string?>("Studio 1"))).Refusal.Should().Contain("Studio 1");
        s.Store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before);
        Hour(T0).LoadedVersion.Should().BeLessThan(Hour(T0).Version);

        // Une heure libre chargee : ni edition du log ni rechargement.
        using (var db = _st.Db())
        {
            db.LogHours.Single(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == T0).IsFree = true;
            db.SaveChanges();
        }
        await FluentActions.Awaiting(() => s.Svc.RemoveEntryAsync(_st.StationId, rows[10].Id, loaded: Live(s.Store))).Should().ThrowAsync<InvalidOperationException>().WithMessage("*heure libre*");
        (await Reload(s, _st.StationId, now, confirmed: false)).Refusal.Should().Contain("heure libre");
    }

    [Fact]
    public async Task A_cut_between_the_playlist_and_the_log_never_duplicates_a_line_the_next_reload_adopts_it()
    {
        // Coupure de la base apres le dernier controle (relecture de la version) : pendant l'ecriture du log.
        int? allowed = null;
        bool fail = false;
        Func<RadioDbContext> db = () => fail && (allowed = allowed - 1) < 0 ? throw new InvalidOperationException("base injoignable") : _st.Db();
        await using var s = await LoadedAsync(loaderDb: db);
        var (now, _) = Air(s.Store, 2, TimeSpan.FromSeconds(30));
        long added = MusicId(2);
        await s.Svc.InsertEntryAsync(_st.StationId, T0, 10, added, loaded: Live(s.Store));
        var preview = await Reload(s, _st.StationId, now, confirmed: false);
        // Coupure juste avant la playlist : la base tombe apres le dernier controle, pendant l'ecriture du log.
        var res = await Reload(s, _st.StationId, now, confirmed: true, preview.PreviewToken, airHeldBy: _ => { fail = true; allowed = 2; return Task.FromResult<string?>(null); });
        fail = false;
        res.Applied.Should().BeTrue(res.Refusal);
        res.Message.Should().Contain("n'a pas pu être enregistré");
        s.Store.Playlist.Snapshot().Count(e => e.MediaItemId == added).Should().Be(1);
        _st.Rows(T0).Single(r => r.MediaItemId == added).State.Should().Be(0, "le log n'a pas suivi");

        var again = await Reload(s, _st.StationId, now, confirmed: false);
        again.Refusal.Should().BeNull();
        again.Added.Should().BeEmpty("la ligne deja dans la playlist est adoptee, pas ajoutee une seconde fois");
        again.ConfirmDetail.Should().StartWith("Rien ne change");
        (await Reload(s, _st.StationId, now, confirmed: true, again.PreviewToken)).Applied.Should().BeTrue();
        s.Store.Playlist.Snapshot().Count(e => e.MediaItemId == added).Should().Be(1, "jamais de doublon");
        var row = _st.Rows(T0).Single(r => r.MediaItemId == added);
        row.State.Should().Be(1);
        row.PlaylistEntryId.Should().Be(s.Store.Playlist.Snapshot().Single(e => e.MediaItemId == added).Id);
        Hour(T0).LoadedVersion.Should().Be(Hour(T0).Version);
    }

    [Fact]
    public async Task An_hour_loaded_before_the_tracking_starts_tracking_at_its_first_edit_and_a_released_hour_forgets_it()
    {
        await using var s = await LoadedAsync(next: true);
        using (var db = _st.Db())
        {
            foreach (var h in db.LogHours.Where(h => h.StationId == _st.StationId && h.State == 1)) h.LoadedVersion = null;
            db.SaveChanges();
        }
        var rows = _st.Rows(T0.AddHours(1));
        int version = Hour(T0.AddHours(1)).Version;
        var dto = await s.Svc.RemoveEntryAsync(_st.StationId, rows[4].Id, loaded: Live(s.Store));
        dto.LoadedVersion.Should().Be(version, "la version jouee est celle d'avant la premiere edition");
        LoadedHourReload.ChangedSinceLoad(dto).Should().BeTrue();

        // L'heure suivante retiree de la playlist : rendue au chargement, plus rien a suivre.
        s.Store.Playlist.RemovePending(e => e.LogHourUtc == T0.AddHours(1));
        await s.Loader.ReleaseRemovedHoursAsync(_st.StationId, s.Store, new[] { T0.AddHours(1) }, T0.AddMinutes(50));
        var released = Hour(T0.AddHours(1));
        released.State.Should().Be(0);
        released.LoadedVersion.Should().BeNull();
        released.DroppedEntryIds.Should().BeNull();
    }
}
