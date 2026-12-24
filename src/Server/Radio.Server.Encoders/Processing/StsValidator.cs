using System.Text;

namespace Radio.Server.Encoders.Processing;

/// <summary>Verdict sur un fichier propose comme preset Stereo Tool : refus (avec la raison) ou acceptation (avec d'eventuels avertissements).</summary>
public sealed record StsCheck(bool Accepted, string? Refusal, IReadOnlyList<string> Warnings, bool LooksLikeStereoTool);

/// <summary>
/// Verification indulgente d'un preset Stereo Tool (.sts, ADR-0041). Un .sts est un fichier texte de reglages (sections « [ … ] » et lignes
/// « clé=valeur », comme le .stereo_tool.rc de la version web) ; Thimeo ne documente pas son format et un preset protege peut etre binaire.
/// On refuse donc seulement ce qui ne peut pas en etre un : fichier vide ou enorme, et les formats reconnus d'autre chose (programme, archive,
/// PDF, audio, image, page web d'un telechargement rate). Le reste passe, avec un avertissement s'il ne ressemble pas a des reglages : c'est
/// stereo_tool_cmd qui juge au demarrage, et un preset qu'il refuse fait passer le traitement en secours brut, jamais l'antenne en silence.
/// </summary>
public static class StsValidator
{
    public const long MinBytes = 16;
    public const long MaxBytes = 16L * 1024 * 1024;
    /// <summary>Octets du debut du fichier examines.</summary>
    public const int HeadBytes = 64 * 1024;

    public static StsCheck Check(ReadOnlySpan<byte> head, long length, string? fileName)
    {
        var warnings = new List<string>();
        if (length < MinBytes) return Refuse($"fichier vide ou tronqué ({length} octet{(length > 1 ? "s" : "")})");
        if (length > MaxBytes) return Refuse($"fichier trop gros pour un preset Stereo Tool ({length / (1024.0 * 1024):F1} Mo, 16 Mo au plus)");
        if (Foreign(head) is { } other) return Refuse($"ce fichier est {other}, pas un preset Stereo Tool (.sts)");

        string ext = Path.GetExtension(fileName ?? "").ToLowerInvariant();
        if (ext != ".sts") warnings.Add(ext.Length == 0 ? "fichier sans extension : un preset Stereo Tool porte d'habitude l'extension .sts" : $"extension « {ext} » : un preset Stereo Tool porte d'habitude l'extension .sts");

        bool binary = head.IndexOf((byte)0) >= 0;
        bool marker = false;
        if (binary) warnings.Add("fichier binaire : accepté (preset protégé ?) ; Stereo Tool dira au démarrage s'il sait le lire");
        else
        {
            string text = Encoding.UTF8.GetString(head);
            marker = text.Contains("Stereo Tool", StringComparison.OrdinalIgnoreCase) || text.Contains("StereoTool", StringComparison.OrdinalIgnoreCase);
            bool sections = false, pairs = false;
            foreach (var raw in text.Split('\n'))
            {
                string line = raw.Trim();
                if (line.StartsWith('[') && line.EndsWith(']')) sections = true;
                else if (line.Length > 1 && line.IndexOf('=') > 0) pairs = true;
                if (sections && pairs) break;
            }
            if (!sections && !pairs) warnings.Add("aucune section « [ … ] » ni ligne « clé=valeur » : vérifiez qu'il s'agit bien d'un preset exporté par Stereo Tool");
        }
        return new StsCheck(true, null, warnings, marker);
    }

    private static bool Starts(ReadOnlySpan<byte> h, params byte[] magic) => h.Length >= magic.Length && h[..magic.Length].SequenceEqual(magic);

    private static StsCheck Refuse(string reason) => new(false, reason, Array.Empty<string>(), false);

    /// <summary>Nature reconnue d'un fichier qui n'est pas un preset (« un programme Linux »…), null sinon.</summary>
    private static string? Foreign(ReadOnlySpan<byte> h)
    {
        if (Starts(h, 0x7F, (byte)'E', (byte)'L', (byte)'F')) return "un programme Linux (ELF)";
        if (Starts(h, (byte)'M', (byte)'Z')) return "un programme Windows";
        if (Starts(h, (byte)'P', (byte)'K', 3, 4)) return "une archive ZIP (décompressez-la et envoyez le .sts qu'elle contient)";
        if (Starts(h, (byte)'%', (byte)'P', (byte)'D', (byte)'F')) return "un document PDF";
        if (Starts(h, (byte)'I', (byte)'D', (byte)'3') || (h.Length >= 2 && h[0] == 0xFF && (h[1] & 0xE0) == 0xE0 && h[1] != 0xFE)) return "un fichier audio MP3";
        if (Starts(h, (byte)'R', (byte)'I', (byte)'F', (byte)'F')) return "un fichier audio WAV";
        if (Starts(h, (byte)'O', (byte)'g', (byte)'g', (byte)'S') || Starts(h, (byte)'f', (byte)'L', (byte)'a', (byte)'C')) return "un fichier audio (Ogg / FLAC)";
        if (Starts(h, 0x89, (byte)'P', (byte)'N', (byte)'G') || Starts(h, (byte)'G', (byte)'I', (byte)'F', (byte)'8') || Starts(h, 0xFF, 0xD8, 0xFF)) return "une image";
        string start = Encoding.UTF8.GetString(h[..Math.Min(h.Length, 512)]).TrimStart('﻿', ' ', '\t', '\r', '\n').ToLowerInvariant();
        if (start.StartsWith("<!doctype html") || start.StartsWith("<html") || start.StartsWith("<?xml") && start.Contains("<html")) return "une page web (téléchargement raté ?)";
        return null;
    }
}
