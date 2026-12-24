using System.Globalization;
using System.Text;
using System.Text.RegularExpressions;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Analyseur strict du format texte de Prometheus (0.0.4), plus les regles de « promtool check metrics » qui comptent ici : les tests d'export
/// lisent la sortie reelle de /metrics avec lui, promtool n'etant pas toujours la. Toute entorse leve une <see cref="FormatException"/>.
/// </summary>
internal static class PrometheusText
{
    internal sealed record Sample(string Name, IReadOnlyDictionary<string, string> Labels, double Value);

    internal sealed class Family(string name)
    {
        public string Name { get; } = name;
        public string? Type { get; set; }
        public string? Help { get; set; }
        public List<Sample> Samples { get; } = new();
    }

    private static readonly Regex MetricName = new("^[a-zA-Z_:][a-zA-Z0-9_:]*$");
    private static readonly Regex LabelName = new("^[a-zA-Z_][a-zA-Z0-9_]*$");
    /// <summary>Unites que promtool refuse au profit de l'unite de base.</summary>
    private static readonly Regex NonBaseUnit = new("_(milliseconds|ms|microseconds|minutes|hours|days|weeks|kilobytes|megabytes|gigabytes|percent)(_|$)");

    public static IReadOnlyDictionary<string, Family> Parse(string text)
    {
        if (text.Length == 0) throw new FormatException("exposition vide");
        if (!text.EndsWith('\n')) throw new FormatException("la derniere ligne doit finir par un saut de ligne");
        if (text.Contains('\r')) throw new FormatException("retour chariot");
        var families = new Dictionary<string, Family>(StringComparer.Ordinal);
        var series = new HashSet<string>(StringComparer.Ordinal);
        Family? current = null;
        foreach (string line in text[..^1].Split('\n'))
        {
            if (line.Length == 0) throw new FormatException("ligne vide");
            if (line.StartsWith('#'))
            {
                var parts = line.Split(' ', 4);
                if (parts.Length < 4 || parts[0] != "#" || parts[1] is not ("HELP" or "TYPE")) throw new FormatException($"commentaire inattendu : {line}");
                string name = parts[2];
                if (!MetricName.IsMatch(name)) throw new FormatException($"nom invalide : {name}");
                if (current is null || current.Name != name)
                {
                    if (families.ContainsKey(name)) throw new FormatException($"famille {name} en deux morceaux");
                    current = families[name] = new Family(name);
                }
                if (current.Samples.Count > 0) throw new FormatException($"{parts[1]} de {name} apres ses echantillons");
                if (parts[1] == "HELP")
                {
                    if (current.Help is not null) throw new FormatException($"second HELP pour {name}");
                    CheckHelpEscapes(parts[3], name);
                    current.Help = parts[3];
                }
                else
                {
                    if (current.Type is not null) throw new FormatException($"second TYPE pour {name}");
                    if (parts[3] is not ("counter" or "gauge")) throw new FormatException($"type inattendu pour {name} : {parts[3]}");
                    current.Type = parts[3];
                }
                continue;
            }
            var sample = ParseSample(line);
            if (current is null || current.Name != sample.Name) throw new FormatException($"echantillon {sample.Name} sans HELP / TYPE juste avant");
            if (current.Help is null || current.Type is null) throw new FormatException($"{sample.Name} : HELP et TYPE doivent preceder les echantillons");
            string key = sample.Name + "{" + string.Join(",", sample.Labels.OrderBy(l => l.Key, StringComparer.Ordinal).Select(l => l.Key + "=" + l.Value)) + "}";
            if (!series.Add(key)) throw new FormatException($"serie en double : {key}");
            current.Samples.Add(sample);
        }
        foreach (var f in families.Values) Lint(f);
        return families;
    }

    private static void Lint(Family f)
    {
        if (f.Type is null || string.IsNullOrWhiteSpace(f.Help)) throw new FormatException($"{f.Name} : HELP et TYPE obligatoires");
        if (f.Samples.Count == 0) throw new FormatException($"{f.Name} : famille sans echantillon");
        bool total = f.Name.EndsWith("_total", StringComparison.Ordinal);
        if (f.Type == "counter" && !total) throw new FormatException($"{f.Name} : un compteur finit par _total");
        if (f.Type != "counter" && total) throw new FormatException($"{f.Name} : seul un compteur finit par _total");
        if (Regex.IsMatch(f.Name, "_(count|sum|bucket)$")) throw new FormatException($"{f.Name} : suffixe reserve aux histogrammes");
        if (NonBaseUnit.IsMatch(f.Name)) throw new FormatException($"{f.Name} : unite de base attendue (secondes, octets)");
        if (f.Samples.Any(s => s.Labels.ContainsKey("le") || s.Labels.ContainsKey("quantile"))) throw new FormatException($"{f.Name} : etiquette reservee");
    }

    private static void CheckHelpEscapes(string help, string name)
    {
        for (int i = 0; i < help.Length; i++)
        {
            if (help[i] != '\\') continue;
            if (i + 1 >= help.Length || help[i + 1] is not ('\\' or 'n')) throw new FormatException($"echappement invalide dans le HELP de {name}");
            i++;
        }
    }

    private static Sample ParseSample(string line)
    {
        int i = 0;
        while (i < line.Length && line[i] != '{' && line[i] != ' ') i++;
        string name = line[..i];
        if (!MetricName.IsMatch(name)) throw new FormatException($"nom invalide : {line}");
        var labels = new Dictionary<string, string>(StringComparer.Ordinal);
        if (i < line.Length && line[i] == '{')
        {
            i++;
            while (true)
            {
                if (i >= line.Length) throw new FormatException($"accolade non fermee : {line}");
                if (line[i] == '}') { i++; break; }
                int eq = line.IndexOf('=', i);
                if (eq < 0) throw new FormatException($"etiquette sans valeur : {line}");
                string label = line[i..eq];
                if (!LabelName.IsMatch(label)) throw new FormatException($"nom d'etiquette invalide « {label} » : {line}");
                if (eq + 1 >= line.Length || line[eq + 1] != '"') throw new FormatException($"valeur d'etiquette sans guillemet : {line}");
                i = eq + 2;
                var value = new StringBuilder();
                while (true)
                {
                    if (i >= line.Length) throw new FormatException($"guillemet non ferme : {line}");
                    char c = line[i++];
                    if (c == '"') break;
                    if (c != '\\') { value.Append(c); continue; }
                    if (i >= line.Length) throw new FormatException($"echappement coupe : {line}");
                    value.Append(line[i++] switch { '\\' => '\\', '"' => '"', 'n' => '\n', _ => throw new FormatException($"echappement invalide : {line}") });
                }
                if (!labels.TryAdd(label, value.ToString())) throw new FormatException($"etiquette en double : {line}");
                if (i < line.Length && line[i] == ',') i++;
                else if (i >= line.Length || line[i] != '}') throw new FormatException($"separateur d'etiquettes attendu : {line}");
            }
        }
        if (i >= line.Length || line[i] != ' ') throw new FormatException($"espace attendue avant la valeur : {line}");
        string raw = line[(i + 1)..];
        double parsed = raw switch
        {
            "NaN" => double.NaN,
            "+Inf" => double.PositiveInfinity,
            "-Inf" => double.NegativeInfinity,
            _ => double.TryParse(raw, NumberStyles.Float, CultureInfo.InvariantCulture, out double v) ? v : throw new FormatException($"valeur illisible : {line}"),
        };
        return new Sample(name, labels, parsed);
    }

    /// <summary>La valeur d'une serie, par ses etiquettes ; null si elle n'existe pas.</summary>
    public static double? Value(this IReadOnlyDictionary<string, Family> families, string name, params (string Label, string Value)[] labels)
    {
        if (!families.TryGetValue(name, out var f)) return null;
        var s = f.Samples.FirstOrDefault(x => labels.All(l => x.Labels.TryGetValue(l.Label, out string? v) && v == l.Value));
        return s?.Value;
    }
}
