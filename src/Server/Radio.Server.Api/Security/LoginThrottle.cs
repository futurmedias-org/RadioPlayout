using System.Collections.Concurrent;

namespace Radio.Server.Api.Security;

/// <summary>Seuils de la limitation des tentatives de connexion (poste et administration web, ADR-0044).</summary>
public sealed record LoginThrottleOptions(
    /// <summary>Echecs tolérés pour un meme compte depuis une meme adresse dans la fenetre, avant blocage du couple.</summary>
    int MaxFailuresPerAccount = 5,
    /// <summary>Echecs tolérés depuis une meme adresse, tous comptes confondus, avant blocage de l'adresse.</summary>
    int MaxFailuresPerAddress = 20,
    TimeSpan? Window = null,
    TimeSpan? LockFor = null)
{
    public TimeSpan WindowValue => Window ?? TimeSpan.FromMinutes(15);
    public TimeSpan LockForValue => LockFor ?? TimeSpan.FromMinutes(15);
}

/// <summary>
/// Limitation des tentatives de connexion, partagee par <c>POST /api/auth/login</c> et la page de connexion de l'administration web : au-dela
/// de <see cref="LoginThrottleOptions.MaxFailuresPerAccount"/> echecs pour un meme couple adresse + compte, ou de
/// <see cref="LoginThrottleOptions.MaxFailuresPerAddress"/> depuis une meme adresse, dans la fenetre, les essais suivants sont refuses (429)
/// pendant <see cref="LoginThrottleOptions.LockForValue"/>, sans meme verifier le mot de passe. Pas de blocage d'un compte pour toutes les
/// adresses : un tiers pourrait sinon fermer la porte a l'administrateur. Une connexion reussie efface les echecs du couple. En memoire : un
/// redemarrage remet les compteurs a zero (le cout PBKDF2 et le delai de 400 ms par echec restent).
/// </summary>
public sealed class LoginThrottle
{
    private readonly LoginThrottleOptions _o;
    private readonly Func<DateTime> _now;
    private readonly ConcurrentDictionary<string, Bucket> _buckets = new(StringComparer.Ordinal);

    private sealed class Bucket
    {
        public readonly Queue<DateTime> Failures = new();
        public DateTime? LockedUntilUtc;
    }

    public LoginThrottle(LoginThrottleOptions? options = null, Func<DateTime>? utcNow = null)
    {
        _o = options ?? new LoginThrottleOptions();
        _now = utcNow ?? (() => DateTime.UtcNow);
    }

    private static string AddressKey(string? address) => "a:" + (address ?? "?");
    private static string AccountKey(string? address, string? username) => "u:" + (address ?? "?") + "|" + (username ?? "").Trim().ToLowerInvariant();

    /// <summary>Temps d'attente restant si la tentative doit etre refusee sans verification ; null si elle peut avoir lieu.</summary>
    public TimeSpan? RetryAfter(string? address, string? username)
    {
        var now = _now();
        TimeSpan? wait = null;
        foreach (var key in new[] { AccountKey(address, username), AddressKey(address) })
        {
            if (!_buckets.TryGetValue(key, out var b)) continue;
            lock (b)
            {
                if (b.LockedUntilUtc is { } until && until > now && (wait is null || until - now > wait)) wait = until - now;
            }
        }
        return wait;
    }

    /// <summary>Note un echec ; vrai si cet echec declenche un blocage.</summary>
    public bool Failure(string? address, string? username)
    {
        var now = _now();
        bool locked = Record(AccountKey(address, username), _o.MaxFailuresPerAccount, now);
        locked |= Record(AddressKey(address), _o.MaxFailuresPerAddress, now);
        if (_buckets.Count > 10_000) Purge(now);
        return locked;
    }

    /// <summary>Connexion reussie : les echecs du couple adresse + compte sont oublies (ceux de l'adresse restent).</summary>
    public void Success(string? address, string? username) => _buckets.TryRemove(AccountKey(address, username), out _);

    private bool Record(string key, int max, DateTime now)
    {
        var b = _buckets.GetOrAdd(key, _ => new Bucket());
        lock (b)
        {
            while (b.Failures.Count > 0 && now - b.Failures.Peek() > _o.WindowValue) b.Failures.Dequeue();
            b.Failures.Enqueue(now);
            if (b.Failures.Count < Math.Max(1, max)) return false;
            b.LockedUntilUtc = now + _o.LockForValue;
            b.Failures.Clear();
            return true;
        }
    }

    private void Purge(DateTime now)
    {
        foreach (var (key, b) in _buckets)
        {
            lock (b)
            {
                bool stale = (b.LockedUntilUtc is null || b.LockedUntilUtc < now) && (b.Failures.Count == 0 || now - b.Failures.Peek() > _o.WindowValue);
                if (stale) _buckets.TryRemove(key, out _);
            }
        }
    }

    /// <summary>« 3 min », « 45 s » : delai a afficher.</summary>
    public static string Describe(TimeSpan wait) => wait.TotalSeconds >= 90 ? $"{Math.Ceiling(wait.TotalMinutes):0} min" : $"{Math.Max(1, Math.Ceiling(wait.TotalSeconds)):0} s";
}
