using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Migration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Correspondance mAirList (complement ADR-0032 du 2026-10-30) : regles par nom par defaut, fichier de correspondance (familles imposees
/// par identifiant ou par nom, stockages, dossiers de rotation, listes d'ecran), erreurs lisibles, --print-mapping relisible.
/// </summary>
public sealed class MairListMappingTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;

    public MairListMappingTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
    }

    public void Dispose() => _database.Dispose();
    private RadioDbContext Db() => new(_options);

    /// <summary>Une autre station que celle des tests d'import : noms anglais, identifiants quelconques, ecrans « :20 » et « Break 40 ».</summary>
    private static MairListSnapshot Snapshot() => new()
    {
        Folders =
        {
            new(10, null, "Music library"), new(11, 10, "Power"), new(12, 10, "Recurrents"), new(13, 10, "Trash"),
            new(20, null, "Station imaging"), new(21, 20, "Sweepers night"), new(22, 20, "Top horaire"),
            new(30, null, "Advertising"), new(40, null, "Divers"), new(41, 40, "Concerts"),
        },
        Storages = { new(1, "Songs", @"\\nas\audio\songs"), new(2, "Jingles", @"\\nas\audio\jingles"), new(3, "Spots", @"\\nas\audio\spots") },
        Items =
        {
            new(1, "Song A", "Artist", "Music", 180, 180, null, null, 1, "a.mp3", null, null),
            new(2, "Song B", "Artist", "Music", 180, 180, null, null, 1, "b.mp3", null, null),
        },
        ItemFolders = { new(1, 11), new(1, 12), new(2, 12), new(2, 13) },
        Subplaylists = { new(1, "Break :20", 90), new(2, "Commercial break H40", 120), new(3, "Specials", 0) },
        MusicTemplates = { new(1, "DAY", "<TDBMusicTemplate><BlockConfig Block=\"1\"><BlockConfigItem Folder=\"12\"/><BlockConfigItem Folder=\"11\"/></BlockConfig></TDBMusicTemplate>") },
    };

    [Fact]
    public void Default_rules_read_names_not_identifiers()
    {
        var m = new MairListMapping();
        var d = m.ResolveFolders(Snapshot().Folders);
        d[10].Kind.Should().Be(ItemKind.Music);
        d[11].Kind.Should().Be(ItemKind.Music, "hérité de la racine");
        d[20].Kind.Should().Be(ItemKind.Jingle, "« imaging »");
        d[21].Kind.Should().Be(ItemKind.Sweeper, "règle de sous-dossier « sweeper »");
        d[22].Kind.Should().Be(ItemKind.Id);
        d[30].Kind.Should().Be(ItemKind.Ad);
        d[40].Kind.Should().Be(ItemKind.Other);
        d[40].Reason.Should().Contain("à préciser");
        d[41].Kind.Should().Be(ItemKind.Other);

        var s = Snapshot();
        m.StorageKind(s.Storages[0]).Should().Be(ItemKind.Music);
        m.StorageKind(s.Storages[1]).Should().Be(ItemKind.Jingle);
        m.StorageKind(s.Storages[2]).Should().Be(ItemKind.Ad);

        m.ScreenFor(s.Subplaylists[0]).Should().Be(("ECRAN20", (int?)20, false));
        m.ScreenFor(s.Subplaylists[1]).Should().Be(("ECRAN40", (int?)40, false));
        m.ScreenFor(s.Subplaylists[2]).Should().Be(("SPECIALS", (int?)null, false));

        m.RotationRanks(s).OrderBy(kv => kv.Value).Select(kv => kv.Key).Should().Equal(12, 11);
    }

    [Theory]
    [InlineData("Ecran pub H15", 15)]
    [InlineData("PUB - H45", 45)]
    [InlineData("Écran de 14h30", 30)]
    [InlineData("Break :20", 20)]
    [InlineData("h05 matin", 5)]
    [InlineData("Hebdo spécial", null)]
    [InlineData("Écran H75", null)]
    [InlineData("Spécial 2 h", null)]
    public void Screen_minutes_are_read_from_names(string name, int? minute) => MairListMapping.MinuteFromName(name).Should().Be(minute);

    [Theory]
    [InlineData(@"Z:\medias\Musique|Z:\medias\Pub", @"Z:\medias")]
    [InlineData(@"D:\mairlist\Musique", @"D:\mairlist")]
    [InlineData(@"\\nas\audio\songs|\\nas\audio\jingles", @"\\nas\audio")]
    [InlineData(@"C:\a\b|D:\c", "")]
    [InlineData(@"E:\radio|E:\radio\pub", @"E:")]
    public void Storage_prefix_is_the_common_folder(string locations, string expected)
        => MairListMapping.CommonStoragePrefix(locations.Split('|').Select((l, i) => new MlStorage(i, "s" + i, l))).Should().Be(expected);

    [Fact]
    public void Mapping_file_overrides_rules_by_id_or_name()
    {
        var m = MairListMapping.Parse("""
            {
              // commentaires et virgules finales admis
              "folders": { "40": "News", "concerts": "Music", "Trash": "Other", },
              "storages": { "spots": "Jingle" },
              "rootRules": [ { "match": "divers|misc", "kind": "Bed" } ],
              "subfolderRules": [ { "match": "power", "kind": "Id" } ],
              "rotationFolders": [ "11", "Recurrents" ],
              "screenCodePrefix": "pub",
              "screens": { "Specials": { "code": "spec", "minute": 50 }, "2": { "minute": 41 } }
            }
            """);
        var s = Snapshot();
        var d = m.ResolveFolders(s.Folders);
        d[40].Kind.Should().Be(ItemKind.News, "imposé par identifiant, avant les règles de racine");
        d[40].Explicit.Should().BeTrue();
        d[41].Kind.Should().Be(ItemKind.Music, "imposé par nom, insensible à la casse");
        d[11].Kind.Should().Be(ItemKind.Id, "règle de sous-dossier ajoutée");
        d[13].Kind.Should().Be(ItemKind.Other);
        d[12].Kind.Should().Be(ItemKind.Music);
        m.StorageKind(s.Storages[2]).Should().Be(ItemKind.Jingle);

        m.ScreenFor(s.Subplaylists[0]).Should().Be(("PUB20", (int?)20, false), "préfixe du fichier, mis en majuscules");
        m.ScreenFor(s.Subplaylists[1]).Should().Be(("PUB41", (int?)41, true), "minute imposée, code déduit");
        m.ScreenFor(s.Subplaylists[2]).Should().Be(("SPEC", (int?)50, true));
        m.RotationRanks(s).OrderBy(kv => kv.Value).Select(kv => kv.Key).Should().Equal(new long[] { 11, 12 }, "dossiers imposés seulement");

        var bare = MairListMapping.Parse("""{ "builtInRules": false, "folders": { "Music library": "Music" } }""");
        var bd = bare.ResolveFolders(s.Folders);
        bd[11].Kind.Should().Be(ItemKind.Music);
        bd[20].Kind.Should().Be(ItemKind.Other, "règles intégrées désactivées");
        bd[21].Kind.Should().Be(ItemKind.Other);
    }

    [Theory]
    [InlineData("""{ "folder": { "1": "Music" } }""", "folder")]
    [InlineData("""{ "folders": { "1": "Musique" } }""", "familles admises")]
    [InlineData("""{ "folders": { "1": 0 } }""", "folders")]
    [InlineData("""{ "screens": { "x": { "minute": 75 } } }""", "75")]
    [InlineData("""{ "screens": { "x": { "code": "MAIN" } } }""", "MAIN")]
    [InlineData("""{ "screenCodePrefix": "É-CRAN" }""", "screenCodePrefix")]
    [InlineData("""{ "folders": { "Pub": "Ad", "PUB": "Ad" } }""", "deux fois")]
    [InlineData("""{ "rootRules": [ { "match": " ", "kind": "Ad" } ] }""", "match")]
    public void Bad_mapping_files_are_rejected_with_a_readable_message(string json, string mention)
        => FluentActions.Invoking(() => MairListMapping.Parse(json)).Should().Throw<ArgumentException>().Which.Message.Should().Contain(mention);

    [Fact]
    public void Printed_mapping_reads_back_to_the_same_decisions()
    {
        var s = Snapshot();
        var deduced = new MairListMapping();
        string text = deduced.Describe(s);
        text.Should().Contain("\"10\": \"Music\"").And.Contain("Music library").And.Contain("\"21\": \"Sweeper\"").And.Contain("\"ECRAN20\"");
        text.Should().NotContain("\"11\": \"Music\"", "un sous-dossier qui hérite simplement n'est pas listé");
        var reread = MairListMapping.Parse(text);
        var a = deduced.ResolveFolders(s.Folders);
        var b = reread.ResolveFolders(s.Folders);
        b.Values.Select(x => (x.Folder.Idx, x.Kind)).Should().BeEquivalentTo(a.Values.Select(x => (x.Folder.Idx, x.Kind)));
        s.Subplaylists.Select(reread.ScreenFor).Select(x => (x.Code, x.Minute)).Should().Equal(s.Subplaylists.Select(deduced.ScreenFor).Select(x => (x.Code, x.Minute)));
        reread.RotationRanks(s).Should().BeEquivalentTo(deduced.RotationRanks(s));
    }

    [Fact]
    public async Task Import_applies_the_mapping_and_reports_it()
    {
        var mapping = MairListMapping.Parse("""{ "folders": { "Divers": "News" }, "rotationFolders": [ "Power" ], "screenCodePrefix": "PUB" }""");
        var root = Path.Combine(Path.GetTempPath(), "radio-mapping-" + Guid.NewGuid().ToString("N"));
        var r = await new MairListImporter(Db).ImportAsync(new InMemoryMairListSource(Snapshot()), new MairListImportOptions(_stationId, root, CheckFiles: false, Mapping: mapping));

        using (var db = Db())
        {
            var cats = await db.Categories.Where(c => c.StationId == _stationId).ToDictionaryAsync(c => c.Code);
            cats["DIVERS"].Kind.Should().Be(ItemKind.News);
            cats["CONCERTS"].Kind.Should().Be(ItemKind.News, "hérité du dossier imposé");
            cats["SWEEPERS_NIGHT"].Kind.Should().Be(ItemKind.Sweeper);
            var items = await db.MediaItems.Where(m => m.StationId == _stationId).ToDictionaryAsync(m => m.Title);
            items["Song A"].CategoryId.Should().Be(cats["POWER"].Id, "Power est imposé comme premier dossier de rotation");
            items["Song B"].CategoryId.Should().Be(cats["RECURRENTS"].Id, "Trash passe en dernier");
            items["Song A"].FilePath.Should().Be((root.Replace('\\', '/').TrimEnd('/') + "/songs/a.mp3"), "préfixe commun \\\\nas\\audio déduit");
            (await db.ScanRoots.Where(x => x.StationId == _stationId).Select(x => x.DefaultKind).ToListAsync()).Should().BeEquivalentTo(new[] { ItemKind.Music, ItemKind.Jingle, ItemKind.Ad });
        }
        var lists = await new SchedulingService(Db).GetListsAsync(_stationId);
        lists.Should().Contain(l => l.Code == "PUB20" && l.InsertOffsetMin == 20).And.Contain(l => l.Code == "PUB40" && l.InsertOffsetMin == 40).And.Contain(l => l.Code == "SPECIALS" && l.InsertOffsetMin == null);

        r.Mapping.Should().Contain(l => l.Contains("« Divers »") && l.Contains("News") && l.Contains("imposé"));
        r.Mapping.Should().Contain(l => l.StartsWith("préfixe des stockages") && l.Contains(@"\\nas\audio") && l.Contains("déduit"));
        r.Mapping.Should().Contain(l => l.Contains("dossiers de rotation (imposés)") && l.Contains("« Power »"));
        r.Mapping.Should().Contain(l => l.Contains("« Commercial break H40 »") && l.Contains("PUB40"));
        r.Mapping.Should().NotContain(l => l.Contains("« Power »") && l.StartsWith("dossier #"), "les sous-dossiers qui héritent ne sont pas détaillés");
        r.Warnings.Should().NotContain(w => w.Contains("sans famille reconnue"), "Divers est imposé");

        var plain = await new MairListImporter(Db).ImportAsync(new InMemoryMairListSource(Snapshot()), new MairListImportOptions(_stationId, root, DryRun: true, CheckFiles: false));
        plain.Warnings.Should().Contain(w => w.Contains("« Divers »") && w.Contains("sans famille reconnue"));
    }
}
