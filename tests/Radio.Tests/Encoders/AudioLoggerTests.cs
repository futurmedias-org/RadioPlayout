using System.Diagnostics;
using FluentAssertions;
using Radio.Audio;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>Logger d'antenne : fichiers par periode, rotation sans perte visible, purge par anciennete, disque plein, retention et qualite a chaud.</summary>
public sealed class AudioLoggerTests : IDisposable
{
    private static readonly AudioFormat Fmt = new(48000, 2);
    private static readonly string? Ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-logger-" + Guid.NewGuid().ToString("N"));

    public void Dispose() { try { Directory.Delete(_root, true); } catch (Exception) { } }

    /// <summary>Attend que FFmpeg ait ecrit la premiere trame du fichier courant (jusqu'a 5 s : demarrage du processus sous charge) et rend son debit.</summary>
    private static async Task<int> BitrateWhenWrittenAsync(string path)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (sw.ElapsedMilliseconds < 5000)
        {
            int b = File.Exists(path) ? BitrateOfFirstFrame(path) : 0;
            if (b > 0) return b;
            await Task.Delay(100);
        }
        return File.Exists(path) ? BitrateOfFirstFrame(path) : 0;
    }

    /// <summary>Lit un fichier que le logger tient encore ouvert (FileShare.Read cote ecriture) : ouverture en lecture partagee.</summary>
    private static byte[] ReadShared(string path)
    {
        using var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite);
        using var ms = new MemoryStream();
        fs.CopyTo(ms);
        return ms.ToArray();
    }

    /// <summary>Debit (kb/s) de la premiere trame audio du fichier ; 0 si aucune trame.</summary>
    private static int BitrateOfFirstFrame(string path) => FrameBitrates(path).FirstOrDefault();

    /// <summary>
    /// Debits (kb/s) des trames MPEG-1 Layer III du fichier, de trame en trame (longueur = 144 x debit / frequence + bourrage) : un en-tete
    /// ID3v2 eventuel est saute, comme une trame d'information Xing / Info (debit du conteneur, pas de son) ; la premiere synchro valide est
    /// cherchee dans les 8 premiers ko. Une trame tronquee en fin de fichier (fichier encore ouvert) n'est pas comptee.
    /// </summary>
    private static List<int> FrameBitrates(string path)
    {
        var bytes = ReadShared(path);
        int[] kbpsTable = { 0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0 };
        int[] rateTable = { 44100, 48000, 32000, 0 };
        (int Kbps, int Length) Header(int at)
        {
            if (at + 4 > bytes.Length || bytes[at] != 0xFF || (bytes[at + 1] & 0xFE) != 0xFA) return (0, 0); // synchro, MPEG-1, Layer III
            int kbps = kbpsTable[bytes[at + 2] >> 4], rate = rateTable[(bytes[at + 2] >> 2) & 3];
            return kbps == 0 || rate == 0 ? (0, 0) : (kbps, 144_000 * kbps / rate + ((bytes[at + 2] >> 1) & 1));
        }
        bool IsInfoFrame(int at)
        {
            int side = (bytes[at + 3] >> 6) == 3 ? 17 : 32; // informations annexes : mono 17 octets, stereo 32
            int tag = at + 4 + ((bytes[at + 1] & 1) == 0 ? 2 : 0) + side;
            if (tag + 4 > bytes.Length) return false;
            string s = System.Text.Encoding.ASCII.GetString(bytes, tag, 4);
            return s is "Xing" or "Info";
        }

        int i = 0;
        if (bytes.Length >= 10 && bytes[0] == (byte)'I' && bytes[1] == (byte)'D' && bytes[2] == (byte)'3')
            i = 10 + ((bytes[6] & 0x7F) << 21 | (bytes[7] & 0x7F) << 14 | (bytes[8] & 0x7F) << 7 | (bytes[9] & 0x7F));
        int limit = Math.Min(bytes.Length, i + 8192);
        while (i < limit && Header(i).Length == 0) i++;
        var result = new List<int>();
        for (var h = Header(i); h.Length > 0 && i + h.Length <= bytes.Length; i += h.Length, h = Header(i))
            if (result.Count > 0 || !IsInfoFrame(i)) result.Add(h.Kbps);
        return result;
    }

    [Fact]
    public void Flac_is_refused_by_the_logger_with_a_clear_message()
    {
        // Les piges restent compressees (ADR-0040) : le FLAC sert a alimenter Stereo Tool, pas a remplir le disque des piges.
        var opt = new AudioLoggerOptions(_root, "RADIO", StreamCodec.Flac, 128, RetentionDays: 7, MinFreeBytes: 0);
        var act = () => new AudioLogger(opt, Ffmpeg ?? "ffmpeg", new TonePcmSource(Fmt));
        act.Should().Throw<ArgumentException>().WithMessage("*FLAC*MP3, AAC ou Opus*");
    }

    [SkippableFact]
    public async Task Bitrate_changed_at_runtime_applies_to_the_next_file_while_the_current_one_keeps_its_own()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        var opt = new AudioLoggerOptions(_root, "RADIO", StreamCodec.Mp3, 64, RetentionDays: 7, MinFreeBytes: 0, Rotation: TimeSpan.FromSeconds(2));
        await using var logger = new AudioLogger(opt, Ffmpeg!, new TonePcmSource(Fmt));
        logger.BitrateKbps.Should().Be(64, "valeur des options au demarrage");
        logger.Start();
        await Task.Delay(700);
        string before = logger.Status.CurrentFile!;
        logger.BitrateKbps = 192;
        logger.BitrateKbps.Should().Be(192, "lu par la rotation suivante");
        // Rotation suivante (au plus 2 s) : le fichier en cours au moment du changement est ferme, avec la fin de son encodage.
        (await WaitAsync(() => logger.Status.CurrentFile != before, 10)).Should().BeTrue("rotation toutes les 2 s");
        string next = logger.Status.CurrentFile!;
        var beforeFrames = FrameBitrates(before);
        beforeFrames.Should().NotBeEmpty($"le fichier ferme contient son son, meme s'il n'a vecu qu'une fraction de periode ({new FileInfo(before).Length} octets)");
        beforeFrames.Should().OnlyContain(k => k == 64, "le fichier en cours au moment du changement garde son debit d'un bout a l'autre");
        (await BitrateWhenWrittenAsync(next)).Should().Be(192, "le fichier suivant prend la nouvelle qualite des sa premiere trame : rien de l'encodeur precedent n'y deborde");
        // Encore une rotation : la nouvelle qualite tient, sans redemarrage.
        (await WaitAsync(() => logger.Status.CurrentFile != next, 10)).Should().BeTrue("rotation toutes les 2 s");
        string after = logger.Status.CurrentFile!;
        FrameBitrates(next).Should().NotBeEmpty().And.OnlyContain(k => k == 192, "fichier entier a 192 kb/s");
        (await BitrateWhenWrittenAsync(after)).Should().Be(192, "le fichier d'apres aussi");
        logger.Status.IsRecording.Should().BeTrue();
    }

    private static async Task<bool> WaitAsync(Func<bool> condition, double seconds)
    {
        var sw = Stopwatch.StartNew();
        while (sw.Elapsed.TotalSeconds < seconds)
        {
            if (condition()) return true;
            await Task.Delay(50);
        }
        return condition();
    }

    [Fact]
    public void Bitrate_must_be_one_of_the_proposed_values_at_startup_and_at_runtime()
    {
        var logger = new AudioLogger(new AudioLoggerOptions(_root, "RADIO"), "ffmpeg", new TonePcmSource(Fmt));
        logger.BitrateKbps.Should().Be(128, "128 kb/s par defaut depuis le 2026-09-24 : 64 kb/s a ete juge mediocre a l'ecoute");
        AircheckConventions.DefaultBitrateKbps.Should().Be(128);
        AircheckConventions.BitrateChoices.Should().Equal(64, 96, 128, 160, 192, 256, 320);
        foreach (int kbps in AircheckConventions.BitrateChoices) { logger.BitrateKbps = kbps; logger.BitrateKbps.Should().Be(kbps); }
        var free = () => logger.BitrateKbps = 100;
        free.Should().Throw<ArgumentOutOfRangeException>("pas de valeur libre : FFmpeg arrondirait en silence a un palier MPEG");
        logger.BitrateKbps.Should().Be(320, "une valeur refusee ne change rien");
        var badOptions = () => new AudioLogger(new AudioLoggerOptions(_root, "RADIO", BitrateKbps: 112), "ffmpeg", new TonePcmSource(Fmt));
        badOptions.Should().Throw<ArgumentOutOfRangeException>();
    }

    [SkippableFact]
    public async Task Rotates_on_period_boundaries_and_produces_mp3_files()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        var opt = new AudioLoggerOptions(_root, "RADIO", StreamCodec.Mp3, 64, RetentionDays: 7, MinFreeBytes: 0, Rotation: TimeSpan.FromSeconds(2));
        await using var logger = new AudioLogger(opt, Ffmpeg!, new TonePcmSource(Fmt));
        logger.Start();
        await Task.Delay(5500);
        var status = logger.Status;
        status.IsRecording.Should().BeTrue();
        status.BytesWritten.Should().BeGreaterThan(20_000, "64 kb/s = 8 ko/s");
        var files = Directory.GetFiles(Path.Combine(_root, "RADIO"), "*.mp3", SearchOption.AllDirectories).OrderBy(f => f).ToList();
        files.Count.Should().BeInRange(3, 4, "un fichier par periode de 2 s sur 5,5 s (la premiere periode est partielle)");
        foreach (var f in files.Skip(1).Take(files.Count - 2))
        {
            var bytes = File.ReadAllBytes(f);
            bytes.Length.Should().BeGreaterThan(8000, f + " : une periode pleine de 2 s a 8 ko/s");
            bytes[0].Should().Be(0xFF, "trame MP3");
        }
        var first = File.ReadAllBytes(files[0]);
        if (first.Length > 0) first[0].Should().Be(0xFF, "meme le fichier partiel est un MP3 valide (il peut etre vide si la periode partielle etait trop courte)");
        status.CurrentFile.Should().Be(files.Last());
        Path.GetFileName(Path.GetDirectoryName(files[0])!).Should().MatchRegex(@"^\d{4}-\d{2}-\d{2}$");
    }

    [Fact]
    public void Purge_removes_day_folders_older_than_the_retention_and_counts_kept_files()
    {
        var opt = new AudioLoggerOptions(_root, "RADIO", RetentionDays: 2, MinFreeBytes: 0);
        var now = new DateTime(2026, 9, 21, 12, 0, 0, DateTimeKind.Utc);
        foreach (var day in new[] { "2026-09-17", "2026-09-18", "2026-09-19", "2026-09-20", "2026-09-21" })
        {
            var dir = Path.Combine(_root, "RADIO", day);
            Directory.CreateDirectory(dir);
            File.WriteAllBytes(Path.Combine(dir, "10.mp3"), new byte[10]);
            File.WriteAllBytes(Path.Combine(dir, "11.mp3"), new byte[10]);
        }
        Directory.CreateDirectory(Path.Combine(_root, "RADIO", "notes")); // dossier etranger : jamais touche
        var logger = new AudioLogger(opt, "ffmpeg", new TonePcmSource(Fmt), utcNow: () => now);
        int kept = logger.Purge();
        kept.Should().Be(6, "3 jours gardes (19, 20, 21) x 2 fichiers");
        Directory.Exists(Path.Combine(_root, "RADIO", "2026-09-17")).Should().BeFalse();
        Directory.Exists(Path.Combine(_root, "RADIO", "2026-09-18")).Should().BeFalse();
        Directory.Exists(Path.Combine(_root, "RADIO", "2026-09-19")).Should().BeTrue();
        Directory.Exists(Path.Combine(_root, "RADIO", "notes")).Should().BeTrue();
    }

    [Fact]
    public void Retention_changed_at_runtime_applies_to_the_next_purge_and_stays_within_bounds()
    {
        var opt = new AudioLoggerOptions(_root, "RADIO", RetentionDays: 30, MinFreeBytes: 0);
        var now = new DateTime(2026, 9, 24, 12, 0, 0, DateTimeKind.Utc);
        foreach (var day in new[] { "2026-09-10", "2026-09-20", "2026-09-22", "2026-09-23", "2026-09-24" })
        {
            var dir = Path.Combine(_root, "RADIO", day);
            Directory.CreateDirectory(dir);
            File.WriteAllBytes(Path.Combine(dir, "10.mp3"), new byte[10]);
        }
        var logger = new AudioLogger(opt, "ffmpeg", new TonePcmSource(Fmt), utcNow: () => now);
        logger.RetentionDays.Should().Be(30, "valeur des options au demarrage");
        logger.Purge().Should().Be(5, "tout tient dans 30 jours");

        logger.RetentionDays = 2;
        logger.Purge().Should().Be(3, "22, 23 et 24 septembre gardes : la nouvelle retention est lue par la purge suivante");
        Directory.Exists(Path.Combine(_root, "RADIO", "2026-09-10")).Should().BeFalse();
        Directory.Exists(Path.Combine(_root, "RADIO", "2026-09-20")).Should().BeFalse();
        Directory.Exists(Path.Combine(_root, "RADIO", "2026-09-22")).Should().BeTrue();
        logger.Status.FilesKept.Should().Be(3);

        var tooShort = () => logger.RetentionDays = 0;
        tooShort.Should().Throw<ArgumentOutOfRangeException>();
        var tooLong = () => logger.RetentionDays = 366;
        tooLong.Should().Throw<ArgumentOutOfRangeException>();
        logger.RetentionDays.Should().Be(2, "une valeur refusee ne change rien");
        var badOptions = () => new AudioLogger(new AudioLoggerOptions(_root, "RADIO", RetentionDays: 0), "ffmpeg", new TonePcmSource(Fmt));
        badOptions.Should().Throw<ArgumentOutOfRangeException>();
        AudioLoggerOptions.DefaultRetentionDays.Should().Be(30, "un mois : le minimum legal, reglable depuis le client");
        new AudioLoggerOptions(_root, "RADIO").RetentionDays.Should().Be(30);
    }

    [Fact]
    public void Paths_and_boundaries_follow_the_station_local_hour()
    {
        var paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
        var opt = new AudioLoggerOptions(_root, "RADIO", TimeZone: paris);
        var logger = new AudioLogger(opt, "ffmpeg", new TonePcmSource(Fmt));
        var utc = new DateTime(2026, 9, 21, 22, 30, 0, DateTimeKind.Utc); // 00:30 le 22/09 a Paris
        logger.CurrentPathFor(utc).Should().Be(Path.Combine(_root, "RADIO", "2026-09-22", "00.mp3"));
        logger.NextBoundary(utc).Should().Be(new DateTime(2026, 9, 21, 23, 0, 0, DateTimeKind.Utc));
    }

    [SkippableFact]
    public async Task Low_disk_space_pauses_recording_with_an_incident_instead_of_filling_the_disk()
    {
        Skip.If(Ffmpeg is null, "ffmpeg introuvable");
        var opt = new AudioLoggerOptions(_root, "RADIO", MinFreeBytes: long.MaxValue, Rotation: TimeSpan.FromSeconds(2));
        var incidents = new List<string>();
        await using var logger = new AudioLogger(opt, Ffmpeg!, new TonePcmSource(Fmt));
        logger.Incident += incidents.Add;
        logger.Start();
        await Task.Delay(600);
        logger.Status.IsRecording.Should().BeFalse();
        incidents.Should().ContainSingle().Which.Should().Contain("suspendu");
        Directory.Exists(Path.Combine(_root, "RADIO")).Should().BeFalse("aucun fichier ouvert");
    }
}
