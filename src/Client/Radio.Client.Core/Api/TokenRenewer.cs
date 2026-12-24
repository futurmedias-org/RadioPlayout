using System.Net;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;

namespace Radio.Client.Core.Api;

/// <summary>
/// Renouvellement proactif du jeton d'API tant que le poste tourne (ADR-0016, complement du 2026-09-26). Seuil : il reste moins d'un tiers
/// de la duree de vie ou moins de 30 minutes, le premier des deux atteint, sans jamais renouveler avant la moitie de la duree de vie (jetons
/// courts : pas de boucle). Une session reprise dont le jeton est deja sous le seuil est renouvelee tout de suite. Echec reseau : nouvel essai
/// avec recul (30 s, 1 min, 2 min, 4 min, puis 5 min) tant que le jeton est valide. 401 : l'ApiClient declare la session expiree
/// (<see cref="ApiClient.SessionExpired"/>) et le renouvellement s'arrete jusqu'a la connexion suivante (<see cref="ApiClient.SessionRestored"/>).
/// Serveur sans l'endpoint (404 / 405, contrat &lt; 1.3) : arret, le jeton va jusqu'a sa fin et l'appel refuse suivant expire la session.
/// Chaque jeton neuf (d'ici ou d'un rejeu apres 401) est reecrit dans <see cref="ClientConfig.SessionToken"/>.
/// Horloge et attente injectables : les tests pilotent <see cref="StepAsync"/> sans attendre.
/// </summary>
public sealed class TokenRenewer : IAsyncDisposable
{
    public static readonly TimeSpan MinimumRemaining = TimeSpan.FromMinutes(30);
    public static readonly TimeSpan FirstRetryDelay = TimeSpan.FromSeconds(30);
    public static readonly TimeSpan MaxRetryDelay = TimeSpan.FromMinutes(5);
    /// <summary>Plus longue attente entre deux evaluations : une mise en veille du poste ou un saut d'horloge est rattrape.</summary>
    public static readonly TimeSpan MaxWait = TimeSpan.FromMinutes(10);
    /// <summary>Plus courte attente : jamais d'evaluation en rafale.</summary>
    public static readonly TimeSpan MinWait = TimeSpan.FromMilliseconds(500);
    /// <summary>Duree de vie supposee d'un jeton repris sans date d'emission (celle du serveur par defaut).</summary>
    public static readonly TimeSpan AssumedLifetime = TimeSpan.FromHours(12);

    private readonly ApiClient _api;
    private readonly ClientConfig? _config;
    private readonly IClock _clock;
    private readonly ILogger _log;
    private readonly Action<Action> _post;
    private readonly Func<TimeSpan, CancellationToken, Task> _delay;
    private readonly CancellationTokenSource _cts = new();
    private readonly SemaphoreSlim _restored = new(0, 1);
    private readonly object _gate = new();
    private Task? _loop;
    private int _failures;

    /// <param name="config">Configuration du poste : chaque jeton neuf y est reecrit (SessionToken) et enregistre ; null = rien d'ecrit.</param>
    /// <param name="post">Marshaling de l'ecriture de la configuration (thread UI dans l'application) ; par defaut sur place.</param>
    /// <param name="delay">Attente entre deux evaluations (tests) ; par defaut Task.Delay.</param>
    public TokenRenewer(ApiClient api, ClientConfig? config = null, IClock? clock = null, ILogger? log = null, Action<Action>? post = null, Func<TimeSpan, CancellationToken, Task>? delay = null)
    {
        _api = api;
        _config = config;
        _clock = clock ?? SystemClock.Instance;
        _log = log ?? NullLogger.Instance;
        _post = post ?? (a => a());
        _delay = delay ?? ((t, ct) => Task.Delay(t, ct));
        api.TokenRenewed += OnTokenRenewed;
        api.SessionRestored += OnSessionRestored;
    }

    /// <summary>Renouvellements faits par ce service (les rejeux apres 401 ne comptent pas).</summary>
    public int Renewals { get; private set; }
    /// <summary>Echecs reseau consecutifs (recul en cours).</summary>
    public int ConsecutiveFailures => Volatile.Read(ref _failures);
    /// <summary>Derniere chose notable (renouvele jusqu'a, echec, arret et pourquoi) : journal et tests.</summary>
    public string? LastMessage { get; private set; }

    /// <summary>Reste sous lequel on renouvelle : max(duree / 3, min(30 min, duree / 2)).</summary>
    public static TimeSpan Threshold(TimeSpan lifetime)
    {
        if (lifetime <= TimeSpan.Zero) return TimeSpan.Zero;
        var third = lifetime / 3;
        var half = lifetime / 2;
        var floor = MinimumRemaining < half ? MinimumRemaining : half;
        return third > floor ? third : floor;
    }

    /// <summary>Instant du renouvellement d'un jeton : expiration moins le seuil ; sans date d'emission, <see cref="AssumedLifetime"/>.</summary>
    public static DateTime DueUtc(DateTime? issuedUtc, DateTime expiresUtc)
    {
        var lifetime = issuedUtc is { } issued && expiresUtc > issued ? expiresUtc - issued : AssumedLifetime;
        return expiresUtc - Threshold(lifetime);
    }

    /// <summary>Recul apres <paramref name="failures"/> echecs consecutifs : 30 s, 1 min, 2 min, 4 min, puis 5 min.</summary>
    public static TimeSpan RetryDelay(int failures)
    {
        double seconds = FirstRetryDelay.TotalSeconds * Math.Pow(2, Math.Clamp(failures - 1, 0, 10));
        return TimeSpan.FromSeconds(Math.Min(seconds, MaxRetryDelay.TotalSeconds));
    }

    /// <summary>Le jeton de <paramref name="api"/> est a renouveler maintenant (expiration inconnue : oui, c'est le moyen de la connaitre).</summary>
    public static bool IsDue(ApiClient api, DateTime nowUtc)
        => api.Token is not null && (api.ExpiresUtc is not { } expires || nowUtc >= DueUtc(api.IssuedUtc, expires));

    /// <summary>
    /// Reprise de session (ecran de connexion) : renouvelle tout de suite un jeton deja sous le seuil. Faux seulement si le serveur refuse
    /// (401 : jeton expire, compte desactive) ; serveur sans l'endpoint ou injoignable : vrai, le jeton repris reste utilisable.
    /// </summary>
    public static async Task<bool> RenewIfDueAsync(ApiClient api, DateTime? nowUtc = null, CancellationToken ct = default)
    {
        if (!IsDue(api, nowUtc ?? DateTime.UtcNow)) return true;
        try { await api.RefreshAsync(ct); return true; }
        catch (ApiException ex) when (ex.IsUnauthorized) { return false; }
        catch (Exception ex) when (ex is ApiException or HttpRequestException or IOException || (ex is OperationCanceledException && !ct.IsCancellationRequested)) { return true; }
    }

    /// <summary>Lance la boucle (une seule pour la vie du service ; elle se met en attente quand la session expire et repart a la reconnexion).</summary>
    public void Start()
    {
        lock (_gate)
        {
            if (_cts.IsCancellationRequested || _loop is not null) return;
            _loop = Task.Run(() => LoopAsync(_cts.Token));
        }
    }

    private async Task LoopAsync(CancellationToken ct)
    {
        while (!ct.IsCancellationRequested)
        {
            TimeSpan? wait;
            try { wait = await StepAsync(ct); }
            catch (OperationCanceledException) when (ct.IsCancellationRequested) { return; }
            catch (Exception ex)
            {
                _log.LogWarning("Renouvellement du jeton : {Error}", ex.Message);
                wait = FirstRetryDelay;
            }
            try
            {
                if (wait is { } w) await _delay(w, ct);
                else await _restored.WaitAsync(ct); // plus rien a faire jusqu'a une nouvelle connexion
            }
            catch (OperationCanceledException) { return; }
        }
    }

    /// <summary>
    /// Une evaluation : renouvelle si c'est l'heure et rend l'attente avant la suivante ; null = plus rien a faire tant qu'une nouvelle
    /// connexion n'a pas eu lieu (session expiree, jeton arrive a sa fin sans renouvellement, serveur sans l'endpoint).
    /// </summary>
    public async Task<TimeSpan?> StepAsync(CancellationToken ct = default)
    {
        if (_api.IsSessionExpired) return Stop("session expirée : reconnexion nécessaire");
        if (_api.Token is null) return Stop("aucune session ouverte");
        var now = _clock.UtcNow;
        if (_api.ExpiresUtc is { } expires)
        {
            if (now >= expires) return Stop("jeton arrivé à expiration sans renouvellement : le prochain appel refusé expirera la session");
            var due = DueUtc(_api.IssuedUtc, expires);
            if (now < due) return Clamp(due - now);
        }
        try
        {
            await _api.RefreshAsync(ct);
            Renewals++;
            Volatile.Write(ref _failures, 0);
            LastMessage = _api.ExpiresUtc is { } e ? $"jeton renouvelé jusqu'au {e:yyyy-MM-dd HH:mm:ss} UTC" : "jeton renouvelé";
            _log.LogInformation("Jeton d'API renouvelé ({Message})", LastMessage);
            return _api.ExpiresUtc is { } next ? Clamp(DueUtc(_api.IssuedUtc, next) - _clock.UtcNow) : MaxWait;
        }
        catch (ApiException ex) when (ex.IsUnauthorized)
        {
            return Stop("renouvellement refusé (" + ex.Message + ") : session expirée");
        }
        catch (ApiException ex) when (ex.Status is HttpStatusCode.NotFound or HttpStatusCode.MethodNotAllowed)
        {
            return Stop("serveur sans renouvellement (contrat antérieur à 1.3) : le jeton ira jusqu'à son expiration");
        }
        catch (ApiException ex) when ((int)ex.Status is >= 400 and < 500)
        {
            return Stop("renouvellement refusé : " + ex.Message);
        }
        catch (OperationCanceledException) when (ct.IsCancellationRequested) { throw; }
        catch (Exception ex)
        {
            int failures = Interlocked.Increment(ref _failures);
            var backoff = RetryDelay(failures);
            LastMessage = $"renouvellement impossible ({ex.Message}) : nouvel essai dans {backoff.TotalSeconds:0} s";
            _log.LogWarning("Jeton d'API : {Message}", LastMessage);
            // Tant que le jeton est valide : on n'attend pas au-dela de sa fin (l'essai suivant constatera l'expiration et s'arretera).
            var remaining = _api.ExpiresUtc is { } end ? end - _clock.UtcNow : backoff;
            return Clamp(backoff < remaining ? backoff : remaining);
        }
    }

    private TimeSpan? Stop(string why)
    {
        if (LastMessage != why) _log.LogInformation("Renouvellement du jeton suspendu : {Reason}", why);
        LastMessage = why;
        return null;
    }

    private static TimeSpan Clamp(TimeSpan wait) => wait < MinWait ? MinWait : wait > MaxWait ? MaxWait : wait;

    private void OnTokenRenewed(string token, DateTime expiresUtc)
    {
        Volatile.Write(ref _failures, 0);
        if (_config is { } config) _post(() => config.RememberSessionToken(token));
    }

    private void OnSessionRestored()
    {
        Volatile.Write(ref _failures, 0);
        try { if (_restored.CurrentCount == 0) _restored.Release(); }
        catch (SemaphoreFullException) { }
        catch (ObjectDisposedException) { }
    }

    public async ValueTask DisposeAsync()
    {
        _api.TokenRenewed -= OnTokenRenewed;
        _api.SessionRestored -= OnSessionRestored;
        _cts.Cancel();
        Task? loop;
        lock (_gate) loop = _loop;
        if (loop is not null) { try { await loop; } catch (Exception) { } }
        _cts.Dispose();
        _restored.Dispose();
    }
}
