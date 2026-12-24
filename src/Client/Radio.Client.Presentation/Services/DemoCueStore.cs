using Radio.Client.Core;
using Radio.Contracts;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Presentation.Services;

/// <summary>
/// Magasin de marqueurs en memoire pour la maquette (jalon 1-4) : forme d'onde synthetique deterministe,
/// marqueurs automatiques plausibles, surcharges manuelles conservees le temps de la session.
/// Remplace par l'API du serveur au jalon 11.
/// </summary>
public sealed class DemoCueStore : ICueStore
{
    private readonly Dictionary<long, MediaCueDto> _items = new();

    public void Register(PlaylistItemViewModel item, string? filePath = null)
    {
        int duration = (int)item.Duration.TotalMilliseconds;
        var peaks = SynthesizePeaks((int)item.Id * 7919, duration);
        var auto = new CuePointsDto(180, duration - 250, null, duration - 4000, duration - 3000, item.Intro > TimeSpan.Zero ? null : null, null, -4.2f);
        _items[item.Id] = new MediaCueDto(item.Id, item.Title, item.Artist, filePath ?? "", duration, auto, ManualCuesDto.Empty,
            CueRules.Effective(auto, ManualCuesDto.Empty, duration), -12.8, 4.2, new WaveformDto(duration, 20, peaks));
    }

    public Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default)
        => Task.FromResult(_items.TryGetValue(mediaItemId, out var d) ? d : null);

    /// <summary>Forme d'onde synthetique deterministe (un pic toutes les 20 ms, montee de 2 %, descente de 4 %) : meme graine, meme onde.</summary>
    public static byte[] SynthesizePeaks(int seed, int durationMs)
    {
        var rng = new Random(seed);
        int columns = Math.Max(1, durationMs / 20);
        var peaks = new byte[columns];
        double env = 0.2;
        for (int i = 0; i < columns; i++)
        {
            env = Math.Clamp(env + (rng.NextDouble() - 0.5) * 0.08, 0.05, 1.0);
            double t = i / (double)columns;
            double fade = Math.Min(1, Math.Min(t / 0.02, (1 - t) / 0.04)); // 2 % de montee, 4 % de descente
            peaks[i] = (byte)(Math.Clamp(env * (0.7 + 0.3 * rng.NextDouble()) * fade, 0, 1) * 255);
        }
        return peaks;
    }

    /// <summary>
    /// « Aucun » enregistre comme le serveur 1.37 (CueNoneRules.Merge) : un drapeau null garde l'etat enregistre, une valeur manuelle l'efface.
    /// </summary>
    internal static ManualCuesDto KeepNone(ManualCuesDto manual, ManualCuesDto stored) => manual with
    {
        NoIntro = CueNoneRules.Merge(manual.IntroEndMs, manual.NoIntro, stored.NoIntro == true),
        NoOutro = CueNoneRules.Merge(manual.OutroStartMs, manual.NoOutro, stored.NoOutro == true),
        NoSegue = CueNoneRules.Merge(manual.SegueMs, manual.NoSegue, stored.NoSegue == true),
    };

    public Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default)
    {
        var d = _items[mediaItemId];
        manual = KeepNone(manual, d.Manual);
        var effective = CueRules.Effective(d.Auto, manual, d.DurationMs);
        var errors = CueRules.Validate(effective, d.DurationMs);
        if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));
        var saved = d with { Manual = manual, Effective = effective };
        _items[mediaItemId] = saved;
        return Task.FromResult(saved);
    }
}

/// <summary>Pre-ecoute indisponible (poste sans audio configure, maquette sans fichiers).</summary>
public sealed class NoAudition : ICueAudition
{
    public bool IsAvailable => false;
    public bool IsPlaying => false;
    public int PositionMs => 0;
    public (float Left, float Right) Peak => (0f, 0f);
    public void Play(string path, int startMs, int? endMs, float gainDb) { }
    public void Stop() { }
}
