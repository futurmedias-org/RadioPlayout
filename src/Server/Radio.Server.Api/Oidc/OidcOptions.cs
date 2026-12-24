using System.Globalization;
using System.Text.Json;
using System.Text.RegularExpressions;
using Microsoft.Extensions.Logging;
using Radio.Contracts;
using Radio.Server.Api.Security;

namespace Radio.Server.Api.Oidc;

/// <summary>
/// Application declaree (ADR-0058) : elle confie sa connexion a la session de l'administration web. Adresse de retour comparee a l'identique,
/// secret lu dans un fichier a chaque echange (un Secret monte : le changer ne demande pas de relancer le serveur). Un compte l'ouvre s'il a le droit « applications.&lt;id&gt; » (ADR-0059), joker « applications.* » possible.
/// <para>
/// <see cref="LegacyMinRole"/> : ancien « minRole » des valeurs de deploiement, encore lu pour ne rien ouvrir de plus a la mise a jour : sa valeur s'ajoute au droit, par l'ancien role deduit du compte (<see cref="LegacyRoles.Deduce"/>).
/// A retirer des valeurs : poser un refus ou n'accorder le droit qu'aux comptes voulus dit la meme chose.
/// </para>
/// </summary>
public sealed record OidcClient(string Id, string RedirectUri, string SecretFile, UserRole? LegacyMinRole = null, string? Label = null, string? Url = null)
{
    /// <summary>Le droit qui ouvre cette application.</summary>
    public string Permission => Perm.Application(Id);

    /// <summary>Ce compte peut-il ouvrir l'application ? <paramref name="role"/> : son ancien role deduit, seulement utile a un « minRole » encore declare.</summary>
    public bool IsOpenTo(AccountAccess access, UserRole role) => access.Can(Permission) && (access.IsSuperAdmin || LegacyMinRole is not { } minimum || role >= minimum);

    /// <summary>Libelle du menu ; l'identifiant s'il n'y en a pas.</summary>
    public string DisplayLabel => string.IsNullOrWhiteSpace(Label) ? Id : Label;
}

/// <summary>Entree du menu de l'administration web vers une application declaree.</summary>
public sealed record OidcMenuEntry(string Label, string Url);

/// <summary>
/// Reglages du fournisseur de connexion. Ils ne viennent que de la configuration (<see cref="FromConfiguration"/>) : sans application declaree, aucune route n'existe.
/// </summary>
/// <param name="Issuer">Adresse du serveur telle que la voit le navigateur, sans chemin (« https://radio.example.org ») ; jamais deduite de l'hote de la requete.</param>
/// <param name="EmailDomain">Domaine de l'adresse de courriel synthetique des comptes, qui n'en ont pas.</param>
/// <param name="Clients">Applications declarees.</param>
/// <param name="AccessTokenLifetime">Duree du jeton d'acces ; 5 minutes par defaut.</param>
/// <param name="PlainBackchannel">Accepte <c>token</c> et <c>userinfo</c> en HTTP en clair depuis le reseau, pour une application voisine dans le meme cluster.</param>
/// <param name="Throttle">Seuils de la limitation des essais sur <c>token</c> ; null = defauts.</param>
/// <param name="UtcNow">Horloge (tests).</param>
public sealed record OidcOptions(string Issuer, string EmailDomain, IReadOnlyList<OidcClient> Clients, TimeSpan? AccessTokenLifetime = null, bool PlainBackchannel = false, LoginThrottleOptions? Throttle = null, Func<DateTime>? UtcNow = null)
{
    /// <summary>Le jeton d'acces vit peu : l'application ne s'en sert qu'a la connexion.</summary>
    public static readonly TimeSpan DefaultAccessTokenLifetime = TimeSpan.FromMinutes(5);
    /// <summary>Au plus la duree maximale d'une session de l'administration : un jeton ne survit pas a la session qui l'a obtenu.</summary>
    public const int MaxAccessTokenMinutes = 720;

    public TimeSpan AccessTokenLifetimeValue => AccessTokenLifetime ?? DefaultAccessTokenLifetime;

    private static readonly Regex ClientIdPattern = new("^[a-z0-9][a-z0-9._-]{0,63}$", RegexOptions.CultureInvariant);
    private static readonly Regex DomainPattern = new("^[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)+$", RegexOptions.CultureInvariant);

    /// <summary>
    /// Lit RADIO_OIDC_ISSUER, RADIO_OIDC_EMAIL_DOMAIN, RADIO_OIDC_CLIENTS (JSON), RADIO_OIDC_ACCESS_TOKEN_MINUTES et RADIO_OIDC_PLAIN_BACKCHANNEL. Rien de declare : null, sans bruit. Une
    /// declaration fausse ne doit jamais empecher le serveur de demarrer : elle est signalee au journal, l'application fautive (ou tout le module) reste eteinte. Une valeur illisible
    /// n'est jamais remplacee par un defaut plus ouvert.
    /// </summary>
    public static OidcOptions? FromConfiguration(Func<string, string?> config, ILogger log)
    {
        string? raw = config("OIDC_CLIENTS");
        if (string.IsNullOrWhiteSpace(raw)) return null;
        try
        {
            string? issuer = ReadIssuer(config("OIDC_ISSUER"), log);
            string domain = (config("OIDC_EMAIL_DOMAIN") ?? "").Trim().ToLowerInvariant();
            if (domain.Length > 190 || !DomainPattern.IsMatch(domain))
            {
                log.LogError("OIDC : RADIO_OIDC_EMAIL_DOMAIN manquant ou illisible (attendu : radio.example.org) ; connexion des applications desactivee");
                return null;
            }
            if (issuer is null) return null;
            TimeSpan lifetime = DefaultAccessTokenLifetime;
            if (config("OIDC_ACCESS_TOKEN_MINUTES") is { Length: > 0 } minutes)
            {
                if (!int.TryParse(minutes, NumberStyles.None, CultureInfo.InvariantCulture, out int m) || m < 1 || m > MaxAccessTokenMinutes)
                {
                    log.LogError("OIDC : RADIO_OIDC_ACCESS_TOKEN_MINUTES illisible (de 1 a {Max}) ; connexion des applications desactivee", MaxAccessTokenMinutes);
                    return null;
                }
                lifetime = TimeSpan.FromMinutes(m);
            }
            bool plain = false;
            if (config("OIDC_PLAIN_BACKCHANNEL") is { Length: > 0 } flag && !bool.TryParse(flag, out plain))
            {
                log.LogError("OIDC : RADIO_OIDC_PLAIN_BACKCHANNEL illisible (true ou false) ; connexion des applications desactivee");
                return null;
            }
            var clients = ReadClients(raw, log);
            if (clients.Count == 0)
            {
                log.LogError("OIDC : aucune application utilisable dans RADIO_OIDC_CLIENTS ; connexion des applications desactivee");
                return null;
            }
            return new OidcOptions(issuer, domain, clients, lifetime, plain);
        }
        catch (Exception ex)
        {
            log.LogError("OIDC : declaration illisible ({Error}) ; connexion des applications desactivee", ex.GetType().Name);
            return null;
        }
    }

    private static string? ReadIssuer(string? raw, ILogger log)
    {
        string value = (raw ?? "").Trim().TrimEnd('/');
        bool ok = Uri.TryCreate(value, UriKind.Absolute, out var uri)
            && (uri.Scheme == Uri.UriSchemeHttps || (uri.Scheme == Uri.UriSchemeHttp && uri.IsLoopback))
            && uri.AbsolutePath == "/" && uri.Query.Length == 0 && uri.Fragment.Length == 0 && uri.UserInfo.Length == 0;
        if (ok) return value;
        log.LogError("OIDC : RADIO_OIDC_ISSUER manquant ou illisible (attendu : l'adresse https du serveur, sans chemin) ; connexion des applications desactivee");
        return null;
    }

    private static List<OidcClient> ReadClients(string raw, ILogger log)
    {
        var clients = new List<OidcClient>();
        using var doc = JsonDocument.Parse(raw);
        if (doc.RootElement.ValueKind != JsonValueKind.Array) throw new JsonException();
        int index = 0;
        foreach (var e in doc.RootElement.EnumerateArray())
        {
            index++;
            string? Text(string name) => e.ValueKind == JsonValueKind.Object && e.TryGetProperty(name, out var v) && v.ValueKind == JsonValueKind.String ? v.GetString() : null;
            string id = (Text("id") ?? "").Trim();
            string? redirect = Text("redirectUri")?.Trim();
            string? secretFile = Text("secretFile")?.Trim();
            string? url = Text("url")?.Trim();
            UserRole role = UserRole.Observer;
            bool hasMinRole = false;
            string? problem = !ClientIdPattern.IsMatch(id) ? "identifiant illisible (minuscules, chiffres, . _ -)"
                : clients.Any(c => c.Id == id) ? "identifiant deja declare"
                : !IsHttpAddress(redirect) ? "redirectUri doit etre une adresse http(s) complete, sans fragment"
                : string.IsNullOrWhiteSpace(secretFile) ? "secretFile manquant"
                : url is { Length: > 0 } && !IsHttpAddress(url) ? "url doit etre une adresse http(s) complete"
                : Text("minRole") is { Length: > 0 } r && !(hasMinRole = Enum.TryParse(r, ignoreCase: true, out role) && Enum.IsDefined(role)) ? "minRole inconnu (Observer, Host, Programmer, Admin)"
                : null;
            if (problem is not null)
            {
                log.LogError("OIDC : application {Client} ignoree : {Reason}", ClientIdPattern.IsMatch(id) ? id : "n° " + index.ToString(CultureInfo.InvariantCulture), problem);
                continue;
            }
            if (hasMinRole && role > UserRole.Observer)
                log.LogWarning("OIDC : application {Client} : minRole {Role} encore lu, en plus du droit {Permission} ; a remplacer par des regles sur ce droit (ADR-0059)", id, role, Perm.Application(id));
            clients.Add(new OidcClient(id, redirect!, secretFile!, hasMinRole && role > UserRole.Observer ? role : null, Text("label")?.Trim(), url is { Length: > 0 } ? url : null));
        }
        return clients;
    }

    private static bool IsHttpAddress(string? value)
        => Uri.TryCreate(value, UriKind.Absolute, out var uri) && (uri.Scheme == Uri.UriSchemeHttps || uri.Scheme == Uri.UriSchemeHttp)
            && uri.Fragment.Length == 0 && uri.UserInfo.Length == 0 && !value!.Contains('#') && !value.Any(c => char.IsWhiteSpace(c) || char.IsControl(c));
}
