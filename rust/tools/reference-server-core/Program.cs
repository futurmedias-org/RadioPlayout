using System.Diagnostics;
using System.Globalization;
using System.Text;

/// <summary>
/// Écrit les fichiers de référence : chaque section appelle le vrai Radio.Server.Core et note ce qu'il rend. Les ports ouverts pour l'occasion deviennent
/// « PORT », le dossier de travail « RACINE ».
/// </summary>
internal static class Program
{
    public static string OutDir = "";

    private static async Task<int> Main(string[] args)
    {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        OutDir = args.Length > 0 ? args[0] : "../../crates/radio-server-core/tests/golden";
        Directory.CreateDirectory(OutDir);
        var only = args.Skip(1).ToHashSet();
        foreach (var (name, run) in new (string, Func<Task>)[]
        {
            ("s3", S3Sections.RunAsync),
            ("texts", CoreSections.TextsAsync),
            ("alerts", CoreSections.AlertsAsync),
            ("secrets", CoreSections.SecretsAsync),
            ("reports", CoreSections.ReportsAsync),
            ("mairlist", CoreSections.MairListAsync),
            ("mairlist-source", CoreSections.MairListSourceAsync),
            ("mairlist-import", CoreSections.MairListImportAsync),
            ("scenario", CoreSections.ScenarioAsync),
            ("playout", CoreSections.PlayoutAsync),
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
