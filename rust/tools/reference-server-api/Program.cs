using System.Diagnostics;
using System.Globalization;
using System.Text;

/// <summary>
/// Le vrai Radio.Server.Api face au portage Rust :
/// <list type="bullet">
/// <item><c>golden [dossier]</c> : joue les scénarios de tests/scenarios contre le serveur C# et écrit ce qu'il répond dans tests/golden, avec les valeurs des
/// fonctions pures et une installation complète (base, secrets, certificats) que le serveur Rust doit reprendre.</item>
/// <item><c>verify &lt;dossier&gt;</c> : l'inverse ; le serveur C# reprend une installation écrite par le serveur Rust.</item>
/// <item><c>client &lt;adresse&gt; …</c> : le vrai client C# contre un serveur Rust qui tourne.</item>
/// <item><c>serve &lt;réglages&gt;</c> : le serveur C# des pages de l'administration (voir PageServer.cs et tests/admin_pages.rs).</item>
/// </list>
/// </summary>
internal static class Program
{
    public static string Tests = "../../crates/radio-server-api/tests";
    public static string OutDir => Path.Combine(Tests, "golden");

    private static async Task<int> Main(string[] args)
    {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        switch (args.FirstOrDefault())
        {
            case "verify": return await Installation.VerifyAsync(args[1]);
            case "client": return await ClientRun.RunAsync(args[1..]);
            case "serve": return await PageServer.RunAsync(args[1]);
            case "golden": break;
            default: Console.Error.WriteLine("golden [dossier des tests] | verify <dossier> | client <adresse>… | serve <réglages>"); return 2;
        }
        if (args.Length > 1) Tests = args[1];
        Directory.CreateDirectory(OutDir);
        var only = args.Skip(2).ToHashSet();
        async Task Run(string name, Func<Task> run)
        {
            if (only.Count > 0 && !only.Contains(name)) return;
            var sw = Stopwatch.StartNew();
            await run();
            Console.WriteLine($"{name} : {sw.ElapsedMilliseconds} ms");
        }
        foreach (string file in Directory.EnumerateFiles(Path.Combine(Tests, "scenarios"), "*.jsonl").Order(StringComparer.Ordinal))
        {
            string name = Path.GetFileNameWithoutExtension(file);
            await Run(name, async () =>
                await File.WriteAllTextAsync(Path.Combine(OutDir, name + ".txt"), await new Scenario().PlayAsync(file), new UTF8Encoding(false)));
        }
        await Run("units", () => { Units.Write(); return Task.CompletedTask; });
        await Run("routes", () => RouteTable.WriteAsync(Path.Combine(OutDir, "routes.txt")));
        await Run("installation", () => Installation.WriteAsync(Path.Combine(OutDir, "installation")));
        return 0;
    }
}

/// <summary>Un fichier de référence en texte : une valeur par ligne, « clé = valeur », échappée.</summary>
internal sealed class Lines : IDisposable
{
    private readonly StringBuilder _sb = new();
    private readonly string _file;
    public Lines(string file) => _file = file;

    public void Add(string key, object? value) => _sb.Append(Esc(key)).Append(" = ")
        .Append(value is null ? "<null>" : Esc(Convert.ToString(value, CultureInfo.InvariantCulture)!)).Append('\n');

    public static string Esc(string s)
    {
        var sb = new StringBuilder();
        foreach (char c in s)
            sb.Append(c switch { '\\' => "\\\\", '\n' => "\\n", '\r' => "\\r", '\t' => "\\t", < ' ' or '\u007f' => $"\\x{(int)c:x2}", _ => c.ToString() });
        return sb.ToString();
    }

    public void Dispose() => File.WriteAllText(Path.Combine(Program.OutDir, _file), _sb.ToString(), new UTF8Encoding(false));
}
