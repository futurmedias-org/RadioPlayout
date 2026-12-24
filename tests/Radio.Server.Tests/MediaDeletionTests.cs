using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Automation.Cartwall;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Reporting;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests;

/// <summary>
/// Suppression definitive dans la mediatheque (contrat 1.24, complement ADR-0035 du 2026-11-07) sur une racine temporaire : apercu sans ecriture, fiche et
/// fichier supprimes avec l'audit, fichier partage, absent ou hors de la mediatheque garde, refus nommes (antenne, playlist, horloge, campagne, cart,
/// evenement, fichier verrouille), as-run et releves gardes, heures a venir remplacees ou retirees, heures chargees jamais touchees.
/// </summary>
public sealed class MediaDeletionTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-delete-" + Guid.NewGuid().ToString("N"));
    private readonly string _root, _outside;
    private readonly int _stationId, _otherId, _music, _jingle;

    public MediaDeletionTests()
    {
        _options = _database.Options;
        _root = Path.Combine(_dir, "musique");
        _outside = Path.Combine(_dir, "ailleurs");
        Directory.CreateDirectory(_root);
        Directory.CreateDirectory(_outside);
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        var other = new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" };
        db.Stations.AddRange(st, other);
        db.SaveChanges();
        _stationId = st.Id;
        _otherId = other.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, jin);
        db.SaveChanges();
        _music = mus.Id;
        _jingle = jin.Id;
        db.ScanRoots.Add(new ScanRoot { StationId = st.Id, Path = _root, DefaultKind = ItemKind.Music, DefaultCategoryId = mus.Id });
        db.SaveChanges();
    }

    public void Dispose()
    {
        _database.Dispose();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private RadioDbContext Db() => new(_options);
    private MediaDeletionService Service(Func<IReadOnlyList<PlaylistEntry>?>? live = null, DateTime? now = null) => new(Db, livePlaylist: live, utcNow: now is { } n ? () => n : null);

    /// <summary>Un element de la station ; avec un fichier reel sous la racine sauf <paramref name="path"/> fourni (sans fichier ecrit).</summary>
    private long Item(string artist, string title, string? path = null, int? station = null, ItemKind kind = ItemKind.Music, int? category = null, bool writeFile = true, string? author = null, string? isrc = null)
    {
        path ??= Path.Combine(_root, $"{artist} - {title}.mp3");
        if (writeFile && !path.Contains("://", StringComparison.Ordinal)) File.WriteAllBytes(path, new byte[] { 1, 2, 3, 4 });
        using var db = Db();
        var m = new MediaItem
        {
            StationId = station ?? _stationId,
            Kind = kind,
            CategoryId = category ?? (station is null ? _music : null),
            Title = title,
            Artist = artist,
            FilePath = path,
            FilePathHash = RadioDbContext.HashPath(path),
            DurationMs = 200_000,
            AutoCueOutMs = 200_000,
            SearchText = (artist + " " + title).ToLowerInvariant(),
            Author = author,
            Isrc = isrc,
        };
        db.MediaItems.Add(m);
        db.SaveChanges();
        return m.Id;
    }

    private static MediaDeleteRequest Ask(params long[] ids) => new(ids);
    private static MediaDeleteRequest Confirm(params long[] ids) => new(ids, Confirmed: true);

    [Fact]
    public async Task Preview_writes_nothing_then_confirmed_deletion_removes_record_and_file_and_keeps_the_history()
    {
        long id = Item("Angèle", "Bruxelles", author: "A. Van Laeken", isrc: "BEA011800001");
        string path = Path.Combine(_root, "Angèle - Bruxelles.mp3");
        using (var db = Db())
        {
            var folder = new VirtualFolder { StationId = _stationId, Name = "Été", Path = "/Été" };
            db.VirtualFolders.Add(folder);
            await db.SaveChangesAsync();
            db.VirtualFolderItems.Add(new VirtualFolderItem { VirtualFolderId = folder.Id, MediaItemId = id });
            db.AsRun.Add(new AsRunEntry { StationId = _stationId, MediaItemId = id, Kind = ItemKind.Music, Title = "Bruxelles", Artist = "Angèle", StartedAtUtc = T0, PlayedMs = 190_000, ClientKey = "k1" });
            await db.SaveChangesAsync();
        }

        var preview = await Service().DeleteAsync(_stationId, Ask(id), "prog");
        preview.Applied.Should().BeFalse();
        preview.Deletable.Should().Be(1);
        preview.ConfirmQuestion.Should().Be("Supprimer « Angèle — Bruxelles » ?");
        preview.ConfirmDetail.Should().Contain("Suppression définitive").And.Contain("rien ne pourra être annulé").And.Contain("L'historique de diffusion");
        File.Exists(path).Should().BeTrue("l'apercu n'ecrit rien");
        using (var db = Db()) (await db.MediaItems.AnyAsync(m => m.Id == id)).Should().BeTrue();

        var done = await Service().DeleteAsync(_stationId, Confirm(id), "prog", "10.0.0.5");
        done.Applied.Should().BeTrue();
        done.Deleted.Should().ContainSingle().Which.Should().Be(new MediaDeletedDto(id, "Angèle — Bruxelles", path, MediaFileOutcome.Deleted));
        File.Exists(path).Should().BeFalse("le fichier part avec la fiche : un scan ne le reprendra pas");
        Directory.GetFiles(_root).Should().BeEmpty("rien ne reste a l'ecart");
        using (var db = Db())
        {
            (await db.MediaItems.AnyAsync(m => m.Id == id)).Should().BeFalse();
            (await db.VirtualFolderItems.AnyAsync()).Should().BeFalse("l'appartenance aux dossiers part avec la fiche");
            var aired = await db.AsRun.SingleAsync();
            aired.Title.Should().Be("Bruxelles", "l'as-run n'est jamais supprime");
            aired.Author.Should().Be("A. Van Laeken");
            aired.Isrc.Should().Be("BEA011800001");
            var audit = await db.Audit.SingleAsync(a => a.Action == "media.delete");
            audit.User.Should().Be("prog");
            audit.Success.Should().BeTrue();
            audit.RemoteAddress.Should().Be("10.0.0.5");
            audit.Details.Should().Contain($"#{id}").And.Contain("Angèle — Bruxelles").And.Contain(path).And.Contain("fichier supprimé");
        }
        // Les releves gardent titre, artiste et droits de l'element supprime.
        var (_, lines) = await new ReportService(Db).QueryAsync(_stationId, T0.AddHours(-1), T0.AddHours(1));
        lines.Should().ContainSingle().Which.Should().Match<AsRunReportLineDto>(l => l.Title == "Bruxelles" && l.Artist == "Angèle" && l.Author == "A. Van Laeken" && l.Isrc == "BEA011800001" && l.DurationMs == 200_000);

        // Deja supprime : inconnu, rien a faire.
        var again = await Service().DeleteAsync(_stationId, Confirm(id), "prog");
        again.Ignored.Should().Be(1);
        again.Deleted.Should().BeEmpty();
    }

    [Fact]
    public async Task Shared_missing_outside_and_fileless_items_lose_their_record_only_and_a_duplicate_copy_takes_over()
    {
        string sharedPath = Path.Combine(_root, "Commun - Partage.mp3");
        long shared = Item("Commun", "Partagé", sharedPath);
        Item("Commun", "Partagé", sharedPath, station: _otherId, writeFile: false); // meme fichier lu par une autre station
        long missing = Item("Perdu", "Absent", Path.Combine(_root, "absent.mp3"), writeFile: false);
        string outsidePath = Path.Combine(_outside, "hors.mp3");
        long outside = Item("Hors", "Racine", outsidePath);
        long stream = Item("Radio", "Relais", "https://flux.example/live", kind: ItemKind.Stream, writeFile: false);
        long original = Item("Double", "Original");
        long copy = Item("Double", "Copie", Path.Combine(_root, "copie.mp3"));
        using (var db = Db()) { var c = await db.MediaItems.SingleAsync(m => m.Id == copy); c.DuplicateOfId = original; await db.SaveChangesAsync(); }

        var preview = await Service().DeleteAsync(_stationId, Ask(shared, missing, outside, stream, original), "prog");
        preview.ConfirmQuestion.Should().Be("Supprimer ces 5 éléments ?");
        preview.ConfirmDetail.Should().Contain("2 fichiers seront gardés");

        var done = await Service().DeleteAsync(_stationId, Confirm(shared, missing, outside, stream, original), "prog");
        done.Deleted.Select(d => (d.Id, d.File)).Should().BeEquivalentTo(new[]
        {
            (shared, MediaFileOutcome.KeptShared), (missing, MediaFileOutcome.AlreadyMissing), (outside, MediaFileOutcome.KeptOutside),
            (stream, MediaFileOutcome.NoFile), (original, MediaFileOutcome.Deleted),
        });
        File.Exists(sharedPath).Should().BeTrue("l'autre station lit toujours ce fichier");
        File.Exists(outsidePath).Should().BeTrue("le serveur n'efface rien hors de la mediatheque");
        File.Exists(Path.Combine(_root, "copie.mp3")).Should().BeTrue("la copie d'un doublon est une autre fiche, avec son propre fichier");
        done.Notes.Should().Contain(n => n.Contains("la station AUTRE")).And.Contain(n => n.Contains("hors des dossiers")).And.Contain(n => n.Contains($"#{copy}"));
        using var db2 = Db();
        (await db2.MediaItems.CountAsync(m => m.StationId == _otherId)).Should().Be(1, "la fiche de l'autre station reste");
        (await db2.MediaItems.SingleAsync(m => m.Id == copy)).DuplicateOfId.Should().BeNull("la copie prend le relais, comme apres un nouveau scan");
        (await db2.Audit.CountAsync(a => a.Action == "media.delete" && a.Success)).Should().Be(5);
    }

    [Fact]
    public async Task Items_on_air_loaded_or_pending_in_the_playlist_are_refused_with_the_reason()
    {
        long playing = Item("A", "Antenne"), loaded = Item("B", "Deck"), queued = Item("C", "Suite"), voice = Item("D", "Voix", kind: ItemKind.Voicetrack), played = Item("E", "Passé");
        long liveOnly = Item("F", "Mémoire");
        using (var db = Db())
        {
            db.PlaylistEntries.AddRange(
                new PlaylistEntryRow { Id = 1, StationId = _stationId, Sequence = 1, MediaItemId = played, Status = 3, Title = "Passé" },
                new PlaylistEntryRow { Id = 2, StationId = _stationId, Sequence = 2, MediaItemId = playing, Status = 2, Title = "Antenne" },
                new PlaylistEntryRow { Id = 3, StationId = _stationId, Sequence = 3, MediaItemId = loaded, Status = 1, Title = "Deck" },
                new PlaylistEntryRow { Id = 4, StationId = _stationId, Sequence = 4, MediaItemId = queued, Status = 0, Title = "Suite", OverlayMediaItemId = voice });
            await db.SaveChangesAsync();
        }
        // Playlist en memoire de ce processus, en avance sur la base (ecriture differee).
        var live = new List<PlaylistEntry> { new() { Id = 9, MediaItemId = liveOnly, Title = "Mémoire", Status = EntryStatus.Queued } };

        var result = await Service(() => live).DeleteAsync(_stationId, Confirm(playing, loaded, queued, voice, played, liveOnly), "prog");
        result.Deleted.Select(d => d.Id).Should().Equal(played);
        var reasons = result.Refused.ToDictionary(r => r.Id, r => r.Reason);
        reasons[playing].Should().StartWith("est à l'antenne");
        reasons[loaded].Should().StartWith("est chargé dans un deck");
        reasons[queued].Should().StartWith("est à venir dans la playlist d'antenne");
        reasons[voice].Should().StartWith("est une voix posée");
        reasons[liveOnly].Should().StartWith("est à venir dans la playlist d'antenne");
        File.Exists(Path.Combine(_root, "A - Antenne.mp3")).Should().BeTrue();
        using var db2 = Db();
        (await db2.MediaItems.CountAsync()).Should().Be(5);
        (await db2.Audit.CountAsync(a => a.Action == "media.delete" && !a.Success)).Should().Be(5, "chaque refus est trace");
    }

    [Fact]
    public async Task Clock_slots_campaigns_cartwall_and_actions_protect_their_items()
    {
        long jingle = Item("", "Top horaire", kind: ItemKind.Jingle, category: _jingle);
        long spot = Item("Garage Martin", "Spot automne", kind: ItemKind.Ad);
        long cart = Item("", "Applause", kind: ItemKind.Jingle, category: _jingle);
        long inserted = Item("", "Météo", kind: ItemKind.News);
        long free = Item("Libre", "Rien");
        using (var db = Db())
        {
            var clock = new Clock { StationId = _stationId, Code = "MATIN", Name = "Matin" };
            clock.Slots.Add(new ClockSlot { Position = 0, Kind = ClockSlotKind.Item, MediaItemId = jingle });
            db.Clocks.Add(clock);
            db.AdCampaigns.Add(new AdCampaign { StationId = _stationId, Name = "Automne", MediaItemId = spot, StartDate = new DateOnly(2026, 10, 1), EndDate = new DateOnly(2026, 10, 31) });
            var layout = CartwallLayout.Default();
            layout.Pages[0].Name = "HABILLAGE";
            layout.Pages[0].Set(new CartCell(2, "Applause", "#FF0000", Path.Combine(_root, " - Applause.mp3"), cart, 3000, new CuePointsDto(0, null, null, null, null, null, null, 0)));
            db.CartwallLayouts.Add(new CartwallLayoutRow { StationId = _stationId, Json = layout.ToJson() });
            db.Events.Add(new EventRow { StationId = _stationId, Name = "Météo 7h", ActionsXml = new ActionList(null, new PlayoutAction[] { new InsertMediaAction(inserted, null) }).ToXml() });
            await db.SaveChangesAsync();
        }

        var preview = await Service().DeleteAsync(_stationId, Ask(jingle, spot, cart, inserted, free), "prog");
        preview.Deletable.Should().Be(1);
        preview.ConfirmQuestion.Should().Be("Supprimer « Libre — Rien » ?");
        preview.ConfirmDetail.Should().Contain("4 éléments ne seront pas supprimés");
        var reasons = preview.Refused.ToDictionary(r => r.Id, r => r.Reason);
        reasons[jingle].Should().Be("est un élément fixe de l'horloge MATIN : changez ce créneau d'abord");
        reasons[spot].Should().StartWith("est le spot de la campagne « Automne »");
        reasons[cart].Should().Be("est sur le cartwall (page « HABILLAGE », touche 3) : videz ce cart d'abord");
        reasons[inserted].Should().Be("est inséré par l'événement « Météo 7h » : changez cette action d'abord");

        var done = await Service().DeleteAsync(_stationId, Confirm(jingle, spot, cart, inserted, free), "prog");
        done.Deleted.Select(d => d.Id).Should().Equal(free);
        using var db2 = Db();
        (await db2.AdCampaigns.CountAsync()).Should().Be(1, "jamais de campagne supprimee en silence par la cascade");
        (await db2.MediaItems.CountAsync()).Should().Be(4);
    }

    [SkippableFact]
    public async Task A_file_the_server_cannot_delete_keeps_the_item_whole()
    {
        Skip.IfNot(OperatingSystem.IsWindows(), "fichier verrouille : seul Windows refuse de renommer un fichier ouvert");
        long id = Item("Verrou", "Ouvert");
        string path = Path.Combine(_root, "Verrou - Ouvert.mp3");
        using (new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.None))
        {
            var result = await Service().DeleteAsync(_stationId, Confirm(id), "prog");
            result.Deleted.Should().BeEmpty();
            result.Refused.Should().ContainSingle().Which.Reason.Should().Contain("rien n'a été supprimé");
        }
        File.Exists(path).Should().BeTrue();
        using var db = Db();
        (await db.MediaItems.AnyAsync(m => m.Id == id)).Should().BeTrue("fiche et fichier vont ensemble : sinon le scan suivant recreerait la fiche");
    }

    [Fact]
    public async Task Future_hours_get_a_new_draw_or_lose_the_line_and_loaded_hours_never_change()
    {
        using (var db = Db())
        {
            for (int i = 0; i < 120; i++)
            {
                string path = Path.Combine(_root, $"t{i:D3}.mp3");
                File.WriteAllBytes(path, new byte[] { 1 });
                db.MediaItems.Add(new MediaItem
                {
                    StationId = _stationId,
                    CategoryId = _music,
                    Kind = ItemKind.Music,
                    FilePath = path,
                    FilePathHash = RadioDbContext.HashPath(path),
                    Title = $"Titre {i:D3}",
                    Artist = $"Artiste {i % 30:D2}",
                    DurationMs = 200_000,
                    AutoCueOutMs = 200_000,
                    AutoSegueMs = 196_000,
                    SearchText = "x",
                });
            }
            await db.SaveChangesAsync();
        }
        var scheduling = new SchedulingService(Db);
        await scheduling.CreateDefaultProgrammingAsync(_stationId);
        (await scheduling.GenerateAsync(_stationId, T0, T0.AddHours(4), new GenerationOptions(Seed: 3))).HoursGenerated.Should().Be(4);
        // L'heure en cours est chargee dans la playlist : elle ne change plus.
        using (var db = Db()) { var h = await db.LogHours.SingleAsync(x => x.HourStartUtc == T0); h.State = 1; await db.SaveChangesAsync(); }
        var before = await scheduling.GetHoursAsync(_stationId, T0, T0.AddHours(4), includeEntries: true);
        // Un titre tire dans l'heure chargee et dans une heure a venir, un autre ajoute a la main dans une heure a venir.
        var loadedIds = before[0].Entries.Where(e => e.Kind == ItemKind.Music).Select(e => e.MediaItemId!.Value).ToHashSet();
        long drawn = before.Skip(1).SelectMany(h => h.Entries).Where(e => e.Kind == ItemKind.Music && loadedIds.Contains(e.MediaItemId!.Value)).Select(e => e.MediaItemId!.Value).FirstOrDefault();
        if (drawn == 0) drawn = before[1].Entries.First(e => e.Kind == ItemKind.Music).MediaItemId!.Value;
        long manual = before.SelectMany(h => h.Entries).Where(e => e.Kind == ItemKind.Music).Select(e => e.MediaItemId!.Value).Distinct().Except(new[] { drawn }).First();
        await scheduling.InsertEntryAsync(_stationId, T0.AddHours(3), 1, manual);
        var lines = before.Skip(1).SelectMany(h => h.Entries).Count(e => e.MediaItemId == drawn);
        lines.Should().BeGreaterThan(0);

        var now = T0.AddMinutes(20);
        var preview = await Service(now: now).DeleteAsync(_stationId, Ask(drawn), "prog");
        preview.FutureLines.Should().Be(lines);
        preview.ConfirmDetail.Should().Contain(lines == 1 ? "1 ligne des heures à venir" : $"{lines} lignes des heures à venir");

        var done = await Service(now: now).DeleteAsync(_stationId, Confirm(drawn, manual), "prog", from: "STUDIO-1");
        done.Deleted.Should().HaveCount(2);
        done.LinesReplaced.Should().BeGreaterThan(0, "une ligne tiree par un creneau de l'horloge est retiree au sort a nouveau");
        done.LinesRemoved.Should().BeGreaterThan(0, "une ligne ajoutee a la main n'a pas de tirage : elle est retiree");
        var after = await scheduling.GetHoursAsync(_stationId, T0, T0.AddHours(4), includeEntries: true);
        after.Skip(1).SelectMany(h => h.Entries).Should().NotContain(e => e.MediaItemId == drawn || e.MediaItemId == manual);
        after.Skip(1).SelectMany(h => h.Entries).Should().Contain(e => e.Note == "remplacé : élément supprimé de la médiathèque");
        after[0].Entries.Select(e => e.MediaItemId).Should().Equal(before[0].Entries.Select(e => e.MediaItemId), "une heure chargee ne change jamais");
        after.Skip(1).Where(h => before.Single(b => b.HourStartUtc == h.HourStartUtc).Entries.Any(e => e.MediaItemId == drawn))
            .Should().OnlyContain(h => h.EditedBy == "prog" && h.Version > 1, "audit de l'heure (ADR-0031)");
    }
}
