using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Heure libre cote programmation (contrat 1.29) : marquer et demarquer une heure planifiee, refus (chargee, passee, pas generee),
/// heures fixes internes retirees au marquage et apres toute edition, conflit de duree ecrit comme une information (et de nouveau apres un recalcul),
/// « Régénérer l'heure » qui rend une heure ordinaire ; « Régénérer la suite » refusee sur une heure libre et sur l'heure qui la suit tant qu'elle joue.
/// </summary>
public sealed class FreeHourServiceTests : IDisposable
{
    private readonly FreeHourStation _st = new();
    private static readonly DateTime H = T0, Y = T0.AddHours(1);
    private static readonly TimeSpan RealShow = TimeSpan.FromSeconds(3555);

    public void Dispose() => _st.Dispose();

    private async Task<SchedulingService> PrepareAsync(int? extraHardAtMs = 38_000)
    {
        var svc = new SchedulingService(_st.Db);
        await svc.CreateDefaultProgrammingAsync(_st.StationId);
        await svc.GenerateAsync(_st.StationId, H, H.AddHours(3), new GenerationOptions(Seed: 3));
        await svc.ImportHourAsync(_st.StationId, H, _st.ShowHourXml(RealShow, extraHardAtMs));
        return svc;
    }

    [Fact]
    public async Task Marking_a_free_hour_removes_its_inner_fixed_times_and_its_overrun_becomes_an_information()
    {
        var svc = await PrepareAsync();
        var before = (await svc.GetHourAsync(_st.StationId, H))!;
        before.IsFree.Should().BeFalse();
        before.Entries.Count(e => e.Timing != 0).Should().Be(2, "le top et l'heure fixe interne importee");
        before.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.HourOverrun && c.Severity == ConflictSeverity.Warning, "63:20 : l'heure deborde");

        var free = await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2), "steven", "poste-1");
        free.IsFree.Should().BeTrue();
        free.Version.Should().Be(before.Version + 1);
        (free.EditedBy, free.EditedFrom).Should().Be(("steven", "poste-1"));
        free.IsManuallyEdited.Should().BeTrue();
        free.Entries[0].Timing.Should().Be((int)EntryTiming.Hard, "elle part a son top");
        free.Entries[0].FixedTimeUtc.Should().Be(H);
        free.Entries.Skip(1).Should().OnlyContain(e => e.Timing == 0 && e.FixedTimeUtc == null, "rien ne la coupe ensuite");
        free.PlannedMs.Should().Be((int)(FreeHourStation.ShowOffset + RealShow).TotalMilliseconds);
        var info = free.Conflicts.Single(c => c.Kind == ScheduleConflictKind.HourOverrun);
        info.Severity.Should().Be(ConflictSeverity.Info);
        info.Message.Should().Be("Heure libre : elle dure 63:20 et passera en entier. L'heure suivante reprendra à 13:03:20, sur ce qui est prévu à cet instant.");
        info.Advice.Should().Be(FreeHourRules.OverrunAdvice);
        free.Conflicts.Should().NotContain(c => c.Kind == ScheduleConflictKind.MarkerOverrun || c.Kind == ScheduleConflictKind.MarkerGap);

        // Deja libre : rien n'est ecrit.
        (await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2), "autre")).Version.Should().Be(free.Version);
        // Une edition plus tard (import d'un fichier avec une heure fixe interne) : l'heure reste libre, l'heure fixe interne est retiree de nouveau.
        var imported = await svc.ImportHourAsync(_st.StationId, H, _st.ShowHourXml(RealShow, 38_000));
        imported.IsFree.Should().BeTrue();
        imported.Entries.Skip(1).Should().OnlyContain(e => e.Timing == 0);
        imported.Conflicts.Single(c => c.Kind == ScheduleConflictKind.HourOverrun).Severity.Should().Be(ConflictSeverity.Info);
    }

    [Fact]
    public async Task Unmarking_gives_back_an_ordinary_hour_without_the_removed_times_and_regenerating_it_too()
    {
        var svc = await PrepareAsync();
        await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2));
        var ordinary = await svc.SetHourFreeAsync(_st.StationId, H, false, H.AddHours(-2), "steven");
        ordinary.IsFree.Should().BeFalse();
        ordinary.Entries.Skip(1).Should().OnlyContain(e => e.Timing == 0, "les heures fixes retirees ne reviennent pas");
        ordinary.Conflicts.Single(c => c.Kind == ScheduleConflictKind.HourOverrun).Severity.Should().Be(ConflictSeverity.Warning, "de nouveau une heure trop longue");

        await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2));
        await svc.RegenerateHourAsync(_st.StationId, H, seed: 4);
        var regenerated = (await svc.GetHourAsync(_st.StationId, H))!;
        regenerated.IsFree.Should().BeFalse("« Régénérer l'heure » recree l'heure : elle redevient ordinaire");
        regenerated.Entries.Should().NotContain(e => e.Title == FreeHourStation.ShowTitle);
    }

    [Fact]
    public async Task A_loaded_a_past_or_a_missing_hour_cannot_be_marked()
    {
        var svc = await PrepareAsync();
        var past = () => svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(1));
        (await past.Should().ThrowAsync<InvalidOperationException>()).WithMessage("L'heure de 12 h est passée*");
        var missing = () => svc.SetHourFreeAsync(_st.StationId, H.AddDays(3), true, H);
        await missing.Should().ThrowAsync<ArgumentException>();

        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        await new LogLoader(_st.Db, scheduling: svc).LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));
        var loaded = () => svc.SetHourFreeAsync(_st.StationId, H, true, H);
        (await loaded.Should().ThrowAsync<InvalidOperationException>()).WithMessage("L'heure de 12 h est déjà chargée dans la playlist d'antenne*");
        (await svc.GetHourAsync(_st.StationId, H))!.IsFree.Should().BeFalse();
    }

    [Fact]
    public async Task An_hour_whose_next_hour_is_already_loaded_cannot_be_marked()
    {
        // Relecture (remarque 7) : l'heure suivante chargee en avance n'a pas pu tenir compte de l'heure libre : refus, rien n'est ecrit.
        var svc = await PrepareAsync();
        using (var db = _st.Db()) await db.LogHours.Where(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == Y).ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 1));
        var act = () => svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2));
        (await act.Should().ThrowAsync<InvalidOperationException>()).WithMessage("L'heure qui suit celle de 12 h est déjà chargée dans la playlist d'antenne*");
        (await svc.GetHourAsync(_st.StationId, H))!.IsFree.Should().BeFalse();
    }

    [Fact]
    public async Task The_information_is_written_again_by_a_retime_of_the_main_hour()
    {
        var svc = await PrepareAsync();
        await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2));
        // Conflit perime en base (ecrit avant le marquage, ou par une image plus ancienne) : le recalcul de l'heure (ecran edite, ecran genere) le reecrit.
        using (var db = _st.Db())
        {
            var row = await db.LogHours.SingleAsync(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc == H);
            row.ConflictsJson = SchedulingMapping.ConflictsToJson(new[] { new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, ConflictSeverity.Warning, H, 4, "trop longue", "conseil") });
            await db.SaveChangesAsync();
        }
        (await svc.RetimeMainHoursAsync(_st.StationId, H, H.AddHours(1))).Should().Be(1);
        var hour = (await svc.GetHourAsync(_st.StationId, H))!;
        hour.Conflicts.Where(c => c.Kind == ScheduleConflictKind.HourOverrun).Should().ContainSingle().Which.Severity.Should().Be(ConflictSeverity.Info);
        hour.Conflicts.Single(c => c.Kind == ScheduleConflictKind.HourOverrun).Message.Should().StartWith("Heure libre : elle dure 63:20");
    }

    [Fact]
    public async Task An_older_sqlite_database_receives_the_column_and_its_hours_stay_ordinary()
    {
        var svc = await PrepareAsync();
        using (var db = _st.Db())
        {
            await db.Database.ExecuteSqlRawAsync("ALTER TABLE LogHours DROP COLUMN IsFree");
            await db.Invoking(d => d.LogHours.ToListAsync()).Should().ThrowAsync<Exception>();
        }
        using (var db = _st.Db()) await db.InitializeSchemaAsync();
        using (var db = _st.Db())
        {
            (await db.LogHours.Where(h => h.StationId == _st.StationId).Select(h => h.IsFree).ToListAsync()).Should().NotBeEmpty().And.OnlyContain(f => !f);
            await db.InitializeSchemaAsync(); // idempotent
        }
        (await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2))).IsFree.Should().BeTrue();
    }

    [Fact]
    public async Task Regenerating_the_rest_is_refused_on_a_free_hour_and_on_the_hour_after_it_while_it_is_on_air()
    {
        var svc = await PrepareAsync(extraHardAtMs: null);
        await svc.SetHourFreeAsync(_st.StationId, H, true, H.AddHours(-2));
        await using var writer = new DurableWriter(_st.Db);
        var store = new PlaylistStore(_st.StationId, _st.Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(_st.Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_st.StationId, store, H, TimeSpan.FromMinutes(5));

        var onFree = await loader.RegenerateLoadedHourAsync(_st.StationId, store, H, () => H.AddMinutes(2), confirmed: false);
        onFree.Refusal.Should().StartWith("l'heure de 12 h est une heure libre : elle passe en entier telle qu'elle est");

        FreeHourStation.ShowOnAir(store.Playlist, H, H + FreeHourStation.ShowOffset);
        await loader.LoadDueHoursAsync(_st.StationId, store, H.AddMinutes(45).AddSeconds(10), TimeSpan.FromMinutes(15));
        var before = store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).Select(e => e.Id).ToList();
        before.Should().NotBeEmpty();
        var next = await loader.RegenerateLoadedHourAsync(_st.StationId, store, Y, () => H.AddMinutes(50), confirmed: true);
        next.Applied.Should().BeFalse();
        next.Refusal.Should().StartWith("l'heure libre de 12 h est encore à l'antenne : l'heure de 13 h reprendra à sa fin");
        store.Playlist.Snapshot().Where(e => e.LogHourUtc == Y).Select(e => e.Id).Should().Equal(before, "rien n'a ete remplace");
    }
}
