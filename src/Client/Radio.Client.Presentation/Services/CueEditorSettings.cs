using System.IO;
using System.Text.Json;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Preferences de l'editeur de cue propres au poste : volet « Avance » deplie ou non, forme d'onde normalisee ou 1:1. Fichier %LocalAppData%\RadioPlayout\cue-editor.json
/// (meme famille que windows.json et media-browser.json). Sans dependance a un framework d'interface ; ne leve jamais, la memorisation ne doit pas gener l'antenne.
/// </summary>
public sealed class CueEditorSettings
{
    /// <summary>Volet « Avance » (table complete des marqueurs, hook, boucle, mesures) ouvert a la prochaine ouverture.</summary>
    public bool ShowAdvanced { get; set; }

    /// <summary>Forme d'onde en vue normalisee (le pic du fichier occupe toute la hauteur) ; false = echelle 1:1.</summary>
    public bool WaveNormalized { get; set; } = true;

    /// <summary>Fichier d'origine ; null = emplacement par defaut.</summary>
    [System.Text.Json.Serialization.JsonIgnore] public string? StoragePath { get; set; }


    public static string DefaultPath => Radio.Client.Core.ClientFolders.PathOf("cue-editor.json");

    public static CueEditorSettings Load(string? path = null)
    {
        path ??= DefaultPath;
        CueEditorSettings? s = null;
        try { if (File.Exists(path)) s = JsonSerializer.Deserialize(File.ReadAllText(path), PresentationSettingsJson.Default.CueEditorSettings); }
        catch (Exception) { /* fichier corrompu : preferences par defaut */ }
        s ??= new CueEditorSettings();
        s.StoragePath = path;
        return s;
    }

    /// <summary>Ecrit le fichier de facon atomique ; ne leve jamais.</summary>
    public void Save(string? path = null)
    {
        path ??= StoragePath ?? DefaultPath;
        try
        {
            Directory.CreateDirectory(Path.GetDirectoryName(path)!);
            string tmp = path + ".tmp";
            File.WriteAllText(tmp, JsonSerializer.Serialize(this, PresentationSettingsJson.Default.CueEditorSettings));
            File.Move(tmp, path, overwrite: true);
        }
        catch (Exception) { }
    }
}
