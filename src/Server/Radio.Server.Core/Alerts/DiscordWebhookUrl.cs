using System.Text.RegularExpressions;

namespace Radio.Server.Core.Alerts;

/// <summary>
/// Adresse de webhook Discord validee (ADR-0053) : https, hotes officiels (discord.com, discordapp.com, variantes ptb et canary), port par defaut,
/// chemin /api/webhooks/{id}/{jeton}, ni identifiants, ni requete, ni fragment. Le texte saisi doit correspondre en entier : c'est ce qui empeche de
/// faire appeler une adresse interne au serveur. Le seul moyen d'envoyer passe par ce type (<see cref="DiscordWebhookClient.SendAsync"/>) et il n'existe
/// aucune option pour assouplir la regle ; les tests redirigent par le client HTTP injecte, jamais en changeant la validation.
/// <see cref="ToString"/> rend la forme masquee : une interpolation par megarde ne divulgue pas le jeton.
/// </summary>
public sealed class DiscordWebhookUrl
{
    public const int MaxLength = 512;

    private static readonly Regex Pattern = new(
        @"\A(?i:https)://(?<host>(?i:(?:ptb\.|canary\.)?(?:discord|discordapp)\.com))/api/webhooks/(?<id>[0-9]{5,30})/(?<token>[A-Za-z0-9_\-]{10,200})/?\z",
        RegexOptions.CultureInvariant | RegexOptions.ExplicitCapture);

    private readonly string _host;
    private readonly string _id;
    private readonly string _token;

    private DiscordWebhookUrl(string host, string id, string token)
    {
        _host = host;
        _id = id;
        _token = token;
    }

    /// <summary>Forme canonique, a ne transmettre qu'a la base et a Discord (hote en minuscules, sans barre finale).</summary>
    public string Secret => $"https://{_host}/api/webhooks/{_id}/{_token}";

    public Uri Uri => new(Secret, UriKind.Absolute);

    /// <summary>Forme affichable : l'hote et la fin de l'identifiant du webhook, jamais le jeton.</summary>
    public string Masked => $"https://{_host}/api/webhooks/…{_id[^Math.Min(4, _id.Length)..]}/••••••";

    public override string ToString() => Masked;

    public static bool TryParse(string? text, out DiscordWebhookUrl? url)
    {
        url = null;
        if (string.IsNullOrWhiteSpace(text)) return false;
        string s = text.Trim();
        if (s.Length > MaxLength) return false;
        var m = Pattern.Match(s);
        if (!m.Success) return false;
        url = new DiscordWebhookUrl(m.Groups["host"].Value.ToLowerInvariant(), m.Groups["id"].Value, m.Groups["token"].Value);
        return true;
    }

    /// <summary>Forme masquee d'une adresse enregistree ; une valeur qui n'est pas valide (base modifiee a la main) n'est jamais recopiee.</summary>
    public static string Mask(string? stored) => TryParse(stored, out var url) ? url!.Masked : "adresse non valide";
}
