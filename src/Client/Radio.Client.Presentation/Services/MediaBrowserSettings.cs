using System.IO;
using System.Text.Json;

namespace Radio.Client.Presentation.Services;

/// <summary>Une colonne de la liste de resultats : cle de tri et largeur, dans l'ordre d'affichage.</summary>
public sealed class MediaColumnLayout
{
    public string Key { get; set; } = "";
    public double Width { get; set; }
}

/// <summary>
/// Preferences du navigateur de mediatheque propres au poste : tri courant, volet de details, largeur du volet gauche,
/// ordre et largeurs des colonnes, dossiers deplies de l'arbre et affichage des categories vides. Fichier %LocalAppData%\RadioPlayout\media-browser.json (meme famille que windows.json).
/// Sans dependance a un framework d'interface : la vue lit et ecrit la disposition des colonnes, le ViewModel le tri et le volet.
/// </summary>
public sealed class MediaBrowserSettings
{
    /// <summary>Cles de tri connues du navigateur (serveur ou local) ; une cle inconnue retombe sur « artist ».</summary>
    public static readonly IReadOnlyList<string> SortKeys = new[] { "kind", "artist", "title", "album", "duration", "intro", "year", "category", "lastplayed", "playcount", "added" };

    public string SortKey { get; set; } = "artist";
    public bool SortDescending { get; set; }
    public bool DetailVisible { get; set; } = true;
    public double LeftPaneWidth { get; set; } = 240;
    public List<MediaColumnLayout> Columns { get; set; } = new();
    /// <summary>Cles des noeuds deplies de l'arbre (« cat:12 ») ; par defaut tout est replie, seuls les dossiers de premier niveau se voient.</summary>
    public List<string> ExpandedNodes { get; set; } = new();
    /// <summary>
    /// Masquer les categories sans element diffusable. Depuis le 2026-11-07 elles se montrent par defaut, attenuees : une station qui demarre
    /// (Flashback) a surtout des categories vides, et c'est la qu'on les remplit. Nouvelle cle : l'ancienne « showEmptyCategories », ecrite a
    /// false par tous les postes, est ignoree.
    /// </summary>
    public bool HideEmptyCategories { get; set; }

    /// <summary>Au-dela, les plus anciennes cles depliees sont oubliees (plusieurs antennes partagent le fichier).</summary>
    public const int MaxExpandedNodes = 500;

    /// <summary>Fichier d'origine ; null = emplacement par defaut.</summary>
    [System.Text.Json.Serialization.JsonIgnore] public string? StoragePath { get; set; }


    public static string DefaultPath => Radio.Client.Core.ClientFolders.PathOf("media-browser.json");

    public static MediaBrowserSettings Load(string? path = null)
    {
        path ??= DefaultPath;
        MediaBrowserSettings? s = null;
        try { if (File.Exists(path)) s = JsonSerializer.Deserialize(File.ReadAllText(path), PresentationSettingsJson.Default.MediaBrowserSettings); }
        catch (Exception) { /* fichier corrompu : preferences par defaut */ }
        s ??= new MediaBrowserSettings();
        s.Normalize();
        s.StoragePath = path;
        return s;
    }

    /// <summary>Largeur de colonne en dessous de laquelle une valeur lue est ignoree (colonne illisible : largeur par defaut de la vue).</summary>
    public const double MinColumnWidth = 40;

    /// <summary>Borne les valeurs lues (cle de tri connue, largeurs positives, colonnes dedoublonnees).</summary>
    public void Normalize()
    {
        if (!SortKeys.Contains(SortKey, StringComparer.OrdinalIgnoreCase)) SortKey = "artist";
        SortKey = SortKey.ToLowerInvariant();
        if (double.IsNaN(LeftPaneWidth) || LeftPaneWidth < 120 || LeftPaneWidth > 1200) LeftPaneWidth = 240;
        Columns ??= new List<MediaColumnLayout>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        Columns = Columns.Where(c => !string.IsNullOrWhiteSpace(c.Key) && seen.Add(c.Key) && c.Width is >= MinColumnWidth and <= 2000 && !double.IsNaN(c.Width)).ToList();
        var keys = new HashSet<string>(StringComparer.Ordinal);
        ExpandedNodes = (ExpandedNodes ?? new List<string>()).Where(k => !string.IsNullOrWhiteSpace(k) && k.Length <= 64 && keys.Add(k)).TakeLast(MaxExpandedNodes).ToList();
    }

    /// <summary>Ecrit le fichier ; ne leve jamais (la memorisation ne doit pas gener l'exploitation).</summary>
    public void Save(string? path = null)
    {
        path ??= StoragePath ?? DefaultPath;
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            string tmp = path + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(this, PresentationSettingsJson.Default.MediaBrowserSettings));
            File.Move(tmp, path, overwrite: true);
        }
        catch (Exception) { }
    }
}
