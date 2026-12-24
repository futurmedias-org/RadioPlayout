using System.IO;
using System.Text.Json;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Preferences de la fenetre Piges propres au poste : dernier dossier de telechargement. Fichier %LocalAppData%\RadioPlayout\airchecks.json
/// (meme famille que windows.json et media-browser.json). Sans dependance a un framework d'interface.
/// </summary>
public sealed class AircheckSettings
{
    public string? LastFolder { get; set; }

    /// <summary>Fichier d'origine ; null = emplacement par defaut.</summary>
    [System.Text.Json.Serialization.JsonIgnore] public string? StoragePath { get; set; }


    public static string DefaultPath => Radio.Client.Core.ClientFolders.PathOf("airchecks.json");

    public static AircheckSettings Load(string? path = null)
    {
        path ??= DefaultPath;
        AircheckSettings? s = null;
        try { if (File.Exists(path)) s = JsonSerializer.Deserialize(File.ReadAllText(path), PresentationSettingsJson.Default.AircheckSettings); }
        catch (Exception) { /* fichier corrompu : preferences par defaut */ }
        s ??= new AircheckSettings();
        if (string.IsNullOrWhiteSpace(s.LastFolder)) s.LastFolder = null;
        s.StoragePath = path;
        return s;
    }

    /// <summary>Ecrit le fichier ; ne leve jamais (la memorisation ne doit pas gener l'exploitation).</summary>
    public void Save(string? path = null)
    {
        path ??= StoragePath ?? DefaultPath;
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            string tmp = path + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(this, PresentationSettingsJson.Default.AircheckSettings));
            File.Move(tmp, path, overwrite: true);
        }
        catch (Exception) { }
    }
}
