using System.Collections.Concurrent;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Server.Data;

namespace Radio.Server.Core;

/// <summary>
/// Ecriture differee vers la base. L'antenne n'attend jamais la base : les operations sont mises en file et
/// rejouees dans l'ordre ; si MariaDB tombe, la file grossit (bornee), l'etat passe en degrade et tout est
/// rejoue au retour. Une operation qui echoue reste en tete de file, sauf si la base a repondu en la refusant
/// (<see cref="DbErrors.IsRefusedWrite"/>) : apres quelques essais elle est ecartee et journalisee, sinon elle bloquerait tout ce qui
/// la suit (playlist, as-run, incidents) jusqu'au redemarrage, et la base passerait pour injoignable alors qu'elle repond.
/// </summary>
public sealed class DurableWriter : IAsyncDisposable
{
    /// <summary>Essais d'une ecriture que la base refuse avant de l'ecarter (une ligne referencee peut arriver juste apres).</summary>
    private const int MaxRefusals = 3;

    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;
    private readonly ConcurrentQueue<(string Key, Func<RadioDbContext, CancellationToken, Task> Op)> _queue = new();
    private readonly CancellationTokenSource _cts = new();
    private readonly Task _loop;
    private readonly int _maxPending;
    private readonly TimeSpan _interval;
    private volatile bool _degraded;
    private volatile string? _lastError;
    private long _written, _dropped;

    public DurableWriter(Func<RadioDbContext> db, ILogger? log = null, int maxPending = 50_000, TimeSpan? interval = null)
    {
        _db = db;
        _log = log ?? NullLogger.Instance;
        _maxPending = maxPending;
        _interval = interval ?? TimeSpan.FromMilliseconds(250);
        _loop = Task.Run(LoopAsync);
    }

    public bool IsDegraded => _degraded;
    public string? LastError => _lastError;
    public int PendingCount => _queue.Count;
    public long Written => Interlocked.Read(ref _written);
    public long Dropped => Interlocked.Read(ref _dropped);
    public event Action<bool>? DegradedChanged;

    public void Enqueue(string key, Func<RadioDbContext, CancellationToken, Task> op)
    {
        if (_queue.Count >= _maxPending)
        {
            Interlocked.Increment(ref _dropped);
            _log.LogError("File d'ecriture saturee ({Max}) : operation {Key} perdue", _maxPending, key);
            return;
        }
        _queue.Enqueue((key, op));
    }

    /// <summary>
    /// Attend que tout ce qui est en file soit ecrit : vrai seulement si la file est vide dans le delai et qu'aucune ecriture n'a ete ecartee par la base
    /// (ou perdue, file saturee) pendant l'attente : une ecriture refusee n'est pas une ecriture faite.
    /// </summary>
    public async Task<bool> FlushWrittenAsync(TimeSpan timeout)
    {
        long dropped = Dropped;
        return await FlushAsync(timeout) && Dropped == dropped;
    }

    /// <summary>Vide la file (tests, arret propre). Retourne false si la base est toujours injoignable.</summary>
    public async Task<bool> FlushAsync(TimeSpan timeout)
    {
        var deadline = DateTime.UtcNow + timeout;
        while (_queue.Count > 0 && DateTime.UtcNow < deadline) await Task.Delay(50);
        return _queue.IsEmpty;
    }

    private async Task LoopAsync()
    {
        var ct = _cts.Token;
        var backoff = _interval;
        int refusals = 0;
        while (!ct.IsCancellationRequested)
        {
            if (!_queue.TryPeek(out var item))
            {
                try { await Task.Delay(_interval, ct); } catch (OperationCanceledException) { break; }
                continue;
            }
            try
            {
                using var db = _db();
                // On traite par lots sur un seul contexte pour limiter les allers-retours.
                int n = 0;
                while (n < 200 && _queue.TryPeek(out item))
                {
                    await item.Op(db, ct);
                    _queue.TryDequeue(out _);
                    Interlocked.Increment(ref _written);
                    refusals = 0;
                    n++;
                }
                if (_degraded) { _degraded = false; _lastError = null; _log.LogInformation("Base de nouveau joignable, file rejouee"); DegradedChanged?.Invoke(false); }
                backoff = _interval;
            }
            catch (OperationCanceledException) { break; }
            catch (Exception ex) when (DbErrors.IsRefusedWrite(ex))
            {
                // La base repond : ce n'est pas une panne, et insister n'y changera rien.
                if (++refusals >= MaxRefusals)
                {
                    refusals = 0;
                    backoff = _interval;
                    _queue.TryDequeue(out _);
                    Interlocked.Increment(ref _dropped);
                    _log.LogError(ex, "Ecriture {Key} refusee par la base et ecartee : la suite de la file continue", item.Key);
                    continue;
                }
                try { await Task.Delay(backoff, ct); } catch (OperationCanceledException) { break; }
                backoff = TimeSpan.FromMilliseconds(Math.Min(backoff.TotalMilliseconds * 2, 5000));
            }
            catch (Exception ex)
            {
                if (!_degraded) { _degraded = true; _log.LogError(ex, "Base injoignable : passage en mode degrade, {Pending} ecriture(s) en attente", _queue.Count); DegradedChanged?.Invoke(true); }
                _lastError = ex.Message;
                try { await Task.Delay(backoff, ct); } catch (OperationCanceledException) { break; }
                backoff = TimeSpan.FromMilliseconds(Math.Min(backoff.TotalMilliseconds * 2, 5000));
            }
        }
    }

    public async ValueTask DisposeAsync()
    {
        await FlushAsync(TimeSpan.FromSeconds(2));
        _cts.Cancel();
        try { await _loop; } catch (Exception) { }
        _cts.Dispose();
    }
}
