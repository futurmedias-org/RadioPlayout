using System.Diagnostics;
using System.Globalization;
using System.Text;

/// <summary>
/// Écrit les fichiers de référence : chaque section appelle le vrai Radio.Automation sur des entrées tirées au sort (<see cref="Rng"/>, le même tirage est refait en Rust)
/// et note ce qu'il rend, une valeur par ligne.
/// </summary>
internal static class Program
{
    private static void Main(string[] args)
    {
        // RADIO_REF_CULTURE=invariant : la culture du serveur, pour vérifier que rien ici n'en dépend.
        var culture = Environment.GetEnvironmentVariable("RADIO_REF_CULTURE") == "invariant" ? CultureInfo.InvariantCulture : CultureInfo.GetCultureInfo("fr-FR");
        CultureInfo.DefaultThreadCurrentCulture = CultureInfo.CurrentCulture = culture;
        string dir = args.Length > 0 ? args[0] : "../../crates/radio-automation/tests/golden";
        Directory.CreateDirectory(dir);
        var only = args.Skip(1).ToHashSet();
        foreach (var (name, run) in new (string, Action<Lines>)[]
        {
            ("json", JsonSections.Files),
            ("dto", JsonSections.Dto),
            ("mix", PureSections.Mix),
            ("airtime", PureSections.AirTimes),
            ("backtiming", PureSections.Backtimings),
            ("retention", PureSections.Retentions),
            ("editrules", PureSections.EditRules),
            ("playlist", PureSections.Playlists),
            ("voice", PureSections.Voice),
            ("schedule", ActionSections.Schedules),
            ("masks", ActionSections.Masks),
            ("actions", ActionSections.Texts),
            ("scheduler", ActionSections.Scheduler),
            ("framing", ConsoleSections.Framing),
            ("matcher", ConsoleSections.Matcher),
            ("learning", ConsoleSections.Learning),
            ("mapping", ConsoleSections.Mapping),
            ("engine", EngineSections.OnAir),
            ("restart", EngineSections.Restart),
        })
        {
            if (only.Count > 0 && !only.Contains(name)) continue;
            var sw = Stopwatch.StartNew();
            var lines = new Lines();
            run(lines);
            File.WriteAllText(Path.Combine(dir, name + ".txt"), lines.ToString());
            Console.WriteLine($"{name} : {lines.Count} lignes, {sw.ElapsedMilliseconds} ms");
        }
    }
}

/// <summary>Tirage xorshift64, refait à l'identique en Rust.</summary>
internal sealed class Rng(ulong seed)
{
    private ulong _s = seed;
    public ulong Next()
    {
        _s ^= _s << 13;
        _s ^= _s >> 7;
        _s ^= _s << 17;
        return _s;
    }
    public int Below(int n) => (int)((Next() >> 11) % (ulong)n);
    public bool One(int n) => Below(n) == 0;
    public int Range(int from, int to) => from + Below(to - from + 1);
    public T Pick<T>(params T[] values) => values[Below(values.Length)];
}

internal sealed class Lines
{
    private readonly StringBuilder _sb = new();
    public int Count { get; private set; }
    public void Add(FormattableString line) => Raw(line.ToString(CultureInfo.InvariantCulture));
    public void Raw(string line)
    {
        _sb.Append(line).Append('\n');
        Count++;
    }
    public override string ToString() => _sb.ToString();

    /// <summary>Un texte sur une ligne.</summary>
    public static string Esc(string? s) => s is null ? "-" : s.Replace("\\", "\\\\").Replace("\r", "\\r").Replace("\n", "\\n").Replace("\t", "\\t").Replace("\0", "\\0");
}
