using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Audio.Analysis;
using Radio.Audio.Decoding;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Data;
using Radio.Server.Data.Scanning;
using Xunit;

namespace Radio.Server.Tests;

/// <summary>
/// Ajout de fichiers depuis un poste et ancienne corbeille (ADR-0035, gardee pour les postes de moins de 1.24) sur une racine temporaire : rangement dans la bonne racine, nom assaini et
/// suffixe de collision, fichier partiel efface en cas d'echec, contenu deja present, fiche « fichier manquant » reliee, complements de la
/// fiche (categorie, titre / artiste du poste, trace), corbeille exclue des pages et de l'arbre.
/// </summary>
public sealed class MediaUploadTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string? _ffmpeg = FfmpegDecoderFactory.Locate();
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-upload-" + Guid.NewGuid().ToString("N"));
    private readonly string _musicRoot, _jingleRoot, _classiquesRoot;
    private readonly int _stationId, _classiques, _current, _jingle, _news;

    public MediaUploadTests()
    {
        _options = _database.Options;
        _musicRoot = Path.Combine(_dir, "musique"); _jingleRoot = Path.Combine(_dir, "habillage"); _classiquesRoot = Path.Combine(_dir, "classiques");
        Directory.CreateDirectory(_musicRoot); Directory.CreateDirectory(_jingleRoot); Directory.CreateDirectory(_classiquesRoot);
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var classiques = new Category { StationId = st.Id, Code = "CLASSIQUES", Name = "Classiques", Kind = ItemKind.Music };
        var current = new Category { StationId = st.Id, Code = "CURRENT", Name = "Nouveautés", Kind = ItemKind.Music };
        var jingle = new Category { StationId = st.Id, Code = "JINGLE", Name = "Jingles", Kind = ItemKind.Jingle };
        var news = new Category { StationId = st.Id, Code = "NEWS", Name = "Info", Kind = ItemKind.News };
        db.Categories.AddRange(classiques, current, jingle, news);
        db.SaveChanges();
        _classiques = classiques.Id; _current = current.Id; _jingle = jingle.Id; _news = news.Id;
        db.ScanRoots.AddRange(
            new ScanRoot { StationId = st.Id, Path = _musicRoot, DefaultKind = ItemKind.Music, DefaultCategoryId = current.Id },
            new ScanRoot { StationId = st.Id, Path = _jingleRoot, DefaultKind = ItemKind.Jingle, DefaultCategoryId = jingle.Id },
            new ScanRoot { StationId = st.Id, Path = _classiquesRoot, DefaultKind = ItemKind.Music, DefaultCategoryId = classiques.Id },
            new ScanRoot { StationId = st.Id, Path = Path.Combine(_dir, "inactive"), IsEnabled = false, DefaultKind = ItemKind.News, DefaultCategoryId = news.Id });
        db.SaveChanges();
    }

    private RadioDbContext Db() => new(_options);
    private MediaUploadService Service(bool analyze = true) => new(Db, new MediaScanner(Db, analyze && _ffmpeg is not null ? new AudioAnalyzer(new FfmpegDecoderFactory(_ffmpeg)) : null));
    private MediaLibraryService Library() => new(Db);

    private string Wav(string name, double seconds = 1.5, double freq = 440)
    {
        string path = Path.Combine(_dir, name);
        TestAudio.WriteWav(path, seconds, 0.3f, freq: freq);
        return path;
    }

    private static async Task<MediaUploadResultDto> Send(MediaUploadService svc, int stationId, string localPath, MediaUploadRequest req, string by = "julie")
    {
        await using var fs = File.OpenRead(localPath);
        return await svc.UploadAsync(stationId, req with { Length = req.Length == 0 ? fs.Length : req.Length }, fs, by);
    }

    [Fact]
    public async Task Upload_stores_the_file_in_the_category_root_and_completes_the_record()
    {
        var svc = Service();
        string local = Wav("Angele - Bruxelles je t'aime.wav", seconds: 2);
        var result = await Send(svc, _stationId, local, new MediaUploadRequest(_classiques, Path.GetFileName(local), 0));

        result.Created.Should().BeTrue();
        result.StoredPath.Should().Be(Path.Combine(_classiquesRoot, "Angele - Bruxelles je t'aime.wav"), "la racine dont la categorie par defaut est CLASSIQUES");
        File.Exists(result.StoredPath).Should().BeTrue();
        Directory.GetFiles(_classiquesRoot, ".upload-*").Should().BeEmpty("le fichier partiel a ete renomme");
        var item = result.Item;
        item.CategoryId.Should().Be(_classiques);
        item.CategoryName.Should().Be("Classiques");
        item.Kind.Should().Be(ItemKind.Music);
        item.Title.Should().Be("Bruxelles je t'aime", "tags absents : repli sur « Artiste - Titre » du nom de fichier");
        item.Artist.Should().Be("Angele");
        item.Comment.Should().Contain("Ajouté depuis le poste par julie le ");
        item.IsEnabled.Should().BeTrue();
        item.IsMissing.Should().BeFalse();
        item.FileSize.Should().Be(new FileInfo(local).Length);
        if (_ffmpeg is not null)
        {
            item.DurationMs.Should().BeInRange(1900, 2100);
            item.AnalyzedAt.Should().NotBeNull();
            item.LoudnessLufs.Should().NotBeNull();
            result.Warning.Should().BeNull();
        }
        else result.Warning.Should().Contain("analyse impossible");

        // Visible dans la mediatheque par defaut, avec le texte de recherche.
        var page = await Library().PageAsync(_stationId, new MediaQueryDto(Text: "angele bruxelles"));
        page.Items.Should().ContainSingle(i => i.Id == item.Id);
        using var db = Db();
        var row = await db.MediaItems.SingleAsync(m => m.Id == item.Id);
        row.FilePathHash.Should().Be(RadioDbContext.HashPath(result.StoredPath));
        row.ContentHash.Should().NotBeNullOrEmpty();
    }

    [Fact]
    public async Task Title_and_artist_from_the_workstation_win_when_file_tags_are_not_kept()
    {
        var svc = Service(analyze: false);
        string local = Wav("prise brute.wav");
        var kept = await Send(svc, _stationId, local, new MediaUploadRequest(_current, "prise brute.wav", 0, KeepFileTags: true, Title: "Ignoré", Artist: "Ignoré"));
        kept.Item.Title.Should().Be("prise brute", "les tags (ici le nom du fichier) font foi");

        string local2 = Wav("prise brute 2.wav", freq: 660);
        var forced = await Send(svc, _stationId, local2, new MediaUploadRequest(_current, "prise brute 2.wav", 0, KeepFileTags: false, Title: "Jingle du matin", Artist: "Antenne"));
        forced.Item.Title.Should().Be("Jingle du matin");
        forced.Item.Artist.Should().Be("Antenne");
        (await Library().PageAsync(_stationId, new MediaQueryDto(Text: "antenne matin"))).Items.Should().ContainSingle(i => i.Id == forced.Item.Id, "texte de recherche recalcule");
    }

    [Fact]
    public async Task Root_is_chosen_by_category_then_by_kind_then_first_enabled_and_missing_root_is_refused()
    {
        var svc = Service(analyze: false);
        // Categorie sans racine propre mais de famille Jingle -> racine habillage.
        using (var db = Db())
        {
            db.Categories.Add(new Category { StationId = _stationId, Code = "SWEEP", Name = "Sweepers", Kind = ItemKind.Jingle });
            await db.SaveChangesAsync();
        }
        int sweep;
        using (var db = Db()) sweep = (await db.Categories.SingleAsync(c => c.Code == "SWEEP")).Id;
        var byKind = await Send(svc, _stationId, Wav("sweep.wav"), new MediaUploadRequest(sweep, "sweep.wav", 0));
        Path.GetDirectoryName(byKind.StoredPath).Should().Be(_jingleRoot);
        byKind.Item.Kind.Should().Be(ItemKind.Jingle);

        // Famille News : seule racine News desactivee -> premiere racine active (musique).
        var first = await Send(svc, _stationId, Wav("flash.wav", freq: 880), new MediaUploadRequest(_news, "flash.wav", 0));
        Path.GetDirectoryName(first.StoredPath).Should().Be(_musicRoot);
        first.Item.Kind.Should().Be(ItemKind.News);

        // Aucune racine active : refus explicite, rien d'ecrit.
        using (var db = Db()) { foreach (var r in db.ScanRoots) r.IsEnabled = false; await db.SaveChangesAsync(); }
        var act = () => Send(svc, _stationId, Wav("perdu.wav"), new MediaUploadRequest(_classiques, "perdu.wav", 0));
        await act.Should().ThrowAsync<ArgumentException>().WithMessage("*aucune racine de stockage*");

        // Categorie d'une autre station / inconnue.
        var badCat = () => Send(svc, _stationId, Wav("x.wav"), new MediaUploadRequest(99_999, "x.wav", 0));
        await badCat.Should().ThrowAsync<ArgumentException>().WithMessage("*Catégorie*");
    }

    [Fact]
    public async Task Upload_goes_to_the_folder_where_the_category_or_its_parent_already_has_its_files()
    {
        // Rangement migré de mAirList : « 3 Hit » (enfant de « 1 MUSIQUE », sans racine propre) a ses fichiers dans classiques/Hit ; la racine de type Musique
        // choisie avant (musique) n'est pas la bonne.
        string hitDir = Path.Combine(_classiquesRoot, "Hit");
        Directory.CreateDirectory(hitDir);
        int musique, hit, superhit;
        using (var db = Db())
        {
            var parent = new Category { StationId = _stationId, Code = "MUSIQUE", Name = "1 MUSIQUE", Kind = ItemKind.Music };
            db.Categories.Add(parent);
            await db.SaveChangesAsync();
            var h = new Category { StationId = _stationId, Code = "HIT", Name = "3 Hit", Kind = ItemKind.Music, ParentId = parent.Id };
            var s = new Category { StationId = _stationId, Code = "SUPERHIT", Name = "2 Superhit", Kind = ItemKind.Music, ParentId = parent.Id };
            db.Categories.AddRange(h, s);
            await db.SaveChangesAsync();
            musique = parent.Id; hit = h.Id; superhit = s.Id;
            void Add(int cat, string path) => db.MediaItems.Add(new MediaItem { StationId = _stationId, CategoryId = cat, Kind = ItemKind.Music, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = Path.GetFileName(path), Artist = "", DurationMs = 1000, SearchText = "x" });
            Add(hit, Path.Combine(hitDir, "a.mp3"));
            Add(hit, Path.Combine(hitDir, "b.mp3"));
            Add(hit, Path.Combine(_musicRoot, "egare.mp3"));
            Add(musique, Path.Combine(_classiquesRoot, "m.mp3"));
            await db.SaveChangesAsync();
        }
        var svc = Service(analyze: false);

        var r = await Send(svc, _stationId, Wav("nouveau-hit.wav"), new MediaUploadRequest(hit, "nouveau-hit.wav", 0));
        Path.GetDirectoryName(r.StoredPath).Should().Be(hitDir);
        File.Exists(r.StoredPath).Should().BeTrue();

        // Categorie sans fichier : le dossier de sa famille (parent).
        var s2 = await Send(svc, _stationId, Wav("superhit.wav", freq: 660), new MediaUploadRequest(superhit, "superhit.wav", 0));
        Path.GetDirectoryName(s2.StoredPath).Should().Be(_classiquesRoot);
    }

    [Fact]
    public void Target_folder_must_exist_and_be_covered_by_an_enabled_root()
    {
        var cat = new Category { Id = 7, Code = "HIT", Name = "3 Hit", Kind = ItemKind.Music };
        var rec = new ScanRoot { Id = 1, Path = "/srv/audio/Musique", DefaultKind = ItemKind.Music };
        var flat = new ScanRoot { Id = 2, Path = "/srv/audio/flat", DefaultKind = ItemKind.Jingle, Recursive = false };
        var roots = new[] { flat, rec };
        bool Exists(string d) => d != "/srv/audio/Musique/supprime";

        MediaUploadService.ChooseTarget(roots, cat, new[] { "/srv/audio/Musique/HIT/a.mp3", "/srv/audio/Musique/HIT/b.mp3", "/srv/audio/Musique/c.mp3" }, Exists)
            .Should().Be((rec, "/srv/audio/Musique/HIT"));
        // Dossier disparu ou hors de toute racine : dossier suivant, sinon la racine choisie par categorie / type.
        MediaUploadService.ChooseTarget(roots, cat, new[] { "/srv/audio/Musique/supprime/a.mp3", "/srv/audio/Musique/supprime/b.mp3", "/autre/x.mp3", "/srv/audio/Musique/c.mp3" }, Exists)
            .Should().Be((rec, "/srv/audio/Musique"));
        MediaUploadService.ChooseTarget(roots, cat, new[] { "/autre/x.mp3", "/srv/audio/MusiqueBis/y.mp3" }, Exists).Should().Be((rec, rec.Path));
        // Racine non recursive : ses sous-dossiers ne sont pas a elle.
        var jingle = new Category { Id = 8, Code = "JING", Name = "Jingles", Kind = ItemKind.Jingle };
        MediaUploadService.ChooseTarget(roots, jingle, new[] { "/srv/audio/flat/sous/j.mp3" }, Exists).Should().Be((flat, flat.Path));
        MediaUploadService.ChooseTarget(Array.Empty<ScanRoot>(), cat, new[] { "/srv/audio/Musique/HIT/a.mp3" }, Exists).Should().BeNull();
    }

    [Theory]
    [InlineData("/srv/audio/Bruitages/arme/ak47.mp3", true)]
    [InlineData("/srv/audio/Musique/Titre.MP3", true)]
    [InlineData("/srv/audio/Bruitages/arme/._ak47.mp3", false)]
    [InlineData("/srv/audio/Musique/.upload-0123.part", false)]
    [InlineData("/srv/audio/Musique/.cache.mp3", false)]
    [InlineData("/srv/audio/Musique/lisezmoi.txt", false)]
    public void Hidden_and_AppleDouble_files_are_not_scanned(string path, bool expected)
        => ScanOptions.IsScannable(path).Should().Be(expected);

    [Fact]
    public async Task File_names_are_sanitised_and_collisions_get_a_numbered_suffix()
    {
        MediaUploadService.SanitizeFileName(@"C:\Users\flo\Mes titres\Zaho: <Éclairs>*?.MP3").Should().Be("Zaho Éclairs.MP3");
        MediaUploadService.SanitizeFileName("../../etc/passwd.flac").Should().Be("passwd.flac");
        MediaUploadService.SanitizeFileName("  ..  .wav").Should().Be("fichier.wav");
        MediaUploadService.SanitizeFileName("").Should().Be("fichier");
        MediaUploadService.SanitizeFileName(new string('a', 300) + ".flac").Should().HaveLength(MediaUploadService.MaxFileNameLength).And.EndWith(".flac");
        MediaUploadService.SanitizeFileName("con\ttrol\u0001.ogg").Should().Be("control.ogg");

        var svc = Service(analyze: false);
        var a = await Send(svc, _stationId, Wav("a.wav", freq: 300), new MediaUploadRequest(_classiques, "Mon:titre?.wav", 0));
        Path.GetFileName(a.StoredPath).Should().Be("Montitre.wav");
        var b = await Send(svc, _stationId, Wav("b.wav", freq: 500), new MediaUploadRequest(_classiques, "Mon:titre?.wav", 0));
        Path.GetFileName(b.StoredPath).Should().Be("Montitre (2).wav", "meme nom, contenu different");
        var c = await Send(svc, _stationId, Wav("c.wav", freq: 700), new MediaUploadRequest(_classiques, "Montitre.wav", 0));
        Path.GetFileName(c.StoredPath).Should().Be("Montitre (3).wav");
        new[] { a.Item.Id, b.Item.Id, c.Item.Id }.Should().OnlyHaveUniqueItems();

        var noExt = () => Send(svc, _stationId, Wav("d.wav"), new MediaUploadRequest(_classiques, "sans-extension", 0));
        await noExt.Should().ThrowAsync<ArgumentException>().WithMessage("*extension*");
        var badExt = () => Send(svc, _stationId, Wav("e.wav"), new MediaUploadRequest(_classiques, "virus.exe", 0));
        await badExt.Should().ThrowAsync<ArgumentException>().WithMessage("*extension*");
        Directory.GetFiles(_classiquesRoot).Should().HaveCount(3, "les refus ne laissent rien");
    }

    [Fact]
    public async Task Length_mismatch_and_empty_body_are_refused_and_leave_no_partial_file()
    {
        var svc = Service(analyze: false);
        string local = Wav("court.wav");
        long realLength = new FileInfo(local).Length;
        await using (var fs = File.OpenRead(local))
        {
            var act = () => svc.UploadAsync(_stationId, new MediaUploadRequest(_classiques, "court.wav", realLength + 10), fs, "julie");
            await act.Should().ThrowAsync<ArgumentException>().WithMessage("*taille reçue*");
        }
        var empty = () => svc.UploadAsync(_stationId, new MediaUploadRequest(_classiques, "vide.wav", 0), Stream.Null, "julie");
        await empty.Should().ThrowAsync<ArgumentException>().WithMessage("*vide*");
        Directory.GetFiles(_classiquesRoot).Should().BeEmpty();
        using var db = Db();
        (await db.MediaItems.CountAsync()).Should().Be(0);
    }

    [Fact]
    public async Task Same_content_is_not_stored_twice_and_a_missing_record_is_reattached()
    {
        var svc = Service(analyze: false);
        string local = Wav("Groupe - Original.wav", seconds: 1.2);
        var first = await Send(svc, _stationId, local, new MediaUploadRequest(_classiques, "Groupe - Original.wav", 0));
        first.Created.Should().BeTrue();

        // Meme contenu sous un autre nom : la copie est effacee, la fiche existante revient avec un avertissement.
        var again = await Send(svc, _stationId, local, new MediaUploadRequest(_current, "copie.wav", 0));
        again.Created.Should().BeFalse();
        again.Item.Id.Should().Be(first.Item.Id);
        again.Item.CategoryId.Should().Be(_classiques, "la fiche existante n'est pas modifiee");
        again.StoredPath.Should().Be(first.StoredPath);
        again.Warning.Should().Be("fichier identique déjà présent : Original");
        Directory.GetFiles(_classiquesRoot).Should().ContainSingle();
        Directory.GetFiles(_musicRoot).Should().BeEmpty();

        // Hors diffusion (ancienne corbeille d'un poste de moins de 1.24) : l'avertissement le dit.
        (await Library().TrashAsync(first.Item.Id)).Should().BeTrue();
        (await Send(svc, _stationId, local, new MediaUploadRequest(_classiques, "copie2.wav", 0))).Warning.Should().Contain("(hors diffusion)");
        (await Library().RestoreAsync(first.Item.Id)).Should().BeTrue();

        // Fichier disparu du serveur puis renvoye depuis le poste : la fiche (marqueurs manuels, historique) est reliee au nouveau fichier.
        File.Delete(first.StoredPath);
        using (var db = Db())
        {
            var m = await db.MediaItems.SingleAsync(x => x.Id == first.Item.Id);
            m.IsMissing = true; m.CueInMs = 1234; m.PlayCount = 7;
            await db.SaveChangesAsync();
        }
        var back = await Send(svc, _stationId, local, new MediaUploadRequest(_current, "Groupe - Original (2026).wav", 0), by: "marc");
        back.Created.Should().BeFalse();
        back.Item.Id.Should().Be(first.Item.Id);
        back.Item.IsMissing.Should().BeFalse();
        back.Item.CategoryId.Should().Be(_current, "la categorie demandee s'applique");
        back.Item.Cues.CueInMs.Should().Be(1234, "marqueur manuel conserve");
        back.Item.PlayCount.Should().Be(7);
        back.Item.FilePath.Should().Be(Path.Combine(_musicRoot, "Groupe - Original (2026).wav"));
        back.Item.Comment.Should().Contain("par marc");
        back.Warning.Should().Contain("fichier retrouvé");
        using (var db = Db()) (await db.MediaItems.CountAsync()).Should().Be(1, "pas de seconde fiche");
    }

    [Fact]
    public async Task A_reattached_record_loses_the_secondary_category_that_becomes_its_primary_and_those_of_another_nature()
    {
        // Categories secondaires : la fiche reliee prend la categorie demandee ; elle ne la garde pas aussi en secondaire, et une nature
        // nouvelle retire les secondaires qu'elle n'admet plus.
        var svc = Service(analyze: false);
        string local = Wav("Groupe - Double.wav", seconds: 1.1, freq: 523);
        var first = await Send(svc, _stationId, local, new MediaUploadRequest(_classiques, "Groupe - Double.wav", 0));
        async Task MissingWithSecondary(params int[] secondary)
        {
            File.Delete((await Library().DetailAsync(first.Item.Id))!.FilePath);
            using var db = Db();
            (await db.MediaItems.SingleAsync(x => x.Id == first.Item.Id)).IsMissing = true;
            db.MediaItemCategories.RemoveRange(db.MediaItemCategories.Where(s => s.MediaItemId == first.Item.Id));
            foreach (int c in secondary) db.MediaItemCategories.Add(new MediaItemCategory { MediaItemId = first.Item.Id, CategoryId = c });
            await db.SaveChangesAsync();
        }
        await MissingWithSecondary(_current);
        var back = await Send(svc, _stationId, local, new MediaUploadRequest(_current, "Groupe - Double (2).wav", 0));
        back.Item.Id.Should().Be(first.Item.Id);
        back.Item.CategoryId.Should().Be(_current);
        back.Item.SecondaryCategoryIds.Should().BeEmpty("devenue principale, elle n'est plus secondaire");
        using (var db = Db()) (await db.MediaItemCategories.CountAsync(s => s.MediaItemId == first.Item.Id)).Should().Be(0);

        await MissingWithSecondary(_classiques);
        var jingle = await Send(svc, _stationId, local, new MediaUploadRequest(_jingle, "Groupe - Double (3).wav", 0));
        jingle.Item.Kind.Should().Be(ItemKind.Jingle);
        jingle.Item.SecondaryCategoryIds.Should().BeEmpty("un jingle ne reste pas dans une categorie de musique");
        using (var db = Db()) (await db.MediaItemCategories.CountAsync(s => s.MediaItemId == first.Item.Id)).Should().Be(0);
    }

    [Fact]
    public async Task Old_poste_trash_puts_items_out_of_rotation_hides_them_and_restore_brings_them_back()
    {
        var svc = Service(analyze: false);
        var a = await Send(svc, _stationId, Wav("Un - Deux.wav", freq: 330), new MediaUploadRequest(_classiques, "Un - Deux.wav", 0));
        var b = await Send(svc, _stationId, Wav("Trois - Quatre.wav", freq: 550), new MediaUploadRequest(_classiques, "Trois - Quatre.wav", 0));
        var lib = Library();

        (await lib.TrashAsync(a.Item.Id)).Should().BeTrue();
        (await lib.TrashAsync(a.Item.Id)).Should().BeFalse("deja a la corbeille");
        (await lib.TrashAsync(999_999)).Should().BeFalse("inconnu");
        File.Exists(a.StoredPath).Should().BeTrue("le fichier reste sur le disque");

        (await lib.PageAsync(_stationId, new MediaQueryDto())).Items.Select(i => i.Id).Should().Equal(b.Item.Id);
        (await lib.PageAsync(_stationId, new MediaQueryDto(Filter: "live"))).Items.Select(i => i.Id).Should().Equal(b.Item.Id);
        (await lib.PageAsync(_stationId, new MediaQueryDto(CategoryId: _classiques))).Total.Should().Be(1);
        (await lib.PageAsync(_stationId, new MediaQueryDto(Text: "deux"))).Total.Should().Be(0, "la recherche par defaut ignore la corbeille");
        var trash = await lib.PageAsync(_stationId, new MediaQueryDto(Filter: "trash"));
        trash.Items.Select(i => i.Id).Should().Equal(a.Item.Id);
        (await lib.PageAsync(_stationId, new MediaQueryDto(Filter: "all"))).Total.Should().Be(2);
        var tree = await lib.TreeAsync(_stationId);
        tree.Total.Should().Be(1);
        var nodes = tree.Nodes.ToDictionary(n => n.Key);
        nodes["trash"].Count.Should().Be(1);
        nodes["trash"].Filter.Should().Be("trash");
        nodes["cat:" + _classiques].Count.Should().Be(1);
        (await lib.DetailAsync(a.Item.Id))!.IsEnabled.Should().BeFalse();

        // Un element a la corbeille dont le fichier disparait reste dans la corbeille (pas seulement dans « manquants »).
        using (var db = Db()) { var m = await db.MediaItems.SingleAsync(x => x.Id == a.Item.Id); m.IsMissing = true; await db.SaveChangesAsync(); }
        (await lib.PageAsync(_stationId, new MediaQueryDto(Filter: "trash"))).Total.Should().Be(1);
        (await lib.PageAsync(_stationId, new MediaQueryDto(Filter: "disabled"))).Total.Should().Be(0, "« hors diffusion » = fichier present");
        using (var db = Db()) { var m = await db.MediaItems.SingleAsync(x => x.Id == a.Item.Id); m.IsMissing = false; await db.SaveChangesAsync(); }

        (await lib.RestoreAsync(a.Item.Id)).Should().BeTrue();
        (await lib.RestoreAsync(a.Item.Id)).Should().BeFalse("deja actif");
        (await lib.RestoreAsync(999_999)).Should().BeFalse();
        (await lib.PageAsync(_stationId, new MediaQueryDto(OrderBy: "title"))).Items.Select(i => i.Id).Should().BeEquivalentTo(new[] { a.Item.Id, b.Item.Id });
        (await lib.TreeAsync(_stationId)).Nodes.Single(n => n.Key == "trash").Count.Should().Be(0);
    }

    [Fact]
    public async Task Watcher_rescan_of_an_uploaded_file_keeps_the_operator_title_and_note()
    {
        // La surveillance repasse derriere l'ajout (meme fichier, inchange) : elle ne doit pas remplacer ce que le poste a pose.
        var svc = Service();
        var up = await Send(svc, _stationId, Wav("brut.wav"), new MediaUploadRequest(_classiques, "brut.wav", 0, KeepFileTags: false, Title: "Titre du poste", Artist: "Artiste du poste"));
        ScanRoot root;
        using (var db = Db()) root = await db.ScanRoots.SingleAsync(r => r.Path == _classiquesRoot);
        var scanner = new MediaScanner(Db, _ffmpeg is not null ? new AudioAnalyzer(new FfmpegDecoderFactory(_ffmpeg)) : null);
        var rescanned = await scanner.ScanFileAsync(root, up.StoredPath, analyze: true);
        rescanned!.Id.Should().Be(up.Item.Id);
        rescanned.Title.Should().Be("Titre du poste");
        rescanned.Artist.Should().Be("Artiste du poste");
        rescanned.Comment.Should().Contain("Ajouté depuis le poste");
        rescanned.CategoryId.Should().Be(_classiques);

        // Fichier reellement modifie : le scan relit bien.
        TestAudio.WriteWav(up.StoredPath, 3, 0.3f);
        File.SetLastWriteTimeUtc(up.StoredPath, DateTime.UtcNow.AddMinutes(1));
        var changed = await scanner.ScanFileAsync(root, up.StoredPath, analyze: true);
        changed!.FileSize.Should().BeGreaterThan(rescanned.FileSize);
        changed.Title.Should().Be("brut", "un fichier change est relu comme par la surveillance");
    }

    [Fact]
    public void Comment_note_is_appended_without_overflowing_the_column()
    {
        MediaUploadService.AppendNote(null, "note").Should().Be("note");
        MediaUploadService.AppendNote("ancien ", "note").Should().Be("ancien\nnote");
        string longOld = new('x', 1020);
        var r = MediaUploadService.AppendNote(longOld, "Ajouté depuis le poste par julie le 22/09/2026 14:05");
        r.Length.Should().BeLessOrEqualTo(1024);
        r.Should().EndWith("14:05");
    }

    public void Dispose()
    {
        _database.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }
}
