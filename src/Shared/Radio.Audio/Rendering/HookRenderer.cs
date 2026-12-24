using System.Diagnostics;
using System.Globalization;
using System.Text;

namespace Radio.Audio.Rendering;

/// <summary>Un extrait a monter : fichier, bornes (HookIn / HookOut) et libelle pour la trace.</summary>
public sealed record HookSource(string FilePath, TimeSpan In, TimeSpan Out, string Title, string Artist);

/// <summary>Montage rendu : fichier lisible par le decodeur et duree reelle.</summary>
public sealed record HookRender(string FilePath, TimeSpan Duration);

/// <summary>
/// Monte les hooks des prochains titres en un seul fichier (element « extraits à venir », ADR-0029). Appele par l'automation au
/// prechargement de l'element, hors thread audio ; null = rien a rendre (aucun fichier lisible), jamais d'exception vers l'appelant.
/// </summary>
public interface IHookRenderer
{
    Task<HookRender?> RenderAsync(IReadOnlyList<HookSource> sources, TimeSpan crossfade, CancellationToken ct);
}

/// <summary>
/// Rendu par sous-processus FFmpeg (comme le decodage, ADR-0003) : chaque extrait est decoupe a l'entree (-ss / -t), les extraits
/// s'enchainent par acrossfade, sortie WAV 48 kHz stereo 16 bits dans un dossier de travail purge des fichiers de plus d'un jour.
/// </summary>
public sealed class FfmpegHookRenderer : IHookRenderer
{
    private readonly string _ffmpeg;
    private readonly string _dir;
    private readonly TimeSpan _timeout;

    public FfmpegHookRenderer(string ffmpegPath, string? outputDir = null, TimeSpan? timeout = null)
    {
        _ffmpeg = ffmpegPath;
        _dir = outputDir ?? Path.Combine(Path.GetTempPath(), "radio-hooks");
        _timeout = timeout ?? TimeSpan.FromSeconds(20);
        Directory.CreateDirectory(_dir);
        Cleanup();
    }

    /// <summary>Derniere sortie d'erreur de FFmpeg (diagnostic).</summary>
    public string? LastError { get; private set; }

    public async Task<HookRender?> RenderAsync(IReadOnlyList<HookSource> sources, TimeSpan crossfade, CancellationToken ct)
    {
        if (crossfade < TimeSpan.Zero) crossfade = TimeSpan.Zero;
        var usable = sources.Where(s => s.Out > s.In && File.Exists(s.FilePath)).ToList();
        // acrossfade exige des extraits plus longs que le fondu : les trop courts sont ecartes quand il y a un enchainement.
        if (usable.Count > 1) usable = usable.Where(s => s.Out - s.In > crossfade + TimeSpan.FromMilliseconds(200)).ToList();
        if (usable.Count == 0) return null;

        string output = Path.Combine(_dir, $"hook-{DateTime.UtcNow:yyyyMMdd-HHmmss}-{Guid.NewGuid():N}.wav");
        var psi = new ProcessStartInfo(_ffmpeg) { RedirectStandardError = true, RedirectStandardOutput = true, UseShellExecute = false, CreateNoWindow = true };
        var a = psi.ArgumentList;
        a.Add("-nostdin"); a.Add("-hide_banner"); a.Add("-loglevel"); a.Add("error"); a.Add("-y");
        foreach (var s in usable)
        {
            a.Add("-ss"); a.Add(F(s.In));
            a.Add("-t"); a.Add(F(s.Out - s.In));
            a.Add("-i"); a.Add(s.FilePath);
        }
        var filter = new StringBuilder();
        for (int i = 0; i < usable.Count; i++) filter.Append(CultureInfo.InvariantCulture, $"[{i}:a]aformat=sample_fmts=fltp:sample_rates=48000:channel_layouts=stereo[s{i}];");
        if (usable.Count == 1) filter.Append("[s0]anull[out]");
        else
        {
            string last = "[s0]";
            for (int i = 1; i < usable.Count; i++)
            {
                string name = i == usable.Count - 1 ? "[out]" : $"[x{i}]";
                filter.Append(CultureInfo.InvariantCulture, $"{last}[s{i}]acrossfade=d={F(crossfade)}:c1=tri:c2=tri{name};");
                last = name;
            }
            filter.Length--; // dernier ';'
        }
        a.Add("-filter_complex"); a.Add(filter.ToString());
        a.Add("-map"); a.Add("[out]");
        a.Add("-fflags"); a.Add("+bitexact"); a.Add("-flags:a"); a.Add("+bitexact");
        a.Add("-ar"); a.Add("48000"); a.Add("-ac"); a.Add("2"); a.Add("-c:a"); a.Add("pcm_s16le");
        a.Add(output);

        Process? p;
        try { p = Process.Start(psi); } catch (Exception ex) { LastError = ex.Message; return null; }
        if (p is null) { LastError = "FFmpeg n'a pas démarré."; return null; }
        using (p)
        {
            var stderr = p.StandardError.ReadToEndAsync(ct);
            _ = p.StandardOutput.ReadToEndAsync(ct);
            using var cts = CancellationTokenSource.CreateLinkedTokenSource(ct);
            cts.CancelAfter(_timeout);
            try { await p.WaitForExitAsync(cts.Token).ConfigureAwait(false); }
            catch (OperationCanceledException)
            {
                try { p.Kill(true); } catch (Exception) { /* deja termine */ }
                LastError = "FFmpeg : délai de rendu dépassé";
                TryDelete(output);
                return null;
            }
            LastError = (await stderr.ConfigureAwait(false)).Trim();
            if (p.ExitCode != 0 || !File.Exists(output)) { TryDelete(output); return null; }
        }
        var duration = TimeSpan.FromTicks(usable.Sum(s => (s.Out - s.In).Ticks)) - crossfade * (usable.Count - 1);
        long bytes = new FileInfo(output).Length - 44; // en-tete WAV canonique (bitexact)
        if (bytes > 0) duration = TimeSpan.FromSeconds(bytes / (48000.0 * 2 * 2));
        return new HookRender(output, duration);
    }

    private void Cleanup()
    {
        try
        {
            var limit = DateTime.UtcNow.AddDays(-1);
            foreach (var f in Directory.EnumerateFiles(_dir, "hook-*.wav"))
                if (File.GetLastWriteTimeUtc(f) < limit) TryDelete(f);
        }
        catch (Exception) { /* dossier de travail : sans consequence */ }
    }

    private static void TryDelete(string path) { try { if (File.Exists(path)) File.Delete(path); } catch (Exception) { } }
    private static string F(TimeSpan t) => t.TotalSeconds.ToString("F3", CultureInfo.InvariantCulture);
}
