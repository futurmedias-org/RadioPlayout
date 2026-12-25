using System.Collections;
using System.Globalization;
using System.Reflection;
using System.Text;
using System.Text.Json;
using System.Text.RegularExpressions;
using System.Windows.Input;
using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Input;
using Avalonia.Media;
using Avalonia.VisualTree;
using Radio.Client.Desktop.Tests;

namespace Radio.ReferenceUi;

/// <summary>
/// Le poste avec sa session de demonstration (<see cref="DemoPost"/>, celui des tests du client C#) : pour chaque ecran, l'image, la mise en page, et « nom.json »,
/// ce que les liaisons des vues peuvent lire des ViewModels a cet instant. radio-ui affiche ces memes donnees et doit rendre la meme image.
/// </summary>
internal static class Session
{
    public static void Capture(string folder, IReadOnlyList<string> screens, double width, double height)
    {
        Directory.CreateDirectory(folder);
        string settings = Path.Combine(Path.GetTempPath(), "reference-ui-settings-" + Environment.ProcessId);
        Environment.SetEnvironmentVariable("RADIO_SETTINGS_DIR", settings);
        var post = new DemoPost(width, height);
        foreach (string screen in screens)
        {
            post.Shell.Navigate(screen);
            for (int i = 0; i < 20; i++)
            {
                post.Tick(2);
                Thread.Sleep(20);
            }
            // Les vues sont reconstruites sur les donnees finales : une liste virtualisee garde sinon les traces de son remplissage.
            post.Window.DataContext = null;
            post.Tick(2);
            post.Window.DataContext = post.Root;
            post.Tick(2);
            Program.Settle(post.Window);
            Program.Write(post.Window, Path.Combine(folder, screen));
            File.WriteAllText(Path.Combine(folder, screen + ".json"), new ModelWriter(Names(), post.Window).Write(post.Root));
        }
        post.DisposeAsync().AsTask().Wait(TimeSpan.FromSeconds(5));
        try { Directory.Delete(settings, true); } catch (IOException) { }
    }

    /// <summary>Noms cites dans les liaisons des vues : le reste d'un ViewModel ne sert pas a l'affichage.</summary>
    private static HashSet<string> Names()
    {
        string root = Path.GetFullPath(Path.Combine(AppContext.BaseDirectory, Environment.GetEnvironmentVariable("RADIO_CLIENT_SOURCE") ?? "../../../../../../src/Client/Radio.Client.Desktop"));
        var names = new HashSet<string>(StringComparer.Ordinal) { "Page", "Path", "SortKey", "SortDescending", "IsAnalyzed" };
        foreach (string file in Directory.EnumerateFiles(root, "*.axaml", SearchOption.AllDirectories).Where(f => !f.Contains("/obj/") && !f.Contains("/bin/")))
            foreach (Match markup in Regex.Matches(File.ReadAllText(file), "\"\\{(Binding|CompiledBinding|ReflectionBinding)[^\"]*\"|\\bPath=\"[^\"]*\""))
                foreach (Match name in Regex.Matches(markup.Value, "[A-Za-z_][A-Za-z0-9_]*"))
                    names.Add(name.Value);
        return names;
    }
}

/// <summary>Ecrit un graphe de ViewModels : une liste d'objets, qui se citent par leur rang.</summary>
internal sealed class ModelWriter(HashSet<string> names, Visual window)
{
    private readonly Dictionary<object, int> _ranks = new(ReferenceEqualityComparer.Instance);
    private readonly List<object> _objects = new();
    private readonly ILookup<ICommand, (object? Parameter, bool Can)> _uses = window.GetVisualDescendants().OfType<ICommandSource>()
        .Where(s => s.Command is not null)
        .ToLookup(s => s.Command!, s => (s.CommandParameter, s.Command!.CanExecute(s.CommandParameter)));

    public string Write(object root)
    {
        using var stream = new MemoryStream();
        using (var json = new Utf8JsonWriter(stream, new JsonWriterOptions { Encoder = System.Text.Encodings.Web.JavaScriptEncoder.UnsafeRelaxedJsonEscaping }))
        {
            json.WriteStartArray();
            Rank(root);
            for (int i = 0; i < _objects.Count; i++) WriteObject(json, _objects[i]);
            json.WriteEndArray();
        }
        // Une ligne par objet : un fichier de texte se compare et se relit.
        return Encoding.UTF8.GetString(stream.ToArray()).Replace("},{\"type\"", "},\n{\"type\"");
    }

    private int Rank(object value)
    {
        if (_ranks.TryGetValue(value, out int rank)) return rank;
        _ranks[value] = _objects.Count;
        _objects.Add(value);
        return _objects.Count - 1;
    }

    private void WriteObject(Utf8JsonWriter json, object value)
    {
        json.WriteStartObject();
        var type = value.GetType();
        json.WriteString("type", type.Name);
        if (value is ICommand command)
        {
            json.WriteBoolean("can", Try(() => command.CanExecute(null)) is true);
            var uses = _uses[command].Where(u => u.Parameter is not null).DistinctBy(u => u.Parameter).ToList();
            if (uses.Count > 0)
            {
                json.WriteStartArray("with");
                foreach (var (parameter, can) in uses)
                {
                    json.WriteStartArray();
                    WriteValue(json, parameter);
                    json.WriteBooleanValue(can);
                    json.WriteEndArray();
                }
                json.WriteEndArray();
            }
            json.WriteEndObject();
            return;
        }
        var bases = new List<string>();
        for (var t = type.BaseType; t is not null && t != typeof(object); t = t.BaseType) bases.Add(t.Name);
        bases.AddRange(type.GetInterfaces().Where(i => i.Namespace?.StartsWith("Radio") == true).Select(i => i.Name));
        if (bases.Count > 0)
        {
            json.WriteStartArray("bases");
            foreach (string name in bases) json.WriteStringValue(name);
            json.WriteEndArray();
        }
        string text = value.ToString() ?? "";
        if (text != type.FullName) json.WriteString("text", text);
        json.WriteStartObject("members");
        foreach (var property in type.GetProperties(BindingFlags.Public | BindingFlags.Instance).Where(p => p.GetIndexParameters().Length == 0 && names.Contains(p.Name)).DistinctBy(p => p.Name))
        {
            object? member = Try(() => property.GetValue(value));
            json.WritePropertyName(property.Name);
            WriteValue(json, member);
        }
        json.WriteEndObject();
        json.WriteEndObject();
    }

    private static object? Try(Func<object?> read)
    {
        try { return read(); }
        catch (Exception) { return null; }
    }

    private void WriteValue(Utf8JsonWriter json, object? value)
    {
        switch (value)
        {
            case null: json.WriteNullValue(); break;
            case bool b: json.WriteBooleanValue(b); break;
            case string s: json.WriteStringValue(s); break;
            case int or long or short or byte or uint or ulong: json.WriteNumberValue(Convert.ToInt64(value, CultureInfo.InvariantCulture)); break;
            case double or float or decimal:
                double number = Convert.ToDouble(value, CultureInfo.InvariantCulture);
                // Un reel garde sa virgule : « 3 » serait relu comme un entier.
                if (double.IsFinite(number)) json.WriteRawValue(number == Math.Floor(number) && Math.Abs(number) < 1e15 ? number.ToString("0.0", CultureInfo.InvariantCulture) : number.ToString("R", CultureInfo.InvariantCulture));
                else Tagged(json, "number", number.ToString(CultureInfo.InvariantCulture));
                break;
            case Enum e: Tagged(json, "enum", e.ToString()); break;
            case DateTime d: Tagged(json, "date", d.ToString("s", CultureInfo.InvariantCulture)); break;
            case DateOnly d: Tagged(json, "date", d.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture)); break;
            case TimeSpan t: Tagged(json, "time", t.TotalSeconds.ToString("R", CultureInfo.InvariantCulture)); break;
            case byte[] bytes: Tagged(json, "bytes", Convert.ToHexString(bytes)); break;
            case IBrush or Geometry or Control: json.WriteNullValue(); break;
            case KeyValuePair<string, string> pair: json.WriteStringValue(pair.ToString()); break;
            case IEnumerable list:
                json.WriteStartArray();
                foreach (object? item in list) WriteValue(json, item);
                json.WriteEndArray();
                break;
            default:
                json.WriteStartObject();
                json.WriteNumber("ref", Rank(value));
                json.WriteEndObject();
                break;
        }
    }

    private static void Tagged(Utf8JsonWriter json, string tag, string value)
    {
        json.WriteStartObject();
        json.WriteString(tag, value);
        json.WriteEndObject();
    }
}
