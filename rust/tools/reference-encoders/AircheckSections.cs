using System.Globalization;
using Radio.Audio;
using Radio.Contracts;
using Radio.Server.Encoders;

/// <summary>Piges : noms, frontières d'heure (changements d'heure compris), catalogue d'une arborescence, textes du logger.</summary>
internal static class AircheckSections
{
    private static readonly string[] Zones = { "Europe/Paris", "UTC", "America/St_Johns", "Australia/Lord_Howe", "Asia/Kolkata" };

    public static Task RunAsync()
    {
        Rotation();
        Catalog();
        Texts();
        return Task.CompletedTask;
    }

    private static string Iso(DateTime? t) => t is { } d ? d.ToString("yyyy-MM-ddTHH:mm:ss.fffffff", CultureInfo.InvariantCulture) + " " + d.Kind : "<null>";

    private static AudioLogger Logger(string root, TimeZoneInfo zone, TimeSpan rotation, StreamCodec codec = StreamCodec.Mp3)
        => new(new AudioLoggerOptions(root, "RADIO", codec, Rotation: rotation, TimeZone: zone), "ffmpeg", new TonePcmSource(new AudioFormat(48000, 2)));

    private static void Rotation()
    {
        using var w = new Lines("airchecks-rotation.txt");
        foreach (var id in Zones)
        {
            var zone = TimeZoneInfo.FindSystemTimeZoneById(id);
            foreach (var (name, rotation) in new[] { ("1h", TimeSpan.FromHours(1)), ("30s", TimeSpan.FromSeconds(30)), ("2h", TimeSpan.FromHours(2)), ("7min", TimeSpan.FromMinutes(7)) })
            {
                var logger = Logger("/piges", zone, rotation);
                foreach (var day in new[] { new DateTime(2026, 3, 28, 22, 0, 0, DateTimeKind.Utc), new DateTime(2026, 10, 24, 21, 0, 0, DateTimeKind.Utc), new DateTime(2026, 4, 4, 13, 0, 0, DateTimeKind.Utc), new DateTime(2026, 12, 31, 20, 0, 0, DateTimeKind.Utc) })
                    for (int i = 0; i < 24; i++)
                    {
                        var utc = day.AddMinutes(i * 17).AddTicks(i * 1234567);
                        w.Add($"{id} {name} {Iso(utc)}", $"{logger.CurrentPathFor(utc)} {Iso(logger.NextBoundary(utc))}");
                    }
            }
        }
        foreach (var codec in new[] { StreamCodec.Aac, StreamCodec.Opus, StreamCodec.Mp3 })
            w.Add($"codec {codec}", Logger("piges relatives", TimeZoneInfo.Utc, TimeSpan.FromMinutes(59), codec).CurrentPathFor(new DateTime(2026, 1, 2, 3, 4, 5)));
    }

    private static void Catalog()
    {
        using var w = new Lines("airchecks-catalog.txt");
        string root = Path.Combine(Path.GetTempPath(), "ref-airchecks-" + Guid.NewGuid().ToString("N"));
        try
        {
            // Même arborescence dans le test Rust : (chemin, taille).
            (string Path, int Size)[] files =
            {
                ("RADIO/2026-10-24/23.mp3", 2_000_000), ("RADIO/2026-10-25/00.mp3", 1_048_576), ("RADIO/2026-10-25/01.mp3", 1_048_575), ("RADIO/2026-10-25/02.mp3", 5), ("RADIO/2026-10-25/03.mp3", 0),
                ("RADIO/2026-10-25/7.mp3", 11), ("RADIO/2026-10-25/99.mp3", 12), ("RADIO/2026-10-25/24.mp3", 13), ("RADIO/2026-10-25/.mp3", 14), ("RADIO/2026-10-25/123.mp3", 15), ("RADIO/2026-10-25/ab.mp3", 16),
                ("RADIO/2026-10-25/05.aac", 17), ("RADIO/2026-10-25/05.mp3.tmp", 18), ("RADIO/2026-10-25/ 6.mp3", 19), ("RADIO/2026-10-25/+8.mp3", 20), ("RADIO/2026-03-29/02.mp3", 21), ("RADIO/2026-03-29/03.mp3", 22),
                ("RADIO/2026-3-29/04.mp3", 23), ("RADIO/divers/05.mp3", 24), ("RADIO/2026-13-01/05.mp3", 25), ("AUTRE/2026-10-25/05.mp3", 26), ("RADIO/2026-10-26/10.MP3", 27),
            };
            foreach (var (path, size) in files)
            {
                string full = Path.Combine(root, path);
                Directory.CreateDirectory(Path.GetDirectoryName(full)!);
                File.WriteAllBytes(full, new byte[size]);
                File.SetLastWriteTimeUtc(full, new DateTime(2026, 10, 25, 1, 2, 3, DateTimeKind.Utc));
            }
            var paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
            var from = new DateOnly(2026, 3, 1);
            var to = new DateOnly(2026, 12, 31);
            string current = Path.Combine(root, "RADIO", "2026-10-25", "..", "2026-10-25", "00.mp3");
            var status = new AudioLoggerStatusDto(true, current, new DateTime(2026, 10, 24, 22, 10, 0, DateTimeKind.Utc), 1, 2, 3, null);
            var remote = new Dictionary<(DateOnly, int), long> { [(new DateOnly(2026, 10, 25), 0)] = 1, [(new DateOnly(2026, 10, 25), 4)] = 3_000_000, [(new DateOnly(2026, 10, 20), 12)] = 100, [(new DateOnly(2026, 1, 1), 1)] = 7 };
            foreach (var (name, catalog) in new (string, AircheckCatalog)[]
            {
                ("mp3", new(root, "RADIO", paris)),
                ("en cours", new(root, "RADIO", paris, status: () => status)),
                ("aac", new(root, "RADIO", paris, StreamCodec.Aac)),
                ("distant", new(root, "RADIO", paris) { RemoteHours = () => remote }),
                ("vide", new(root, "RIEN", paris)),
            })
            {
                foreach (var day in catalog.List(from, to))
                    foreach (var h in day.Hours)
                        w.Add($"{name} liste {day.LocalDate:yyyy-MM-dd} {h.Hour}", $"{h.SizeBytes} {Iso(h.StartedUtc)} complete={h.IsComplete} recording={h.IsRecording} {h.FileName}");
                foreach (var h in catalog.LocalHours()) w.Add($"{name} locale", $"{h.Date:yyyy-MM-dd} {h.Hour} {h.Path.Replace(root, "RACINE")} {h.SizeBytes} {Iso(h.LastWriteUtc)}");
                var (bytes, count) = catalog.Usage();
                w.Add($"{name} occupation", $"{bytes} {count}");
                w.Add($"{name} courant", $"{catalog.CurrentFile is not null} {catalog.IsCurrent(Path.Combine(root, "RADIO", "2026-10-25", "00.mp3"))} {catalog.IsCurrent(Path.Combine(root, "RADIO", "2026-10-25", "01.mp3"))}");
                foreach (var day in new[] { new DateOnly(2026, 10, 25), new DateOnly(2026, 3, 29), new DateOnly(2026, 10, 20) })
                    for (int hour = -1; hour <= 24; hour++)
                    {
                        if (catalog.Find(day, hour) is { } h) w.Add($"{name} heure {day:yyyy-MM-dd} {hour}", $"{h.SizeBytes} {Iso(h.StartedUtc)} complete={h.IsComplete} recording={h.IsRecording} {h.FileName}");
                        if (hour is >= 0 and < 24 && catalog.RemoteOnlySize(day, hour) is { } size) w.Add($"{name} distante {day:yyyy-MM-dd} {hour}", $"{size}");
                    }
            }
        }
        finally { Directory.Delete(root, true); }

        // Début en UTC de chaque heure, jours de changement d'heure compris, lu par des heures distantes (aucun fichier à créer).
        foreach (var id in Zones)
        {
            var catalog = new AircheckCatalog("/nulle-part", "RADIO", TimeZoneInfo.FindSystemTimeZoneById(id));
            foreach (var day in new[] { new DateOnly(2026, 3, 29), new DateOnly(2026, 3, 8), new DateOnly(2026, 10, 25), new DateOnly(2026, 11, 1), new DateOnly(2026, 4, 5), new DateOnly(2026, 10, 4), new DateOnly(2026, 7, 1) })
            {
                catalog.RemoteHours = () => Enumerable.Range(0, 24).ToDictionary(h => (day, h), h => 1L);
                foreach (var h in catalog.List(day, day).Single().Hours) w.Add($"début {id} {day:yyyy-MM-dd} {h.Hour}", Iso(h.StartedUtc));
            }
        }
    }

    private static void Texts()
    {
        using var w = new Lines("airchecks-logger.txt");
        var source = new TonePcmSource(new AudioFormat(48000, 2));
        void Refused(string name, Action build)
        {
            try { build(); w.Add(name, null); }
            catch (ArgumentException ex) { w.Add(name, ex.Message); }
        }
        foreach (int days in new[] { 0, 1, 365, 366, -5 }) Refused($"rétention {days}", () => _ = new AudioLogger(new AudioLoggerOptions("/piges", "RADIO", RetentionDays: days), "ffmpeg", source));
        foreach (int kbps in new[] { 0, 64, 100, 128, 320 }) Refused($"qualité {kbps}", () => _ = new AudioLogger(new AudioLoggerOptions("/piges", "RADIO", BitrateKbps: kbps), "ffmpeg", source));
        Refused("flac", () => _ = new AudioLogger(new AudioLoggerOptions("/piges", "RADIO", StreamCodec.Flac), "ffmpeg", source));
        var log = new List<string>();
        var logger = new AudioLogger(new AudioLoggerOptions("/piges", "RADIO"), "ffmpeg", source, new Journal(log.Add));
        Refused("changement rétention 0", () => logger.RetentionDays = 0);
        Refused("changement qualité 1", () => logger.BitrateKbps = 1);
        logger.RetentionDays = 45;
        logger.BitrateKbps = 192;
        w.Add("journal", string.Join(" | ", log));

        int i = 0;
        foreach (bool recording in new[] { true, false })
            foreach (var error in new[] { null, "", " ", "disque plein" })
                foreach (var (stalled, restarts) in new (double?, int)[] { (null, 0), (12.5, 0), (13.5, 2), (0.4, 1) })
                    foreach (var file in new[] { null, "/piges/RADIO/2026-10-08/05.mp3" })
                    {
                        var s = new AudioLoggerStatusDto(recording, file, null, 0, 0, 0, error, restarts, stalled);
                        var (status, message) = AudioLogger.Health(s);
                        w.Add($"santé {i++:000}", $"{status} {message} / {AudioLogger.Problem(s) ?? "<null>"}");
                    }
    }
}
