namespace Radio.Server.Core.Migration;

// Photographie des tables mAirList (schema v24) utiles a la migration (ADR-0032). Les noms suivent la base source.

public sealed record MlFolder(long Idx, long? Parent, string Name);
public sealed record MlStorage(long Idx, string Name, string DefaultLocation);
public sealed record MlItem(long Idx, string Title, string Artist, string Type, double? Duration, double? TotalDuration, double? Amplification,
    string? Comment, long? Storage, string? Filename, string? XmlData, DateTime? Created);
public sealed record MlItemFolder(long Item, long Folder);
public sealed record MlCue(long Item, string Type, double Value);
public sealed record MlAttribute(long Item, string Name, string Value);
/// <summary>Restriction : 168 caracteres, lundi 0 h en premier (une par heure de la semaine), plus une periode de validite.</summary>
public sealed record MlRestriction(long Item, string Hours, DateTime? NotBefore, DateTime? NotAfter);
public sealed record MlConfig(string Name, string Value);
public sealed record MlFolderConfig(long Folder, string Name, string Value);
public sealed record MlSubplaylist(long Idx, string Name, int TargetDurationSec);
/// <summary>Modele d'heure (templates) ou modele musical (musictemplates) : le XML porte la structure.</summary>
public sealed record MlTemplate(long Idx, string Name, string Xml);
/// <summary>Affectation jour × heure ; weekday 1 = lundi … 7 = dimanche (ISO) ; subplaylist 0 = liste principale.</summary>
public sealed record MlAssignment(long Subplaylist, string Condition, int Weekday, int Hour, long Template);
public sealed record MlCampaign(long Item, long Campaign, string? Description, int Priority, DateTime? NotBefore, DateTime? NotAfter, bool Enabled);
public sealed record MlCampaignEntry(long Item, long Campaign, int Weekday, int Hour, int Block);
/// <summary>Ligne d'as-run (playlistlog) ; starttime en heure locale de la station.</summary>
public sealed record MlPlayLog(DateTime StartLocal, string? Studio, long? Item, string? UniqueId, double? Duration, long? ListenersStart, long? ListenersStop);

public sealed class MairListSnapshot
{
    public List<MlFolder> Folders { get; init; } = new();
    public List<MlStorage> Storages { get; init; } = new();
    public List<MlItem> Items { get; init; } = new();
    public List<MlItemFolder> ItemFolders { get; init; } = new();
    public List<MlCue> Cues { get; init; } = new();
    public List<MlAttribute> Attributes { get; init; } = new();
    public List<MlRestriction> Restrictions { get; init; } = new();
    public List<MlConfig> Config { get; init; } = new();
    public List<MlFolderConfig> FolderConfig { get; init; } = new();
    public List<MlSubplaylist> Subplaylists { get; init; } = new();
    public List<MlTemplate> Templates { get; init; } = new();
    public List<MlTemplate> MusicTemplates { get; init; } = new();
    public List<MlAssignment> TemplateAssignments { get; init; } = new();
    public List<MlAssignment> MusicTemplateAssignments { get; init; } = new();
    public List<MlCampaign> Campaigns { get; init; } = new();
    public List<MlCampaignEntry> CampaignEntries { get; init; } = new();
}

/// <summary>Source des donnees mAirList : la base MySQL, ou une photographie en memoire pour les tests.</summary>
public interface IMairListSource
{
    Task<MairListSnapshot> LoadAsync(CancellationToken ct = default);
    /// <summary>As-run, en flux (des millions de lignes sur une base de plusieurs annees), a partir d'une date locale optionnelle.</summary>
    IAsyncEnumerable<MlPlayLog> PlayLogAsync(DateTime? fromLocal, CancellationToken ct = default);
}

public sealed class InMemoryMairListSource : IMairListSource
{
    private readonly MairListSnapshot _snapshot;
    private readonly IReadOnlyList<MlPlayLog> _log;
    public InMemoryMairListSource(MairListSnapshot snapshot, IReadOnlyList<MlPlayLog>? log = null) { _snapshot = snapshot; _log = log ?? Array.Empty<MlPlayLog>(); }
    public Task<MairListSnapshot> LoadAsync(CancellationToken ct = default) => Task.FromResult(_snapshot);
    public async IAsyncEnumerable<MlPlayLog> PlayLogAsync(DateTime? fromLocal, [System.Runtime.CompilerServices.EnumeratorCancellation] CancellationToken ct = default)
    {
        foreach (var l in _log.Where(l => fromLocal is null || l.StartLocal >= fromLocal).OrderBy(l => l.StartLocal)) { ct.ThrowIfCancellationRequested(); yield return l; }
        await Task.CompletedTask;
    }
}

public sealed record MairListImportOptions(
    int StationId,
    /// <summary>Racine locale des medias (ex. /srv/audio) : remplace le prefixe des stockages mAirList.</summary>
    string MediaRoot,
    /// <summary>Prefixe commun des stockages mAirList (defaultLocation), ex. D:\mairlist ; null = dossier commun a tous les stockages, deduit de la base.</summary>
    string? SourcePrefix = null,
    bool DryRun = false,
    bool ImportAsRun = true,
    DateTime? AsRunFromLocal = null,
    /// <summary>Verifier la presence des fichiers sous MediaRoot (IsMissing) ; faux = tout est repute present, le scan corrigera.</summary>
    bool CheckFiles = true,
    /// <summary>Correspondance des dossiers, stockages, dossiers de rotation et listes d'ecran (null = regles par nom integrees).</summary>
    MairListMapping? Mapping = null);

public sealed class MairListImportReport
{
    public Dictionary<string, int> Counts { get; } = new(StringComparer.Ordinal);
    public List<string> Warnings { get; } = new();
    public TimeSpan Elapsed { get; set; }
    public bool DryRun { get; set; }
    /// <summary>Correspondance appliquee (familles des dossiers et stockages, rotation, listes d'ecran), une ligne par decision.</summary>
    public List<string> Mapping { get; } = new();
    public void Add(string counter, int n = 1) => Counts[counter] = Counts.GetValueOrDefault(counter) + n;
    public void Warn(string message) { if (Warnings.Count < 5000) Warnings.Add(message); Add("avertissements"); }
    public override string ToString()
    {
        var lines = Counts.OrderBy(k => k.Key, StringComparer.Ordinal).Select(k => $"  {k.Key,-28} {k.Value,8}");
        return $"{(DryRun ? "SIMULATION" : "IMPORT")} mAirList en {Elapsed.TotalSeconds:F1} s\n" + string.Join("\n", lines);
    }
}
