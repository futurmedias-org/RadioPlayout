using System.Diagnostics;
using System.Globalization;
using Radio.Audio;
using Radio.Contracts;
using Radio.Server.Encoders;
using Radio.Server.Encoders.Processing;

/// <summary>Ce qui se compare en texte : arguments de FFmpeg, découpage des lignes de commande, nombres, noms.</summary>
internal static class TextSections
{
    public static async Task RunAsync()
    {
        Arguments();
        await SplitAsync();
        Numbers();
    }

    private static string Try(Func<string?> f)
    {
        try { return f() ?? "<null>"; }
        catch (Exception ex) { return $"!{ex.GetType().Name}: {ex.Message}"; }
    }

    private static void Arguments()
    {
        using var o = new Lines("arguments.txt");
        foreach (var codec in Enum.GetValues<StreamCodec>().Append((StreamCodec)9))
        {
            foreach (int rate in new[] { 44100, 48000 })
                foreach (int ch in new[] { 1, 2 })
                    o.Add($"encoder {(int)codec} {rate} {ch}", Try(() => FfmpegStreamEncoder.BuildArguments(new AudioFormat(rate, ch), codec, 192)));
            foreach (var extra in new[] { "", "  ", "-af volume=0.5", " -metadata title=\"Ma radio\" " })
                o.Add($"encoder {(int)codec} extra <{extra}>", Try(() => FfmpegStreamEncoder.BuildArguments(new AudioFormat(48000, 2), codec, 96, extra)));
            o.Add($"relay {(int)codec}", Try(() => StreamRelay.BuildArguments("http://127.0.0.1:8000/radio", codec)));
            o.Add($"content-type {(int)codec}", Try(() => FfmpegStreamEncoder.ContentType(codec)));
            o.Add($"lossless {(int)codec}", Try(() => FfmpegStreamEncoder.IsLossless(codec).ToString()));
            o.Add($"describe {(int)codec}", Try(() => FfmpegStreamEncoder.Describe(codec, 128)));
            o.Add($"nominal {(int)codec}", Try(() => FfmpegStreamEncoder.NominalBitrateKbps(codec, 320).ToString()));
        }
        foreach (var t in new[] { null, "", "mp3", " MP3 ", "Flac", "opus", "AAC", "0", "1", "-1", "+1", "ogg", "mp3,aac", "mp3, opus", "aac,flac" })
            o.Add($"codec <{t ?? "null"}>", Try(() => StreamCodecs.Parse(t).ToString()));
        foreach (var c in new[] { "stereo_tool", "  a  b  c ", "\"C:\\Program Files\\x.exe\" -a  \"b c\"", "\"sans fin", "\"\" a", "a\tb c", "x " })
            o.Add($"split-command <{c}>", Try(() => { var (e, a) = FfmpegStreamEncoder.SplitCommand(c); return $"<{e}> <{a}>"; }));
    }

    /// <summary>Découpage par .NET de ProcessStartInfo.Arguments (chaîne) en arguments : observé sur un vrai processus.</summary>
    private static async Task SplitAsync()
    {
        using var o = new Lines("split.txt");
        foreach (var line in new[]
        {
            "a b", "  a   b  ", "a\tb", "\"a b\" c", "a\"b c\"d", "\"\"", "a \"\" b", "\"a\"\"b\"", "a\\b", "a\\\"b", "a\\\\\"b c\"", "\"a\\\"b\"", "\"a\\\\\" b", "\\\\\\\"x", "'a b'", "a\nb", "\"non fermé c d",
            "\"a\"\"\"b", "\"a\"\" b", "é \"à ü\"", "a\\", "\"a\\", "x=\"y z\" t", "\"\"\"a b\"\"\"", "a\u00a0b", "a\vb", "a\rb",
        })
        {
            var psi = new ProcessStartInfo(Environment.ProcessPath!, "echo-args " + line) { RedirectStandardOutput = true, UseShellExecute = false };
            using var p = Process.Start(psi)!;
            string text = await p.StandardOutput.ReadToEndAsync();
            await p.WaitForExitAsync();
            o.Add($"<{line}>", text);
        }
    }

    private static void Numbers()
    {
        using var o = new Lines("numbers.txt");
        foreach (double v in new[] { 0, 0.05, 0.15, 0.25, 0.35, 0.45, 0.5, 1.5, 2.5, 3.5, 0.005, 0.015, 0.125, 0.375, 1.005, 12.345, 99.95, 999.949, 1234.5678, -0.5, -0.04, -1.25, 1e-9, 123456789.55, 2.675, 6.6666, 0.1 + 0.2, 1.0, 10, 100.5, 101.5 })
        {
            string k = v.ToString("R", CultureInfo.InvariantCulture);
            o.Add($"F0 {k}", v.ToString("F0", CultureInfo.InvariantCulture));
            o.Add($"F1 {k}", v.ToString("F1", CultureInfo.InvariantCulture));
            o.Add($"F2 {k}", v.ToString("F2", CultureInfo.InvariantCulture));
            o.Add($"round1 {k}", Math.Round(v, 1).ToString(CultureInfo.InvariantCulture));
            o.Add($"round0 {k}", Math.Round(v).ToString(CultureInfo.InvariantCulture));
            o.Add($"text {k}", v.ToString(CultureInfo.InvariantCulture));
        }
    }
}
