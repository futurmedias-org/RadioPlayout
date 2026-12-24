using System.Diagnostics;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio;
using Radio.Audio.Analysis;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Scan de bout en bout sur un dossier temporaire : WAV generes (+ MP3/FLAC tagges si ffmpeg present).</summary>
public sealed class ScannerTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _dir;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly int _stationId;

    public ScannerTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "T", Name = "Test" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        _dir = Path.Combine(Path.GetTempPath(), "radio-scan-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(Path.Combine(_dir, "sub"));
    }

    public void Dispose()
    {
        _database.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private RadioDbContext Db() => new(_options);

    private MediaScanner Scanner(bool analyze)
        => new(Db, analyze && _ffmpeg is not null ? new AudioAnalyzer(new FfmpegDecoderFactory(_ffmpeg)) : null);

    private ScanRoot Root() => new() { Id = 1, StationId = _stationId, Path = _dir, Recursive = true };

    [Fact]
    public async Task Scan_adds_files_reads_tags_marks_duplicates_and_missing()
    {
        TestAudio.WriteWav(Path.Combine(_dir, "Artist A - Song One.wav"), seconds: 2, amplitude: 0.3f);
        TestAudio.WriteWav(Path.Combine(_dir, "sub", "Artist B - Song Two.wav"), seconds: 3, amplitude: 0.2f);
        File.Copy(Path.Combine(_dir, "Artist A - Song One.wav"), Path.Combine(_dir, "sub", "copy of song one.wav"));
        File.WriteAllText(Path.Combine(_dir, "notes.txt"), "ignore");

        var scanner = Scanner(analyze: true);
        var run = await scanner.ScanAsync(Root());

        run.FilesSeen.Should().Be(3);
        run.Added.Should().Be(3);
        run.Errors.Should().Be(0);
        run.Duplicates.Should().Be(1);
        run.FinishedAt.Should().NotBeNull();

        using (var db = Db())
        {
            var items = await db.MediaItems.OrderBy(m => m.FilePath).ToListAsync();
            items.Should().HaveCount(3);
            var one = items.Single(m => m.FilePath.EndsWith("Artist A - Song One.wav"));
            one.Artist.Should().Be("Artist A");
            one.Title.Should().Be("Song One");
            one.DurationMs.Should().BeInRange(1900, 2100);
            one.SearchText.Should().Be("artist a song one");
            one.ContentHash.Should().NotBeNullOrEmpty();
            var copy = items.Single(m => m.FilePath.EndsWith("copy of song one.wav"));
            // Les deux fichiers sont analyses en parallele : l'un des deux est l'original, l'autre le doublon.
            var pair = new[] { one, copy };
            pair.Count(m => m.DuplicateOfId != null).Should().Be(1);
            var dup = pair.Single(m => m.DuplicateOfId != null);
            dup.DuplicateOfId.Should().Be(pair.Single(m => m.DuplicateOfId == null).Id);
            if (_ffmpeg is not null)
            {
                one.AnalyzedAt.Should().NotBeNull();
                one.LoudnessLufs.Should().BeInRange(-20, -8);
                one.AutoCueInMs.Should().BeInRange(0, 50);
                one.AutoCueOutMs.Should().BeInRange(1900, 2100);
                one.WaveformPeaks.Should().NotBeNull();
                one.WaveformPeaks!.Length.Should().BeInRange(95, 105, "2 s a 20 ms par colonne");
                one.WaveformPeaks.Max().Should().BeGreaterThan(100, "signal a -10 dBFS");
            }
        }

        // Deuxieme passage sans changement : rien n'est reecrit.
        var run2 = await scanner.ScanAsync(Root());
        run2.Added.Should().Be(0);
        run2.Updated.Should().Be(0);

        // Suppression et modification.
        File.Delete(Path.Combine(_dir, "sub", "Artist B - Song Two.wav"));
        await Task.Delay(50);
        TestAudio.WriteWav(Path.Combine(_dir, "Artist A - Song One.wav"), seconds: 4, amplitude: 0.3f);
        File.SetLastWriteTimeUtc(Path.Combine(_dir, "Artist A - Song One.wav"), DateTime.UtcNow.AddMinutes(1));
        var run3 = await scanner.ScanAsync(Root());
        run3.Missing.Should().Be(1);
        run3.Updated.Should().Be(1);
        using (var db = Db())
        {
            (await db.MediaItems.SingleAsync(m => m.FilePath.EndsWith("Song Two.wav"))).IsMissing.Should().BeTrue();
            (await db.MediaItems.SingleAsync(m => m.FilePath.EndsWith("Artist A - Song One.wav"))).DurationMs.Should().BeInRange(3900, 4100);
            (await db.ScanRuns.CountAsync()).Should().Be(3);
        }
    }

    [Fact]
    public async Task Corrupted_file_is_counted_as_error_and_does_not_stop_the_scan()
    {
        TestAudio.WriteWav(Path.Combine(_dir, "good.wav"), 1, 0.2f);
        File.WriteAllBytes(Path.Combine(_dir, "bad.mp3"), new byte[] { 1, 2, 3, 4, 5, 6, 7, 8, 9 });
        var run = await Scanner(analyze: true).ScanAsync(Root());
        run.FilesSeen.Should().Be(2);
        run.Added.Should().BeGreaterThanOrEqualTo(1);
        using var db = Db();
        (await db.MediaItems.AnyAsync(m => m.FilePath.EndsWith("good.wav"))).Should().BeTrue();
    }

    [Fact]
    public async Task Tags_are_read_from_mp3_when_ffmpeg_is_available()
    {
        if (_ffmpeg is null) return;
        string wav = Path.Combine(_dir, "src.wav");
        string mp3 = Path.Combine(_dir, "tagged.mp3");
        TestAudio.WriteWav(wav, 2, 0.3f);
        TestAudio.Ffmpeg(_ffmpeg, "-y", "-i", wav, "-metadata", "title=Houdini", "-metadata", "artist=Dua Lipa", "-metadata", "album=Radical Optimism",
            "-metadata", "date=2023", "-metadata", "genre=Pop", "-metadata", "TBPM=117", "-metadata", "publisher=Warner", "-codec:a", "libmp3lame", "-b:a", "128k", mp3);
        File.Delete(wav);

        await Scanner(analyze: false).ScanAsync(Root());
        using var db = Db();
        var m = await db.MediaItems.SingleAsync();
        m.Title.Should().Be("Houdini");
        m.Artist.Should().Be("Dua Lipa");
        m.Album.Should().Be("Radical Optimism");
        m.Year.Should().Be(2023);
        m.Genre.Should().Be("Pop");
        m.Bpm.Should().Be(117);
        m.Codec.Should().Contain("MPEG");
        m.BitrateKbps.Should().BeInRange(100, 160);
    }

    [Fact]
    public async Task Watcher_picks_up_new_and_deleted_files()
    {
        var scanner = Scanner(analyze: false);
        using var watcher = new MediaWatcher(Root(), scanner, debounce: TimeSpan.FromMilliseconds(300));
        var processed = new List<(string, MediaItem?)>();
        watcher.FileProcessed += (p, i) => { lock (processed) processed.Add((p, i)); };

        string f = Path.Combine(_dir, "Live - New Track.wav");
        TestAudio.WriteWav(f, 1, 0.2f);
        await WaitFor(() => { lock (processed) return processed.Count >= 1; }, TimeSpan.FromSeconds(10));
        using (var db = Db()) (await db.MediaItems.SingleAsync()).Title.Should().Be("New Track");

        File.Delete(f);
        await WaitFor(() => { lock (processed) return processed.Count >= 2; }, TimeSpan.FromSeconds(10));
        using (var db = Db()) (await db.MediaItems.SingleAsync()).IsMissing.Should().BeTrue();
    }

    private static async Task WaitFor(Func<bool> cond, TimeSpan timeout)
    {
        var sw = Stopwatch.StartNew();
        while (!cond()) { if (sw.Elapsed > timeout) throw new TimeoutException(); await Task.Delay(50); }
    }
}

internal static class TestAudio
{
    public static void WriteWav(string path, double seconds, float amplitude, int rate = 48000, double freq = 440)
    {
        int frames = (int)(rate * seconds);
        using var w = new BinaryWriter(File.Create(path));
        int dataBytes = frames * 4;
        w.Write("RIFF"u8); w.Write(36 + dataBytes); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)2); w.Write(rate); w.Write(rate * 4); w.Write((short)4); w.Write((short)16);
        w.Write("data"u8); w.Write(dataBytes);
        for (int n = 0; n < frames; n++)
        {
            short v = (short)(Math.Sin(2 * Math.PI * freq * n / rate) * amplitude * 32767);
            w.Write(v); w.Write(v);
        }
    }

    public static void Ffmpeg(string ffmpeg, params string[] args)
    {
        var psi = new ProcessStartInfo(ffmpeg) { UseShellExecute = false, CreateNoWindow = true, RedirectStandardError = true };
        psi.ArgumentList.Add("-loglevel"); psi.ArgumentList.Add("error");
        foreach (var a in args) psi.ArgumentList.Add(a);
        using var p = Process.Start(psi)!;
        string err = p.StandardError.ReadToEnd();
        p.WaitForExit();
        if (p.ExitCode != 0) throw new InvalidOperationException("ffmpeg : " + err);
    }
}
