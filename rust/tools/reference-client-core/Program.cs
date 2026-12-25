using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using Radio.Client.Core;

/// <summary>Écrit les fichiers de référence : chaque section appelle le vrai Radio.Client.Core et note ce qu'il envoie, écrit ou rend.</summary>
internal static class Program
{
    private static async Task<int> Main(string[] args)
    {
        CultureInfo.DefaultThreadCurrentCulture = CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("fr-FR");
        if (args is ["coffre", var verb, var file]) return Vault(verb, file);
        string dir = args.Length > 0 ? args[0] : "../../crates/radio-client-core/tests/golden";
        Directory.CreateDirectory(dir);
        var only = args.Skip(1).ToHashSet();
        foreach (var (name, run) in new (string, Func<Task<object>>)[]
        {
            ("requests", Requests.Run),
            ("settings", () => Task.FromResult(Files.Settings())),
            ("files", () => Task.FromResult(Files.Others())),
            ("pure", () => Task.FromResult(Pure.Run())),
        })
        {
            if (only.Count > 0 && !only.Contains(name)) continue;
            var sw = Stopwatch.StartNew();
            var options = new JsonSerializerOptions { WriteIndented = true, Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };
            File.WriteAllText(Path.Combine(dir, name + ".json"), JsonSerializer.Serialize(await run(), options) + "\n");
            Console.WriteLine($"{name} : {sw.ElapsedMilliseconds} ms");
        }
        return 0;
    }

    /// <summary>Croisement du coffre avec le crate : valeurs factices seulement.</summary>
    private static int Vault(string verb, string file)
    {
        var vault = new SessionVault(file);
        if (verb == "ecrire") return vault.Save(Files.Remembered()) ? 0 : 1;
        Console.WriteLine(JsonSerializer.Serialize(vault.Load(), new JsonSerializerOptions(JsonSerializerDefaults.Web)));
        return 0;
    }
}

/// <summary>Dossier de travail jetable d'une section.</summary>
internal sealed class Scratch : IDisposable
{
    public string Dir { get; } = Directory.CreateTempSubdirectory("reference-client-core").FullName;
    public string At(string name) => Path.Combine(Dir, name);
    public string Write(string name, string content)
    {
        File.WriteAllText(At(name), content);
        return At(name);
    }
    public void Dispose() => Directory.Delete(Dir, true);
}

internal static class Text
{
    public static string Hex(byte[] bytes) => Convert.ToHexString(bytes);
    public static byte[] Utf8(string s) => Encoding.UTF8.GetBytes(s);
}
