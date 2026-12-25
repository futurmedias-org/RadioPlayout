using System.Diagnostics;
using System.Globalization;
using System.Text;
using System.Text.Encodings.Web;
using System.Text.Json;
using System.Text.Json.Serialization;

/// <summary>Écrit les fichiers de référence : chaque section appelle le vrai Radio.Client.Presentation et note ce qu'il rend, un cas par ligne.</summary>
internal static class Program
{
    private static readonly JsonSerializerOptions Web = new(JsonSerializerDefaults.Web) { DefaultIgnoreCondition = JsonIgnoreCondition.WhenWritingNull, Encoder = JavaScriptEncoder.UnsafeRelaxedJsonEscaping };

    private static int Main(string[] args)
    {
        CultureInfo.DefaultThreadCurrentCulture = CultureInfo.CurrentCulture = CultureInfo.GetCultureInfo("fr-FR");
        string dir = args.Length > 0 ? args[0] : "../../crates/radio-client-presentation/tests/golden";
        Directory.CreateDirectory(dir);
        var only = args.Skip(1).ToHashSet();
        foreach (var (name, run) in new (string, Func<IEnumerable<object>>)[]
        {
            ("clock_planner", ClockPlans.Run),
            ("clock_text", ClockTexts.Run),
        })
        {
            if (only.Count > 0 && !only.Contains(name)) continue;
            var sw = Stopwatch.StartNew();
            var text = new StringBuilder();
            foreach (var line in run()) text.Append(JsonSerializer.Serialize(line, Web)).Append('\n');
            File.WriteAllText(Path.Combine(dir, name + ".jsonl"), text.ToString());
            Console.WriteLine($"{name} : {sw.ElapsedMilliseconds} ms");
        }
        return 0;
    }
}
