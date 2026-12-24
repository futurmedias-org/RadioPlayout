using System.Diagnostics.CodeAnalysis;
using System.Globalization;
using System.Text;
using System.Text.Json;
using System.Text.Json.Serialization;
using System.Text.RegularExpressions;
using System.Xml.Linq;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Migration;

/// <summary>
/// Regle par nom : un dossier ou un stockage dont le nom contient l'un des motifs (separes par « | », compares sans accents ni casse)
/// recoit la famille <see cref="Kind"/>.
/// </summary>
public sealed record MairListNameRule(string Match, ItemKind Kind)
{
    public bool Matches(string name)
    {
        string n = " " + MairListMapping.Normalize(name) + " ";
        foreach (var part in Match.Split('|'))
        {
            string m = MairListMapping.Normalize(part);
            if (m.Length > 0 && n.Contains(m, StringComparison.Ordinal)) return true;
        }
        return false;
    }
}

/// <summary>Liste d'ecran imposee pour une sous-playlist mAirList : code de la liste et minute d'insertion (null = deduits du nom).</summary>
public sealed record MairListScreen(string? Code = null, int? Minute = null);

/// <summary>Famille retenue pour un dossier mAirList, et pourquoi (rapport de simulation, --print-mapping).</summary>
public sealed record MairListFolderDecision(MlFolder Folder, ItemKind Kind, string Reason, bool Explicit);

/// <summary>
/// Correspondance entre une base mAirList et le schema Radio (ADR-0032, complement du 2026-10-30) : familles des dossiers et des stockages,
/// dossiers de rotation prioritaires, listes d'ecran. Tout ce qui n'est pas impose ici est deduit par des regles sur les noms (dossiers
/// « Musique », « Habillage », « Pub »…, sous-playlists « Écran H15 »…). Se lit depuis un fichier JSON (commentaires admis) :
/// <c>migrate-mairlist … --mapping correspondance.json</c> ; <c>--print-mapping</c> ecrit la correspondance deduite d'une base, a relire
/// et corriger.
/// </summary>
public sealed class MairListMapping
{
    /// <summary>Prefixe par defaut du code des listes d'ecran : « Écran pub H15 » → ECRAN15.</summary>
    public const string DefaultScreenCodePrefix = "ECRAN";

    /// <summary>Familles imposees par dossier : cle = identifiant mAirList (folders.idx) ou nom du dossier ; vaut pour ses sous-dossiers.</summary>
    public Dictionary<string, ItemKind> Folders { get; set; } = new(StringComparer.OrdinalIgnoreCase);

    /// <summary>Famille par defaut des racines de scan : cle = identifiant (storages.idx) ou nom du stockage mAirList.</summary>
    public Dictionary<string, ItemKind> Storages { get; set; } = new(StringComparer.OrdinalIgnoreCase);

    /// <summary>Regles supplementaires sur le nom des dossiers racines (et des stockages), essayees avant les regles integrees.</summary>
    public List<MairListNameRule> RootRules { get; set; } = new();

    /// <summary>Regles supplementaires sur le nom des sous-dossiers (affinent la famille heritee), essayees avant les regles integrees.</summary>
    public List<MairListNameRule> SubfolderRules { get; set; } = new();

    /// <summary>Faux : seules les regles et familles de ce fichier s'appliquent (un dossier sans correspondance devient « Other »).</summary>
    public bool BuiltInRules { get; set; } = true;

    /// <summary>
    /// Dossiers de rotation (identifiant ou nom), du plus prioritaire au moins prioritaire : categorie principale d'un element range dans
    /// plusieurs dossiers. Vide : les dossiers tires par les modeles musicaux et les modeles d'heure, dans leur ordre d'apparition.
    /// </summary>
    public List<string> RotationFolders { get; set; } = new();

    /// <summary>Prefixe du code des listes d'ecran dont la minute se lit dans le nom de la sous-playlist (« H15 » → ECRAN15).</summary>
    public string ScreenCodePrefix { get; set; } = DefaultScreenCodePrefix;

    /// <summary>Listes d'ecran imposees : cle = identifiant (subplaylists.idx) ou nom de la sous-playlist.</summary>
    public Dictionary<string, MairListScreen> Screens { get; set; } = new(StringComparer.OrdinalIgnoreCase);

    // ------------------------------------------------------------------ regles integrees

    /// <summary>Regles integrees sur le nom des dossiers racines et des stockages, dans l'ordre (la premiere qui correspond l'emporte).</summary>
    public static readonly IReadOnlyList<MairListNameRule> BuiltInRootRules = new MairListNameRule[]
    {
        new("musique|music|titres|chansons|songs", ItemKind.Music),
        new("habillage|jingle|jing|imaging|identite", ItemKind.Jingle),
        new("pub|publicite|advert|spots|annonceurs|commercial", ItemKind.Ad),
        new("voice|voix", ItemKind.Voicetrack),
        new("info|news|journal|flash", ItemKind.News),
        new("tapis|bed", ItemKind.Bed),
        new("flux|stream|relais", ItemKind.Stream),
        new("script|commande|command", ItemKind.Command),
    };

    /// <summary>Regles integrees sur le nom des sous-dossiers : elles affinent la famille heritee de la racine.</summary>
    public static readonly IReadOnlyList<MairListNameRule> BuiltInSubfolderRules = new MairListNameRule[]
    {
        new("sweeper", ItemKind.Sweeper),
        new("top horaire|station id|stationid|identifiant", ItemKind.Id),
    };

    /// <summary>Dossiers « corbeille » : jamais retenus comme categorie principale s'il y a mieux.</summary>
    public static readonly IReadOnlyList<string> TrashMarkers = new[] { "corbeille", "trash", "poubelle" };

    public IEnumerable<MairListNameRule> EffectiveRootRules => BuiltInRules ? RootRules.Concat(BuiltInRootRules) : RootRules;
    public IEnumerable<MairListNameRule> EffectiveSubfolderRules => BuiltInRules ? SubfolderRules.Concat(BuiltInSubfolderRules) : SubfolderRules;

    // ------------------------------------------------------------------ lecture

    private static readonly JsonSerializerOptions JsonOptions = new()
    {
        PropertyNameCaseInsensitive = true,
        ReadCommentHandling = JsonCommentHandling.Skip,
        AllowTrailingCommas = true,
        UnmappedMemberHandling = JsonUnmappedMemberHandling.Disallow,
        Converters = { new JsonStringEnumConverter(allowIntegerValues: false) },
    };

    /// <summary>Lit un fichier de correspondance (JSON, commentaires admis) ; erreurs lisibles (ArgumentException).</summary>
    public static MairListMapping Load(string path)
    {
        if (!File.Exists(path)) throw new ArgumentException($"Fichier de correspondance introuvable : {path}");
        return Parse(File.ReadAllText(path), path);
    }

    public static MairListMapping Parse(string json, string? origin = null)
    {
        MairListMapping m;
        try { m = JsonSerializer.Deserialize<MairListMapping>(json, JsonOptions) ?? new MairListMapping(); }
        catch (JsonException ex)
        {
            throw new ArgumentException($"Correspondance mAirList {origin ?? ""} illisible : {ex.Message} (familles admises : {string.Join(", ", Enum.GetNames<ItemKind>())})".Replace("  ", " "), ex);
        }
        // Le desserialiseur cree des dictionnaires sensibles a la casse : cles remises insensibles (un doublon de casse est une erreur).
        m.Folders = CaseInsensitive(m.Folders, "folders");
        m.Storages = CaseInsensitive(m.Storages, "storages");
        m.Screens = CaseInsensitive(m.Screens, "screens");
        m.RootRules ??= new(); m.SubfolderRules ??= new(); m.RotationFolders ??= new();
        m.Validate();
        return m;
    }

    private static Dictionary<string, T> CaseInsensitive<T>(Dictionary<string, T>? source, string name)
    {
        var d = new Dictionary<string, T>(StringComparer.OrdinalIgnoreCase);
        foreach (var (k, v) in source ?? new Dictionary<string, T>())
            if (!d.TryAdd(k.Trim(), v)) throw new ArgumentException($"Correspondance mAirList : « {k} » apparait deux fois dans {name}");
        return d;
    }

    /// <summary>Verifie les valeurs (prefixe et codes de liste, minutes, regles non vides).</summary>
    public void Validate()
    {
        if (string.IsNullOrWhiteSpace(ScreenCodePrefix) || ScreenCodePrefix.Length > 28 || !Regex.IsMatch(ScreenCodePrefix, "^[A-Za-z0-9_]+$"))
            throw new ArgumentException($"screenCodePrefix « {ScreenCodePrefix} » : lettres, chiffres ou « _ », 28 caracteres au plus");
        foreach (var (key, s) in Screens)
        {
            if (s.Minute is { } mn && mn is < 0 or > 59) throw new ArgumentException($"screens « {key} » : minute {mn} hors de 0 a 59");
            if (s.Code is { } c && (c.Trim().Length is 0 or > 32 || c.Trim().Equals("MAIN", StringComparison.OrdinalIgnoreCase)))
                throw new ArgumentException($"screens « {key} » : code « {c} » invalide (1 a 32 caracteres, MAIN reserve)");
        }
        foreach (var r in RootRules.Concat(SubfolderRules))
            if (string.IsNullOrWhiteSpace(r.Match)) throw new ArgumentException("rootRules / subfolderRules : « match » vide");
    }

    // ------------------------------------------------------------------ resolution

    /// <summary>Nom compare : sans accents, minuscules, lettres et chiffres separes par une espace.</summary>
    internal static string Normalize(string s) => Regex.Replace(RadioDbContext.NormalizeSearchText(s), @"\s+", " ").Trim();

    private static bool TryKey<T>(Dictionary<string, T> map, long idx, string name, [MaybeNullWhen(false)] out T value)
        => map.TryGetValue(idx.ToString(CultureInfo.InvariantCulture), out value) || map.TryGetValue(name.Trim(), out value);

    /// <summary>Famille de chaque dossier : imposee, sinon regle de sous-dossier, sinon heritee du parent le plus proche, sinon regle de la racine.</summary>
    public IReadOnlyDictionary<long, MairListFolderDecision> ResolveFolders(IReadOnlyCollection<MlFolder> folders)
    {
        var byIdx = folders.GroupBy(f => f.Idx).ToDictionary(g => g.Key, g => g.First());
        var result = new Dictionary<long, MairListFolderDecision>();
        foreach (var f in folders)
        {
            if (result.ContainsKey(f.Idx)) continue;
            result[f.Idx] = Decide(f, byIdx);
        }
        return result;
    }

    private MairListFolderDecision Decide(MlFolder folder, Dictionary<long, MlFolder> byIdx)
    {
        var cur = folder;
        for (int depth = 0; depth < 32; depth++)
        {
            bool isRoot = cur.Parent is not { } p || !byIdx.ContainsKey(p);
            string via = depth == 0 ? "" : $", hérité de « {cur.Name.Trim()} »";
            if (TryKey(Folders, cur.Idx, cur.Name, out var k)) return new(folder, k, "imposé par la correspondance" + via, Explicit: true);
            if (!isRoot && EffectiveSubfolderRules.FirstOrDefault(r => r.Matches(cur.Name)) is { } sub) return new(folder, sub.Kind, $"règle « {sub.Match} »" + via, false);
            if (isRoot)
            {
                if (EffectiveRootRules.FirstOrDefault(r => r.Matches(cur.Name)) is { } root) return new(folder, root.Kind, $"règle « {root.Match} »" + via, false);
                return new(folder, ItemKind.Other, "aucune règle ne correspond" + via + " : à préciser (folders)", false);
            }
            cur = byIdx[cur.Parent!.Value];
        }
        return new(folder, ItemKind.Other, "arborescence trop profonde", false);
    }

    /// <summary>Famille par defaut de la racine de scan d'un stockage : imposee, sinon regle sur son nom, sinon « Other ».</summary>
    public ItemKind StorageKind(MlStorage s)
    {
        if (TryKey(Storages, s.Idx, s.Name, out var k)) return k;
        return EffectiveRootRules.FirstOrDefault(r => r.Matches(s.Name))?.Kind ?? ItemKind.Other;
    }

    /// <summary>Minute d'un ecran lue dans un nom : « Écran pub H15 », « PUB - H45 », « Écran de 14h30 » → 30, « Écran :45 ».</summary>
    public static int? MinuteFromName(string name)
    {
        var m = Regex.Match(name, @"(?:^|[^A-Za-z0-9])(?:\d{1,2})?H\s*(\d{1,2})(?![0-9])", RegexOptions.IgnoreCase);
        if (!m.Success) m = Regex.Match(name, @":(\d{2})(?![0-9])");
        return m.Success && int.TryParse(m.Groups[1].Value, NumberStyles.None, CultureInfo.InvariantCulture, out int mm) && mm is >= 0 and <= 59 ? mm : null;
    }

    /// <summary>Liste d'ecran d'une sous-playlist : code et minute imposes, sinon minute lue dans le nom (code = prefixe + minute), sinon code tire du nom.</summary>
    public (string Code, int? Minute, bool Explicit) ScreenFor(MlSubplaylist sp)
    {
        TryKey(Screens, sp.Idx, sp.Name, out var forced);
        int? minute = forced?.Minute ?? MinuteFromName(sp.Name);
        string code = forced?.Code is { Length: > 0 } c ? c.Trim().ToUpperInvariant()
            : minute is { } mn ? $"{ScreenCodePrefix.ToUpperInvariant()}{mn:00}"
            : MairListImporter.Slug(sp.Name, 12);
        return (code, minute, forced is not null);
    }

    /// <summary>
    /// Rang de rotation de chaque dossier (plus petit = prioritaire) : dossiers imposes (RotationFolders) d'abord, puis ceux que tirent les
    /// modeles musicaux et les modeles d'heure, dans leur ordre d'apparition. Un dossier absent n'a pas de rang.
    /// </summary>
    public Dictionary<long, int> RotationRanks(MairListSnapshot s)
    {
        var ranks = new Dictionary<long, int>();
        void Add(long idx) { if (!ranks.ContainsKey(idx)) ranks[idx] = ranks.Count; }
        foreach (var key in RotationFolders)
        {
            var f = s.Folders.FirstOrDefault(x => x.Idx.ToString(CultureInfo.InvariantCulture) == key.Trim())
                ?? s.Folders.FirstOrDefault(x => x.Name.Trim().Equals(key.Trim(), StringComparison.OrdinalIgnoreCase));
            if (f is not null) Add(f.Idx);
        }
        if (RotationFolders.Count > 0) return ranks;
        foreach (var mt in s.MusicTemplates.OrderBy(t => t.Idx))
            foreach (var idx in FolderRefs(mt.Xml, "BlockConfigItem")) Add(idx);
        foreach (var t in s.Templates.OrderBy(t => t.Idx))
            foreach (var idx in FolderRefs(t.Xml, "DBTemplateItem", "Random")) Add(idx);
        return ranks;
    }

    private static IEnumerable<long> FolderRefs(string xml, string element, string? cls = null)
    {
        XDocument doc;
        try { doc = XDocument.Parse(xml); } catch (Exception) { yield break; }
        foreach (var e in doc.Descendants(element))
        {
            if (cls is not null && (string?)e.Attribute("Class") != cls) continue;
            if (long.TryParse((string?)e.Attribute("Folder"), NumberStyles.Integer, CultureInfo.InvariantCulture, out long idx)) yield return idx;
        }
    }

    public static bool IsTrash(string folderName)
    {
        string n = Normalize(folderName);
        return TrashMarkers.Any(t => n.Contains(t, StringComparison.Ordinal));
    }

    /// <summary>
    /// Prefixe commun des stockages mAirList (defaultLocation) quand --prefix n'est pas donne : « Z:\musique\Pop » et « Z:\musique\Pubs »
    /// → « Z:\musique » ; un seul stockage → son dossier parent. Vide si les stockages n'ont rien en commun.
    /// </summary>
    public static string CommonStoragePrefix(IEnumerable<MlStorage> storages)
    {
        var paths = storages.Select(s => s.DefaultLocation.Replace('/', '\\').TrimEnd('\\')).Where(p => p.Length > 0).ToList();
        if (paths.Count == 0) return "";
        var parts = paths.Select(p => p.Split('\\')).ToList();
        int n = paths.Count == 1 ? parts[0].Length - 1 : parts.Min(p => p.Length);
        int common = 0;
        while (common < n && parts.All(p => p[common].Equals(parts[0][common], StringComparison.OrdinalIgnoreCase))) common++;
        if (paths.Count > 1 && common == parts.Min(p => p.Length)) common--; // un stockage contenu dans un autre : garder un dossier propre a chacun
        return common <= 0 ? "" : string.Join('\\', parts[0].Take(common));
    }

    // ------------------------------------------------------------------ ecriture (--print-mapping)

    /// <summary>
    /// Correspondance deduite d'une base, en JSON commente, prete a etre corrigee puis passee a --mapping : racines et dossiers dont la famille
    /// differe de celle du parent, stockages, listes d'ecran, dossiers de rotation. La relire telle quelle donne le meme resultat.
    /// </summary>
    public string Describe(MairListSnapshot s)
    {
        var decisions = ResolveFolders(s.Folders);
        var byIdx = s.Folders.GroupBy(f => f.Idx).ToDictionary(g => g.Key, g => g.First());
        string Path(MlFolder f)
        {
            var names = new List<string>();
            var cur = f;
            for (int g = 0; g < 32; g++) { names.Insert(0, cur.Name.Trim()); if (cur.Parent is not { } p || !byIdx.TryGetValue(p, out var parent)) break; cur = parent; }
            return string.Join(" / ", names);
        }
        static string Q(string v) => JsonSerializer.Serialize(v);
        static string Comment(string v) => v.Replace('\r', ' ').Replace('\n', ' ');

        var sb = new StringBuilder();
        sb.AppendLine("{");
        sb.AppendLine("  // Correspondance mAirList → Radio Playout déduite de la base source (radio-server migrate-mairlist --print-mapping).");
        sb.AppendLine("  // À relire, corriger, puis passer à « migrate-mairlist … --mapping <ce fichier> ». Documentation : docs/migration-mairlist.md.");
        sb.AppendLine($"  // Familles : {string.Join(", ", Enum.GetNames<ItemKind>().Where(n => n != nameof(ItemKind.Hook)))}.");
        sb.AppendLine($"  \"builtInRules\": {(BuiltInRules ? "true" : "false")},");

        // Dossiers : les racines, et les sous-dossiers dont la famille change par rapport au parent.
        var listed = s.Folders.OrderBy(f => Path(f), StringComparer.OrdinalIgnoreCase).Where(f =>
        {
            if (f.Parent is not { } p || !decisions.TryGetValue(p, out var parent)) return true;
            return decisions[f.Idx].Kind != parent.Kind;
        }).ToList();
        sb.AppendLine("  \"folders\": {");
        for (int i = 0; i < listed.Count; i++)
        {
            var d = decisions[listed[i].Idx];
            string entry = $"    {Q(listed[i].Idx.ToString(CultureInfo.InvariantCulture))}: {Q(d.Kind.ToString())}{(i < listed.Count - 1 ? "," : "")}";
            sb.AppendLine($"{entry,-34} // {Comment(Path(listed[i]))} ({Comment(d.Reason)})");
        }
        sb.AppendLine("  },");

        sb.AppendLine("  \"storages\": {");
        var storages = s.Storages.OrderBy(x => x.Idx).ToList();
        for (int i = 0; i < storages.Count; i++)
        {
            string entry = $"    {Q(storages[i].Name.Trim())}: {Q(StorageKind(storages[i]).ToString())}{(i < storages.Count - 1 ? "," : "")}";
            sb.AppendLine($"{entry,-34} // {Comment(storages[i].DefaultLocation)}");
        }
        sb.AppendLine("  },");

        var ranks = RotationRanks(s).OrderBy(kv => kv.Value).Select(kv => kv.Key).Where(byIdx.ContainsKey).ToList();
        sb.AppendLine("  // Dossiers de rotation, du plus prioritaire au moins prioritaire (catégorie principale d'un titre rangé dans plusieurs dossiers).");
        sb.AppendLine("  \"rotationFolders\": [");
        for (int i = 0; i < ranks.Count; i++)
        {
            string entry = $"    {Q(ranks[i].ToString(CultureInfo.InvariantCulture))}{(i < ranks.Count - 1 ? "," : "")}";
            sb.AppendLine($"{entry,-34} // {Comment(Path(byIdx[ranks[i]]))}");
        }
        sb.AppendLine("  ],");

        sb.AppendLine($"  \"screenCodePrefix\": {Q(ScreenCodePrefix)},");
        sb.AppendLine("  \"screens\": {");
        var subs = s.Subplaylists.OrderBy(x => x.Idx).ToList();
        for (int i = 0; i < subs.Count; i++)
        {
            var (code, minute, _) = ScreenFor(subs[i]);
            string entry = $"    {Q(subs[i].Idx.ToString(CultureInfo.InvariantCulture))}: {{ \"code\": {Q(code)}, \"minute\": {(minute is { } mn ? mn.ToString(CultureInfo.InvariantCulture) : "null")} }}{(i < subs.Count - 1 ? "," : "")}";
            sb.AppendLine($"{entry,-34} // {Comment(subs[i].Name.Trim())}{(subs[i].TargetDurationSec > 0 ? $" (cible {subs[i].TargetDurationSec} s)" : "")}");
        }
        sb.AppendLine("  }");
        sb.AppendLine("}");
        return sb.ToString();
    }
}
