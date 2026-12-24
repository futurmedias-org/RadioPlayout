using System.Globalization;
using Radio.Contracts;

namespace Radio.Server.Encoders;

/// <summary>Une heure de pige sur le disque, telle que le catalogue la voit.</summary>
public sealed record AircheckLocalHour(DateOnly Date, int Hour, string Path, long SizeBytes, DateTime LastWriteUtc);

/// <summary>
/// Catalogue des piges : lit l'arborescence du logger d'antenne (<racine>/<station>/<aaaa-MM-jj>/<HH>.<ext>) sans
/// rien ecrire, marque l'heure en cours (fichier encore ecrit) et mesure l'occupation. Independant du logger lui-meme : les fichiers
/// des lancements precedents restent listables quand il est arrete ou desactive ; l'etat du logger vient d'un delegue.
/// <para>Les heures qui ne sont plus que sur le stockage S3 (<see cref="RemoteHours"/>, ADR-0057) se lisent de la meme facon : un appelant ne voit pas la difference. La taille exacte de l'objet tient
/// lieu de taille de fichier (seuil <see cref="PlausibleHourBytes"/>, cache du poste) ; la duree, le poste la lit dans le fichier qu'il recoit.</para>
/// </summary>
public sealed class AircheckCatalog
{
    /// <summary>En dessous de cette taille, une heure achevee est declaree incomplete (~2 min a 64 kb/s : serveur relance en cours d'heure, encodeur tombe).</summary>
    public const long PlausibleHourBytes = 1024 * 1024;

    private readonly Func<AudioLoggerStatusDto?> _status;

    public AircheckCatalog(string rootDirectory, string stationCode, TimeZoneInfo? timeZone = null, StreamCodec codec = StreamCodec.Mp3, Func<AudioLoggerStatusDto?>? status = null)
    {
        RootDirectory = rootDirectory;
        StationCode = stationCode;
        TimeZone = timeZone ?? TimeZoneInfo.Utc;
        (Extension, ContentType) = codec switch
        {
            StreamCodec.Aac => (".aac", "audio/aac"),
            StreamCodec.Opus or StreamCodec.Flac => (".ogg", "audio/ogg"),
            _ => (".mp3", "audio/mpeg"),
        };
        _status = status ?? (() => null);
    }

    public string RootDirectory { get; }
    public string StationCode { get; }

    /// <summary>
    /// Heures presentes sur le stockage S3, avec la taille de leur objet (ADR-0057) ; null ou absent : pas de stockage distant. Lu en memoire : ni la liste ni la fiche d'une heure n'attendent le reseau.
    /// Le fichier local, quand il existe, l'emporte.
    /// </summary>
    public Func<IReadOnlyDictionary<(DateOnly Date, int Hour), long>?>? RemoteHours { get; set; }
    /// <summary>Dossier des piges de la station : <racine>/<station>.</summary>
    public string StationDirectory => Path.Combine(RootDirectory, StationCode);
    public TimeZoneInfo TimeZone { get; }
    public string Extension { get; }
    public string ContentType { get; }

    public string PathFor(DateOnly date, int hour) => Path.Combine(StationDirectory, date.ToString("yyyy-MM-dd", CultureInfo.InvariantCulture), hour.ToString("00", CultureInfo.InvariantCulture) + Extension);

    /// <summary>Nom propose au telechargement : « RADIO_2026-09-23_21h.mp3 ».</summary>
    public string DownloadName(DateOnly date, int hour) => AircheckConventions.FileName(StationCode, date, hour, Extension);

    /// <summary>Date locale (fuseau de la station) de l'instant donne.</summary>
    public DateOnly LocalDate(DateTime utc) => DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(utc, DateTimeKind.Utc), TimeZone));

    /// <summary>Le fichier que le logger ecrit en ce moment ; null sans logger.</summary>
    public string? CurrentFile => _status()?.CurrentFile;

    /// <summary>Vrai si le chemin est le fichier que le logger ecrit en ce moment.</summary>
    public bool IsCurrent(string path) => CurrentFile is { } current && SamePath(current, path);

    public static bool SamePath(string a, string b)
        => string.Equals(Path.GetFullPath(a), Path.GetFullPath(b), OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal);

    /// <summary>Taille de l'objet distant d'une heure qui n'est plus sur le disque ; null si l'heure est locale ou inconnue du stockage distant.</summary>
    public long? RemoteOnlySize(DateOnly date, int hour)
    {
        if (RemoteHours?.Invoke() is not { } remote || !remote.TryGetValue((date, hour), out long size)) return null;
        return File.Exists(PathFor(date, hour)) ? null : size;
    }

    /// <summary>Heures presentes sur le disque, la plus ancienne en premier. Illisible : ignoree a ce tour, reprise au suivant.</summary>
    public IReadOnlyList<AircheckLocalHour> LocalHours()
    {
        var hours = new List<AircheckLocalHour>();
        if (!Directory.Exists(StationDirectory)) return hours;
        foreach (var dir in Directory.GetDirectories(StationDirectory))
        {
            if (!DateOnly.TryParseExact(Path.GetFileName(dir), "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var day)) continue;
            string[] files;
            try { files = Directory.GetFiles(dir, "??" + Extension); } catch (Exception) { continue; }
            foreach (var file in files)
            {
                if (!int.TryParse(Path.GetFileNameWithoutExtension(file), NumberStyles.None, CultureInfo.InvariantCulture, out int hour) || hour > 23) continue;
                try
                {
                    var info = new FileInfo(file);
                    if (info.Exists) hours.Add(new AircheckLocalHour(day, hour, file, info.Length, info.LastWriteTimeUtc));
                }
                catch (Exception) { }
            }
        }
        hours.Sort((a, b) => a.Date != b.Date ? a.Date.CompareTo(b.Date) : a.Hour.CompareTo(b.Hour));
        return hours;
    }

    /// <summary>Journees de <paramref name="from"/> a <paramref name="to"/> incluses qui ont au moins un fichier, la plus recente en premier ; heures croissantes dans la journee.</summary>
    public IReadOnlyList<AircheckDayDto> List(DateOnly from, DateOnly to)
    {
        var byDay = new Dictionary<DateOnly, List<AircheckHourDto>>();
        if (Directory.Exists(StationDirectory))
        {
            var status = _status();
            foreach (var dir in Directory.GetDirectories(StationDirectory))
            {
                if (!DateOnly.TryParseExact(Path.GetFileName(dir), "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out var day) || day < from || day > to) continue;
                var hours = new List<AircheckHourDto>();
                foreach (var file in Directory.GetFiles(dir, "??" + Extension))
                {
                    if (Describe(day, file, status) is { } hour) hours.Add(hour);
                }
                if (hours.Count > 0) byDay[day] = hours;
            }
        }
        if (RemoteHours?.Invoke() is { } remote)
        {
            foreach (var ((day, hour), size) in remote)
            {
                if (day < from || day > to) continue;
                if (byDay.TryGetValue(day, out var hours))
                {
                    if (hours.All(h => h.Hour != hour)) hours.Add(DescribeRemote(day, hour, size));
                }
                else byDay[day] = new List<AircheckHourDto> { DescribeRemote(day, hour, size) };
            }
        }
        var days = byDay.Select(d =>
        {
            d.Value.Sort((a, b) => a.Hour.CompareTo(b.Hour));
            return new AircheckDayDto(d.Key, d.Value);
        }).ToList();
        days.Sort((a, b) => b.LocalDate.CompareTo(a.LocalDate));
        return days;
    }

    /// <summary>La pige d'une heure donnee, ou null si le fichier n'existe pas.</summary>
    public AircheckHourDto? Find(DateOnly date, int hour)
    {
        if (hour is < 0 or > 23) return null;
        string path = PathFor(date, hour);
        if (File.Exists(path)) return Describe(date, path, _status());
        return RemoteHours?.Invoke() is { } remote && remote.TryGetValue((date, hour), out long size) ? DescribeRemote(date, hour, size) : null;
    }

    /// <summary>Une heure seulement sur le stockage distant : achevee par construction (on n'y envoie que des fichiers fermes), meme seuil de plausibilite qu'un fichier local.</summary>
    private AircheckHourDto DescribeRemote(DateOnly day, int hour, long size)
        => new(hour, size, HourStartUtc(day, hour), size >= PlausibleHourBytes, false, DownloadName(day, hour));

    private AircheckHourDto? Describe(DateOnly day, string path, AudioLoggerStatusDto? status)
    {
        if (!int.TryParse(Path.GetFileNameWithoutExtension(path), NumberStyles.None, CultureInfo.InvariantCulture, out int hour) || hour > 23) return null;
        long size;
        try { size = new FileInfo(path).Length; } catch (Exception) { return null; }
        bool recording = status?.CurrentFile is { } current && string.Equals(Path.GetFullPath(current), Path.GetFullPath(path), OperatingSystem.IsWindows() ? StringComparison.OrdinalIgnoreCase : StringComparison.Ordinal);
        DateTime? started = recording ? status!.CurrentFileStartedUtc ?? HourStartUtc(day, hour) : HourStartUtc(day, hour);
        return new AircheckHourDto(hour, size, started, !recording && size >= PlausibleHourBytes, recording, DownloadName(day, hour));
    }

    /// <summary>Debut de l'heure locale en UTC ; heure sautee au changement d'heure : l'heure suivante ; heure doublee : la premiere occurrence.</summary>
    private DateTime? HourStartUtc(DateOnly day, int hour)
    {
        var local = day.ToDateTime(new TimeOnly(hour, 0), DateTimeKind.Unspecified);
        try
        {
            if (TimeZone.IsInvalidTime(local)) local = local.AddHours(1);
            return TimeZoneInfo.ConvertTimeToUtc(local, TimeZone);
        }
        catch (Exception) { return null; }
    }

    /// <summary>Octets et nombre de fichiers-heures sous le dossier de la station (toutes journees confondues), sur ce disque : le stockage distant n'occupe pas le serveur.</summary>
    public (long UsedBytes, int Files) Usage()
    {
        long bytes = 0;
        int files = 0;
        if (!Directory.Exists(StationDirectory)) return (0, 0);
        foreach (var dir in Directory.GetDirectories(StationDirectory))
        {
            if (!DateOnly.TryParseExact(Path.GetFileName(dir), "yyyy-MM-dd", CultureInfo.InvariantCulture, DateTimeStyles.None, out _)) continue;
            foreach (var file in Directory.GetFiles(dir, "??" + Extension))
            {
                if (!int.TryParse(Path.GetFileNameWithoutExtension(file), NumberStyles.None, CultureInfo.InvariantCulture, out int hour) || hour > 23) continue;
                try { bytes += new FileInfo(file).Length; files++; } catch (Exception) { }
            }
        }
        return (bytes, files);
    }

    /// <summary>Espace libre du volume qui porte la racine ; -1 si inconnu.</summary>
    public long FreeBytes() => FreeBytesFor(RootDirectory);

    /// <summary>Espace libre du volume qui porte un dossier (ou son premier ancetre existant : la racine n'existe pas encore au premier lancement) ; -1 si inconnu.</summary>
    public static long FreeBytesFor(string directory)
    {
        try
        {
            string? dir = Path.GetFullPath(directory);
            while (dir is not null && !Directory.Exists(dir)) dir = Path.GetDirectoryName(dir);
            return dir is null ? -1 : new DriveInfo(dir).AvailableFreeSpace;
        }
        catch (Exception) { return -1; }
    }
}
