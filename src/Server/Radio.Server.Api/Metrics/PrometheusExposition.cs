using System.Globalization;
using System.Text;

namespace Radio.Server.Api.Metrics;

/// <summary>
/// Exposition au format texte de Prometheus (version 0.0.4), ecrite a la main (ADR-0052) : les echantillons d'une famille sortent groupes, derriere
/// un seul # HELP et un seul # TYPE, quel que soit l'ordre d'ajout ; une serie deja vue (meme nom, memes etiquettes) est ignoree, une exposition
/// invalide ferait perdre tout le releve. Noms de metriques et d'etiquettes : des constantes du code, jamais des donnees.
/// </summary>
internal sealed class PrometheusExposition
{
    public const string ContentType = "text/plain; version=0.0.4; charset=utf-8";

    private sealed class Family(string name, string type, string help)
    {
        public string Name { get; } = name;
        public string Type { get; } = type;
        public string Help { get; } = help;
        public List<string> Samples { get; } = new();
        public HashSet<string> Seen { get; } = new(StringComparer.Ordinal);
    }

    private readonly List<Family> _families = new();
    private readonly Dictionary<string, Family> _byName = new(StringComparer.Ordinal);

    public void Gauge(string name, string help, double value, params (string Name, string Value)[] labels) => Add(name, "gauge", help, value, labels);

    public void Counter(string name, string help, double value, params (string Name, string Value)[] labels) => Add(name, "counter", help, value, labels);

    private void Add(string name, string type, string help, double value, (string Name, string Value)[] labels)
    {
        if (!_byName.TryGetValue(name, out var family))
        {
            family = new Family(name, type, help);
            _byName[name] = family;
            _families.Add(family);
        }
        string series = labels.Length == 0 ? "" : "{" + string.Join(",", labels.Select(l => $"{l.Name}=\"{EscapeLabelValue(l.Value)}\"")) + "}";
        if (family.Seen.Add(series)) family.Samples.Add($"{name}{series} {Format(value)}");
    }

    public string Render()
    {
        var sb = new StringBuilder(capacity: 8 * 1024);
        foreach (var f in _families)
        {
            sb.Append("# HELP ").Append(f.Name).Append(' ').Append(EscapeHelp(f.Help)).Append('\n');
            sb.Append("# TYPE ").Append(f.Name).Append(' ').Append(f.Type).Append('\n');
            foreach (var s in f.Samples) sb.Append(s).Append('\n');
        }
        return sb.ToString();
    }

    /// <summary>Valeur d'etiquette : seuls la barre oblique inverse, le guillemet et le saut de ligne s'echappent ; un retour chariot n'a pas d'echappement valide.</summary>
    internal static string EscapeLabelValue(string value) => (value ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"").Replace("\n", "\\n").Replace('\r', ' ');

    /// <summary>Texte de # HELP : la barre oblique inverse et le saut de ligne s'echappent, pas le guillemet.</summary>
    internal static string EscapeHelp(string help) => help.Replace("\\", "\\\\").Replace("\n", "\\n");

    internal static string Format(double value)
    {
        if (double.IsNaN(value)) return "NaN";
        if (double.IsPositiveInfinity(value)) return "+Inf";
        if (double.IsNegativeInfinity(value)) return "-Inf";
        return value.ToString("R", CultureInfo.InvariantCulture);
    }
}
