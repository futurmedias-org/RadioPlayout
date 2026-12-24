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
/// Suppression d'une sequence sur MariaDB : ce que SQLite ne montre pas, puisqu'il fait passer toutes les ecritures
/// l'une apres l'autre. Le verrou de ligne de la sequence (SELECT … FOR UPDATE) fait attendre une ecriture qui la cite pendant sa suppression, et
/// l'inverse. Entrelacements forces. MariaDB jetable (MariaDbFixture : variable RADIO_TEST_MARIADB, Docker ou MariaDB portable,
/// RADIO_MARIADB_PORTABLE) ; ignores sans elle.
/// </summary>
[Collection("mariadb")]
public sealed class SequenceDeletionMariaDbTests
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private static readonly TimeSpan Held = TimeSpan.FromMilliseconds(600);
    private readonly MariaDbFixture _fx;
    public SequenceDeletionMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private DbContextOptions<RadioDbContext> Options(IInterceptor? hook = null)
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.MariaDb, _fx.ConnectionString!);
        if (hook is not null) b.AddInterceptors(hook);
        return b.Options;
    }

    private RadioDbContext Db() => new(Options());
    private SchedulingService Service(IInterceptor? hook = null) { var o = Options(hook); return new SchedulingService(() => new RadioDbContext(o)); }

    private sealed record Setup(int Station, int Clock, int Music);

    /// <summary>Une station neuve : une categorie musicale, une horloge STD ; sa sequence « COURSE ».</summary>
    private async Task<(Setup S, MusicTemplateDto Seq)> StationAsync()
    {
        int station, music;
        using (var db = Db())
        {
            await db.Database.MigrateAsync();
            var st = new Station { Code = "Q" + Guid.NewGuid().ToString("N")[..8].ToUpperInvariant(), Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            var cat = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
            db.Categories.Add(cat);
            await db.SaveChangesAsync();
            (station, music) = (st.Id, cat.Id);
        }
        var svc = Service();
        var clock = await svc.SaveClockAsync(new ClockDto(0, station, "STD", "Standard", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(music, null, null, null, null, null, null, null), null, null) }));
        var seq = await svc.SaveTemplateAsync(new MusicTemplateDto(0, station, "COURSE", "Course", null, new[] { new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(music, null, null, null, null, null, null, null)) }));
        return (new Setup(station, clock.Id, music), seq);
    }

    private static Task Write(SchedulingService svc, Setup s, string writer, int sequenceId) => writer switch
    {
        "grille" => svc.SetGridAsync(s.Station, new[] { new GridAssignmentDto(1, 2, s.Clock, GridRotation.Default, 0, sequenceId) }),
        "exception" => svc.AddExceptionAsync(s.Station, new GridExceptionDto(0, new DateOnly(2099, 12, 25), null, s.Clock, "Noël", 0, sequenceId)),
        _ => svc.SaveClockAsync(new ClockDto(0, s.Station, "CITE", "Cite la séquence", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Template, "Bloc", 0, 0, null, sequenceId, None, null, null) })),
    };

    private static string Table(string writer) => writer switch { "grille" => "`GridAssignments`", "exception" => "`GridExceptions`", _ => "`Clocks`" };

    private async Task AssertConsistentAsync(int sequenceId)
    {
        using var db = Db();
        if (await db.MusicTemplates.AnyAsync(t => t.Id == sequenceId)) return;
        (await db.GridAssignments.CountAsync(g => g.MusicTemplateId == sequenceId)).Should().Be(0, "aucune case ne cite une séquence supprimée");
        (await db.GridExceptions.CountAsync(g => g.MusicTemplateId == sequenceId)).Should().Be(0, "aucune exception ne cite une séquence supprimée");
        (await db.ClockSlots.CountAsync(c => c.MusicTemplateId == sequenceId)).Should().Be(0, "aucun créneau ne cite une séquence supprimée");
    }

    // ------------------------------------------------------------------ deux demandes, chacune sa transaction (deux postes)

    [SkippableTheory]
    [InlineData("grille")]
    [InlineData("exception")]
    [InlineData("horloge")]
    public async Task A_write_citing_the_sequence_during_its_deletion_waits_on_the_row_lock_and_is_then_refused(string writer)
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        var (s, seq) = await StationAsync();
        var plain = Service();
        Task? write = null;
        var hook = new Interleave(c => c.Contains("`GridExceptions`") && c.Contains("LOCK IN SHARE MODE"), async () =>
        {
            write = Task.Run(() => Write(plain, s, writer, seq.Id));
            await Task.Delay(Held);
            write.IsCompleted.Should().BeFalse($"l'écriture ({writer}) attend le verrou de la séquence que la suppression tient");
        });
        (await Service(hook).DeleteTemplateAsync(s.Station, seq.Id)).Should().BeTrue();
        hook.Fired.Should().BeTrue();
        var refused = await FluentActions.Awaiting(() => write!).Should().ThrowAsync<ArgumentException>();
        refused.Which.Message.Should().Contain(writer == "horloge" ? "n'existe pas (ou plus)" : $"Séquence musicale #{seq.Id} inconnue");
        await AssertConsistentAsync(seq.Id);
    }

    [SkippableTheory]
    [InlineData("grille", "case(s) de grille")]
    [InlineData("exception", "exception(s) de date")]
    [InlineData("horloge", "horloges CITE")]
    public async Task A_deletion_during_a_write_citing_the_sequence_waits_on_the_row_lock_and_is_then_refused(string writer, string reason)
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        var (s, seq) = await StationAsync();
        var plain = Service();
        Task<bool>? delete = null;
        var hook = new Interleave(c => c.Contains("INSERT INTO " + Table(writer)), async () =>
        {
            delete = Task.Run(() => plain.DeleteTemplateAsync(s.Station, seq.Id));
            await Task.Delay(Held);
            delete.IsCompleted.Should().BeFalse($"la suppression attend le verrou de la séquence que l'écriture ({writer}) tient");
        });
        await Write(Service(hook), s, writer, seq.Id);
        hook.Fired.Should().BeTrue();
        (await FluentActions.Awaiting(() => delete!).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain(reason);
        (await plain.GetTemplatesAsync(s.Station)).Should().Contain(t => t.Id == seq.Id);
    }

    [SkippableFact]
    public async Task Writes_and_deletions_racing_freely_on_mariadb_never_leave_a_reference_or_an_internal_error()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        var (s, first) = await StationAsync();
        var svc = Service();
        for (int i = 0; i < 25; i++)
        {
            var seq = i == 0 ? first : await svc.SaveTemplateAsync(first with { Id = 0, Code = $"R{i:00}", DeleteBlockers = null });
            var other = await svc.SaveTemplateAsync(first with { Id = 0, Code = $"O{i:00}", DeleteBlockers = null });
            var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            // Sequences croisees dans un ordre different : une ecriture n'en bloque jamais une autre pour toujours.
            var tasks = new[]
            {
                Task.Run(async () => { await gate.Task; await svc.SetGridAsync(s.Station, new[] { new GridAssignmentDto(2, 5, s.Clock, GridRotation.Default, 0, seq.Id), new GridAssignmentDto(2, 6, s.Clock, GridRotation.Default, 0, other.Id) }); }),
                Task.Run(async () => { await gate.Task; await svc.SaveClockAsync(new ClockDto(0, s.Station, $"X{i:00}", "X", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Template, "b", 0, 0, null, other.Id, None, null, null), new ClockSlotDto(0, 1, ClockSlotKind.Template, "a", 0, 0, null, seq.Id, None, null, null) })); }),
                Task.Run(async () => { await gate.Task; await svc.DeleteTemplateAsync(s.Station, seq.Id); }),
            };
            gate.SetResult();
            foreach (var t in tasks)
            {
                try { await t; }
                catch (Exception ex) when (ex is ArgumentException or InvalidOperationException) { } // refus metier, avec sa phrase
            }
            await AssertConsistentAsync(seq.Id);
            await svc.SetGridAsync(s.Station, new[] { new GridAssignmentDto(2, 5, s.Clock, GridRotation.Default, 0, null), new GridAssignmentDto(2, 6, s.Clock, GridRotation.Default, 0, null) });
        }
    }

    /// <summary>Retient une fois la commande qui repond a <c>when</c> le temps de <c>meanwhile</c>.</summary>
    private sealed class Interleave : DbCommandInterceptor
    {
        private readonly Func<string, bool> _when;
        private Func<Task>? _meanwhile;
        public Interleave(Func<string, bool> when, Func<Task> meanwhile) { _when = when; _meanwhile = meanwhile; }
        public bool Fired { get; private set; }

        public override async ValueTask<InterceptionResult<DbDataReader>> ReaderExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result, CancellationToken cancellationToken = default)
        {
            await HoldAsync(command);
            return result;
        }

        public override async ValueTask<InterceptionResult<int>> NonQueryExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
        {
            await HoldAsync(command);
            return result;
        }

        private async Task HoldAsync(DbCommand command)
        {
            if (_meanwhile is not { } run || !_when(command.CommandText)) return;
            _meanwhile = null;
            Fired = true;
            await run();
        }
    }
}
