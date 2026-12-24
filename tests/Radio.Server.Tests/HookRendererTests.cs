using FluentAssertions;
using Radio.Audio.Decoding;
using Radio.Audio.Rendering;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Rendu FFmpeg des « extraits à venir » (ADR-0029) sur de vrais fichiers WAV. Sans ffmpeg sur le poste, le test ne verifie rien.</summary>
public sealed class HookRendererTests
{
    [Fact]
    public async Task Ffmpeg_renders_the_hooks_with_a_crossfade_and_never_throws()
    {
        var ffmpeg = FfmpegDecoderFactory.Locate();
        if (ffmpeg is null) return;
        var dir = Path.Combine(Path.GetTempPath(), "radio-hook-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            string a = Path.Combine(dir, "a.wav"), b = Path.Combine(dir, "b.wav");
            TestAudio.WriteWav(a, 3, 0.3f);
            TestAudio.WriteWav(b, 3, 0.3f, freq: 660);
            var renderer = new FfmpegHookRenderer(ffmpeg, Path.Combine(dir, "out"));
            var xf = TimeSpan.FromSeconds(1);

            var two = await renderer.RenderAsync(new[]
            {
                new HookSource(a, TimeSpan.FromSeconds(0.5), TimeSpan.FromSeconds(2.5), "A", "x"),
                new HookSource(b, TimeSpan.Zero, TimeSpan.FromSeconds(2), "B", "y"),
            }, xf, CancellationToken.None);
            two.Should().NotBeNull(renderer.LastError);
            File.Exists(two!.FilePath).Should().BeTrue();
            two.Duration.TotalSeconds.Should().BeApproximately(3.0, 0.15, "2 s + 2 s - 1 s de fondu enchaine");
            string ffprobe = Path.Combine(Path.GetDirectoryName(ffmpeg)!, Path.GetFileName(ffmpeg).Replace("ffmpeg", "ffprobe"));
            if (File.Exists(ffprobe) && FfmpegDecoderFactory.ProbeDuration(ffprobe, two.FilePath) is { } probed) probed.TotalSeconds.Should().BeApproximately(3.0, 0.15);

            var one = await renderer.RenderAsync(new[] { new HookSource(a, TimeSpan.FromSeconds(1), TimeSpan.FromSeconds(2), "A", "x") }, xf, CancellationToken.None);
            one.Should().NotBeNull(renderer.LastError);
            one!.Duration.TotalSeconds.Should().BeApproximately(1.0, 0.1, "un seul extrait : pas de fondu");

            // Extrait trop court pour le fondu quand il y a un enchainement : ecarte, l'autre reste
            var mixed = await renderer.RenderAsync(new[]
            {
                new HookSource(a, TimeSpan.Zero, TimeSpan.FromSeconds(0.5), "court", "x"),
                new HookSource(b, TimeSpan.Zero, TimeSpan.FromSeconds(2), "B", "y"),
            }, xf, CancellationToken.None);
            mixed!.Duration.TotalSeconds.Should().BeApproximately(2.0, 0.1);

            // Fichier absent : null, pas d'exception
            (await renderer.RenderAsync(new[] { new HookSource(Path.Combine(dir, "nope.wav"), TimeSpan.Zero, TimeSpan.FromSeconds(1), "N", "") }, xf, CancellationToken.None)).Should().BeNull();
        }
        finally { try { Directory.Delete(dir, true); } catch (Exception) { } }
    }
}
