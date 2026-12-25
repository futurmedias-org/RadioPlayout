using System.Diagnostics;
using System.Globalization;
using System.Text;
using Microsoft.Extensions.Logging;

/// <summary>
/// Écrit les fichiers de référence : chaque section appelle le vrai Radio.Server.Encoders et note ce qu'il rend. Les ports ouverts pour l'occasion
/// deviennent « PORT » (et « PORT+1 »), le dossier de travail « RACINE » : les fichiers sont les mêmes d'une exécution à l'autre.
/// </summary>
internal static class Program
{
    public static string OutDir = "";

    private static async Task<int> Main(string[] args)
    {
        // Petits rôles tenus par ce même programme quand il se lance lui-même.
        if (args.Length > 0 && args[0] == "echo-args")
        {
            foreach (var a in args.Skip(1)) Console.Out.Write("[" + Lines.Esc(a) + "]");
            return 0;
        }
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        OutDir = args.Length > 0 ? args[0] : "../../crates/radio-server-encoders/tests/golden";
        Directory.CreateDirectory(OutDir);
        var only = args.Skip(1).ToHashSet();
        foreach (var (name, run) in new (string, Func<Task>)[]
        {
            ("text", TextSections.RunAsync),
            ("wire", WireSections.RunAsync),
            ("nowplaying", NowPlayingSections.RunAsync),
            ("airchecks", AircheckSections.RunAsync),
            ("processing", ProcessingSections.RunAsync),
        })
        {
            if (only.Count > 0 && !only.Contains(name)) continue;
            var sw = Stopwatch.StartNew();
            await run();
            Console.WriteLine($"{name} : {sw.ElapsedMilliseconds} ms");
        }
        return 0;
    }
}

/// <summary>Journal gardé en mémoire : « niveau texte ».</summary>
internal sealed class Journal : ILogger
{
    private readonly Action<string> _add;
    public Journal(Action<string> add) => _add = add;
    public IDisposable? BeginScope<TState>(TState state) where TState : notnull => null;
    public bool IsEnabled(LogLevel logLevel) => true;
    public void Log<TState>(LogLevel level, EventId id, TState state, Exception? ex, Func<TState, Exception?, string> formatter) => _add($"{level} {formatter(state, ex)}");
}

/// <summary>Un fichier de référence en texte : une valeur par ligne, « clé = valeur », échappée.</summary>
internal sealed class Lines : IDisposable
{
    private readonly StringBuilder _sb = new();
    private readonly string _file;
    public Lines(string file) => _file = file;

    public void Add(string key, string? value) => _sb.Append(Esc(key)).Append(" = ").Append(value is null ? "<null>" : Esc(value)).Append('\n');

    public static string Esc(string s)
    {
        var sb = new StringBuilder();
        foreach (char c in s)
            sb.Append(c switch { '\\' => "\\\\", '\n' => "\\n", '\r' => "\\r", '\t' => "\\t", < ' ' or '\u007f' => $"\\x{(int)c:x2}", _ => c.ToString() });
        return sb.ToString();
    }

    public void Dispose() => File.WriteAllText(Path.Combine(Program.OutDir, _file), _sb.ToString(), new UTF8Encoding(false));
}
