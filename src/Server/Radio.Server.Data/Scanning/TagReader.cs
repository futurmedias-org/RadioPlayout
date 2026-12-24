namespace Radio.Server.Data.Scanning;

public sealed record FileTags(
    string Title,
    string Artist,
    string? Album,
    string? AlbumArtist,
    int? Year,
    string? Genre,
    string? Publisher,
    string? Author,
    string? Composer,
    string? Isrc,
    int? Bpm,
    string? MusicalKey,
    string? Comment,
    int DurationMs,
    int? SampleRate,
    int? Channels,
    int? BitrateKbps,
    string? Codec);

/// <summary>Lecture des tags ID3 / Vorbis / MP4 / ASF / RIFF via TagLibSharp. Repli sur le nom de fichier.</summary>
public static class TagReader
{
    public static FileTags Read(string path)
    {
        string fallbackTitle = Path.GetFileNameWithoutExtension(path);
        string fallbackArtist = "";
        int dash = fallbackTitle.IndexOf(" - ", StringComparison.Ordinal);
        if (dash > 0)
        {
            fallbackArtist = fallbackTitle[..dash].Trim();
            fallbackTitle = fallbackTitle[(dash + 3)..].Trim();
        }

        try
        {
            using var file = TagLib.File.Create(path);
            var t = file.Tag;
            var p = file.Properties;
            string? key = null;
            try { key = t.InitialKey; } catch (Exception) { }
            string? isrc = null;
            try { isrc = t.ISRC; } catch (Exception) { }
            string? publisher = null;
            try { publisher = t.Publisher; } catch (Exception) { }
            string? composer = null;
            try { composer = t.JoinedComposers; } catch (Exception) { }
            // Pas de champ auteur des paroles dans le tag generique de TagLib (trame ID3v2 TEXT non exposee) : renseigne a la main ou par import.
            string? author = null;

            return new FileTags(
                Title: Clean(t.Title) ?? fallbackTitle,
                Artist: Clean(t.JoinedPerformers) ?? fallbackArtist,
                Album: Clean(t.Album),
                AlbumArtist: Clean(t.JoinedAlbumArtists),
                Year: t.Year is > 0 and < 3000 ? (int)t.Year : null,
                Genre: Clean(t.JoinedGenres),
                Publisher: Clean(publisher),
                Author: Clean(author),
                Composer: Clean(composer),
                Isrc: Clean(isrc)?.Replace("-", "").ToUpperInvariant(),
                Bpm: t.BeatsPerMinute is > 0 and < 400 ? (int)t.BeatsPerMinute : null,
                MusicalKey: Clean(key),
                Comment: Clean(t.Comment),
                DurationMs: (int)Math.Round(p?.Duration.TotalMilliseconds ?? 0),
                SampleRate: p?.AudioSampleRate is > 0 ? p.AudioSampleRate : null,
                Channels: p?.AudioChannels is > 0 ? p.AudioChannels : null,
                BitrateKbps: p?.AudioBitrate is > 0 ? p.AudioBitrate : null,
                Codec: p?.Codecs?.FirstOrDefault()?.Description);
        }
        catch (Exception)
        {
            // Tags illisibles (fichier exotique, corrompu) : le scan continue avec le nom de fichier ;
            // l'analyse FFmpeg fournira la duree.
            return new FileTags(fallbackTitle, fallbackArtist, null, null, null, null, null, null, null, null, null, null, null, 0, null, null, null, null);
        }
    }

    private static string? Clean(string? s)
    {
        if (string.IsNullOrWhiteSpace(s)) return null;
        s = s.Trim().Replace('\0', ' ');
        return s.Length > 256 ? s[..256] : s;
    }
}
