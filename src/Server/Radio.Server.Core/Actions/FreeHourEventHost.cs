using System.Globalization;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;

namespace Radio.Server.Core.Actions;

/// <summary>
/// Evenements a heure fixe pendant une heure libre (complement ADR-0011 du 2026-11-17) : un evenement ne coupe jamais une heure libre a
/// l'antenne. Pendant qu'une ligne d'une heure libre joue (ou une ligne hors log qui la suit : ecran insere, ajout a la main), une action d'un evenement tire a son
/// heure qui couperait l'antenne est adaptee, avec un incident « programmation » qui le dit :
/// <list type="bullet">
/// <item>insertion a heure fixe (InsertList d'un ecran « à heure fixe », InsertMedia, InsertFromSource, InsertHook avec timing=Hard) : <b>decalee</b>, inseree a
/// sa position sans heure fixe : elle passe apres la ligne a l'antenne (position Top), comme un ecran « après la ligne » ; pendant le debordement, c'est la fin
/// de l'emission, donc la reprise. Rien n'est perdu, la garde de recalage compte l'ecran dans la fin de l'heure libre ;</item>
/// <item>PlayNext, Fade, Stop, SkipNext, Resume : <b>sautees</b> (elles couperaient ou sauteraient une ligne de l'heure libre).</item>
/// </list>
/// Le reste passe tel quel : insertions sans heure fixe (elles ne coupent rien), SetMode, Log, cartouches, et tout ce qui ne vient pas d'un evenement tire a son
/// heure (bouton, raccourci, GPIO, REST, « tirer maintenant », ligne Commande de la playlist) : c'est un geste voulu. Sans heure libre a l'antenne, rien ne change ;
/// la question n'est posee que pour une action d'evenement qui couperait. Une erreur de lecture laisse l'action passer comme avant.
/// </summary>
public sealed class FreeHourEventHost : IActionHost
{
    /// <summary>Evenement en cours d'execution dans ce flot (pose par <see cref="EnterEvent"/> juste avant ses actions), null ailleurs.</summary>
    private static readonly AsyncLocal<FiredEvent?> Firing = new();

    private sealed record FiredEvent(string Name, DateTime NominalUtc);

    private readonly IActionHost _inner;
    private readonly Func<CancellationToken, Task<DateTime?>> _freeHourOnAir;
    private readonly Action<IncidentDto> _incident;
    private readonly TimeZoneInfo _tz;
    private readonly Func<DateTime> _utcNow;
    private readonly ILogger _log;

    /// <summary>
    /// Delai de la question « heure libre a l'antenne ? » (une lecture en memoire dans le cas courant, en base seulement pour une heure que le chargeur ne connait
    /// pas encore). Au-dela, l'action passe telle quelle, comme avant : une heure libre chargee par le chargeur, marquee par un poste ou deja vue par la garde de
    /// recalage est toujours connue en memoire ; une heure qui ne l'est pas encore n'est presque jamais libre, et une station sans heure libre doit jouer
    /// exactement comme avant. Jamais d'attente plus longue sur le fil des actions.
    /// </summary>
    public static readonly TimeSpan DefaultLookupTimeout = TimeSpan.FromMilliseconds(1500);

    private readonly TimeSpan _lookupTimeout;

    /// <param name="freeHourOnAir">Debut de l'heure libre a l'antenne, null sinon (<see cref="Scheduling.LogLoader.FreeHourOnAirAsync"/>).</param>
    /// <param name="lookupTimeout">Delai de la question (<see cref="DefaultLookupTimeout"/> par defaut).</param>
    public FreeHourEventHost(IActionHost inner, Func<CancellationToken, Task<DateTime?>> freeHourOnAir, Action<IncidentDto> incident, TimeZoneInfo tz,
        Func<DateTime>? utcNow = null, ILogger? log = null, TimeSpan? lookupTimeout = null)
    {
        _inner = inner;
        _freeHourOnAir = freeHourOnAir;
        _incident = incident;
        _tz = tz;
        _utcNow = utcNow ?? (() => DateTime.UtcNow);
        _log = log ?? NullLogger.Instance;
        _lookupTimeout = lookupTimeout ?? DefaultLookupTimeout;
    }

    /// <summary>
    /// A brancher sur <see cref="ActionEngine.EventFired"/> : leve dans le flot de l'evenement juste avant l'execution de ses actions (methode synchrone : la
    /// valeur reste posee pour ce flot, et pour lui seul ; les liaisons et les commandes ont leur propre flot).
    /// </summary>
    public static void EnterEvent(ScheduledEvent e, DateTime nominalUtc) => Firing.Value = new FiredEvent(e.Name, nominalUtc);

    /// <summary>
    /// Heure libre a l'antenne quand une action de l'evenement en cours couperait, null sinon (pas d'evenement, pas d'heure libre, lecture en echec ou plus
    /// longue que le delai : l'action passe telle quelle).
    /// </summary>
    private async Task<(FiredEvent Event, DateTime Free)?> GuardAsync(CancellationToken ct)
    {
        if (Firing.Value is not { } fired) return null;
        using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
        try { return await _freeHourOnAir(cts.Token).WaitAsync(_lookupTimeout, ct).ConfigureAwait(false) is { } f ? (fired, f) : null; }
        catch (TimeoutException)
        {
            cts.Cancel();
            _log.LogWarning("Heure libre a l'antenne : pas de reponse en {Ms} ms pour l'evenement {Event}, action executee telle quelle", (int)_lookupTimeout.TotalMilliseconds, fired.Name);
            return null;
        }
        catch (Exception ex) when (ex is not OperationCanceledException || !ct.IsCancellationRequested)
        {
            _log.LogWarning("Heure libre a l'antenne inconnue pour l'evenement {Event} ({Error}) : action executee telle quelle", fired.Name, ex.Message);
            return null;
        }
    }

    private string Local(DateTime utc, string format) => TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), _tz).ToString(format, CultureInfo.InvariantCulture);

    private void Trace(FiredEvent fired, DateTime free, string what)
    {
        string message = $"Événement « {fired.Name} » de {Local(fired.NominalUtc, "HH:mm")} pendant l'heure libre de {Local(free, "HH")} h : {what}";
        _log.LogInformation("{Message}", message);
        try { _incident(new IncidentDto(_utcNow(), "programmation", message, null, "server")); }
        catch (Exception ex) { _log.LogWarning("Incident non transmis : {Error}", ex.Message); }
    }

    /// <summary>
    /// Insertion a heure fixe pendant une heure libre : sans heure fixe, apres la ligne a l'antenne. Une position « fin » devient « apres la ligne a l'antenne »
    /// (Top) : a la fin de la playlist, derriere l'heure suivante deja chargee, l'ecran passerait tres tard ou serait saute a un top. Rend le timing, l'heure et
    /// la position a utiliser.
    /// </summary>
    private async Task<(EntryTiming Timing, DateTime? At, InsertPosition Position)> InsertTimingAsync(EntryTiming timing, DateTime? at, InsertPosition position, string what, CancellationToken ct)
    {
        if (timing != EntryTiming.Hard || await GuardAsync(ct) is not { } g) return (timing, at, position);
        Trace(g.Event, g.Free, $"{what} passe sans heure fixe, à sa place dans la playlist (après la ligne à l'antenne) : il ne coupe pas l'heure libre.");
        return (EntryTiming.Normal, null, position == InsertPosition.End ? InsertPosition.Top : position);
    }

    /// <summary>Action qui couperait l'antenne : vrai si elle doit etre sautee (evenement pendant une heure libre), avec sa trace.</summary>
    private bool Skip(string kind)
    {
        if (Firing.Value is null) return false;
        // Methode synchrone de l'interface : la question se pose rarement (evenement qui coupe), se repond en memoire dans le cas courant et n'attend jamais plus
        // que le delai (GuardAsync).
        var g = GuardAsync(CancellationToken.None).GetAwaiter().GetResult();
        if (g is not { } guard) return false;
        Trace(guard.Event, guard.Free, $"« {kind} » n'est pas exécuté : il couperait l'heure libre, qui passe en entier.");
        return true;
    }

    public async Task InsertMediaAsync(long? mediaItemId, string? filePath, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
    {
        var (t, at, p) = await InsertTimingAsync(timing, fixedTimeUtc, position, "l'élément inséré", ct);
        await _inner.InsertMediaAsync(mediaItemId, filePath, p, t, at, ct);
    }

    public Task InsertMediaAtAsync(long mediaItemId, int index, CancellationToken ct) => _inner.InsertMediaAtAsync(mediaItemId, index, ct);

    public async Task InsertHookAsync(int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
    {
        var (t, at, p) = await InsertTimingAsync(timing, fixedTimeUtc, position, "l'élément « extraits à venir »", ct);
        await _inner.InsertHookAsync(count, p, t, at, ct);
    }

    public async Task<int> InsertFromSourceAsync(int? categoryId, int? virtualFolderId, int count, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, CancellationToken ct)
    {
        var (t, at, p) = await InsertTimingAsync(timing, fixedTimeUtc, position, "le tirage inséré", ct);
        return await _inner.InsertFromSourceAsync(categoryId, virtualFolderId, count, p, t, at, ct);
    }

    public async Task<int> InsertListAsync(string list, InsertPosition position, EntryTiming timing, DateTime? fixedTimeUtc, DateTime nominalUtc, CancellationToken ct)
    {
        var (t, at, p) = await InsertTimingAsync(timing, fixedTimeUtc, position, $"l'écran « {list} »", ct);
        return await _inner.InsertListAsync(list, p, t, at, nominalUtc, ct);
    }

    public void PlayNext() { if (!Skip("PlayNext")) _inner.PlayNext(); }
    public void Fade(TimeSpan? fade) { if (!Skip("Fade")) _inner.Fade(fade); }
    public void Stop(bool fade) { if (!Skip("Stop")) _inner.Stop(fade); }
    public void SkipNext() { if (!Skip("SkipNext")) _inner.SkipNext(); }
    public void Resume() { if (!Skip("Resume")) _inner.Resume(); }
    public void SetMode(PlayoutMode mode) => _inner.SetMode(mode);
    public void TriggerCart(string? page, int index) => _inner.TriggerCart(page, index);
    public void StopCarts(bool fade) => _inner.StopCarts(fade);
    public void Log(string level, string message) => _inner.Log(level, message);
}
