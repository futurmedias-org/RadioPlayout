using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Administration;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Admin;

/// <summary>
/// Services d'administration partages par la ligne de commande et l'administration web (ADR-0044) : stations (code, fuseau, --if-missing),
/// categories, racines de scan bornees a la mediatheque montee.
/// </summary>
public sealed class AdministrationServicesTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _media = Path.Combine(Path.GetTempPath(), "radio-admin-svc-" + Guid.NewGuid().ToString("N"));

    public AdministrationServicesTests()
    {
        _options = _database.Options;
        using var db = new RadioDbContext(_options);
        db.Database.EnsureCreated();
        Directory.CreateDirectory(Path.Combine(_media, "jingles"));
    }

    public void Dispose()
    {
        _database.Dispose();
        try { Directory.Delete(_media, true); } catch (Exception) { }
    }

    private RadioDbContext Db() => new(_options);

    [Fact]
    public async Task Stations_are_created_once_validated_and_updated_without_changing_their_code()
    {
        var svc = new StationAdminService(Db);
        var (st, created) = await svc.CreateAsync("DEMO", "Radio de démonstration", "Europe/Brussels");
        created.Should().BeTrue();
        st.TimeZone.Should().Be("Europe/Brussels");
        var (again, createdAgain) = await svc.CreateAsync("demo", "Autre nom", "UTC", ifMissing: true);
        createdAgain.Should().BeFalse("--if-missing : rien n'est modifié");
        again.Name.Should().Be("Radio de démonstration");
        await FluentActions.Awaiting(() => svc.CreateAsync("DEMO", "x", null)).Should().ThrowAsync<InvalidOperationException>().WithMessage("*existe déjà*");
        await FluentActions.Awaiting(() => svc.CreateAsync("avec espace", "x", null)).Should().ThrowAsync<ArgumentException>();
        await FluentActions.Awaiting(() => svc.CreateAsync("NOUVELLE", "x", "Pas/UnFuseau")).Should().ThrowAsync<ArgumentException>().WithMessage("*Fuseau horaire inconnu*");
        (await svc.CreateAsync("SANSNOM", "", null)).Station.Name.Should().Be("SANSNOM", "nom vide : le code");

        var updated = await svc.UpdateAsync("demo", "Nouveau nom", "America/Montreal", false);
        updated.Code.Should().Be("DEMO");
        updated.Name.Should().Be("Nouveau nom");
        updated.IsEnabled.Should().BeFalse();
        await FluentActions.Awaiting(() => svc.UpdateAsync("INCONNUE", "x", "UTC", true)).Should().ThrowAsync<InvalidOperationException>();
    }

    [Fact]
    public async Task Categories_have_unique_codes_and_checked_colors()
    {
        int stationId = (await new StationAdminService(Db).CreateAsync("DEMO", "Démo", "UTC")).Station.Id;
        var svc = new MediaAdminService(Db);
        var c = await svc.CreateCategoryAsync(stationId, "GOLD", "Classiques", ItemKind.Music, "#a1b2c3");
        c.Color.Should().Be("#A1B2C3");
        await FluentActions.Awaiting(() => svc.CreateCategoryAsync(stationId, "gold", "x", ItemKind.Music, null)).Should().ThrowAsync<InvalidOperationException>();
        await FluentActions.Awaiting(() => svc.CreateCategoryAsync(stationId, "PUB", "x", ItemKind.Ad, "rouge")).Should().ThrowAsync<ArgumentException>();
        var u = await svc.UpdateCategoryAsync(stationId, c.Id, "Les classiques", ItemKind.Jingle, null);
        u.Code.Should().Be("GOLD");
        u.Kind.Should().Be(ItemKind.Jingle);
        u.Color.Should().BeNull();
        (await svc.CategoriesAsync(stationId)).Should().ContainSingle();
    }

    [Fact]
    public async Task A_category_is_deleted_only_when_empty_and_unused_and_says_why_otherwise()
    {
        int stationId = (await new StationAdminService(Db).CreateAsync("DEMO", "Démo", "UTC")).Station.Id;
        var svc = new MediaAdminService(Db);
        var pleine = await svc.CreateCategoryAsync(stationId, "PLEINE", "Avec un titre", ItemKind.Music, null);
        var manquant = await svc.CreateCategoryAsync(stationId, "MANQUANT", "Fichier manquant", ItemKind.Music, null);
        var horloge = await svc.CreateCategoryAsync(stationId, "HORLOGE", "Tirée par une horloge", ItemKind.Music, null);
        var sequence = await svc.CreateCategoryAsync(stationId, "SEQ", "Tirée par une séquence", ItemKind.Music, null);
        var racine = await svc.CreateCategoryAsync(stationId, "RACINE", "Défaut d'une racine", ItemKind.Jingle, null);
        var parent = await svc.CreateCategoryAsync(stationId, "PARENT", "Avec une sous-catégorie", ItemKind.Music, null);
        var enfant = await svc.CreateCategoryAsync(stationId, "ENFANT", "Sous-catégorie vide", ItemKind.Music, null);
        var libre = await svc.CreateCategoryAsync(stationId, "LIBRE", "Vide et inutilisée", ItemKind.Music, null);
        await svc.AddRootAsync(stationId, "jingles", recursive: false, ItemKind.Jingle, "RACINE", _media);
        using (var db = Db())
        {
            db.MediaItems.Add(new MediaItem { StationId = stationId, CategoryId = pleine.Id, Kind = ItemKind.Music, Artist = "A", Title = "T", FilePath = "/m/1.flac", FilePathHash = "h1", DurationMs = 1000, SearchText = "a t" });
            db.MediaItems.Add(new MediaItem { StationId = stationId, CategoryId = manquant.Id, Kind = ItemKind.Music, Artist = "B", Title = "U", FilePath = "/m/2.flac", FilePathHash = "h2", DurationMs = 1000, SearchText = "b u", IsMissing = true });
            var clock = new Clock { StationId = stationId, Code = "MATIN", Name = "Matin" };
            clock.Slots.Add(new ClockSlot { Position = 0, Kind = ClockSlotKind.Fill, Source = new PickSource { CategoryId = horloge.Id } });
            db.Clocks.Add(clock);
            var template = new MusicTemplate { StationId = stationId, Code = "BLOC", Name = "Bloc" };
            template.Slots.Add(new MusicTemplateSlot { Position = 0, Source = new PickSource { CategoryId = sequence.Id } });
            db.MusicTemplates.Add(template);
            (await db.Categories.SingleAsync(c => c.Id == enfant.Id)).ParentId = parent.Id;
            await db.SaveChangesAsync();
        }

        var blockers = await svc.CategoryDeleteBlockersAsync(stationId);
        blockers.Keys.Should().BeEquivalentTo(new[] { pleine.Id, manquant.Id, horloge.Id, sequence.Id, racine.Id, parent.Id });
        blockers[pleine.Id].Should().ContainSingle().Which.Should().Contain("porte encore 1 élément");
        blockers[manquant.Id].Should().ContainSingle().Which.Should().Contain("porte encore 1 élément", "un fichier manquant garde sa fiche, donc sa catégorie");
        blockers[horloge.Id].Should().ContainSingle().Which.Should().Contain("horloges MATIN");
        blockers[sequence.Id].Should().ContainSingle().Which.Should().Contain("séquences BLOC");
        blockers[racine.Id].Should().ContainSingle().Which.Should().Contain("racine de scan");
        blockers[parent.Id].Should().ContainSingle().Which.Should().Contain("sous-catégories");
        (await svc.CategoriesAsync(stationId)).Single(c => c.Id == manquant.Id).ItemCount.Should().Be(0, "la liste ne compte que les éléments présents");

        // Le refus du service reprend la même phrase que celle affichée à côté du bouton grisé.
        foreach (var (id, reasons) in blockers)
            (await FluentActions.Awaiting(() => svc.DeleteCategoryAsync(stationId, id)).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Be(reasons[0]);
        (await svc.DeleteCategoryAsync(stationId, libre.Id)).Should().BeTrue();
        (await svc.DeleteCategoryAsync(stationId, enfant.Id)).Should().BeTrue("une sous-catégorie vide part ; son parent devient supprimable");
        (await svc.CategoryDeleteBlockersAsync(stationId)).Should().NotContainKey(parent.Id);
        (await svc.DeleteCategoryAsync(stationId, libre.Id)).Should().BeFalse("déjà supprimée");
        (await svc.DeleteCategoryAsync(stationId + 1000, pleine.Id)).Should().BeFalse("une autre station ne voit pas la catégorie");
    }

    [Fact]
    public async Task Web_roots_stay_under_the_media_mount_while_the_command_line_keeps_its_freedom()
    {
        int stationId = (await new StationAdminService(Db).CreateAsync("DEMO", "Démo", "UTC")).Station.Id;
        var svc = new MediaAdminService(Db);
        MediaAdminService.ResolveRootPath("jingles", _media).Should().Be(Path.Combine(_media, "jingles"));
        MediaAdminService.ResolveRootPath(Path.Combine(_media, "jingles") + Path.DirectorySeparatorChar, _media).Should().Be(Path.Combine(_media, "jingles"));
        FluentActions.Invoking(() => MediaAdminService.ResolveRootPath(Path.Combine("..", "ailleurs"), _media)).Should().Throw<ArgumentException>();
        FluentActions.Invoking(() => MediaAdminService.ResolveRootPath(_media + "-voisin", _media)).Should().Throw<ArgumentException>("préfixe commun n'est pas « dessous »");
        FluentActions.Invoking(() => MediaAdminService.ResolveRootPath(" ", _media)).Should().Throw<ArgumentException>();

        var root = await svc.AddRootAsync(stationId, "jingles", recursive: false, ItemKind.Jingle, null, _media);
        root.Path.Should().Be(Path.Combine(_media, "jingles"));
        await FluentActions.Awaiting(() => svc.AddRootAsync(stationId, Path.Combine(_media, "jingles"), true, ItemKind.Jingle, null, _media)).Should().ThrowAsync<InvalidOperationException>();
        await FluentActions.Awaiting(() => svc.AddRootAsync(stationId, "absent", true, ItemKind.Music, null, _media)).Should().ThrowAsync<ArgumentException>().WithMessage("*introuvable*");
        await FluentActions.Awaiting(() => svc.AddRootAsync(stationId, "jingles2", true, ItemKind.Music, "INCONNUE", _media)).Should().ThrowAsync<ArgumentException>();
        // Ligne de commande (sans point de montage impose) : chemin rendu absolu, dossier pas encore cree accepte.
        var cli = await svc.AddRootAsync(stationId, Path.Combine(_media, "plus-tard"), true, ItemKind.Music, null);
        cli.Path.Should().Be(Path.Combine(_media, "plus-tard"));

        (await svc.SetRootEnabledAsync(stationId, root.Id, false)).Should().BeTrue();
        (await svc.EnabledRootsAsync(stationId)).Should().ContainSingle(r => r.Id == cli.Id);
        (await svc.RemoveRootAsync(stationId, cli.Id))!.Path.Should().Be(cli.Path);
        (await svc.RemoveRootAsync(stationId, cli.Id)).Should().BeNull();
    }
}
