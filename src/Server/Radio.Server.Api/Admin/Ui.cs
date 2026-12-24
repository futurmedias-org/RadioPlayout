using System.Globalization;
using System.Text.Encodings.Web;
using System.Text.Unicode;
using Microsoft.AspNetCore.Html;
using Radio.Contracts;

namespace Radio.Server.Api.Admin;

/// <summary>
/// Petits morceaux de HTML des pages : icones (Lucide, licence ISC, traits du poste), pastilles d'etat toujours ecrites (la couleur ne porte
/// jamais seule une information), formats de date, de taille et de duree.
/// </summary>
public static class Ui
{
    /// <summary>Encodeur HTML des pages : lettres accentuees telles quelles, caracteres speciaux encodes.</summary>
    private static readonly HtmlEncoder Enc = HtmlEncoder.Create(UnicodeRanges.All);

    // Traces Lucide (ISC : Admin/Assets/LICENSE-Lucide.txt, THIRD-PARTY-NOTICES.md), repris du systeme de design du poste : trait de 2, grille 24 x 24.
    private static readonly Dictionary<string, string> IconPaths = new(StringComparer.Ordinal)
    {
        ["gauge"] = "M 12 14 l 4 -4 M3.34 19a10 10 0 1 1 17.32 0",
        ["radio-tower"] = "M4.9 16.1C1 12.2 1 5.8 4.9 1.9 M7.8 4.7a6.14 6.14 0 0 0-.8 7.5 M10 9A2 2 0 1 0 14 9A2 2 0 1 0 10 9Z M16.2 4.8c2 2 2.26 5.11.8 7.47 M19.1 1.9a9.96 9.96 0 0 1 0 14.1 M9.5 18h5 M 8 22 l 4 -11 4 11",
        ["radio"] = "M16.247 7.761a6 6 0 0 1 0 8.478 M19.075 4.933a10 10 0 0 1 0 14.134 M4.925 19.067a10 10 0 0 1 0-14.134 M7.753 16.239a6 6 0 0 1 0-8.478 M10 12A2 2 0 1 0 14 12A2 2 0 1 0 10 12Z",
        ["user-round"] = "M7 8A5 5 0 1 0 17 8A5 5 0 1 0 7 8Z M20 21a8 8 0 0 0-16 0",
        ["sliders"] = "M10 5H3 M12 19H3 M14 3v4 M16 17v4 M21 12h-9 M21 19h-5 M21 5h-7 M8 10v4 M8 12H3",
        ["library"] = "M4 3H10A1 1 0 0 1 11 4V20A1 1 0 0 1 10 21H4A1 1 0 0 1 3 20V4A1 1 0 0 1 4 3Z M7 3v18 M20.4 18.9c.2.5-.1 1.1-.6 1.3l-1.9.7c-.5.2-1.1-.1-1.3-.6L11.1 5.1c-.2-.5.1-1.1.6-1.3l1.9-.7c.5-.2 1.1.1 1.3.6Z",
        ["file-audio"] = "M4 6.835V4a2 2 0 0 1 2-2h8a2.4 2.4 0 0 1 1.706.706l3.588 3.588A2.4 2.4 0 0 1 20 8v12a2 2 0 0 1-2 2h-.343 M14 2v5a1 1 0 0 0 1 1h5 M2 19a2 2 0 0 1 4 0v1a2 2 0 0 1-4 0v-4a6 6 0 0 1 12 0v4a2 2 0 0 1-4 0v-1a2 2 0 0 1 4 0",
        ["history"] = "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8 M3 3v5h5 M12 7v5l4 2",
        ["key-round"] = "M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4z M16 7.5A0.5 0.5 0 1 0 17 7.5A0.5 0.5 0 1 0 16 7.5Z",
        ["log-out"] = "M 16 17 l 5 -5 -5 -5 M21 12H9 M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4",
        ["external-link"] = "M15 3h6v6 M10 14 21 3 M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
        ["triangle-alert"] = "M 21.73 18 l -8 -14 a 2 2 0 0 0 -3.48 0 l -8 14 A 2 2 0 0 0 4 21 h 16 a 2 2 0 0 0 1.73 -3 M12 9v4 M12 17h.01",
        ["circle-check"] = "M2 12A10 10 0 1 0 22 12A10 10 0 1 0 2 12Z M 16 9 l -5.5 5.5 L 8 12",
        ["server"] = "M4 2H20A2 2 0 0 1 22 4V8A2 2 0 0 1 20 10H4A2 2 0 0 1 2 8V4A2 2 0 0 1 4 2Z M4 14H20A2 2 0 0 1 22 16V20A2 2 0 0 1 20 22H4A2 2 0 0 1 2 20V16A2 2 0 0 1 4 14Z M6 6L6.01 6 M6 18L6.01 18",
        ["lock"] = "M5 11H19A2 2 0 0 1 21 13V20A2 2 0 0 1 19 22H5A2 2 0 0 1 3 20V13A2 2 0 0 1 5 11Z M7 11V7a5 5 0 0 1 10 0v4",
        ["plus"] = "M5 12h14 M12 5v14",
        ["refresh-cw"] = "M3 12a9 9 0 0 1 9-9 9.75 9.75 0 0 1 6.74 2.74L21 8 M21 3v5h-5 M21 12a9 9 0 0 1-9 9 9.75 9.75 0 0 1-6.74-2.74L3 16 M8 16H3v5",
        // Telechargement (postes, export).
        ["download"] = "M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4 M 7 10 l 5 5 5 -5 M12 15V3",
        // Voice tracks (complement ADR-0014 du 2026-11-02) : micro.
        ["mic"] = "M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3Z M19 10v2a7 7 0 0 1-14 0v-2 M12 19v3",
        // Presentation (complement ADR-0044) : theme, menu du telephone, retour, cloche des alertes, suppression, information.
        ["sun"] = "M8 12a4 4 0 1 0 8 0a4 4 0 1 0-8 0Z M12 2v2 M12 20v2 M4.93 4.93l1.41 1.41 M17.66 17.66l1.41 1.41 M2 12h2 M20 12h2 M6.34 17.66l-1.41 1.41 M19.07 4.93l-1.41 1.41",
        ["moon"] = "M12 3a6 6 0 0 0 9 9 9 9 0 1 1-9-9Z",
        ["monitor"] = "M4 3H20A2 2 0 0 1 22 5V15A2 2 0 0 1 20 17H4A2 2 0 0 1 2 15V5A2 2 0 0 1 4 3Z M8 21h8 M12 17v4",
        ["menu"] = "M4 6h16 M4 12h16 M4 18h16",
        ["x"] = "M18 6 6 18 M6 6l12 12",
        ["arrow-left"] = "M12 19l-7-7 7-7 M19 12H5",
        ["bell"] = "M10.268 21a2 2 0 0 0 3.464 0 M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326",
        ["trash"] = "M3 6h18 M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6 M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2 M10 11v6 M14 11v6",
        ["info"] = "M2 12a10 10 0 1 0 20 0a10 10 0 1 0-20 0Z M12 16v-4 M12 8h.01",
    };

    /// <summary>Icone en SVG integre (aucune requete, aucun style en ligne : compatible avec la CSP), decorative (aria-hidden).</summary>
    public static IHtmlContent Icon(string name, int size = 18)
        => IconPaths.TryGetValue(name, out var d)
            ? new HtmlString($"<svg class=\"icon\" width=\"{size}\" height=\"{size}\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\" aria-hidden=\"true\" focusable=\"false\"><path d=\"{d}\"/></svg>")
            : HtmlString.Empty;

    /// <summary>Echantillon de couleur (categorie) en SVG : attribut de presentation, pas de style en ligne (CSP) ; rien si la couleur n'est pas #RRGGBB.</summary>
    public static IHtmlContent Swatch(string? color)
        => color is { Length: 7 } c && c[0] == '#' && c.Skip(1).All(Uri.IsHexDigit)
            ? new HtmlString($"<svg class=\"icon\" width=\"14\" height=\"14\" viewBox=\"0 0 14 14\" aria-hidden=\"true\"><rect x=\"1\" y=\"1\" width=\"12\" height=\"12\" rx=\"3\" fill=\"{c}\"/></svg>")
            : HtmlString.Empty;

    /// <summary>Pastille d'etat : ton (ok, info, warning, error, onair, ready, cue, auto, assist, live, neutral) et texte toujours ecrit.</summary>
    public static IHtmlContent Pill(string text, string tone = "neutral")
        => new HtmlString($"<span class=\"pill pill-{Enc.Encode(tone)}\">{Enc.Encode(text)}</span>");

    public static IHtmlContent Health(HealthStatus status) => status switch
    {
        HealthStatus.Ok => Pill("OK", "ok"),
        HealthStatus.Degraded => Pill("DÉGRADÉ", "warning"),
        _ => Pill("EN PANNE", "error"),
    };

    public static IHtmlContent Encoder(EncoderStatusDto s) => s.StalledSeconds is { } stalled
        ? Pill($"BLOQUÉ ({stalled:0} s)", "error")
        : s.State switch
        {
            EncoderState.Streaming => Pill("EN DIFFUSION", "ok"),
            EncoderState.Connecting => Pill("CONNEXION", "info"),
            EncoderState.Retrying => Pill("RECONNEXION", "warning"),
            EncoderState.Failed => Pill("EN ÉCHEC", "error"),
            _ => Pill("ARRÊTÉE", "neutral"),
        };

    public static IHtmlContent Processing(ProcessingState state, string label) => Pill(label, state switch
    {
        ProcessingState.Processed => "ok",
        ProcessingState.Bypass => "warning",
        ProcessingState.Failsafe => "error",
        ProcessingState.Starting => "info",
        _ => "neutral",
    });

    public static IHtmlContent Enabled(bool enabled, string on = "ACTIVE", string off = "DÉSACTIVÉE") => enabled ? Pill(on, "ok") : Pill(off, "neutral");

    /// <summary>
    /// Double authentification d'un compte, toujours ecrite : reliee, en cours (QR code affiche, premier code pas encore saisi), ou pas encore (reliera a sa prochaine connexion).
    /// </summary>
    public static IHtmlContent TotpState(Radio.Server.Api.Security.TotpAccountState? state)
        => state switch
        {
            { Confirmed: true } => Pill("RELIÉ", "ok"),
            { Pending: true } => Pill("EN COURS", "warning"),
            _ => Pill("PAS ENCORE", "neutral"),
        };

    /// <summary>
    /// QR code en SVG integre, compatible avec la CSP (attributs seulement, aucun style en ligne) : modules noirs sur fond blanc quel que soit le theme, quatre modules de marge (la zone
    /// de silence exigee par la norme). Les modules contigus d'une ligne sont reunis pour un trace court.
    /// </summary>
    public static IHtmlContent QrCode(IReadOnlyList<string> rows, string label)
    {
        const int margin = 4;
        int size = rows.Count + 2 * margin;
        var path = new System.Text.StringBuilder();
        for (int y = 0; y < rows.Count; y++)
        {
            string row = rows[y];
            for (int x = 0; x < row.Length; x++)
            {
                if (row[x] != '1') continue;
                int start = x;
                while (x + 1 < row.Length && row[x + 1] == '1') x++;
                int width = x - start + 1;
                path.Append(CultureInfo.InvariantCulture, $"M{start + margin} {y + margin}h{width}v1h-{width}z");
            }
        }
        return new HtmlString($"<svg class=\"qr\" width=\"220\" height=\"220\" viewBox=\"0 0 {size} {size}\" role=\"img\" aria-label=\"{Enc.Encode(label)}\" shape-rendering=\"crispEdges\"><rect width=\"{size}\" height=\"{size}\" fill=\"#ffffff\"/><path d=\"{path}\" fill=\"#000000\"/></svg>");
    }

    public static IHtmlContent Mode(int mode) => mode switch
    {
        0 => Pill("AUTO", "auto"),
        1 => Pill("ASSIST", "assist"),
        _ => Pill("LIVE", "live"),
    };

    private static readonly CultureInfo Fr = CultureInfo.GetCultureInfo("fr-FR");

    /// <summary>Date et heure locales du serveur (« 31/10/2026 14:05:12 »).</summary>
    public static string Local(DateTime? utc, bool seconds = true)
    {
        if (utc is not { } u) return "—";
        var local = TimeZoneInfo.ConvertTimeFromUtc(u.Kind == DateTimeKind.Utc ? u : DateTime.SpecifyKind(u, DateTimeKind.Utc), TimeZoneInfo.Local);
        return local.ToString(seconds ? "dd/MM/yyyy HH:mm:ss" : "dd/MM/yyyy HH:mm", CultureInfo.InvariantCulture);
    }

    /// <summary>Date et heure dans le fuseau d'une station.</summary>
    public static string InZone(DateTime? utc, string timeZone)
    {
        if (utc is not { } u) return "—";
        TimeZoneInfo tz;
        try { tz = TimeZoneInfo.FindSystemTimeZoneById(timeZone); } catch (Exception) { tz = TimeZoneInfo.Utc; }
        return TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(u, DateTimeKind.Utc), tz).ToString("dd/MM HH:mm:ss", CultureInfo.InvariantCulture);
    }

    public static string Bytes(long bytes) => bytes switch
    {
        >= 1L << 40 => (bytes / (double)(1L << 40)).ToString("0.0", Fr) + " Tio",
        >= 1L << 30 => (bytes / (double)(1L << 30)).ToString("0.0", Fr) + " Gio",
        >= 1L << 20 => (bytes / (double)(1L << 20)).ToString("0.0", Fr) + " Mio",
        >= 1L << 10 => (bytes / (double)(1L << 10)).ToString("0", Fr) + " Kio",
        _ => bytes.ToString(Fr) + " o",
    };

    public static string Duration(TimeSpan t) => t.TotalDays >= 1 ? $"{(int)t.TotalDays} j {t.Hours} h" : t.TotalHours >= 1 ? $"{(int)t.TotalHours} h {t.Minutes:00} min" : $"{t.Minutes} min {t.Seconds:00} s";

    public static string Clock(int ms) => TimeSpan.FromMilliseconds(Math.Max(0, ms)).ToString(ms >= 3_600_000 ? @"h\:mm\:ss" : @"m\:ss", CultureInfo.InvariantCulture);

    public static string Number(long n) => n.ToString("N0", Fr);


    public static string KindLabel(ItemKind kind) => kind switch
    {
        ItemKind.Music => "Musique",
        ItemKind.Jingle => "Jingle",
        ItemKind.Id => "Identifiant",
        ItemKind.Sweeper => "Virgule sonore",
        ItemKind.Ad => "Publicité",
        ItemKind.News => "Information",
        ItemKind.Voicetrack => "Voice track",
        ItemKind.Bed => "Tapis",
        ItemKind.Hook => "Extraits à venir",
        ItemKind.Stream => "Flux",
        ItemKind.Command => "Commande",
        ItemKind.Other => "Autre",
        _ => kind.ToString(),
    };
}
