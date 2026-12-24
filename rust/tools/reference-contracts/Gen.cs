using System.Collections; using System.Globalization; using System.Reflection; using System.Text; using System.Text.Json; using System.Text.Json.Serialization; using Radio.Contracts;

/// Exemples JSON de reference : un fichier par type du contrat, plus les enumerations, les constantes et les nombres.
static partial class Gen
{
    static readonly JsonSerializerOptions Web = new(JsonSerializerDefaults.Web);
    static readonly JsonSerializerOptions Http = new Microsoft.AspNetCore.Http.Json.JsonOptions().SerializerOptions;
    static readonly JsonSerializerOptions Stored = new(JsonSerializerDefaults.Web) { Converters = { new JsonStringEnumConverter() } };
    static readonly JsonSerializerOptions Indented = new(JsonSerializerDefaults.Web) { WriteIndented = true };
    static readonly NullabilityInfoContext Nulls = new();

    static bool IsRecord(Type t) => t.IsClass && !t.IsAbstract && t.GetMethod("<Clone>$") is not null;
    static ConstructorInfo Ctor(Type t) => t.GetConstructors().Single(c => c.GetParameters() is var p && !(p.Length == 1 && p[0].ParameterType == t));

    enum Mode { Min, Full, Nulls, Mixed }

    sealed class Rnd(uint seed)
    {
        uint _s = seed;
        public int Next(int max) { _s = _s * 1664525u + 1013904223u; return (int)((_s >> 8) % (uint)max); }
    }

    static readonly string[] Texts = { "Titre d'été « où » & <b>", "C:\\sons\\a+b.wav", "ligne 1\nligne 2\t\"cité\"", "emoji 😀 et ` fin", "simple", "", "№ 7 — œuvre", "\u0001\u007f\u00a0" };
    static readonly double[] Doubles = { 0, -12, 3.5, -0.05, 0.1, 1e-7, 123456.789, 1e16, 1.5e20, -200, 1234.5678901234 };
    static readonly float[] Floats = { 0, -2, 3.1f, -0.75f, 1e-5f, 1e9f, 12.345f };

    static object? Make(Type t, bool nullable, Mode m, Rnd r, int depth)
    {
        if (Nullable.GetUnderlyingType(t) is { } u) { nullable = true; t = u; }
        if (nullable && (m == Mode.Min || m == Mode.Nulls || (m == Mode.Mixed && r.Next(3) == 0))) return null;
        if (m == Mode.Min)
        {
            if (t == typeof(string)) return "";
            if (t == typeof(byte[])) return Array.Empty<byte>();
            if (t.IsValueType) return Activator.CreateInstance(t);
        }
        if (t == typeof(string)) return Texts[r.Next(Texts.Length)];
        if (t == typeof(int)) return r.Next(4) == 0 ? -r.Next(5000) : r.Next(4_000_000);
        if (t == typeof(long)) return r.Next(5) == 0 ? 9_007_199_254_740_993L + r.Next(100) : (long)r.Next(4_000_000);
        if (t == typeof(bool)) return m == Mode.Full || r.Next(2) == 0;
        if (t == typeof(byte)) return (byte)r.Next(256);
        if (t == typeof(double)) return Doubles[r.Next(Doubles.Length)];
        if (t == typeof(float)) return Floats[r.Next(Floats.Length)];
        if (t == typeof(byte[])) return Enumerable.Range(0, 5 + r.Next(3)).Select(i => (byte)(255 - i * r.Next(40))).ToArray();
        if (t == typeof(Guid)) return new Guid(r.Next(1 << 24), (short)r.Next(30000), (short)r.Next(30000), new byte[] { 1, 2, 3, 4, 5, 6, (byte)r.Next(256), 8 });
        if (t == typeof(DateOnly)) return new DateOnly(2026, 1, 1).AddDays(r.Next(900));
        if (t == typeof(TimeSpan)) return TimeSpan.FromTicks((long)r.Next(1 << 24) * r.Next(1 << 20) * (r.Next(6) == 0 ? -1 : 1));
        if (t == typeof(DateTime))
        {
            var d = new DateTime(2026, 1, 1, 0, 0, 0, r.Next(4) == 0 ? DateTimeKind.Unspecified : DateTimeKind.Utc).AddSeconds(r.Next(40_000_000));
            return r.Next(3) switch { 0 => d, 1 => d.AddMilliseconds(r.Next(1000)), _ => d.AddTicks(r.Next(10_000_000)) };
        }
        if (t.IsEnum) { var v = Enum.GetValues(t); return v.GetValue(r.Next(v.Length)); }
        if (t == typeof(object)) return new { cle = "é", valeur = 1.5, liste = new[] { 1, 2 }, rien = (string?)null };
        if (t.FullName!.StartsWith("System.ValueTuple")) return t == typeof((string, string, int)) ? ("Artiste", "Titre", 3) : (object)("Artiste", 3);
        if (t.IsGenericType)
        {
            var a = t.GetGenericArguments();
            if (a.Length == 2)
            {
                var d = (IDictionary)Activator.CreateInstance(typeof(Dictionary<,>).MakeGenericType(a))!;
                if (m != Mode.Min) for (int i = 0; i < 3; i++) d[a[0].IsEnum ? Enum.GetValues(a[0]).GetValue(new[] { 3, 0, 11 }[i])! : new[] { "media", "Clé é", "Brush.Bg" }[i]] = Make(a[1], false, m, r, depth + 1);
                return d;
            }
            var l = (IList)Activator.CreateInstance(typeof(List<>).MakeGenericType(a))!;
            if (m != Mode.Min) for (int i = 0; i < (depth == 0 ? 2 : 1); i++) l.Add(Make(a[0], false, m, r, depth + 1));
            return l;
        }
        if (IsRecord(t)) return New(t, m, r, depth + 1);
        throw new NotSupportedException(t.ToString());
    }

    static object New(Type t, Mode m, Rnd r, int depth) => Ctor(t).Invoke(Ctor(t).GetParameters().Select(p =>
        m == Mode.Min && p.HasDefaultValue ? (p.DefaultValue is { } dv && p.ParameterType.IsEnum ? Enum.ToObject(p.ParameterType, dv) : p.DefaultValue)
        : Make(p.ParameterType, Nulls.Create(p).WriteState == NullabilityState.Nullable, m, r, depth)).ToArray());

    static void Main(string[] args)
    {
        string dir = args[0]; Directory.CreateDirectory(dir);
        var types = typeof(Perm).Assembly.GetTypes().Where(t => t.Namespace == "Radio.Contracts" && t.IsPublic).OrderBy(t => t.Name, StringComparer.Ordinal).ToList();
        void Write(string name, IEnumerable<string> lines) => File.WriteAllText(Path.Combine(dir, name), string.Join("\n", lines) + "\n");
        string J(object? o, JsonSerializerOptions? k = null) => JsonSerializer.Serialize(o, k ?? Web);

        var records = types.Where(IsRecord).ToList();
        int n = 0;
        foreach (var t in records)
        {
            var lines = new List<string>();
            uint seed = (uint)t.Name.Aggregate(7, (h, c) => unchecked(h * 31 + c));
            void Add(string label, Mode m, uint s) { var o = New(t, m, new Rnd(s), 0); lines.Add($"{label}\tweb\t{J(o)}"); if (label == "plein") { lines.Add($"{label}\thttp\t{J(o, Http)}"); lines.Add($"{label}\tnoms\t{J(o, Stored)}"); lines.Add($"{label}\tdefaut\t{JsonSerializer.Serialize(o)}"); } }
            Add("vide", Mode.Min, seed); Add("plein", Mode.Full, seed); Add("nuls", Mode.Nulls, seed);
            for (uint i = 1; i <= 3; i++) lines.Add($"mixte{i}\tweb\t{J(New(t, Mode.Mixed, new Rnd(seed + i * 97), 0))}");
            Write(t.Name + ".txt", lines); n++;
        }
        Write("_enumerations.txt", types.Where(t => t.IsEnum).SelectMany(t => Enum.GetValues(t).Cast<object>().Select(v => $"{t.Name}\t{v}\t{Convert.ToInt32(v)}\t{J(v)}\t{J(v, Stored)}")));
        // Constantes et listes publiques des classes statiques.
        Write("_constantes.txt", types.Where(t => !t.IsEnum).SelectMany(t => t.GetFields(BindingFlags.Public | BindingFlags.Static)
            .Where(f => f.IsLiteral || typeof(IEnumerable<string>).IsAssignableFrom(f.FieldType) || typeof(IEnumerable<int>).IsAssignableFrom(f.FieldType))
            .Select(f => $"{t.Name}.{f.Name}\t{J(f.GetValue(null), Http)}")));
        Write("_nombres.txt", Numbers().Select(d => $"{BitConverter.DoubleToInt64Bits(d)}\t{J(d)}\t{BitConverter.SingleToInt32Bits((float)d)}\t{(float.IsFinite((float)d) ? J((float)d) : "")}"));
        string Ranges(JsonSerializerOptions k) { var all = new List<string>(); int s0 = -1; for (int c = 0; c <= 0x10000; c++) { bool esc = c < 0x10000 && (c < 0xD800 || c >= 0xE000) && J(((char)c).ToString(), k).Contains("\\u"); if (esc && s0 < 0) s0 = c; if (!esc && s0 >= 0) { all.Add($"{s0:X4}-{c - 1:X4}"); s0 = -1; } } return string.Join(" ", all); }
        Write("_caracteres.txt", new[] { "web\t" + Ranges(Web), "http\t" + Ranges(Http), "exemple\t" + J("\b\t\n\f\r\"\\/\u001f\u2028é😀𝄞\U0010FFFF"), "exemple\t" + J("\b\t\n\f\r\"\\/\u001f\u2028é😀𝄞\U0010FFFF", Http) });
        var hour = (LogHourDto)New(typeof(LogHourDto), Mode.Full, new Rnd(5), 0);
        Write("_indente.txt", new[] { J(hour, Indented) });
        Write("_fonctions.txt", Functions());
        Console.WriteLine($"{n} records, {types.Count(t => t.IsEnum)} enums; non couverts: " + string.Join(", ", types.Where(t => !IsRecord(t) && !t.IsEnum && !(t.IsAbstract && t.IsSealed)).Select(t => t.Name)));
    }

    static IEnumerable<double> Numbers()
    {
        for (int e = -30; e <= 30; e++) foreach (double m in new[] { 1, 1.5, 9.999, 1.2345678901234567, -3.3 }) yield return double.Parse($"{m.ToString("R", CultureInfo.InvariantCulture)}E{e}", CultureInfo.InvariantCulture);
        yield return -0.0; yield return double.MaxValue; yield return double.Epsilon; yield return double.MinValue; yield return 0.1 + 0.2; yield return 1 / 3.0; yield return 5e-324;
        var r = new Rnd(42);
        for (int i = 0; i < 150; i++) { var d = BitConverter.Int64BitsToDouble(((long)r.Next(1 << 24) << 40) ^ ((long)r.Next(1 << 24) << 20) ^ r.Next(1 << 24)); if (double.IsFinite(d)) yield return d; }
        for (int i = 0; i < 150; i++) yield return r.Next(1 << 24) / 1000.0 - 5000;
    }
}
