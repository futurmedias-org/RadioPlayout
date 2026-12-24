using System.Collections.Concurrent;
using System.Data.Common;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Diagnostics;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Deuxieme relecture, sur le vrai moteur : un poste a jour enregistre une horloge (son lot efface les creneaux puis met a jour la
/// ligne de l'horloge) pendant qu'un poste ancien (contrat 1.29) la reecrit sous la garde « condition en base ». Les deux prennent la ligne de l'horloge d'abord
/// (<see cref="SchedulingService.SaveClockAsync"/>) : l'un attend l'autre, jamais d'interblocage, jamais de lot rejoue, et la condition du poste n'est
/// pas ecrasee. Avant, la garde prenait la ligne puis les creneaux, dans l'ordre inverse du lot du poste : MariaDB annulait le poste ancien (1213) et la
/// strategie de reprise le rejouait.
/// </summary>
[Collection("mariadb")]
public sealed class ClockLockMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public ClockLockMariaDbTests(MariaDbFixture fx) => _fx = fx;

    /// <summary>Note les commandes et leurs echecs ; fait attendre la premiere commande qui contient <see cref="PauseOn"/> ; previent quand une commande en contient <see cref="WatchOn"/>.</summary>
    private sealed class Spy : DbCommandInterceptor
    {
        public readonly ConcurrentQueue<string> Commands = new();
        public readonly ConcurrentQueue<string> Failures = new();
        public string? PauseOn;
        public TaskCompletionSource Reached { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public Task Gate = Task.CompletedTask;
        public string? WatchOn;
        public TaskCompletionSource Issued { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public TaskCompletionSource Done { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);

        private async Task BeforeAsync(DbCommand c)
        {
            Commands.Enqueue(c.CommandText);
            if (WatchOn is not null && c.CommandText.Contains(WatchOn)) Issued.TrySetResult();
            if (PauseOn is not null && c.CommandText.Contains(PauseOn)) { PauseOn = null; Reached.TrySetResult(); await Gate; }
        }

        private void After(DbCommand c) { if (WatchOn is not null && c.CommandText.Contains(WatchOn)) Done.TrySetResult(); }

        public override async ValueTask<InterceptionResult<DbDataReader>> ReaderExecutingAsync(DbCommand c, CommandEventData e, InterceptionResult<DbDataReader> r, CancellationToken ct = default) { await BeforeAsync(c); return r; }
        public override ValueTask<DbDataReader> ReaderExecutedAsync(DbCommand c, CommandExecutedEventData e, DbDataReader r, CancellationToken ct = default) { After(c); return ValueTask.FromResult(r); }
        public override async ValueTask<InterceptionResult<int>> NonQueryExecutingAsync(DbCommand c, CommandEventData e, InterceptionResult<int> r, CancellationToken ct = default) { await BeforeAsync(c); return r; }
        public override Task CommandFailedAsync(DbCommand c, CommandErrorEventData e, CancellationToken ct = default) { Failures.Enqueue(e.Exception.Message); return Task.CompletedTask; }
    }

    private RadioDbContext Db(Spy? spy = null)
    {
        var options = RadioDbOptions.Build(DbProvider.MariaDb, _fx.ConnectionString!);
        return spy is null ? new(options) : new(new DbContextOptionsBuilder<RadioDbContext>(options).AddInterceptors(spy).Options);
    }

    [SkippableFact]
    public async Task Two_postes_saving_the_same_clock_wait_for_each_other_without_deadlock_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        string code = "LK" + Guid.NewGuid().ToString("N")[..6];
        int stationId, music;
        long jingle;
        using (var db = Db())
        {
            var st = new Station { Code = code, Name = "Verrous", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            var mus = new Category { StationId = stationId, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
            db.Categories.Add(mus);
            string path = $"/lk/{stationId}/jingle.wav";
            var j = new MediaItem { StationId = stationId, Kind = ItemKind.Jingle, Title = "Jingle", Artist = "", FilePath = path, FilePathHash = RadioDbContext.HashPath(path), DurationMs = 8000, SearchText = "j" };
            db.MediaItems.Add(j);
            await db.SaveChangesAsync();
            (music, jingle) = (mus.Id, j.Id);
        }
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var marker = new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, none, null, null);
        var fill = new ClockSlotDto(0, 1, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(music, null, null, null, null, null, null, null), null, null);
        var condition = new ClockSlotDto(0, 2, ClockSlotKind.Condition, "Selon l'heure", 0, 0, null, null, none, null, null, 1, null, null, new[] { ClockConditions.Otherwise(ClockSlotKind.Item, jingle) });
        var plain = await new SchedulingService(() => Db()).SaveClockAsync(new ClockDto(0, stationId, "JOUR", "Journée", null, null, new[] { marker, fill }));

        // Le poste (contrat a jour, aucune garde) renomme JOUR et lui ajoute une condition ; il est arrete juste avant son lot d'ecriture.
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var posteSpy = new Spy { PauseOn = "DELETE FROM `ClockSlots`", Gate = release.Task };
        var poste = new SchedulingService(() => Db(posteSpy)).SaveClockAsync(new ClockDto(plain.Id, stationId, "JOUR", "Renommée", null, null, new[] { marker, fill, condition }), default, callerContract: ContractVersion.Full);
        await posteSpy.Reached.Task.WaitAsync(TimeSpan.FromSeconds(20));

        // Un poste ancien reecrit JOUR (par son code). Le premier repart des que l'ancien a la ligne de l'horloge, ou 500 ms apres
        // qu'il l'a demandee (il attend alors le poste) : c'est l'entrelacement qui produisait l'interblocage.
        var oldSpy = new Spy { WatchOn = "FOR UPDATE" };
        var old = new SchedulingService(() => Db(oldSpy)).SaveClockAsync(new ClockDto(0, stationId, "JOUR", "Réécrite", null, null, new[] { fill with { Position = 0 } }),
            default, callerContract: "1.29");
        await oldSpy.Issued.Task.WaitAsync(TimeSpan.FromSeconds(20));
        await Task.WhenAny(oldSpy.Done.Task, Task.Delay(500));
        release.SetResult();

        (await poste).Name.Should().Be("Renommée");
        (await old.Invoking(t => t).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Be(ClockConditions.TooOldPoste);
        oldSpy.Failures.Should().BeEmpty("aucun interblocage, aucune commande annulée");
        posteSpy.Failures.Should().BeEmpty();
        oldSpy.Commands.Count(c => c.Contains("FROM `Clocks`") && c.Contains("FOR UPDATE")).Should().Be(1, "la ligne de l'horloge n'est demandée qu'une fois : aucun lot rejoué");
        var kept = (await new SchedulingService(() => Db()).GetClocksAsync(stationId)).Single();
        (kept.Name, kept.Slots.Count, kept.Slots[2].Kind).Should().Be(("Renommée", 3, ClockSlotKind.Condition), "la condition du poste n'est pas écrasée");
        await new Radio.Server.Core.Administration.StationAdminService(() => Db()).DeleteAsync(code);
    }

    /// <summary>
    /// Troisieme relecture : la suppression d'une liste d'ecran efface des creneaux de toutes les horloges de la station puis met a jour leur ligne
    /// (liste ramenee a la principale). Un enregistrement d'horloge tient deja la ligne de son horloge avant son lot : la suppression prend
    /// desormais les lignes des horloges d'abord, elle attend l'enregistrement au lieu de s'interbloquer avec lui. Avant : interblocage, et
    /// l'enregistrement rejoue (ligne de l'horloge demandee deux fois).
    /// </summary>
    [SkippableFact]
    public async Task Saving_a_clock_and_deleting_a_screen_list_wait_for_each_other_without_deadlock_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        using (var db = Db()) await db.Database.MigrateAsync();
        string code = "LL" + Guid.NewGuid().ToString("N")[..6];
        int stationId, listId, music;
        using (var db = Db())
        {
            var st = new Station { Code = code, Name = "Verrous", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            stationId = st.Id;
            var mus = new Category { StationId = stationId, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
            var list = new LogList { StationId = stationId, Code = "ECR", Name = "Écran", TargetMs = 180_000 };
            db.Categories.Add(mus);
            db.LogLists.Add(list);
            await db.SaveChangesAsync();
            (music, listId) = (mus.Id, list.Id);
        }
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var marker = new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, none, null, null);
        var fill = new ClockSlotDto(0, 1, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(music, null, null, null, null, null, null, null), null, null);
        var svc = new SchedulingService(() => Db());
        var plain = await svc.SaveClockAsync(new ClockDto(0, stationId, "JOUR", "Journée", null, null, new[] { marker, fill }));
        await svc.SaveClockAsync(new ClockDto(0, stationId, "ECRAN", "Écran", null, null, new[] { fill with { Position = 0 } }, listId));

        // Un poste enregistre JOUR (creneaux dans l'autre ordre) ; il est arrete juste avant son lot, la ligne de JOUR deja prise.
        var release = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        var posteSpy = new Spy { PauseOn = "DELETE FROM `ClockSlots`", Gate = release.Task };
        var save = new SchedulingService(() => Db(posteSpy)).SaveClockAsync(plain with { Name = "Renommée", Slots = new[] { fill with { Position = 0 }, marker with { Position = 1 } } },
            default, callerContract: ContractVersion.Full);
        await posteSpy.Reached.Task.WaitAsync(TimeSpan.FromSeconds(20));

        // Pendant ce temps, la liste d'ecran est supprimee : elle attend la ligne de JOUR.
        var deleteSpy = new Spy();
        var delete = new SchedulingService(() => Db(deleteSpy)).DeleteListAsync(stationId, listId);
        (await Task.WhenAny(delete, Task.Delay(1500))).Should().NotBeSameAs(delete, "la suppression attend l'enregistrement en cours");
        release.SetResult();

        (await save).Name.Should().Be("Renommée");
        (await delete).Should().BeTrue();
        posteSpy.Failures.Should().BeEmpty("aucun interblocage, aucune commande annulée");
        deleteSpy.Failures.Should().BeEmpty();
        posteSpy.Commands.Count(c => c.Contains("FROM `Clocks`") && c.Contains("FOR UPDATE")).Should().Be(1, "l'enregistrement n'est pas rejoué");
        deleteSpy.Commands.Count(c => c.Contains("DELETE FROM `LogLists`")).Should().Be(1, "la suppression n'est pas rejouée");
        var clocks = await svc.GetClocksAsync(stationId);
        clocks.Select(c => (c.Code, c.Name, c.LogListId)).Should().BeEquivalentTo(new[] { ("JOUR", "Renommée", 0), ("ECRAN", "Écran", 0) });
        clocks.Single(c => c.Code == "JOUR").Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Fill, ClockSlotKind.Marker);
        await new Radio.Server.Core.Administration.StationAdminService(() => Db()).DeleteAsync(code);
    }
}
