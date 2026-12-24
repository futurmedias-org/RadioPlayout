using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>
/// Rend un fichier de la mediatheque lisible depuis le poste : correspondance de chemins (lettre reseau SMB) quand elle
/// est configuree et que le fichier y est visible, sinon telechargement HTTP par l'API dans le cache local (une fois,
/// atomique). Utilise par l'editeur de cue (pre-ecoute) et le voice tracking (ecoute du precedent et du suivant).
/// </summary>
public sealed class MediaLocalizer
{
    private readonly ApiClient _api;
    private readonly PathMapping? _mapping;
    private readonly string _dir;
    private readonly Dictionary<long, Task<string>> _inFlight = new();
    private readonly object _gate = new();

    public MediaLocalizer(ApiClient api, PathMapping? mapping, string cacheDirectory)
    {
        _api = api;
        _mapping = mapping;
        _dir = cacheDirectory;
    }

    public string LocalPathFor(long mediaItemId, string serverPath) => Path.Combine(_dir, $"media-{mediaItemId}{Path.GetExtension(serverPath)}");

    /// <summary>Chemin local pret a lire ; leve si ni le partage ni le telechargement n'aboutissent.</summary>
    public Task<string> EnsureAsync(long mediaItemId, string serverPath, CancellationToken ct = default)
    {
        if (_mapping is not null)
        {
            string mapped = _mapping.Map(serverPath);
            if (File.Exists(mapped)) return Task.FromResult(mapped);
        }
        if (File.Exists(serverPath)) return Task.FromResult(serverPath);
        lock (_gate)
        {
            if (_inFlight.TryGetValue(mediaItemId, out var t)) return t;
            var task = DownloadAsync(mediaItemId, serverPath, ct);
            _inFlight[mediaItemId] = task;
            _ = task.ContinueWith(_ => { lock (_gate) _inFlight.Remove(mediaItemId); }, TaskScheduler.Default);
            return task;
        }
    }

    private async Task<string> DownloadAsync(long mediaItemId, string serverPath, CancellationToken ct)
    {
        string local = LocalPathFor(mediaItemId, serverPath);
        if (File.Exists(local) && new FileInfo(local).Length > 0) return local;
        await _api.DownloadMediaAsync(mediaItemId, local, ct);
        return local;
    }
}

/// <summary>Magasin de cues qui remplace le chemin serveur par un chemin lisible localement (pour la pre-ecoute).</summary>
public sealed class LocalizingCueStore : ICueStore
{
    private readonly ICueStore _inner;
    private readonly MediaLocalizer _localizer;

    public LocalizingCueStore(ICueStore inner, MediaLocalizer localizer) { _inner = inner; _localizer = localizer; }

    public async Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default)
    {
        var dto = await _inner.GetAsync(mediaItemId, ct);
        if (dto is null || string.IsNullOrEmpty(dto.FilePath)) return dto;
        try { return dto with { FilePath = await _localizer.EnsureAsync(mediaItemId, dto.FilePath, ct) }; }
        catch (Exception) { return dto; } // pre-ecoute indisponible, l'edition des marqueurs reste possible
    }

    public Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default) => _inner.SaveAsync(mediaItemId, manual, ct);

    public string? NoneUnavailableReason => _inner.NoneUnavailableReason;
}
