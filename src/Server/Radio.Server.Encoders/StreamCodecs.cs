using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>Noms des codecs en ligne de commande (mp3, aac, opus, flac), insensibles a la casse ; un nombre n'est pas accepte.</summary>
public static class StreamCodecs
{
    public const string Names = "mp3, aac, opus ou flac";

    /// <summary>Analyse « mp3 » / « Flac »… ; leve ArgumentException avec la liste des valeurs admises sinon.</summary>
    public static StreamCodec Parse(string? text)
    {
        if (TryParse(text, out var codec)) return codec;
        throw new ArgumentException($"Codec inconnu : « {text} » ({Names}).");
    }

    public static bool TryParse(string? text, out StreamCodec codec)
    {
        codec = StreamCodec.Mp3;
        string t = text?.Trim() ?? "";
        if (t.Length == 0 || char.IsDigit(t[0]) || t[0] == '-') return false;
        if (!Enum.TryParse(t, true, out StreamCodec parsed) || !Enum.IsDefined(parsed)) return false;
        codec = parsed;
        return true;
    }
}
