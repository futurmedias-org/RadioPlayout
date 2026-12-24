using FluentAssertions;
using Radio.Contracts;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Tests.Encoders;

/// <summary>Catalogue des piges : lecture de l'arborescence du logger, heure en cours, completude, occupation, noms de telechargement.</summary>
public sealed class AircheckCatalogTests : IDisposable
{
    private static readonly TimeZoneInfo Paris = TimeZoneInfo.FindSystemTimeZoneById("Europe/Paris");
    private readonly string _root = Path.Combine(Path.GetTempPath(), "radio-airchecks-" + Guid.NewGuid().ToString("N"));

    public void Dispose() { try { Directory.Delete(_root, true); } catch (Exception) { } }

    private string Write(string day, string name, int bytes)
    {
        var dir = Path.Combine(_root, "RADIO", day);
        Directory.CreateDirectory(dir);
        string path = Path.Combine(dir, name);
        File.WriteAllBytes(path, new byte[bytes]);
        return path;
    }

    [Fact]
    public void Lists_existing_hours_by_day_newest_first_with_recording_and_completeness()
    {
        Write("2026-09-22", "08.mp3", 1_500_000);
        Write("2026-09-22", "09.mp3", 1_500_000);
        Write("2026-09-23", "23.mp3", 1_500_000);
        Write("2026-09-24", "07.mp3", 400_000);                      // serveur demarre a 07h50 : incomplete
        Write("2026-09-24", "08.mp3", 1_500_000);
        string current = Write("2026-09-24", "09.mp3", 250_000);    // en cours d'ecriture
        Write("2026-09-24", "notes.txt", 10);                        // etranger : ignore
        Write("2026-09-24", "99.mp3", 10);                           // heure impossible : ignoree
        Directory.CreateDirectory(Path.Combine(_root, "RADIO", "brouillon"));
        var startedUtc = new DateTime(2026, 9, 24, 7, 0, 0, DateTimeKind.Utc);
        var catalog = new AircheckCatalog(_root, "RADIO", Paris, status: () => new AudioLoggerStatusDto(true, current, startedUtc, 250_000, 5, 1L << 40, null));

        var days = catalog.List(new DateOnly(2026, 9, 1), new DateOnly(2026, 9, 30));
        days.Select(d => d.LocalDate).Should().Equal(new DateOnly(2026, 9, 24), new DateOnly(2026, 9, 23), new DateOnly(2026, 9, 22));
        var today = days[0];
        today.Hours.Select(h => h.Hour).Should().Equal(7, 8, 9);
        today.TotalBytes.Should().Be(400_000 + 1_500_000 + 250_000);
        var seven = today.Hours[0];
        seven.IsComplete.Should().BeFalse("moins d'un Mo : le serveur a demarre en cours d'heure");
        seven.IsRecording.Should().BeFalse();
        seven.StartedUtc.Should().Be(new DateTime(2026, 9, 24, 5, 0, 0, DateTimeKind.Utc), "07h a Paris en ete = 05h UTC");
        seven.FileName.Should().Be("RADIO_2026-09-24_07h.mp3");
        today.Hours[1].IsComplete.Should().BeTrue();
        var nine = today.Hours[2];
        nine.IsRecording.Should().BeTrue();
        nine.IsComplete.Should().BeFalse("un fichier en cours d'ecriture n'est jamais complet");
        nine.StartedUtc.Should().Be(startedUtc, "debut reel donne par le logger");
        nine.SizeBytes.Should().Be(250_000);
        catalog.IsCurrent(catalog.PathFor(new DateOnly(2026, 9, 24), 9)).Should().BeTrue();
        catalog.IsCurrent(catalog.PathFor(new DateOnly(2026, 9, 24), 8)).Should().BeFalse();

        catalog.List(new DateOnly(2026, 9, 23), new DateOnly(2026, 9, 23)).Should().ContainSingle().Which.LocalDate.Should().Be(new DateOnly(2026, 9, 23));
        catalog.List(new DateOnly(2026, 10, 1), new DateOnly(2026, 10, 2)).Should().BeEmpty();
        catalog.Find(new DateOnly(2026, 9, 22), 8)!.SizeBytes.Should().Be(1_500_000);
        catalog.Find(new DateOnly(2026, 9, 22), 10).Should().BeNull();
        catalog.Find(new DateOnly(2026, 9, 22), 24).Should().BeNull();

        var (used, files) = catalog.Usage();
        files.Should().Be(6, "les six heures ; ni notes.txt ni 99.mp3");
        used.Should().Be(1_500_000 * 4L + 400_000 + 250_000);
        catalog.FreeBytes().Should().BeGreaterThan(0);
        catalog.StationDirectory.Should().Be(Path.Combine(_root, "RADIO"));
        catalog.ContentType.Should().Be("audio/mpeg");
        catalog.DownloadName(new DateOnly(2026, 9, 23), 21).Should().Be("RADIO_2026-09-23_21h.mp3");
    }

    [Fact]
    public void Empty_or_missing_root_lists_nothing_and_measures_zero()
    {
        var catalog = new AircheckCatalog(Path.Combine(_root, "absent"), "RADIO", Paris);
        catalog.List(new DateOnly(2026, 1, 1), new DateOnly(2026, 12, 31)).Should().BeEmpty();
        catalog.Usage().Should().Be((0L, 0));
        catalog.Find(new DateOnly(2026, 9, 24), 10).Should().BeNull();
        catalog.IsCurrent(catalog.PathFor(new DateOnly(2026, 9, 24), 10)).Should().BeFalse("sans logger, aucune heure n'est en cours");
        catalog.LocalDate(new DateTime(2026, 9, 24, 22, 30, 0, DateTimeKind.Utc)).Should().Be(new DateOnly(2026, 9, 25), "00h30 a Paris");
    }

    [Fact]
    public void Codec_drives_extension_content_type_and_download_name()
    {
        var opus = new AircheckCatalog(_root, "RADIO", Paris, StreamCodec.Opus);
        opus.Extension.Should().Be(".ogg");
        opus.ContentType.Should().Be("audio/ogg");
        opus.DownloadName(new DateOnly(2026, 9, 23), 5).Should().Be("RADIO_2026-09-23_05h.ogg");
        var flac = new AircheckCatalog(_root, "RADIO", Paris, StreamCodec.Flac);
        flac.Extension.Should().Be(".ogg", "FLAC en conteneur Ogg, comme Opus (ADR-0040)");
        flac.ContentType.Should().Be("audio/ogg");
        AircheckConventions.FileName("AUTRE", new DateOnly(2026, 1, 2), 0, "mp3").Should().Be("AUTRE_2026-01-02_00h.mp3");
        AircheckConventions.IsValidRetention(1).Should().BeTrue();
        AircheckConventions.IsValidRetention(365).Should().BeTrue();
        AircheckConventions.IsValidRetention(0).Should().BeFalse();
        AircheckConventions.IsValidRetention(366).Should().BeFalse();
    }
}
