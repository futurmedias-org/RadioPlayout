using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Marqueurs de demonstration des elements de la mediatheque (cle = identifiant de media, comme l'API du serveur) : l'editeur de cue ouvert
/// depuis la mediatheque de demonstration lit ici, sans confondre un media avec une ligne de playlist qui porterait le meme numero
/// (<see cref="DemoCueStore"/> est indexe par ligne). Marqueurs automatiques = ceux de la fiche, onde synthetique deterministe ; un element
/// jamais analyse (sans sonie) n'a pas d'onde, comme sur un vrai serveur. Les surcharges manuelles vivent le temps de la session.
/// </summary>
public sealed class DemoMediaCueStore : ICueStore
{
    private readonly IMediaStore _media;
    private readonly Dictionary<long, MediaCueDto> _items = new();

    public DemoMediaCueStore(IMediaStore media) => _media = media;

    public async Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default)
    {
        if (_items.TryGetValue(mediaItemId, out var known)) return known;
        var d = await _media.DetailAsync(mediaItemId, ct);
        if (d is null) return null;
        int duration = Math.Max(1000, d.DurationMs);
        var auto = d.Cues with { CueOutMs = d.Cues.CueOutMs ?? duration };
        var wave = d.LoudnessLufs is null ? null : new WaveformDto(duration, 20, DemoCueStore.SynthesizePeaks((int)(mediaItemId * 104_729 % int.MaxValue), duration));
        var dto = new MediaCueDto(d.Id, d.Title, d.Artist, d.FilePath, duration, auto, ManualCuesDto.Empty, CueRules.Effective(auto, ManualCuesDto.Empty, duration),
            d.LoudnessLufs, d.ReplayGainDb, wave);
        _items[mediaItemId] = dto;
        return dto;
    }

    public async Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default)
    {
        var d = await GetAsync(mediaItemId, ct) ?? throw new InvalidOperationException($"élément #{mediaItemId} introuvable");
        manual = DemoCueStore.KeepNone(manual, d.Manual);
        var effective = CueRules.Effective(d.Auto, manual, d.DurationMs);
        var errors = CueRules.Validate(effective, d.DurationMs);
        if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));
        var saved = d with { Manual = manual, Effective = effective };
        _items[mediaItemId] = saved;
        return saved;
    }
}
