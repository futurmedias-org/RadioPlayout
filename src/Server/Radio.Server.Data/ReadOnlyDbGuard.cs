using System.Data.Common;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Diagnostics;

namespace Radio.Server.Data;

/// <summary>Une ecriture a ete tentee sur une connexion en lecture seule (<see cref="ReadOnlyCommandGuard"/>).</summary>
public sealed class ReadOnlyViolationException : InvalidOperationException
{
    public ReadOnlyViolationException(string what) : base("Base en lecture seule : ecriture refusee (" + what + ")") { }
}

/// <summary>
/// Garde des contextes du processus de secours (ADR-0051), qui ne doit jamais rien ecrire : ni verrou d'antenne, ni as-run, ni incident, ni version de
/// synchronisation, ni scan. Toute commande qui n'est pas une lecture est refusee avant d'atteindre la base (MariaDB comme SQLite), ce qui
/// comprend SaveChanges, ExecuteUpdate, ExecuteDelete, le SQL brut et les lectures qui posent des verrous (SELECT … FOR UPDATE).
/// <see cref="Observer"/> (tests) voit le texte de chaque commande.
/// </summary>
public sealed class ReadOnlyCommandGuard : DbCommandInterceptor
{
    public static readonly ReadOnlyCommandGuard Instance = new();

    /// <summary>Voit chaque commande avant son execution, permise ou non (tests).</summary>
    public Action<string>? Observer { get; init; }

    /// <summary>Vrai si le texte n'est fait que de lectures (SELECT, SHOW, PRAGMA de lecture de schema), sans verrou.</summary>
    public static bool IsReadOnly(string sql)
    {
        foreach (var raw in sql.Split(';', StringSplitOptions.RemoveEmptyEntries | StringSplitOptions.TrimEntries))
        {
            string statement = StripComments(raw);
            if (statement.Length == 0) continue;
            bool read = statement.StartsWith("SELECT", StringComparison.OrdinalIgnoreCase) || statement.StartsWith("SHOW", StringComparison.OrdinalIgnoreCase)
                || (statement.StartsWith("PRAGMA", StringComparison.OrdinalIgnoreCase) && !statement.Contains('='));
            if (!read) return false;
            if (statement.Contains("FOR UPDATE", StringComparison.OrdinalIgnoreCase) || statement.Contains("LOCK IN SHARE MODE", StringComparison.OrdinalIgnoreCase) || statement.Contains("INTO OUTFILE", StringComparison.OrdinalIgnoreCase))
                return false;
        }
        return true;
    }

    private static string StripComments(string s)
    {
        while (true)
        {
            s = s.TrimStart();
            if (s.StartsWith("--", StringComparison.Ordinal))
            {
                int end = s.IndexOf('\n');
                if (end < 0) return "";
                s = s[(end + 1)..];
            }
            else if (s.StartsWith("/*", StringComparison.Ordinal))
            {
                int end = s.IndexOf("*/", StringComparison.Ordinal);
                if (end < 0) return "";
                s = s[(end + 2)..];
            }
            else return s;
        }
    }

    private void Check(DbCommand command)
    {
        Observer?.Invoke(command.CommandText);
        if (!IsReadOnly(command.CommandText)) throw new ReadOnlyViolationException(command.CommandText.Length > 80 ? command.CommandText[..80] + "…" : command.CommandText);
    }

    public override InterceptionResult<DbDataReader> ReaderExecuting(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result)
    {
        Check(command);
        return result;
    }

    public override ValueTask<InterceptionResult<DbDataReader>> ReaderExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result, CancellationToken cancellationToken = default)
    {
        Check(command);
        return ValueTask.FromResult(result);
    }

    public override InterceptionResult<object> ScalarExecuting(DbCommand command, CommandEventData eventData, InterceptionResult<object> result)
    {
        Check(command);
        return result;
    }

    public override ValueTask<InterceptionResult<object>> ScalarExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<object> result, CancellationToken cancellationToken = default)
    {
        Check(command);
        return ValueTask.FromResult(result);
    }

    public override InterceptionResult<int> NonQueryExecuting(DbCommand command, CommandEventData eventData, InterceptionResult<int> result)
    {
        Check(command);
        return result;
    }

    public override ValueTask<InterceptionResult<int>> NonQueryExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
    {
        Check(command);
        return ValueTask.FromResult(result);
    }
}

/// <summary>SaveChanges refuse des le depart sur un contexte en lecture seule, y compris sans modification suivie (versions de synchronisation).</summary>
public sealed class ReadOnlySaveGuard : SaveChangesInterceptor
{
    public static readonly ReadOnlySaveGuard Instance = new();

    public override InterceptionResult<int> SavingChanges(DbContextEventData eventData, InterceptionResult<int> result)
        => throw new ReadOnlyViolationException("SaveChanges");

    public override ValueTask<InterceptionResult<int>> SavingChangesAsync(DbContextEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
        => throw new ReadOnlyViolationException("SaveChanges");
}

public static class RadioDbReadOnly
{
    /// <summary>Options en lecture seule a partir d'une chaine de connexion (processus de secours).</summary>
    public static DbContextOptions<RadioDbContext> Build(DbProvider provider, string connectionString, ReadOnlyCommandGuard? guard = null)
        => Guarded(RadioDbOptions.Build(provider, connectionString), guard);

    /// <summary>Memes options, avec les gardes de lecture seule.</summary>
    public static DbContextOptions<RadioDbContext> Guarded(DbContextOptions<RadioDbContext> options, ReadOnlyCommandGuard? guard = null)
        => (DbContextOptions<RadioDbContext>)new DbContextOptionsBuilder<RadioDbContext>(options)
            .AddInterceptors(guard ?? ReadOnlyCommandGuard.Instance, ReadOnlySaveGuard.Instance).Options;
}
