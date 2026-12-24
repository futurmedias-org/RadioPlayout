namespace Radio.Client.Presentation.Session;

/// <summary>
/// Fichiers audio de la demonstration. RADIO_DEMO_MEDIA (dossier de .wav, .mp3, .flac…) comme l'ancien client Windows ; sans lui, quelques sons
/// courts synthetises une fois dans le dossier du poste (identifiant, virgule, impact, tapis…) pour que la pre-ecoute et le cartwall
/// s'entendent vraiment des le premier lancement, sans aucun fichier a fournir.
/// </summary>
public static class DemoMedia
{
    private static readonly string[] Extensions = { ".wav", ".mp3", ".flac", ".ogg", ".m4a", ".opus" };

    /// <summary>Fichiers de RADIO_DEMO_MEDIA, sinon les sons synthetises dans <paramref name="dataDir"/>/demo-media (crees au besoin).</summary>
    public static IReadOnlyList<string> Files(string dataDir)
    {
        string? dir = Environment.GetEnvironmentVariable("RADIO_DEMO_MEDIA");
        if (!string.IsNullOrWhiteSpace(dir) && Directory.Exists(dir))
        {
            var files = Directory.EnumerateFiles(dir).Where(f => Extensions.Contains(Path.GetExtension(f), StringComparer.OrdinalIgnoreCase)).OrderBy(f => f).ToList();
            if (files.Count > 0) return files;
        }
        try { return Synthesize(Path.Combine(dataDir, "demo-media")); }
        catch (Exception) { return Array.Empty<string>(); }
    }

    /// <summary>Sons de demonstration (48 kHz stereo 16 bits), ecrits s'ils manquent ; rend leurs chemins.</summary>
    public static IReadOnlyList<string> Synthesize(string dir)
    {
        Directory.CreateDirectory(dir);
        var specs = new (string Name, double Seconds, Func<double, double, (double L, double R)> Voice)[]
        {
            ("01 Identifiant station.wav", 3.2, Arpeggio(new[] { 523.25, 659.25, 783.99, 1046.5 }, 0.18)),
            ("02 Virgule sonore.wav", 2.4, Sweep(220, 1760)),
            ("03 Impact.wav", 1.6, Impact()),
            ("04 Tapis info.wav", 9.0, Pad(new[] { 220.0, 277.18, 329.63, 440.0 })),
            ("05 Jingle court.wav", 2.0, Arpeggio(new[] { 392.0, 493.88, 587.33, 783.99, 987.77 }, 0.12)),
            ("06 Top horaire.wav", 4.0, Pips()),
        };
        var paths = new List<string>();
        foreach (var (name, seconds, voice) in specs)
        {
            string path = Path.Combine(dir, name);
            if (!File.Exists(path)) WriteWav(path, seconds, voice);
            paths.Add(path);
        }
        return paths;
    }

    private const int Rate = 48_000;

    private static void WriteWav(string path, double seconds, Func<double, double, (double L, double R)> voice)
    {
        int frames = (int)(seconds * Rate);
        string tmp = path + ".tmp";
        using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write))
        using (var w = new BinaryWriter(fs))
        {
            int dataBytes = frames * 4;
            w.Write("RIFF"u8); w.Write(36 + dataBytes); w.Write("WAVE"u8);
            w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(Rate); w.Write(Rate * 4); w.Write((short)4); w.Write((short)16);
            w.Write("data"u8); w.Write(dataBytes);
            for (int i = 0; i < frames; i++)
            {
                double t = i / (double)Rate;
                double fade = Math.Min(1, Math.Min(t / 0.01, (seconds - t) / 0.08));
                var (l, r) = voice(t, seconds);
                w.Write((short)Math.Clamp(l * fade * 0.7 * short.MaxValue, short.MinValue, short.MaxValue));
                w.Write((short)Math.Clamp(r * fade * 0.7 * short.MaxValue, short.MinValue, short.MaxValue));
            }
        }
        File.Move(tmp, path, overwrite: true);
    }

    private static double Env(double t, double attack, double decay) => t < 0 ? 0 : Math.Min(1, t / attack) * Math.Exp(-t / decay);

    private static Func<double, double, (double, double)> Arpeggio(double[] notes, double step) => (t, len) =>
    {
        double l = 0, r = 0;
        for (int n = 0; n < notes.Length; n++)
        {
            double local = t - n * step;
            if (local < 0) continue;
            double e = Env(local, 0.005, 0.9);
            double s = Math.Sin(2 * Math.PI * notes[n] * local) + 0.35 * Math.Sin(4 * Math.PI * notes[n] * local);
            double pan = n / (double)Math.Max(1, notes.Length - 1);
            l += s * e * (1 - 0.5 * pan); r += s * e * (0.5 + 0.5 * pan);
        }
        return (l * 0.3, r * 0.3);
    };

    private static Func<double, double, (double, double)> Sweep(double from, double to) => (t, len) =>
    {
        double k = Math.Log(to / from) / len;
        double phase = 2 * Math.PI * from * (Math.Exp(k * t) - 1) / k;
        double e = Math.Sin(Math.PI * Math.Min(1, t / len));
        double s = Math.Sin(phase) * e * 0.6;
        return (s * (1 - t / len * 0.6), s * (0.4 + t / len * 0.6));
    };

    private static Func<double, double, (double, double)> Impact()
    {
        var rng = new Random(3);
        double lp = 0;
        return (t, len) =>
        {
            lp += (rng.NextDouble() * 2 - 1 - lp) * 0.08;
            double boom = Math.Sin(2 * Math.PI * (55 + 80 * Math.Exp(-t * 18)) * t) * Env(t, 0.002, 0.45);
            double s = boom * 0.9 + lp * Env(t, 0.001, 0.12) * 1.5;
            return (s, s);
        };
    }

    private static Func<double, double, (double, double)> Pad(double[] chord) => (t, len) =>
    {
        double l = 0, r = 0;
        for (int n = 0; n < chord.Length; n++)
        {
            double trem = 1 + 0.15 * Math.Sin(2 * Math.PI * (0.3 + n * 0.07) * t);
            l += Math.Sin(2 * Math.PI * chord[n] * t * 1.001) * trem;
            r += Math.Sin(2 * Math.PI * chord[n] * t * 0.999) * trem;
        }
        double e = Math.Min(1, t / 1.2);
        return (l * 0.12 * e, r * 0.12 * e);
    };

    private static Func<double, double, (double, double)> Pips() => (t, len) =>
    {
        double s = 0;
        for (int p = 0; p < 6; p++)
        {
            double start = p * 0.6;
            double dur = p == 5 ? 0.5 : 0.1;
            if (t >= start && t < start + dur) s = Math.Sin(2 * Math.PI * 1000 * t) * 0.5;
        }
        return (s, s);
    };
}
