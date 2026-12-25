using System.Globalization;
using System.Text.Json;
using System.Text.Json.Nodes;
using System.Text.RegularExpressions;
using Microsoft.EntityFrameworkCore;
using Radio.Server.Core.Migration;
using Radio.Server.Data;

/// <summary>
/// Imports complets de bases mAirList décrites par tests/migration/mairlist-import.json (lu aussi par le test Rust) : le rapport de chaque import, puis
/// le contenu de toutes les tables.
/// </summary>
internal static partial class CoreSections
{
    [GeneratedRegex(@"\d{4}-\d\d-\d\d[T ]\d\d:\d\d:\d\d(\.\d+)?Z?")]
    private static partial Regex Instants();

    /// <summary>L'instant de l'exécution, à une heure près, devient « &lt;maintenant&gt; » ; les autres dates restent.</summary>
    private static string CleanNow(string text) => Instants().Replace(text, m =>
        DateTime.TryParse(m.Value, CultureInfo.InvariantCulture, DateTimeStyles.AssumeUniversal | DateTimeStyles.AdjustToUniversal, out var at) && (at - DateTime.UtcNow).Duration() < TimeSpan.FromHours(1) ? "<maintenant>" : m.Value);

    private static List<T> Rows<T>(JsonNode data, string family)
    {
        var constructor = typeof(T).GetConstructors().OrderByDescending(c => c.GetParameters().Length).First();
        var parameters = constructor.GetParameters();
        return (data[family]?.AsArray() ?? new JsonArray()).Select(row => (T)constructor.Invoke(parameters.Select((p, i) => row![i].Deserialize(p.ParameterType)).ToArray())).ToList();
    }

    private static MairListSnapshot SnapshotOf(JsonNode d) => new()
    {
        Folders = Rows<MlFolder>(d, "folders"),
        Storages = Rows<MlStorage>(d, "storages"),
        Items = Rows<MlItem>(d, "items"),
        ItemFolders = Rows<MlItemFolder>(d, "itemFolders"),
        Cues = Rows<MlCue>(d, "cues"),
        Attributes = Rows<MlAttribute>(d, "attributes"),
        Restrictions = Rows<MlRestriction>(d, "restrictions"),
        Config = Rows<MlConfig>(d, "config"),
        FolderConfig = Rows<MlFolderConfig>(d, "folderConfig"),
        Subplaylists = Rows<MlSubplaylist>(d, "subplaylists"),
        Templates = Rows<MlTemplate>(d, "templates"),
        MusicTemplates = Rows<MlTemplate>(d, "musicTemplates"),
        TemplateAssignments = Rows<MlAssignment>(d, "templateAssignments"),
        MusicTemplateAssignments = Rows<MlAssignment>(d, "musicTemplateAssignments"),
        Campaigns = Rows<MlCampaign>(d, "campaigns"),
        CampaignEntries = Rows<MlCampaignEntry>(d, "campaignEntries"),
    };

    public static async Task MairListImportAsync()
    {
        using var lines = new Lines("mairlist-import.txt");
        string work = Directory.CreateTempSubdirectory("radio-ref-").FullName;
        try
        {
            var data = JsonNode.Parse(File.ReadAllText(Path.Combine(Program.OutDir, "../migration/mairlist-import.json")))!;
            var options = new DbContextOptionsBuilder<RadioDbContext>().UseSqlite($"Data Source={Path.Combine(work, "radio.db")}").Options;
            RadioDbContext Db() => new(options);
            using (var db = Db())
            {
                await db.Database.EnsureCreatedAsync();
                foreach (var code in data["stations"]!.AsArray())
                {
                    db.Stations.Add(new Station { Code = code!.GetValue<string>(), Name = code!.GetValue<string>(), TimeZone = "Europe/Paris" });
                    await db.SaveChangesAsync();
                }
            }
            int n = 0;
            foreach (var c in data["cases"]!.AsArray())
            {
                n++;
                var o = c!["options"]!;
                var source = data[c["data"]!.GetValue<string>()]!;
                bool Flag(string key, bool fallback) => o[key]?.GetValue<bool>() ?? fallback;
                var import = new MairListImportOptions(c["station"]!.GetValue<int>(), o["root"]!.GetValue<string>(), o["prefix"]?.GetValue<string>(), Flag("dryRun", false), Flag("importAsRun", true),
                    o["asRunFrom"]?.Deserialize<DateTime>(), Flag("checkFiles", true), o["mapping"] is { } m ? MairListMapping.Parse(m.GetValue<string>()) : null);
                lines.Add($"import {n}", await TryAsync(async () =>
                {
                    var r = await new MairListImporter(Db).ImportAsync(new InMemoryMairListSource(SnapshotOf(source), Rows<MlPlayLog>(source, "playLog")), import);
                    foreach (var k in r.Counts.OrderBy(k => k.Key, StringComparer.Ordinal)) lines.Add($"import {n} compte {k.Key}", k.Value.ToString());
                    foreach (var w in r.Warnings) lines.Add($"import {n} avertissement", w);
                    foreach (var l in r.Mapping) lines.Add($"import {n} correspondance", l);
                    return r.DryRun ? "simulation" : "fait";
                }));
            }
            await DumpAsync(Db, lines, CleanNow);
        }
        finally { Directory.Delete(work, true); }
    }
}
