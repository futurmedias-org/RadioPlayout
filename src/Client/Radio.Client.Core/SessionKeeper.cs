using Radio.Client.Core.Api;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>Ce que « Rester connecté » a pu garder a l'ouverture d'une session.</summary>
public enum KeepOutcome
{
    /// <summary>Case decochee : rien n'est garde, le prochain demarrage redemande le mot de passe.</summary>
    NotAsked,
    /// <summary>Jeton de renouvellement garde (serveur 1.23) : le poste se rouvrira sans mot de passe.</summary>
    Kept,
    /// <summary>Serveur anterieur a 1.23 : seul le jeton porteur est garde, jusqu'a sa fin (12 h sans renouvellement).</summary>
    KeptUntilTokenEnds,
    /// <summary>Le serveur refuse « Rester connecté » (RADIO_SESSION_REMEMBER=off) : rien n'est garde.</summary>
    RefusedByServer,
    /// <summary>Le fichier n'a pas pu s'ecrire : la session reste ouverte, elle ne survivra pas au redemarrage.</summary>
    NotWritten,
}

/// <summary>
/// « Rester connecté » (contrat 1.23, ADR-0016 complement du 2026-11-07) : decide ce que le poste garde a chaque ouverture de session, le garde dans le coffre (<see cref="SessionVault"/>), le suit
/// quand un jeton porteur garde se renouvelle, et l'oublie a la deconnexion. Le mot de passe n'y passe jamais.
/// </summary>
public sealed class SessionKeeper : IDisposable
{
    private readonly ClientConfig _config;
    private readonly Func<DateTime> _now;
    private RememberedSession? _kept;

    public SessionKeeper(ClientConfig config, SessionVault? vault = null, Func<DateTime>? utcNow = null)
    {
        _config = config;
        Vault = vault ?? SessionVault.For(config);
        _now = utcNow ?? (() => DateTime.UtcNow);
        config.SessionTokenRenewed += OnTokenRenewed;
    }

    public SessionVault Vault { get; }

    /// <summary>La session gardee pour le serveur configure ; une session d'un autre serveur est oubliee. Un jeton laisse en clair par un poste anterieur passe d'abord dans le coffre.</summary>
    public RememberedSession? Load()
    {
        if (_config.TakeLegacySessionToken() is { } legacy)
        {
            // Poste anterieur : son jeton etait en clair dans client.json et se reprenait au demarrage. Il passe dans le coffre, la case reste cochee, et le fichier se reecrit sans lui.
            if (_config.HasServer && _config.LastUser is { Length: > 0 } user)
            {
                Vault.Save(new RememberedSession(_config.ServerUrl, user, null, legacy, _now()));
                _config.StaySignedIn = true;
            }
            try { _config.Save(); } catch (Exception ex) when (ex is IOException or UnauthorizedAccessException) { }
        }
        var session = Vault.Load();
        if (session is not null && !session.IsFor(_config.ServerUrl))
        {
            Vault.Clear();
            session = null;
        }
        _kept = session;
        return session;
    }

    /// <summary>Le jeton de renouvellement garde, pour la deconnexion ; null sans session gardee par lui.</summary>
    public string? RenewalToken => _kept?.RenewalToken;

    /// <summary>
    /// Une session vient de s'ouvrir par le mot de passe (et le code) : garde ce que la case demande. Serveur 1.23 : le jeton de renouvellement de la reponse ; serveur plus ancien : le jeton
    /// porteur, suivi a chaque renouvellement. La case est retenue pour la prochaine fois.
    /// </summary>
    public KeepOutcome Opened(ApiClient api, LoginResponse response, bool staySignedIn)
    {
        _config.StaySignedIn = staySignedIn;
        if (!staySignedIn)
        {
            Forget();
            return KeepOutcome.NotAsked;
        }
        string server = api.BaseAddress.ToString().TrimEnd('/');
        string user = response.User.Username;
        RememberedSession session;
        KeepOutcome outcome;
        if (response.RenewalToken is { Length: > 0 } renewal) (session, outcome) = (new RememberedSession(server, user, renewal, null, _now()), KeepOutcome.Kept);
        else if (!api.ServerHasSessions) (session, outcome) = (new RememberedSession(server, user, null, response.Token, _now()), KeepOutcome.KeptUntilTokenEnds);
        else
        {
            Forget();
            return KeepOutcome.RefusedByServer;
        }
        if (!Vault.Save(session))
        {
            _kept = null;
            return KeepOutcome.NotWritten;
        }
        _kept = session;
        return outcome;
    }

    /// <summary>« Se déconnecter », session terminee par le serveur, case decochee : plus rien de garde.</summary>
    public void Forget()
    {
        _kept = null;
        Vault.Clear();
    }

    /// <summary>Un jeton porteur garde (serveur anterieur a 1.23) suit ses renouvellements : un redemarrage reprend avec le dernier.</summary>
    private void OnTokenRenewed(string token)
    {
        if (_kept is not { RenewalToken: null } kept) return;
        var next = kept with { BearerToken = token, SavedUtc = _now() };
        if (Vault.Save(next)) _kept = next;
    }

    public void Dispose() => _config.SessionTokenRenewed -= OnTokenRenewed;
}
