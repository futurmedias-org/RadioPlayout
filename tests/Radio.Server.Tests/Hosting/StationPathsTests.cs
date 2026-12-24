using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Encoders;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;
using Radio.Server.Encoders;
using Xunit;

namespace Radio.Server.Tests.Hosting;

/// <summary>
/// Fichiers par station (ADR-0049) : la station deja installee garde ses chemins (sa racine est la mediatheque entiere) ; une nouvelle station
/// recoit &lt;mediatheque&gt;/&lt;CODE&gt;, que le scan de la premiere saute ; aucune racine ne peut couvrir les fichiers d'une autre station.
/// Piges, voice tracks et presets Stereo Tool sont deja dans un sous-dossier par code sous leurs racines.
/// </summary>
public sealed class StationPathsTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly string _media = Path.Combine(Path.GetTempPath(), "radio-paths-" + Guid.NewGuid().ToString("N"));
    private readonly int _radio, _autre;

    public StationPathsTests()
    {
        Directory.CreateDirectory(_media);
        using var db = Db();
        var radio = new Station { Code = "RADIO", Name = "Station installee" };
        var autre = new Station { Code = "AUTRE", Name = "Nouvelle station" };
        db.Stations.AddRange(radio, autre);
        db.SaveChanges();
        _radio = radio.Id;
        _autre = autre.Id;
    }

    public void Dispose()
    {
        _database.Dispose();
        try { Directory.Delete(_media, true); } catch (Exception) { }
    }

    private RadioDbContext Db() => _database.Db();

    private string File(params string[] parts)
    {
        string path = Path.Combine(new[] { _media }.Concat(parts).ToArray());
        Directory.CreateDirectory(Path.GetDirectoryName(path)!);
        System.IO.File.WriteAllBytes(path, new byte[] { 1, 2, 3, 4 });
        return path;
    }

    private async Task IndexAsync(int stationId, string path)
    {
        using var db = Db();
        db.MediaItems.Add(new MediaItem { StationId = stationId, Title = Path.GetFileNameWithoutExtension(path), Artist = "x", FilePath = path, FilePathHash = RadioDbContext.HashPath(path), DurationMs = 1000, SearchText = "x" });
        await db.SaveChangesAsync();
    }

    [Fact]
    public async Task The_installed_station_keeps_its_root_and_a_new_station_gets_its_own_folder()
    {
        var media = new MediaAdminService(Db);
        var legacy = await media.AddRootAsync(_radio, _media, true, ItemKind.Music, null);
        string titre = File("FR", "titre.mp3");
        await IndexAsync(_radio, titre);

        // Station deja installee : elle a une racine, rien ne change.
        var (none, reason) = await media.EnsureStationRootAsync(_radio, "RADIO", _media);
        none.Should().BeNull();
        reason.Should().Contain("déjà");
        (await media.RootsAsync(_radio)).Select(r => r.Path).Should().Equal(legacy.Path);

        // Nouvelle station : <mediatheque>/AUTRE, cree sur le disque.
        var (root, _) = await media.EnsureStationRootAsync(_autre, "AUTRE", _media);
        root!.Path.Should().Be(Path.Combine(_media, "AUTRE"));
        Directory.Exists(root.Path).Should().BeTrue();
        (await media.EnsureStationRootAsync(_autre, "AUTRE", _media)).Root.Should().BeNull("une seule fois");

        // Le scan de la station installee saute le dossier de l'autre : ni indexe, ni manquant.
        string autreTitre = File("AUTRE", "jingle.mp3");
        var scan = await new MediaScanner(Db, null).ScanAsync((await media.EnabledRootsAsync(_radio)).Single(), new ScanOptions(Analyze: false));
        scan.FilesSeen.Should().Be(1, "seul FR/titre.mp3 est a RADIO");
        using (var db = Db())
        {
            (await db.MediaItems.AnyAsync(m => m.StationId == _radio && m.FilePath == autreTitre)).Should().BeFalse();
            (await db.MediaItems.SingleAsync(m => m.StationId == _radio && m.FilePath == titre)).IsMissing.Should().BeFalse();
        }
        (await MediaScanner.ForeignRootsUnderAsync(Db, (await media.EnabledRootsAsync(_radio)).Single())).Should().ContainSingle()
            .Which.Should().Be(Path.Combine(_media, "AUTRE") + Path.DirectorySeparatorChar);
        // L'autre station voit bien son fichier.
        var autreScan = await new MediaScanner(Db, null).ScanAsync((await media.EnabledRootsAsync(_autre)).Single(), new ScanOptions(Analyze: false));
        autreScan.FilesSeen.Should().Be(1);
    }

    [Fact]
    public async Task A_root_can_neither_be_another_station_root_nor_cover_its_files()
    {
        var media = new MediaAdminService(Db);
        await media.AddRootAsync(_radio, _media, true, ItemKind.Music, null);
        await IndexAsync(_radio, File("A80", "titre.mp3"));
        var same = () => media.AddRootAsync(_autre, _media, true, ItemKind.Music, null, _media);
        (await same.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*autre station (RADIO)*");
        var covering = () => media.AddRootAsync(_autre, Path.Combine(_media, "A80"), true, ItemKind.Music, null, _media);
        (await covering.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*fichiers de la station RADIO*");
        // Le dossier par defaut d'une station ne prend jamais un dossier deja indexe par une autre (station dont le code vaut un dossier existant).
        var (root, reason) = await media.EnsureStationRootAsync(_autre, "A80", _media);
        root.Should().BeNull();
        reason.Should().Contain("RADIO");
        // Un dossier propre, meme sous la racine de RADIO, est accepte.
        Directory.CreateDirectory(Path.Combine(_media, "PROPRE"));
        (await media.AddRootAsync(_autre, "PROPRE", true, ItemKind.Music, null, _media)).Path.Should().Be(Path.Combine(_media, "PROPRE"));
    }

    [Fact]
    public void Logger_voice_tracks_and_stereo_tool_files_live_in_a_folder_per_station_code()
    {
        string root = Path.Combine(_media, "donnees");
        new AircheckCatalog(Path.Combine(root, "logger"), "RADIO").StationDirectory.Should().Be(Path.Combine(root, "logger", "RADIO"));
        new AircheckCatalog(Path.Combine(root, "logger"), "AUTRE").StationDirectory.Should().Be(Path.Combine(root, "logger", "AUTRE"));
        new StereoToolStore(Path.Combine(root, "stereotool"), "RADIO").StationDirectory.Should().Be(Path.Combine(root, "stereotool", "RADIO"));
        new StereoToolStore(Path.Combine(root, "stereotool"), "AUTRE").StationDirectory.Should().Be(Path.Combine(root, "stereotool", "AUTRE"));
        MediaAdminService.StationMediaDirectory(_media, "AUTRE").Should().Be(Path.Combine(_media, "AUTRE"));
        new VoiceTrackService(Db, Path.Combine(root, "vt")).RootDirectory.Should().Be(Path.GetFullPath(Path.Combine(root, "vt")), "voice tracks : <racine>/<CODE>/<annee>/<mois>");
    }
}
