using System.ComponentModel;
using System.Data.Common;
using System.Diagnostics;
using System.Globalization;
using System.Runtime.CompilerServices;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Diagnostics;
using Radio.Server.Data;

namespace Radio.Server.Tests;

/// <summary>
/// Base SQLite d'un test : fichier temporaire, une connexion par contexte avec les reglages de production (RadioDbOptions : journal WAL,
/// busy_timeout), schema deja cree. Remplace la connexion « :memory: » gardee ouverte et partagee par tous les contextes d'un test : une
/// SqliteConnection ne supporte pas deux fils a la fois, or l'API, l'ecrivain differe et l'automation y travaillaient en parallele
/// (« database is locked » a l'ouverture d'un contexte, HTTP 500 au hasard, « nested transactions »).
/// Vitesse : le schema est cree une fois par processus dans un fichier modele, copie pour chaque test (EnsureCreated des tests ne trouve
/// plus rien a faire) ; synchronous=OFF, aucune validation n'attend le disque.
/// Fichiers : un dossier par processus de test (radio-test-db/&lt;pid&gt; sous le dossier temporaire), fichiers nommes d'apres la classe
/// de test. Sous Windows, une base encore ouverte par un service en cours d'arret ne se supprime pas : le dossier est vide a la sortie
/// du processus, et ceux des processus termines au demarrage du suivant.
/// </summary>
internal sealed class TestDatabase : IDisposable
{
    private static readonly string ProcessDir = CreateProcessDir();
    private static readonly Lazy<string> Template = new(CreateTemplate);
    private readonly string _file;

    public TestDatabase([CallerFilePath] string caller = "")
    {
        _file = NewFile(Path.GetFileNameWithoutExtension(caller));
        File.Copy(Template.Value, _file);
        ConnectionString = ConnectionStringFor(_file);
        Options = OptionsFor(ConnectionString);
    }

    public string ConnectionString { get; }
    public DbContextOptions<RadioDbContext> Options { get; }

    public RadioDbContext Db() => new(Options);

    /// <summary>Ferme les connexions gardees par le pool (elles tiennent le fichier ouvert), puis supprime la base et son journal.</summary>
    public void Dispose()
    {
        SqliteConnection.ClearPool(new SqliteConnection(ConnectionString));
        foreach (string f in new[] { _file, _file + "-wal", _file + "-shm" })
        {
            try { File.Delete(f); } catch (IOException) { } catch (UnauthorizedAccessException) { }
        }
    }

    private static string CreateProcessDir()
    {
        string root = Path.Combine(Path.GetTempPath(), "radio-test-db");
        Directory.CreateDirectory(root);
        foreach (string dir in Directory.EnumerateDirectories(root))
        {
            if (int.TryParse(Path.GetFileName(dir), NumberStyles.None, CultureInfo.InvariantCulture, out int pid) && !IsRunning(pid)) TryDeleteDirectory(dir);
        }
        string mine = Path.Combine(root, Environment.ProcessId.ToString(CultureInfo.InvariantCulture));
        Directory.CreateDirectory(mine);
        AppDomain.CurrentDomain.ProcessExit += (_, _) =>
        {
            SqliteConnection.ClearAllPools();
            TryDeleteDirectory(mine);
        };
        return mine;
    }

    private static bool IsRunning(int pid)
    {
        try
        {
            using var process = Process.GetProcessById(pid);
            return !process.HasExited;
        }
        catch (ArgumentException) { return false; }
        catch (InvalidOperationException) { return false; }
        catch (Win32Exception) { return true; } // processus d'un autre compte : on n'y touche pas
    }

    private static void TryDeleteDirectory(string dir)
    {
        try { Directory.Delete(dir, recursive: true); } catch (IOException) { } catch (UnauthorizedAccessException) { }
    }

    private static string CreateTemplate()
    {
        string file = NewFile("modele");
        string cs = ConnectionStringFor(file);
        using (var db = new RadioDbContext(OptionsFor(cs))) db.Database.EnsureCreated();
        // Derniere connexion fermee : le journal WAL est reporte dans le fichier et supprime, le fichier seul suffit a la copie.
        SqliteConnection.ClearPool(new SqliteConnection(cs));
        return file;
    }

    private static string NewFile(string name) => Path.Combine(ProcessDir, $"{name}-{Guid.NewGuid():N}.db");

    private static string ConnectionStringFor(string file) => new SqliteConnectionStringBuilder { DataSource = file }.ToString();

    private static DbContextOptions<RadioDbContext> OptionsFor(string connectionString)
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.Sqlite, connectionString);
        b.AddInterceptors(NoSync.Instance);
        return b.Options;
    }

    /// <summary>synchronous=OFF a chaque ouverture : une base de test n'a pas a survivre a une coupure de courant.</summary>
    private sealed class NoSync : DbConnectionInterceptor
    {
        public static readonly NoSync Instance = new();

        public override void ConnectionOpened(DbConnection connection, ConnectionEndEventData eventData) => Run(connection);

        public override Task ConnectionOpenedAsync(DbConnection connection, ConnectionEndEventData eventData, CancellationToken cancellationToken = default)
        {
            Run(connection);
            return Task.CompletedTask;
        }

        private static void Run(DbConnection connection)
        {
            using var cmd = connection.CreateCommand();
            cmd.CommandText = "PRAGMA synchronous = OFF;";
            cmd.ExecuteNonQuery();
        }
    }
}
