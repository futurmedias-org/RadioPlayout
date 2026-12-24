using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Core.VoiceTracking;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Ce qu'un cas d'un creneau « Condition » cite est aussi protege que ce qu'un creneau ordinaire cite (contrat 1.30, complement
/// ADR-0011 du 2026-11-11) : les cinq controles de reference lisent la table des cas. Suppression d'un media (element fixe d'un cas), d'une
/// categorie et d'un dossier (source d'un cas), purge des voice tracks, question posee avant un deplacement qui viderait la source d'un cas.
/// </summary>
public sealed class ClockConditionReferenceTests : IDisposable
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private const int WeekDays = 0b0111110;
    private readonly TestDatabase _database = new();
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-condition-ref-" + Guid.NewGuid().ToString("N"));
    private readonly int _stationId;
    private readonly int _music, _liners, _unused;
    private readonly int _folder;
    private readonly long _jingle, _free, _voice, _voiceFree, _folderItem;
    private readonly List<long> _linerIds = new();

    public ClockConditionReferenceTests()
    {
        Directory.CreateDirectory(Path.Combine(_dir, "vt"));
        using var db = Db();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var lin = new Category { StationId = st.Id, Code = "LIN", Name = "Liners", Kind = ItemKind.Sweeper };
        var unused = new Category { StationId = st.Id, Code = "RESERVE", Name = "Réserve", Kind = ItemKind.Music };
        db.Categories.AddRange(mus, lin, unused);
        var folder = new VirtualFolder { StationId = st.Id, Name = "Sélection", Path = "/Sélection" };
        db.VirtualFolders.Add(folder);
        db.SaveChanges();
        (_music, _liners, _unused, _folder) = (mus.Id, lin.Id, unused.Id, folder.Id);

        MediaItem Item(string title, ItemKind kind, int? category, string? path = null, DateTime? added = null)
        {
            path ??= $"/m/{title}.wav";
            var m = new MediaItem { StationId = st.Id, CategoryId = category, Kind = kind, Title = title, Artist = "", FilePath = path, FilePathHash = RadioDbContext.HashPath(path), DurationMs = 10_000, SearchText = title.ToLowerInvariant() };
            if (added is { } at) m.AddedAt = at;
            db.MediaItems.Add(m);
            return m;
        }
        var old = DateTime.UtcNow.AddDays(-40);
        string VoicePath(string name) { string p = Path.Combine(_dir, "vt", name + ".wav"); File.WriteAllBytes(p, new byte[] { 1, 2, 3, 4 }); return p; }
        var jingle = Item("Jingle matin", ItemKind.Jingle, null);
        var free = Item("Jingle libre", ItemKind.Jingle, null);
        var voice = Item("Voix du matin", ItemKind.Voicetrack, null, VoicePath("matin"), old);
        var voiceFree = Item("Voix oubliée", ItemKind.Voicetrack, null, VoicePath("oubliee"), old);
        var inFolder = Item("Titre choisi", ItemKind.Music, mus.Id);
        var liners = new[] { Item("Liner 1", ItemKind.Sweeper, lin.Id), Item("Liner 2", ItemKind.Sweeper, lin.Id) };
        for (int i = 0; i < 3; i++) Item($"Titre {i}", ItemKind.Music, mus.Id);
        db.SaveChanges();
        db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = folder.Id, MediaItemId = inFolder.Id });
        db.SaveChanges();
        (_jingle, _free, _voice, _voiceFree, _folderItem) = (jingle.Id, free.Id, voice.Id, voiceFree.Id, inFolder.Id);
        _linerIds.AddRange(liners.Select(l => l.Id));
    }

    public void Dispose()
    {
        _database.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private RadioDbContext Db() => _database.Db();

    private ClockSlotBranchDto Case(int fromHour, ClockSlotKind kind, long? item = null, PickSourceDto? source = null) => new(WeekDays, fromHour * 60, fromHour * 60 + 60, kind, item, source);

    /// <summary>L'horloge JOUR : chaque reference n'est citee que par un cas de son creneau Condition, jamais par un creneau ordinaire.</summary>
    private Task<ClockDto> SaveClockAsync(params ClockSlotBranchDto[] cases) => new SchedulingService(Db).SaveClockAsync(new ClockDto(0, _stationId, "JOUR", "Journée", null, null, new[]
    {
        new ClockSlotDto(0, 0, ClockSlotKind.Marker, null, 0, 1, null, null, None, null, null),
        new ClockSlotDto(0, 1, ClockSlotKind.Condition, "Selon l'heure", 0, 0, null, null, None, null, null, 1, null, null, cases),
        new ClockSlotDto(0, 2, ClockSlotKind.Fill, "Musique", 0, 0, null, null, new PickSourceDto(_music, null, null, null, null, null, null, null), null, null),
    }));

    private Task<ClockDto> WithAllReferencesAsync() => SaveClockAsync(
        Case(6, ClockSlotKind.Item, _jingle),
        Case(7, ClockSlotKind.Pick, source: new PickSourceDto(_unused, null, null, null, null, null, null, null)),
        Case(8, ClockSlotKind.Pick, source: new PickSourceDto(null, _folder, null, null, null, null, null, null)),
        Case(9, ClockSlotKind.Pick, source: new PickSourceDto(_liners, null, null, null, null, null, null, null)),
        Case(10, ClockSlotKind.Item, _voice));

    /// <summary>La meme horloge, dont le creneau Condition ne cite plus rien.</summary>
    private Task<ClockDto> WithoutReferencesAsync() => SaveClockAsync(ClockConditions.Otherwise());

    [Fact]
    public async Task A_media_that_a_case_plays_as_a_fixed_item_cannot_be_deleted()
    {
        await WithAllReferencesAsync();
        var deletion = new MediaDeletionService(Db);
        var preview = await deletion.DeleteAsync(_stationId, new MediaDeleteRequest(new[] { _jingle, _free }), "prog");
        preview.Refused.Should().ContainSingle().Which.Should().Match<MediaDeleteRefusalDto>(r => r.Id == _jingle && r.Reason == "est un élément fixe de l'horloge JOUR : changez ce créneau d'abord");
        var confirmed = await deletion.DeleteAsync(_stationId, new MediaDeleteRequest(new[] { _jingle }, Confirmed: true), "prog");
        confirmed.Deleted.Should().BeEmpty();
        using (var db = Db()) (await db.MediaItems.AnyAsync(m => m.Id == _jingle)).Should().BeTrue("un refus ne supprime rien");

        // Cite aussi par un creneau ordinaire d'une autre horloge : les deux horloges sont nommees, une fois chacune.
        await new SchedulingService(Db).SaveClockAsync(new ClockDto(0, _stationId, "AUBE", "Aube", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Item, null, 0, 0, _jingle, null, None, null, null) }));
        (await deletion.DeleteAsync(_stationId, new MediaDeleteRequest(new[] { _jingle }), "prog")).Refused.Single().Reason.Should().Be("est un élément fixe des horloges AUBE, JOUR : changez ce créneau d'abord");

        // Plus cite par aucun cas ni aucun creneau : il n'est plus retenu.
        await WithoutReferencesAsync();
        (await new SchedulingService(Db).DeleteClockAsync(_stationId, (await new SchedulingService(Db).GetClocksAsync(_stationId)).Single(c => c.Code == "AUBE").Id)).Should().BeTrue();
        (await deletion.DeleteAsync(_stationId, new MediaDeleteRequest(new[] { _jingle }), "prog")).Refused.Should().BeEmpty();
    }

    [Fact]
    public async Task A_category_that_a_case_draws_from_cannot_be_deleted()
    {
        await WithAllReferencesAsync();
        var admin = new MediaAdminService(Db);
        const string Reason = "La catégorie RESERVE sert dans les horloges JOUR : changez ces créneaux d'abord.";
        (await admin.CategoryDeleteBlockersAsync(_stationId))[_unused].Should().Equal(Reason);
        var act = () => admin.DeleteCategoryAsync(_stationId, _unused);
        (await act.Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Be(Reason);
        using (var db = Db()) (await db.Categories.AnyAsync(c => c.Id == _unused)).Should().BeTrue();

        await WithoutReferencesAsync();
        (await admin.CategoryDeleteBlockersAsync(_stationId)).Should().NotContainKey(_unused);
        (await admin.DeleteCategoryAsync(_stationId, _unused)).Should().BeTrue();
    }

    [Fact]
    public async Task A_virtual_folder_that_a_case_draws_from_cannot_be_deleted()
    {
        await WithAllReferencesAsync();
        var admin = new MediaAdminService(Db);
        var act = () => admin.DeleteFolderAsync(_stationId, _folder);
        (await act.Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Be("Le dossier « Sélection » sert dans les horloges JOUR : changez ces créneaux d'abord.");
        using (var db = Db()) (await db.VirtualFolders.AnyAsync(f => f.Id == _folder)).Should().BeTrue();

        await WithoutReferencesAsync();
        (await admin.DeleteFolderAsync(_stationId, _folder)).Should().BeTrue();
    }

    [Fact]
    public async Task The_voice_track_purge_keeps_a_voice_that_a_case_plays()
    {
        await WithAllReferencesAsync();
        var voices = new VoiceTrackService(Db, Path.Combine(_dir, "vt"));
        (await voices.PurgeAsync(_stationId, TimeSpan.FromDays(30))).Should().Be(1, "seule la voix que rien ne cite part");
        using (var db = Db())
        {
            (await db.MediaItems.Where(m => m.Kind == ItemKind.Voicetrack).Select(m => m.Id).ToListAsync()).Should().Equal(_voice);
            File.Exists((await db.MediaItems.SingleAsync(m => m.Id == _voice)).FilePath).Should().BeTrue("le fichier de la voix citée reste");
        }
        (await new SchedulingService(Db).GetClocksAsync(_stationId)).Single().Slots[1].Branches!.Should().Contain(b => b.MediaItemId == _voice);

        // Le cas ne la cite plus : la purge suivante l'emporte.
        await WithoutReferencesAsync();
        (await voices.PurgeAsync(_stationId, TimeSpan.FromDays(30))).Should().Be(1);
        _voiceFree.Should().NotBe(_voice);
    }

    [Fact]
    public async Task Moving_away_everything_a_case_draws_from_asks_first_and_names_the_clock()
    {
        await WithAllReferencesAsync();
        var library = new MediaLibraryService(Db);

        // Les deux seuls liners changent de categorie : la source du cas n'aurait plus rien a tirer.
        var category = await library.MoveAsync(_stationId, new MediaMoveRequest(_linerIds, CategoryId: _music));
        category.Applied.Should().BeFalse("la question est posée avant d'écrire");
        category.ConfirmDetail.Should().Contain("« Liners » n'aurait plus rien à tirer pour l'horloge JOUR");
        using (var db = Db()) (await db.MediaItems.CountAsync(m => m.CategoryId == _liners)).Should().Be(2);

        // Le seul titre du dossier en sort : meme question pour le dossier.
        var folder = await library.MoveAsync(_stationId, new MediaMoveRequest(new[] { _folderItem }, FromFolderId: _folder));
        folder.Applied.Should().BeFalse();
        folder.ConfirmDetail.Should().Contain("le dossier « Sélection » n'aurait plus rien à tirer pour l'horloge JOUR");

        // Sans cas qui y tire : le meme geste ne demande rien.
        await WithoutReferencesAsync();
        (await library.MoveAsync(_stationId, new MediaMoveRequest(_linerIds, CategoryId: _music))).Applied.Should().BeTrue();
        (await library.MoveAsync(_stationId, new MediaMoveRequest(new[] { _folderItem }, FromFolderId: _folder))).Applied.Should().BeTrue();
    }
}
