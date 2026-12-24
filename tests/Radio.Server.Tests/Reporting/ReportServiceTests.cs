using System.Xml.Linq;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Reporting;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Reporting;

public sealed class ReportServiceTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private static readonly DateTime T0 = new(2026, 9, 21, 10, 0, 0, DateTimeKind.Utc);

    public ReportServiceTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var a = new MediaItem { StationId = st.Id, Title = "Bruxelles je t'aime", Artist = "Angèle", Author = "Angèle Van Laeken", Composer = "Angèle Van Laeken; Tristan Salvati", Publisher = "Angèle VL Records", Label = "Universal", Isrc = "BEUM72000123", DurationMs = 203_000, FilePath = "/m/a.flac", FilePathHash = "a", SearchText = "a" };
        var b = new MediaItem { StationId = st.Id, Title = "Alors on danse; remix", Artist = "Stromae", DurationMs = 207_000, FilePath = "/m/b.flac", FilePathHash = "b", SearchText = "b" };
        var j = new MediaItem { StationId = st.Id, Kind = ItemKind.Jingle, Title = "Jingle", Artist = "", DurationMs = 8000, FilePath = "/j/1.wav", FilePathHash = "j", SearchText = "j" };
        db.MediaItems.AddRange(a, b, j);
        db.SaveChanges();
        db.AsRun.AddRange(
            new AsRunEntry { StationId = st.Id, MediaItemId = j.Id, Kind = ItemKind.Jingle, Title = "Jingle", Artist = "", StartedAtUtc = T0, PlayedMs = 8000, ClientKey = "1", HolderName = "srv" },
            new AsRunEntry { StationId = st.Id, MediaItemId = a.Id, Kind = ItemKind.Music, Title = a.Title, Artist = a.Artist, StartedAtUtc = T0.AddSeconds(8), PlayedMs = 200_000, ClientKey = "2", HolderName = "srv", ListenersStart = 120, ListenersEnd = 118 },
            new AsRunEntry { StationId = st.Id, MediaItemId = b.Id, Kind = ItemKind.Music, Title = b.Title, Artist = b.Artist, StartedAtUtc = T0.AddSeconds(208), PlayedMs = 150_000, ClientKey = "3", HolderName = "srv", Note = "coupe" },
            new AsRunEntry { StationId = st.Id, MediaItemId = a.Id, Kind = ItemKind.Music, Title = a.Title, Artist = a.Artist, StartedAtUtc = T0.AddHours(3), PlayedMs = 203_000, ClientKey = "4", HolderName = "studio", Source = "client" },
            new AsRunEntry { StationId = st.Id, MediaItemId = null, Kind = ItemKind.Music, Title = "Hors médiathèque", Artist = "Inconnu", StartedAtUtc = T0.AddHours(4), PlayedMs = 100_000, ClientKey = "5", HolderName = "srv" },
            new AsRunEntry { StationId = st.Id, MediaItemId = a.Id, Kind = ItemKind.Music, Title = a.Title, Artist = a.Artist, StartedAtUtc = T0.AddDays(2), PlayedMs = 203_000, ClientKey = "6", HolderName = "srv" });
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    [Fact]
    public async Task Query_joins_the_library_converts_to_local_time_and_summary_counts_missing_rights_data()
    {
        var svc = new ReportService(Db);
        var (tz, lines) = await svc.QueryAsync(_stationId, T0, T0.AddDays(1));
        tz.Id.Should().NotBe("UTC");
        lines.Should().HaveCount(5, "la ligne a J+2 est hors periode");
        lines[1].StartedAtLocal.Should().Be(T0.AddSeconds(8).AddHours(2), "Paris = UTC+2 en septembre");
        lines[1].Composer.Should().Contain("Salvati");
        lines[1].Isrc.Should().Be("BEUM72000123");
        lines[2].Author.Should().BeNull("Stromae sans donnees de droits");
        lines[4].Title.Should().Be("Hors médiathèque");
        lines[4].DurationMs.Should().Be(100_000, "sans media : la duree jouee sert de duree");

        var s = await svc.SummaryAsync(_stationId, T0, T0.AddDays(1));
        s.Entries.Should().Be(5);
        s.MusicEntries.Should().Be(4);
        s.ByKind[ItemKind.Jingle].Should().Be(1);
        s.MusicMs.Should().Be(200_000 + 150_000 + 203_000 + 100_000);
        s.TopTitles[0].Should().Be(("Angèle", "Bruxelles je t'aime", 2));
        s.MissingRightsData.Should().Be(2, "Stromae et l'inconnu n'ont ni auteur ni ISRC");
    }

    [Fact]
    public async Task Sacem_export_is_music_only_semicolon_csv_with_bom_local_dates_and_quoted_fields()
    {
        var svc = new ReportService(Db);
        string csv = await svc.ExportAsync(_stationId, T0, T0.AddDays(1), AsRunExportFormat.Sacem, "RADIO");
        csv.Should().StartWith("﻿Date;Heure;Titre;Interprete;Auteur;Compositeur;Editeur;Duree;ISRC;Label\r\n");
        var rows = csv.TrimStart('﻿').Split("\r\n", StringSplitOptions.RemoveEmptyEntries);
        rows.Should().HaveCount(5, "en-tete + 4 titres musicaux, pas le jingle");
        rows[1].Should().Be("21/09/2026;12:00:08;Bruxelles je t'aime;Angèle;Angèle Van Laeken;Angèle Van Laeken; Tristan Salvati;Angèle VL Records;00:03:20;BEUM72000123;Universal".Replace("Angèle Van Laeken; Tristan Salvati", "\"Angèle Van Laeken; Tristan Salvati\""));
        rows[2].Should().StartWith("21/09/2026;12:03:28;\"Alors on danse; remix\";Stromae;;;;00:02:30;;");
        string sabam = await svc.ExportAsync(_stationId, T0, T0.AddDays(1), AsRunExportFormat.Sabam, "RADIO");
        sabam.Should().Contain("Uitvoerder/Interprete").And.Contain(";200;").And.Contain(";RADIO\r\n");
        string suisa = await svc.ExportAsync(_stationId, T0, T0.AddDays(1), AsRunExportFormat.Suisa, "RADIO");
        suisa.Should().Contain("Sendedatum;").And.Contain("21.09.2026;12:00:08");
    }

    [Fact]
    public async Task Generic_csv_and_xml_carry_every_kind_and_the_xml_is_well_formed()
    {
        var svc = new ReportService(Db);
        string csv = await svc.ExportAsync(_stationId, T0, T0.AddDays(1), AsRunExportFormat.Csv, "RADIO");
        csv.Split("\r\n", StringSplitOptions.RemoveEmptyEntries).Should().HaveCount(6, "en-tete + 5 lignes dont le jingle");
        csv.Should().Contain(";Jingle;").And.Contain(";coupe;;\r\n");
        csv.Should().Contain("AuditeursDebut;AuditeursFin").And.Contain(";120;118\r\n", "auditeurs au debut et a la fin (ADR-0031)");
        string xml = await svc.ExportAsync(_stationId, T0, T0.AddDays(1), AsRunExportFormat.Xml, "RADIO");
        var doc = XDocument.Parse(xml);
        doc.Root!.Name.LocalName.Should().Be("asrun");
        doc.Root.Attribute("station")!.Value.Should().Be("RADIO");
        doc.Root.Elements("entry").Should().HaveCount(5);
        doc.Root.Elements("entry").Single(e => e.Element("listenersStart") is not null).Element("listenersEnd")!.Value.Should().Be("118");
        doc.Root.Elements("entry").First(e => e.Element("isrc") is not null).Element("composer")!.Value.Should().Contain("Salvati");
        ReportService.FileNameFor("RADIO", AsRunExportFormat.Sacem, new DateTime(2026, 9, 1), new DateTime(2026, 10, 1)).Should().Be("RADIO-sacem-20260901-20260930.csv");
    }
}
