using System.Data.Common;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore.Diagnostics;

namespace Radio.Server.Data;

/// <summary>
/// Reglages de chaque connexion SQLite ouverte par EF (fournisseur sqlite, une connexion par contexte). L'API, l'ecrivain differe,
/// l'automation et les taches de fond ecrivent en meme temps, chacun sur sa connexion :
/// <list type="bullet">
/// <item>busy_timeout : une connexion qui trouve le verrou d'ecriture pris attend jusqu'a « Default Timeout » secondes de la chaine de
/// connexion (30 par defaut) au lieu d'echouer tout de suite en « database is locked » ;</item>
/// <item>journal WAL : les lectures ne bloquent plus l'ecriture ni l'inverse. Le mode est ecrit dans le fichier : une base existante passe
/// en WAL a la premiere ouverture, ensuite l'instruction ne fait plus rien. Sans effet sur une base en memoire ou sur un systeme de
/// fichiers sans memoire partagee (partage reseau), qui gardent leur journal.</item>
/// </list>
/// synchronous reste a FULL (defaut) : une ligne validee du journal d'antenne survit a une coupure de courant.
/// </summary>
public sealed class SqliteConnectionSetup : DbConnectionInterceptor
{
    public static readonly SqliteConnectionSetup Instance = new();

    private SqliteConnectionSetup() { }

    public override void ConnectionOpened(DbConnection connection, ConnectionEndEventData eventData)
    {
        using var cmd = Command(connection);
        cmd.ExecuteNonQuery();
    }

    public override async Task ConnectionOpenedAsync(DbConnection connection, ConnectionEndEventData eventData, CancellationToken cancellationToken = default)
    {
        await using var cmd = Command(connection);
        await cmd.ExecuteNonQueryAsync(cancellationToken);
    }

    private static DbCommand Command(DbConnection connection)
    {
        int timeoutMs = (connection is SqliteConnection sqlite ? sqlite.DefaultTimeout : 30) * 1000;
        var cmd = connection.CreateCommand();
        cmd.CommandText = $"PRAGMA busy_timeout = {timeoutMs}; PRAGMA journal_mode = WAL;";
        return cmd;
    }
}
