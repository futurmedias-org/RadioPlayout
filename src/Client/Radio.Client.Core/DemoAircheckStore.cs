using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Piges de demonstration (sans serveur) : six journees plausibles a ~57,6 Mo l'heure (128 kb/s), un trou (serveur relance), une heure incomplete,
/// l'heure en cours qui grossit avec les minutes. Le telechargement ecrit un petit MP3 silencieux (trames valides) par paliers de
/// progression ; l'heure en cours est refusee comme le ferait le serveur (409). La retention et la qualite se reglent en memoire.
/// </summary>
public sealed class DemoAircheckStore : IAircheckStore
{
    /// <summary>Un fichier d'une heure a 128 kb/s : 57,6 Mo.</summary>
    public const long HourBytes = 128_000L / 8 * 3600;
    private const int FrameBytes = 384; // MPEG-1 Layer III, 128 kb/s, 48 kHz : 144 * 128000 / 48000
    private const int FramesPerSecond = 48000 / 1152;

    private readonly Func<DateTime> _now;
    private readonly string _stationCode;
    private readonly object _gate = new();
    private int _retentionDays = 30;
    private int _bitrateKbps = AircheckConventions.DefaultBitrateKbps;

    public DemoAircheckStore(Func<DateTime>? now = null, string stationCode = "DEMO")
    {
        _now = now ?? (() => DateTime.Now);
        _stationCode = stationCode;
    }

    /// <summary>Pause entre deux paliers de progression du telechargement simule (0 dans les tests).</summary>
    public TimeSpan StepDelay { get; set; } = TimeSpan.FromMilliseconds(150);

    /// <summary>Duree du silence ecrit par le telechargement simule.</summary>
    public TimeSpan SilenceLength { get; set; } = TimeSpan.FromSeconds(2);

    public int RetentionDays { get { lock (_gate) return _retentionDays; } }

    public int BitrateKbps { get { lock (_gate) return _bitrateKbps; } }

    public Task<IReadOnlyList<AircheckDayDto>> ListAsync(DateOnly from, DateOnly to, CancellationToken ct = default)
    {
        var now = _now();
        var today = DateOnly.FromDateTime(now);
        var days = new List<AircheckDayDto>();
        int retention;
        lock (_gate) retention = _retentionDays;
        for (int back = 0; back < 6 && back < retention; back++)
        {
            var day = today.AddDays(-back);
            if (day < from || day > to) continue;
            var hours = new List<AircheckHourDto>();
            int last = back == 0 ? now.Hour : 23;
            for (int h = 0; h <= last; h++)
            {
                // Trou de deux heures il y a trois jours (serveur relance a 05h), heure incomplete avant-hier a 14h.
                if (back == 3 && h is 3 or 4) continue;
                bool recording = back == 0 && h == now.Hour;
                long size = Size(day, h, recording, now);
                if (back == 2 && h == 14) size = 640_000;
                hours.Add(new AircheckHourDto(h, size, day.ToDateTime(new TimeOnly(h, 0)).ToUniversalTime(), !recording && size >= 1024 * 1024, recording, AircheckConventions.FileName(_stationCode, day, h)));
            }
            if (hours.Count > 0) days.Add(new AircheckDayDto(day, hours));
        }
        return Task.FromResult<IReadOnlyList<AircheckDayDto>>(days);
    }

    private static long Size(DateOnly day, int hour, bool recording, DateTime now)
    {
        if (recording) return (long)(HourBytes * (now.Minute * 60 + now.Second) / 3600.0) + 4096;
        int jitter = ((day.DayNumber * 31 + hour * 17) % 400) - 200; // deterministe, ± 200 Ko
        return HourBytes + jitter * 1024L;
    }

    public async Task DownloadAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        var listing = await ListAsync(date, date, ct);
        var found = listing.FirstOrDefault()?.Hours.FirstOrDefault(h => h.Hour == hour);
        if (found is null) throw new FileNotFoundException($"aucun enregistrement pour le {date:dd/MM/yyyy} à {hour:00}h");
        if (found.IsRecording) throw new InvalidOperationException($"pige en cours d'enregistrement : l'heure {hour:00}h est encore à l'antenne, elle sera disponible à la prochaine heure ronde");
        Directory.CreateDirectory(Path.GetDirectoryName(Path.GetFullPath(targetPath))!);
        string tmp = targetPath + ".part";
        int frames = Math.Max(1, (int)(SilenceLength.TotalSeconds * FramesPerSecond));
        await using (var fs = new FileStream(tmp, FileMode.Create, FileAccess.Write, FileShare.None))
        {
            var frame = SilentFrame();
            for (int i = 0; i < frames; i++)
            {
                ct.ThrowIfCancellationRequested();
                await fs.WriteAsync(frame, ct);
                if (i % Math.Max(1, frames / 4) == 0)
                {
                    progress?.Report((double)i / frames);
                    if (StepDelay > TimeSpan.Zero) await Task.Delay(StepDelay, ct);
                }
            }
        }
        File.Move(tmp, targetPath, overwrite: true);
        progress?.Report(1);
    }

    /// <summary>Une trame MP3 valide (en-tete MPEG-1 Layer III 128 kb/s 48 kHz stereo : index de debit 9) au contenu nul : decodee comme du silence.</summary>
    public static byte[] SilentFrame()
    {
        var frame = new byte[FrameBytes];
        frame[0] = 0xFF; frame[1] = 0xFB; frame[2] = 0x94; frame[3] = 0x04;
        return frame;
    }

    public Task<AircheckSettingsDto> GetSettingsAsync(CancellationToken ct = default) => Task.FromResult(Settings());

    public Task<AircheckSettingsDto> SaveSettingsAsync(int retentionDays, int? bitrateKbps = null, CancellationToken ct = default)
    {
        if (!AircheckConventions.IsValidRetention(retentionDays)) throw new ArgumentOutOfRangeException(nameof(retentionDays), retentionDays, $"rétention invalide : entre {AircheckConventions.MinRetentionDays} et {AircheckConventions.MaxRetentionDays} jours");
        if (bitrateKbps is { } kbps && !AircheckConventions.IsValidBitrate(kbps)) throw new ArgumentOutOfRangeException(nameof(bitrateKbps), kbps, $"qualité invalide : {string.Join(", ", AircheckConventions.BitrateChoices)} kb/s");
        lock (_gate)
        {
            _retentionDays = retentionDays;
            if (bitrateKbps is { } b) _bitrateKbps = b;
        }
        return Task.FromResult(Settings());
    }

    private AircheckSettingsDto Settings()
    {
        var today = DateOnly.FromDateTime(_now());
        var days = ListAsync(today.AddDays(-400), today).GetAwaiter().GetResult();
        long used = days.Sum(d => d.TotalBytes);
        int files = days.Sum(d => d.Hours.Count);
        int retention, bitrate;
        lock (_gate) { retention = _retentionDays; bitrate = _bitrateKbps; }
        return new AircheckSettingsDto(retention, "/var/lib/radio-server/logger/" + _stationCode, used, 412L * 1024 * 1024 * 1024, files, bitrate);
    }
}
