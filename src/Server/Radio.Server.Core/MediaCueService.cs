using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Audio.Analysis;
using Radio.Contracts;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;

namespace Radio.Server.Core;

/// <summary>
/// Lecture / ecriture des marqueurs d'un element pour l'editeur de cue. Les marqueurs manuels sont
/// valides (CueRules) avant ecriture ; null = retour a la valeur automatique ; NoIntro / NoOutro / NoSegue (contrat 1.37) = « aucun », null = inchange. Ecriture directe (action
/// d'operateur, la base doit repondre) — pas de differe ici.
/// Forme d'onde a la demande : un element jamais analyse (import mAirList avant le scan, fichier pose a la main) dont le fichier est
/// present est analyse a la premiere ouverture et le resultat garde en base ; deux analyses a la fois au plus.
/// </summary>
public sealed class MediaCueService
{
    private static readonly SemaphoreSlim AnalysisGate = new(2);
    private readonly Func<RadioDbContext> _db;
    private readonly AudioAnalyzer? _analyzer;
    private readonly ILogger _log;

    public MediaCueService(Func<RadioDbContext> db, AudioAnalyzer? analyzer = null, ILogger? log = null)
    {
        _db = db;
        _analyzer = analyzer;
        _log = log ?? NullLogger.Instance;
    }

    public async Task<MediaCueDto?> GetAsync(long mediaItemId, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == mediaItemId, ct);
        if (m is null) return null;
        await EnsureAnalyzedAsync(db, m, ct);
        return ToDto(m);
    }

    public async Task<WaveformDto?> GetWaveformAsync(long mediaItemId, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == mediaItemId, ct);
        if (m is null) return null;
        await EnsureAnalyzedAsync(db, m, ct);
        return m.WaveformPeaks is null ? null : new WaveformDto(m.DurationMs, m.WaveformMsPerColumn, m.WaveformPeaks);
    }

    /// <summary>Analyse a la demande (sonie, marqueurs automatiques, forme d'onde). Un echec laisse l'element tel quel : le scan complet repassera.</summary>
    private async Task EnsureAnalyzedAsync(RadioDbContext db, MediaItem m, CancellationToken ct)
    {
        if (m.WaveformPeaks is not null || _analyzer is null || m.IsMissing || string.IsNullOrEmpty(m.FilePath) || !File.Exists(m.FilePath)) return;
        await AnalysisGate.WaitAsync(ct);
        try
        {
            var analyzer = _analyzer;
            string path = m.FilePath;
            var a = await Task.Run(() => analyzer.Analyze(path, ct), ct);
            MediaScanner.ApplyAnalysis(m, a);
            m.UpdatedAt = DateTime.UtcNow;
            await db.SaveChangesAsync(ct);
            _log.LogInformation("Analyse a la demande : {Title} ({Path})", m.Title, path);
        }
        catch (Exception ex) when (!ct.IsCancellationRequested)
        {
            _log.LogWarning(ex, "Analyse a la demande impossible : {Path}", m.FilePath);
        }
        finally { AnalysisGate.Release(); }
    }

    /// <summary>Enregistre les surcharges manuelles. Leve ArgumentException si les marqueurs effectifs sont incoherents.</summary>
    public async Task<MediaCueDto> SaveAsync(long mediaItemId, ManualCuesDto manual, CancellationToken ct = default)
    {
        using var db = _db();
        var m = await db.MediaItems.FirstOrDefaultAsync(x => x.Id == mediaItemId, ct)
                ?? throw new KeyNotFoundException($"Element {mediaItemId} introuvable");
        var auto = AutoCues(m);
        // « Aucun » (contrat 1.37) : null = inchange (poste plus ancien) ; une valeur manuelle du meme marqueur l'emporte et l'efface.
        manual = manual with
        {
            NoIntro = CueNoneRules.Merge(manual.IntroEndMs, manual.NoIntro, m.NoIntro),
            NoOutro = CueNoneRules.Merge(manual.OutroStartMs, manual.NoOutro, m.NoOutro),
            NoSegue = CueNoneRules.Merge(manual.SegueMs, manual.NoSegue, m.NoSegue),
        };
        var effective = CueRules.Effective(auto, manual, m.DurationMs);
        var errors = CueRules.Validate(effective, m.DurationMs);
        if (errors.Count > 0) throw new ArgumentException(string.Join(" ", errors));

        m.CueInMs = manual.CueInMs; m.CueOutMs = manual.CueOutMs; m.IntroEndMs = manual.IntroEndMs; m.OutroStartMs = manual.OutroStartMs;
        m.SegueMs = manual.SegueMs; m.FadeInMs = manual.FadeInMs; m.FadeOutMs = manual.FadeOutMs; m.GainOverrideDb = manual.GainOverrideDb;
        m.Intro2Ms = manual.Intro2Ms; m.Intro3Ms = manual.Intro3Ms; m.HookInMs = manual.HookInMs; m.HookFadeMs = manual.HookFadeMs; m.HookOutMs = manual.HookOutMs;
        m.LoopInMs = manual.LoopInMs; m.LoopOutMs = manual.LoopOutMs; m.AnchorMs = manual.AnchorMs;
        m.NoIntro = manual.NoIntro == true; m.NoOutro = manual.NoOutro == true; m.NoSegue = manual.NoSegue == true;
        m.UpdatedAt = DateTime.UtcNow;
        await db.SaveChangesAsync(ct);
        return ToDto(m);
    }

    public static CuePointsDto AutoCues(MediaItem m) => new(
        m.AutoCueInMs ?? 0, m.AutoCueOutMs ?? (m.DurationMs > 0 ? m.DurationMs : null), null, m.AutoOutroStartMs, m.AutoSegueMs, m.AutoFadeInMs, null,
        (float)(m.ReplayGainDb ?? 0), HookInMs: m.AutoHookInMs, HookOutMs: m.AutoHookOutMs, HookFadeMs: m.AutoHookInMs is null ? null : 1500);

    public static ManualCuesDto ManualCues(MediaItem m) => new(m.CueInMs, m.CueOutMs, m.IntroEndMs, m.OutroStartMs, m.SegueMs, m.FadeInMs, m.FadeOutMs, m.GainOverrideDb,
        m.Intro2Ms, m.Intro3Ms, m.HookInMs, m.HookFadeMs, m.HookOutMs, m.LoopInMs, m.LoopOutMs, m.AnchorMs, m.NoIntro, m.NoOutro, m.NoSegue);

    public static MediaCueDto ToDto(MediaItem m)
    {
        var auto = AutoCues(m);
        var manual = ManualCues(m);
        return new MediaCueDto(m.Id, m.Title, m.Artist, m.FilePath, m.DurationMs, auto, manual, CueRules.Effective(auto, manual, m.DurationMs),
            m.LoudnessLufs, m.ReplayGainDb, m.WaveformPeaks is null ? null : new WaveformDto(m.DurationMs, m.WaveformMsPerColumn, m.WaveformPeaks));
    }
}
