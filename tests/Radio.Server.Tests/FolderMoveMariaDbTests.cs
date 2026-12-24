using System.Data.Common;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Diagnostics;
using Radio.Contracts;
using Radio.Server.Core.Administration;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Deplacer un dossier sur MariaDB : ce que SQLite ne montre pas, sa transaction immediate faisant deja passer les ecritures l'une
/// apres l'autre. Deux deplacements croises A→B et B→A, chacun retenu apres sa lecture des dossiers jusqu'a ce que l'autre ait lu aussi (1,5 s au plus) :
/// sans le verrou des dossiers de la station (MediaAdminService.LockFoldersAsync), les deux lisent l'etat d'avant et font une boucle de parents ; avec
/// lui, le second attend le premier, relit et est refuse. MariaDB jetable (MariaDbFixture) ; ignore sans elle.
/// </summary>
[Collection("mariadb")]
public sealed class FolderMoveMariaDbTests
{
    private readonly MariaDbFixture _fx;
    public FolderMoveMariaDbTests(MariaDbFixture fx) => _fx = fx;

    private DbContextOptions<RadioDbContext> Options()
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.MariaDb, _fx.ConnectionString!);
        return b.Options;
    }

    /// <summary>
    /// Les deux deplacements de la course, sans reprise automatique : sans le verrou, InnoDB peut detecter un interblocage d'intervalle sur l'index
    /// (station, chemin) et la reprise rejouerait un des deux deplacements, ce qui masquerait la course. Sans reprise, l'absence du verrou se voit
    /// toujours : boucle de parents, ou ecriture refusee au lieu du refus attendu.
    /// </summary>
    private DbContextOptions<RadioDbContext> RacingOptions(IInterceptor hook)
        => new DbContextOptionsBuilder<RadioDbContext>()
            .UseMySql(_fx.ConnectionString!, RadioDbOptions.MariaDbVersion, my => my.CommandTimeout(60))
            .AddInterceptors(hook).Options;

    [SkippableFact]
    public async Task Two_crossed_moves_wait_for_each_other_and_never_make_a_loop_on_mariadb()
    {
        Skip.IfNot(_fx.Available, _fx.Reason);
        int station, a, b;
        using (var db = new RadioDbContext(Options()))
        {
            await db.Database.MigrateAsync();
            var st = new Station { Code = "F" + Guid.NewGuid().ToString("N")[..8].ToUpperInvariant(), Name = "Ma radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            var fa = new VirtualFolder { StationId = st.Id, Name = "A", Path = "/A" };
            var fb = new VirtualFolder { StationId = st.Id, Name = "Z", Path = "/Z" };
            db.VirtualFolders.AddRange(fa, fb);
            await db.SaveChangesAsync();
            (station, a, b) = (st.Id, fa.Id, fb.Id);
        }
        var gate = new AfterFolderRead();
        var options = RacingOptions(gate);
        var admin = new MediaAdminService(() => new RadioDbContext(options));

        var ab = Task.Run(() => admin.MoveFolderAsync(station, a, b, confirmed: true));
        var ba = Task.Run(() => admin.MoveFolderAsync(station, b, a, confirmed: true));
        var outcomes = new List<string>();
        foreach (var t in new[] { ab, ba })
        {
            try { await t; outcomes.Add("ok"); }
            catch (Exception ex) { outcomes.Add("refus : " + ex.Message); }
        }

        outcomes.Count(o => o == "ok").Should().Be(1, "un seul des deux deplacements croises passe");
        outcomes.Should().ContainSingle(o => o.Contains("ne peut pas aller dans lui-même"));
        using var check = new RadioDbContext(Options());
        var folders = await check.VirtualFolders.AsNoTracking().Where(f => f.StationId == station).ToDictionaryAsync(f => f.Id);
        VirtualFolderMoveRules.IsInsideItself(a, folders[a].ParentId, id => folders.GetValueOrDefault(id)?.ParentId).Should().BeFalse("aucune boucle de parents");
        (folders[a].ParentId is null || folders[b].ParentId is null).Should().BeTrue("un des deux reste a la racine");
    }

    /// <summary>Retient chaque lecture de la liste des dossiers jusqu'a ce que deux soient faites (1,5 s au plus) : les deux deplacements lisent « en meme temps ».</summary>
    private sealed class AfterFolderRead : DbCommandInterceptor
    {
        private int _reads;
        private readonly TaskCompletionSource _both = new(TaskCreationOptions.RunContinuationsAsynchronously);

        public override async ValueTask<DbDataReader> ReaderExecutedAsync(DbCommand command, CommandExecutedEventData eventData, DbDataReader result, CancellationToken ct = default)
        {
            if (command.CommandText.TrimStart().StartsWith("SELECT", StringComparison.OrdinalIgnoreCase) && command.CommandText.Contains("FROM `VirtualFolders`", StringComparison.Ordinal))
            {
                if (Interlocked.Increment(ref _reads) >= 2) _both.TrySetResult();
                await Task.WhenAny(_both.Task, Task.Delay(1500, ct));
            }
            return result;
        }
    }
}
