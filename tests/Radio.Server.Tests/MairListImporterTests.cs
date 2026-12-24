using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Migration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>Migration mAirList (ADR-0032) sur une photographie en memoire : categories, elements, marqueurs, masques, regles, sequences, horloges, grille, campagnes, as-run.</summary>
public sealed class MairListImporterTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _root;
    private readonly int _stationId;

    public MairListImporterTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        _root = Path.Combine(Path.GetTempPath(), "radio-migr-" + Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(Path.Combine(_root, "Musique"));
        Directory.CreateDirectory(Path.Combine(_root, "Habillage"));
        File.WriteAllBytes(Path.Combine(_root, "Musique", "Angele - Bruxelles.mp3"), new byte[10]);
        File.WriteAllBytes(Path.Combine(_root, "Habillage", "jingle court.wav"), new byte[10]);
    }

    public void Dispose() { _database.Dispose(); try { Directory.Delete(_root, true); } catch (Exception) { } }
    private RadioDbContext Db() => new(_options);

    private static MairListSnapshot Snapshot()
    {
        const string hours = "111111000000000000000000"; // lundi : 0-5 h seulement
        string mondayOnly = hours + new string('0', 144);
        return new MairListSnapshot
        {
            Folders =
            {
                new(1, null, "1 MUSIQUE"), new(5, 1, "3 Hit"), new(7, 1, "1 Nouveauté"), new(9, 1, "5 Classiques"),
                new(2, null, "2 HABILLAGE"), new(21, 2, "1 JING FLUX"), new(12, 21, "JINGLE COURTS"), new(228, 21, "SWEEPERS"), new(18, 2, "TOP HORAIRE AUTO"),
                new(4, null, "4 PUB"), new(15, 4, "SPOTS COMBLAGE"), new(270, 2, ">CORBEILLE"), new(317, 4, ">CORBEILLE"),
            },
            Storages = { new(2, "Musique", @"D:\mairlist\Musique"), new(3, "Habillage", @"D:\mairlist\Habillage"), new(5, "Pub", @"D:\mairlist\Pub") },
            Items =
            {
                new(100, "Bruxelles", "Angèle", "Music", 200.0, 203.5, -2.5, "coup de cœur", 2, "Angele - Bruxelles.mp3", null, new DateTime(2025, 1, 2)),
                new(101, "Absent", "Stromae", "Music", 180, 182, null, null, 2, @"sub\Stromae - Absent.mp3", null, null),
                new(102, "Jingle court", "", "Jingle", 4, 4.2, null, null, 3, "jingle court.wav", null, null),
                new(103, "Spot Garage", "Garage Martin", "Advertising", 20, 20, null, null, 5, "garage.mp3", null, null),
                new(104, "ECRAN", "", "Command", 0, 0, null, null, null, null, "<PlaylistItem Class=\"Command\"><StartActions><Action Class=\"RunScript\"><Filename>\\\\srv\\Script\\ecran.mls</Filename></Action></StartActions></PlaylistItem>", null),
                new(105, "Sans fichier", "", "Package", 0, 0, null, null, null, null, null, null),
                new(106, "Bruxelles (doublon)", "Angèle", "Music", 200.0, 203.5, null, null, 2, "Angele - Bruxelles.mp3", null, null),
            },
            ItemFolders = { new(100, 7), new(100, 9), new(101, 5), new(102, 12), new(102, 21), new(103, 15) },
            Cues =
            {
                new(100, "CueIn", 0.5), new(100, "CueOut", 200.5), new(100, "StartNext", 197.0), new(100, "Ramp1", 12.0), new(100, "Ramp2", 20.0), new(100, "HookIn", 60.0), new(100, "HookOut", 75.0), new(100, "FadeOut", 199.0),
                new(101, "HookIn", 50.0), // sans HookOut : paire abandonnee
            },
            Attributes = { new(100, "Année", "2021"), new(100, "Genre", "Pop"), new(100, "BPM", "128.4"), new(100, "ISRC", "BE-A12-21-00001"), new(100, "Rating", "5"), new(100, "Album", "Nonante-Cinq") },
            Restrictions = { new(100, mondayOnly, null, new DateTime(2027, 1, 1)) },
            Config = { new("ArtistSeparation", "2"), new("TitleSeparation", "3"), new("TrackSeparation", "3"), new("ArtistSeparationPenalty", "7"), new("TitleSeparationPenalty", "3"), new("TrackSeparationPenalty", "3"), new("MaxPenalty", "0") },
            FolderConfig = { new(21, "SchedulerSettingsOverride", "on"), new(21, "ArtistSeparation", "0"), new(21, "TitleSeparation", "0"), new(21, "TrackSeparation", "1"), new(7, "SchedulerSettingsOverride", "on"), new(7, "ArtistSeparation", "4"), new(7, "TrackSeparation", "4") },
            Subplaylists = { new(1, "Ecran pub H15", 95), new(2, "Ecran pub H45", 80) },
            MusicTemplates = { new(18, "JOURNEE", "<TDBMusicTemplate Name=\"JOURNEE\"><BlockConfig Block=\"1\"><BlockConfigItem Folder=\"7\"/><BlockConfigItem Folder=\"12\"/><BlockConfigItem Folder=\"5\"/></BlockConfig><BlockConfig Block=\"2\"><BlockConfigItem Folder=\"9\"/><BlockConfigItem Folder=\"unsorted\"><Mode>SpecificItem</Mode><Item>9185</Item></BlockConfigItem></BlockConfig><BlockConfig Block=\"3\"/></TDBMusicTemplate>") },
            Templates =
            {
                new(2, "FLUX - General sans info", "<DBTemplate Name=\"FLUX\"><DBTemplateItem Class=\"StartOfHour\" ItemTitle=\"Start\" Timing=\"Soft\" FixTimeFrame=\"40\"/><DBTemplateItem Class=\"Random\" Folder=\"18\"/><DBTemplateItem Class=\"MusicBlock\" Duration=\"870.000\"/><DBTemplateItem Class=\"AllFromSubPlaylist\" SubPlaylist=\"1\" Duration=\"110.000\"/><DBTemplateItem Class=\"Random\" Folder=\"12\"/><DBTemplateItem Class=\"MusicBlock\" Block=\"2\" Duration=\"1650.000\"/><DBTemplateItem Class=\"External\"><Items><PlaylistItem Class=\"AutoHookContainer\"><Count>2</Count><Title>Hook</Title></PlaylistItem></Items></DBTemplateItem><DBTemplateItem Class=\"MusicFill\" Block=\"3\" Infinite=\"true\"/><DBTemplateItem Class=\"EndOfHour\" ItemTitle=\"Fin\" Timing=\"Soft\" FixTime=\"01:00:00\" FixTimeFrame=\"40\"/></DBTemplate>"),
                new(45, "ECRAN - H15", "<DBTemplate Name=\"ECRAN - H15\"><DBTemplateItem Class=\"Specific\" Item=\"102\" Duration=\"4.2\"/><DBTemplateItem Class=\"Advertising\"/><DBTemplateItem Class=\"Random\" Folder=\"15\" Duration=\"80.000\"/><DBTemplateItem Class=\"Specific\" Item=\"102\" Duration=\"4.2\" FixTime=\"00:01:50\"/></DBTemplate>"),
            },
            TemplateAssignments = { new(0, "Default", 1, 6, 2), new(0, "Default", 7, 23, 2), new(0, "Special", 3, 21, 2), new(1, "Default", 1, 6, 45) },
            MusicTemplateAssignments = { new(0, "Default", 1, 6, 18) },
            Campaigns = { new(103, 1, "", 2, new DateTime(2026, 10, 5), new DateTime(2026, 10, 18), true) },
            CampaignEntries = { new(103, 1, 1, 8, 1), new(103, 1, 7, 19, 2), new(103, 1, 2, 12, 3) },
        };
    }

    private static List<MlPlayLog> PlayLog() => new()
    {
        new(new DateTime(2026, 9, 21, 12, 0, 0), "FR-STUDIO", 100, "{A}", 200.5, 0, 0),
        new(new DateTime(2026, 9, 21, 12, 3, 20), "FR-STUDIO", 102, "{B}", 4.2, 0, 0),
        new(new DateTime(2026, 9, 21, 12, 3, 25), "FR-STUDIO", 100, "{C}", 199.0, 12, 11),
        new(new DateTime(2026, 9, 21, 12, 7, 0), "FR-STUDIO", 999, "{D}", 10.0, 0, 0),
    };

    [Fact]
    public async Task Reimport_keeps_secondary_categories_and_drops_the_one_that_becomes_primary_again()
    {
        // Categories secondaires : l'import ne les cree pas et ne les efface pas ; il retire seulement celle qui redevient la principale.
        var importer = new MairListImporter(Db);
        await importer.ImportAsync(new InMemoryMairListSource(Snapshot(), PlayLog()), new MairListImportOptions(_stationId, _root));
        int nouveaute, classiques, hit;
        long id;
        using (var db = Db())
        {
            var cats = await db.Categories.Where(c => c.StationId == _stationId).ToListAsync();
            (nouveaute, classiques, hit) = (cats.Single(c => c.Code == "NOUVEAUTE").Id, cats.Single(c => c.Code == "CLASSIQUES").Id, cats.Single(c => c.Code == "HIT").Id);
            var a = await db.MediaItems.SingleAsync(m => m.StationId == _stationId && m.Title == "Bruxelles");
            id = a.Id;
            a.CategoryId.Should().Be(nouveaute);
            (await db.MediaItemCategories.CountAsync()).Should().Be(0, "l'import ne cree pas de categorie secondaire");
            // L'exploitant l'a range ailleurs et l'a laisse aussi dans NOUVEAUTE et HIT.
            a.CategoryId = classiques;
            db.MediaItemCategories.AddRange(new MediaItemCategory { MediaItemId = id, CategoryId = nouveaute }, new MediaItemCategory { MediaItemId = id, CategoryId = hit });
            await db.SaveChangesAsync();
        }
        await importer.ImportAsync(new InMemoryMairListSource(Snapshot(), PlayLog()), new MairListImportOptions(_stationId, _root));
        using (var db = Db())
        {
            (await db.MediaItems.SingleAsync(m => m.Id == id)).CategoryId.Should().Be(nouveaute, "la re-importation remet le dossier de rotation de mAirList");
            (await db.MediaItemCategories.Where(s => s.MediaItemId == id).Select(s => s.CategoryId).ToListAsync()).Should().Equal(new[] { hit }, "jamais la principale en secondaire ; HIT reste");
        }
    }


    [Fact]
    public async Task Reimport_drops_the_secondary_categories_that_the_nature_from_mairlist_no_longer_admits()
    {
        var importer = new MairListImporter(Db);
        await importer.ImportAsync(new InMemoryMairListSource(Snapshot(), PlayLog()), new MairListImportOptions(_stationId, _root));
        long id;
        int jingles, hit;
        using (var db = Db())
        {
            var cats = await db.Categories.Where(c => c.StationId == _stationId).ToListAsync();
            (jingles, hit) = (cats.Single(c => c.Code == "JINGLE_COURTS").Id, cats.Single(c => c.Code == "HIT").Id);
            var a = await db.MediaItems.SingleAsync(m => m.StationId == _stationId && m.Title == "Bruxelles");
            id = a.Id;
            // Fiche passee en jingle a la main et rangee aussi dans les jingles ; mAirList la redonne en musique.
            a.Kind = ItemKind.Jingle;
            db.MediaItemCategories.AddRange(new MediaItemCategory { MediaItemId = id, CategoryId = jingles }, new MediaItemCategory { MediaItemId = id, CategoryId = hit });
            await db.SaveChangesAsync();
        }
        var report = await importer.ImportAsync(new InMemoryMairListSource(Snapshot(), PlayLog()), new MairListImportOptions(_stationId, _root));
        using (var db = Db())
        {
            (await db.MediaItems.SingleAsync(m => m.Id == id)).Kind.Should().Be(ItemKind.Music);
            (await db.MediaItemCategories.Where(s => s.MediaItemId == id).Select(s => s.CategoryId).ToListAsync()).Should().Equal(new[] { hit }, "une musique ne reste pas dans les jingles ; HIT reste");
        }
        report.Counts["categories secondaires retirees (nature)"].Should().Be(1);
    }
    [Fact]
    public async Task Full_import_maps_every_family_and_reruns_without_duplicates()
    {
        var importer = new MairListImporter(Db);
        var source = new InMemoryMairListSource(Snapshot(), PlayLog());
        var o = new MairListImportOptions(_stationId, _root);
        var r = await importer.ImportAsync(source, o);

        // Categories : un dossier = une categorie, arbre et familles conserves, codes lisibles et uniques
        using (var db = Db())
        {
            var cats = await db.Categories.Where(c => c.StationId == _stationId).ToListAsync();
            cats.Select(c => c.Code).Should().Contain(new[] { "MUSIQUE", "HIT", "NOUVEAUTE", "CLASSIQUES", "HABILLAGE", "JING_FLUX", "JINGLE_COURTS", "SWEEPERS", "TOP_HORAIRE_AUTO", "PUB", "SPOTS_COMBLAGE", "CORBEILLE", "CORBEILLE_2" });
            cats.Single(c => c.Code == "HIT").ParentId.Should().Be(cats.Single(c => c.Code == "MUSIQUE").Id);
            cats.Single(c => c.Code == "JINGLE_COURTS").Kind.Should().Be(ItemKind.Jingle);
            cats.Single(c => c.Code == "SWEEPERS").Kind.Should().Be(ItemKind.Sweeper);
            cats.Single(c => c.Code == "TOP_HORAIRE_AUTO").Kind.Should().Be(ItemKind.Id);
            cats.Single(c => c.Code == "SPOTS_COMBLAGE").Kind.Should().Be(ItemKind.Ad);
            r.Counts["categories creees"].Should().Be(13);

            // Elements : chemins re-bases, present / absent, categorie de rotation la plus chaude, marqueurs, attributs, masque
            var items = await db.MediaItems.Where(m => m.StationId == _stationId).ToListAsync();
            items.Should().HaveCount(5, "5 items exploitables ; le Package sans fichier est ignoré, le doublon de fichier est fusionné");
            r.Counts["elements en doublon de fichier"].Should().Be(1);
            r.Warnings.Should().Contain(w => w.Contains("doublon") && w.Contains("#100"));
            var a = items.Single(m => m.Title == "Bruxelles");
            a.FilePath.Should().Be(Path.Combine(_root, "Musique", "Angele - Bruxelles.mp3").Replace('\\', '/'));
            a.IsMissing.Should().BeFalse();
            a.FileSize.Should().Be(10);
            a.CategoryId.Should().Be(cats.Single(c => c.Code == "NOUVEAUTE").Id, "Nouveauté (7) passe avant Classiques (9) : premier dossier tiré par la séquence JOURNEE");
            a.DurationMs.Should().Be(203_500);
            (a.CueInMs, a.CueOutMs, a.SegueMs, a.IntroEndMs, a.Intro2Ms, a.HookInMs, a.HookOutMs, a.FadeOutMs).Should().Be((500, 200_500, 197_000, 12_000, 20_000, 60_000, 75_000, 1_500));
            a.GainOverrideDb.Should().Be(-2.5);
            (a.Year, a.Genre, a.Bpm, a.Isrc, a.Album).Should().Be((2021, "Pop", 128, "BEA122100001", "Nonante-Cinq"));
            a.Comment.Should().Contain("coup de cœur").And.Contain("Rating : 5");
            a.WeekMask.Should().NotBeNull();
            WeekMasks.IsAllowed(a.WeekMask, DayOfWeek.Monday, 3).Should().BeTrue("lundi 0-5 h chez mAirList = lundi chez nous");
            WeekMasks.IsAllowed(a.WeekMask, DayOfWeek.Sunday, 3).Should().BeFalse();
            WeekMasks.IsAllowed(a.WeekMask, DayOfWeek.Monday, 12).Should().BeFalse();
            WeekMasks.Count(a.WeekMask).Should().Be(6);
            a.EndDate.Should().Be(new DateTime(2027, 1, 1, 0, 0, 0, DateTimeKind.Utc));
            a.AddedAt.Should().Be(new DateTime(2025, 1, 2));

            var b = items.Single(m => m.Title == "Absent");
            b.IsMissing.Should().BeTrue();
            b.FilePath.Should().EndWith("Musique/sub/Stromae - Absent.mp3");
            b.HookInMs.Should().BeNull("hook sans fin : paire abandonnée");
            b.CategoryId.Should().Be(cats.Single(c => c.Code == "HIT").Id);
            items.Single(m => m.Title == "Jingle court").Kind.Should().Be(ItemKind.Jingle);
            items.Single(m => m.Title == "Jingle court").CategoryId.Should().Be(cats.Single(c => c.Code == "JINGLE_COURTS").Id, "le dossier le plus precis gagne sur son parent JING FLUX");
            var cmd = items.Single(m => m.Title == "ECRAN");
            cmd.Kind.Should().Be(ItemKind.Command);
            cmd.IsEnabled.Should().BeFalse("script mAirList non convertible");
            cmd.FilePath.Should().StartWith("command:").And.Contain("ecran.mls");
            r.Warnings.Should().Contain(w => w.Contains("Sans fichier") && w.Contains("ignoré"));
            r.Counts["elements multi-dossiers"].Should().Be(2);

            // Racines de scan par stockage
            (await db.ScanRoots.Where(s => s.StationId == _stationId).Select(s => s.Path).ToListAsync()).Should().BeEquivalentTo(new[] { Combine("Musique"), Combine("Habillage"), Combine("Pub") });
        }

        var sched = new SchedulingService(Db);
        // Regles : heures → minutes, penalites × 10, surcharges heritees par les enfants du dossier surcharge
        var rules = await sched.GetRulesAsync(_stationId);
        (rules.ArtistSeparationMin, rules.TitleSeparationMin, rules.TrackSeparationMin, rules.ArtistPenalty, rules.TitlePenalty, rules.TrackPenalty, rules.MaxPenalty).Should().Be((120, 180, 180, 70, 30, 30, 0));
        var catRules = await sched.GetCategoryRulesAsync(_stationId);
        using (var db = Db())
        {
            int jingleCourts = await db.Categories.Where(c => c.Code == "JINGLE_COURTS").Select(c => c.Id).SingleAsync();
            int nouveaute = await db.Categories.Where(c => c.Code == "NOUVEAUTE").Select(c => c.Id).SingleAsync();
            catRules.Should().Contain(x => x.CategoryId == jingleCourts && x.ArtistSeparationMin == 0 && x.TitleSeparationMin == 0 && x.TrackSeparationMin == 60, "surcharge du dossier JING FLUX heritee");
            catRules.Should().Contain(x => x.CategoryId == nouveaute && x.ArtistSeparationMin == 240 && x.TrackSeparationMin == 240);
        }

        // Listes d'ecran + evenements, sequences, horloges, grille
        var lists = await sched.GetListsAsync(_stationId);
        lists.Should().Contain(l => l.Code == "ECRAN15" && l.InsertOffsetMin == 15 && l.TargetMs == 95_000).And.Contain(l => l.Code == "ECRAN45" && l.TargetMs == 80_000);
        using (var db = Db()) (await db.Events.Where(e => e.StationId == _stationId).Select(e => e.Name).ToListAsync()).Should().BeEquivalentTo(new[] { "Écran ECRAN15", "Écran ECRAN45" });

        var seq = (await sched.GetTemplatesAsync(_stationId)).Single();
        seq.Code.Should().Be("JOURNEE");
        seq.Slots.Select(s => (s.Block, s.Label)).Should().Equal((1, "1 Nouveauté"), (1, "JINGLE COURTS"), (1, "3 Hit"), (2, "5 Classiques"));
        r.Warnings.Should().Contain(w => w.Contains("JOURNEE") && w.Contains("SpecificItem"));

        var clocks = await sched.GetClocksAsync(_stationId);
        var flux = clocks.Single(c => c.Code == "FLUX_GENERAL_SANS_INFO");
        flux.LogListId.Should().Be(0);
        // AllFromSubPlaylist → creneau Ecran (ecrans dans l'heure, complement ADR-0011 du 2026-09-30) : enchaine apres le bloc 1, vers ECRAN15.
        flux.Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Marker, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.ListInsert, ClockSlotKind.Pick, ClockSlotKind.Fill, ClockSlotKind.AutoHook, ClockSlotKind.Fill, ClockSlotKind.Marker);
        flux.Slots[0].Timing.Should().Be(2);
        flux.Slots[2].FillUntilMs.Should().Be(870_000);
        flux.Slots[2].Block.Should().Be(1);
        flux.Slots[3].LogListId.Should().Be(lists.Single(l => l.Code == "ECRAN15").Id, "l'ecran H15 de mAirList devient un creneau Écran vers ECRAN15");
        flux.Slots[3].Label.Should().Be("Ecran pub H15");
        (flux.Slots[3].Timing, flux.Slots[3].OffsetMs).Should().Be((0, 0), "enchaine comme le conteneur mAirList : ni heure fixe, ni repere");
        flux.Slots[4].Timing.Should().Be(0, "pas de repere apres l'ecran : un repere ferait du silence");
        flux.Slots[5].FillUntilMs.Should().Be(15 * 60_000 + 110_000 + 1_650_000);
        flux.Slots[6].MaxItems.Should().Be(2);
        flux.Slots[7].Block.Should().Be(3);
        flux.Slots[8].OffsetMs.Should().Be(3_600_000);
        var pub = clocks.Single(c => c.Code == "ECRAN_H15");
        pub.LogListId.Should().Be(lists.Single(l => l.Code == "ECRAN15").Id);
        pub.Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Item, ClockSlotKind.AdBreak, ClockSlotKind.Fill, ClockSlotKind.Item);
        pub.Slots[2].FillUntilMs.Should().Be(84_200, "4,2 s de jingle + 80 s de comblage, sous la cible de 95 s");
        pub.Slots[3].Timing.Should().Be(0, "le FixTime cosmetique d'un ecran n'est pas repris");

        var grid = await sched.GetGridAsync(_stationId, null);
        grid.Should().HaveCount(3, "deux cases principales + une case ECRAN15 ; la case Special est signalee");
        grid.Should().Contain(g => g.DayOfWeek == 1 && g.Hour == 6 && g.ClockId == flux.Id && g.MusicTemplateId == seq.Id && g.LogListId == 0);
        grid.Should().Contain(g => g.DayOfWeek == 0 && g.Hour == 23 && g.ClockId == flux.Id, "dimanche mAirList (7) = 0 chez nous");
        grid.Should().Contain(g => g.LogListId == pub.LogListId && g.ClockId == pub.Id);
        r.Warnings.Should().Contain(w => w.Contains("Special"));

        // Campagnes : ecran par bloc, jours convertis, bloc inconnu signale
        var camp = (await sched.GetCampaignsAsync(_stationId, true)).Single();
        camp.Name.Should().Be("Spot Garage · 05/10/2026");
        camp.Advertiser.Should().Be("Garage Martin");
        camp.Priority.Should().Be(2);
        camp.Slots.Should().HaveCount(2);
        camp.Slots.Should().Contain(s => s.DayOfWeek == 1 && s.Hour == 8 && s.LogListId == lists.Single(l => l.Code == "ECRAN15").Id);
        camp.Slots.Should().Contain(s => s.DayOfWeek == 0 && s.Hour == 19 && s.LogListId == lists.Single(l => l.Code == "ECRAN45").Id);
        r.Warnings.Should().Contain(w => w.Contains("bloc) 3"));

        // As-run : heure locale → UTC, compteurs, auditeurs 0 = inconnu, element inconnu conserve
        using (var db = Db())
        {
            var asrun = await db.AsRun.Where(x => x.StationId == _stationId).OrderBy(x => x.StartedAtUtc).ToListAsync();
            asrun.Should().HaveCount(4);
            asrun[0].StartedAtUtc.Should().Be(new DateTime(2026, 9, 21, 10, 0, 0), "12 h Paris en septembre = 10 h UTC");
            asrun[0].Source.Should().Be("mairlist");
            asrun[0].HolderName.Should().Be("FR-STUDIO");
            asrun[0].ClientKey.Should().Be("ml:{A}");
            asrun[0].ListenersStart.Should().BeNull();
            asrun[2].ListenersStart.Should().Be(12);
            asrun[3].MediaItemId.Should().BeNull();
            var bx = await db.MediaItems.SingleAsync(m => m.Title == "Bruxelles");
            bx.PlayCount.Should().Be(2);
            bx.LastPlayedAt.Should().Be(new DateTime(2026, 9, 21, 10, 3, 25));
        }
        r.Counts["as-run importes"].Should().Be(4);

        // Relance : rien ne double, l'as-run n'est pas reimporte
        var r2 = await importer.ImportAsync(source, o);
        using (var db = Db())
        {
            (await db.MediaItems.CountAsync(m => m.StationId == _stationId)).Should().Be(5);
            (await db.Categories.CountAsync(c => c.StationId == _stationId)).Should().Be(13);
            (await db.AsRun.CountAsync(x => x.StationId == _stationId)).Should().Be(4);
            (await db.Events.CountAsync(e => e.StationId == _stationId)).Should().Be(2);
        }
        (await sched.GetClocksAsync(_stationId)).Should().HaveCount(2);
        (await sched.GetCampaignsAsync(_stationId, true)).Should().HaveCount(1);
        r2.Counts["elements mis a jour"].Should().Be(5);
        r2.Counts.Should().NotContainKey("elements crees");
        r2.Warnings.Should().Contain(w => w.Contains("as-run") && w.Contains("déjà"));
    }

    [Fact]
    public async Task Dry_run_writes_nothing()
    {
        var importer = new MairListImporter(Db);
        var r = await importer.ImportAsync(new InMemoryMairListSource(Snapshot(), PlayLog()), new MairListImportOptions(_stationId, _root, DryRun: true));
        r.DryRun.Should().BeTrue();
        r.Counts["categories creees"].Should().Be(13);
        r.Counts["elements crees"].Should().Be(5);
        using var db = Db();
        (await db.Categories.CountAsync()).Should().Be(0);
        (await db.MediaItems.CountAsync()).Should().Be(0);
    }

    [Fact]
    public void Slugs_are_short_readable_and_accent_free()
    {
        MairListImporter.Slug("1 Nouveauté").Should().Be("NOUVEAUTE");
        MairListImporter.Slug("1-1 MUSIQUE  ELECTRO").Should().Be("MUSIQUE_ELECTRO");
        MairListImporter.Slug("Z HORS DIFFUSION COMBLAGE").Should().Be("Z_HORS_DIFFUSION_COMBLAGE");
        MairListImporter.Slug("ELECTRO / HARD TECHNO- HARD DANCE").Should().Be("ELECTRO_HARD_TECHNO_HARD_DANCE");
        MairListImporter.Slug(">CORBEILLE").Should().Be("CORBEILLE");
        MairListImporter.Slug("SPECIAL  3H REC PIGES SECOURS").Length.Should().BeLessThanOrEqualTo(32);
    }

    private string Combine(string sub) => (_root.TrimEnd('/', '\\') + "/" + sub).Replace('\\', '/');
}
