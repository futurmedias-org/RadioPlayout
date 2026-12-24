using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Core;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// « Régénérer la suite » d'une heure chargee (contrat 1.26, complement ADR-0011 du 2026-11-08), sur SQLite avec une vraie playlist :
/// l'element a l'antenne, le deja passe, les ajouts et retouches a la main, les voix et l'heure suivante ne bougent pas ; la suite est tiree a nouveau
/// a partir de l'instant ou l'antenne laissera la place, calee sur les reperes de l'horloge ; refus clairs, apercu sans ecriture.
/// Horloge par defaut : heure fixe :00, jingle, remplissage ; repere souple :20, jingle, remplissage ; repere souple :40, jingle, remplissage.
/// </summary>
public sealed class RegenerateLoadedHourTests : IDisposable
{
    private readonly TestDatabase _database = new();
    private readonly DbContextOptions<RadioDbContext> _options;
    private readonly int _stationId;
    private readonly int _musicCat;

    public RegenerateLoadedHourTests()
    {
        _options = _database.Options;
        using var db = Db();
        db.Database.EnsureCreated();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, jin);
        db.SaveChanges();
        _musicCat = mus.Id;
        for (int i = 0; i < 400; i++)
        {
            int sec = 180 + (i * 7) % 61;
            string path = $"/m/{i:D6}.flac";
            db.MediaItems.Add(new MediaItem
            {
                StationId = st.Id,
                CategoryId = mus.Id,
                Kind = ItemKind.Music,
                FilePath = path,
                FilePathHash = RadioDbContext.HashPath(path),
                Title = $"Titre {i:D4}",
                Artist = $"Artiste {i % 60:D3}",
                Album = $"Album {i / 12}",
                Energy = 1 + i % 10,
                DurationMs = sec * 1000,
                AutoCueOutMs = sec * 1000,
                AutoSegueMs = sec * 1000 - 4000,
                SearchText = "x",
            });
        }
        for (int j = 0; j < 3; j++)
        {
            string path = $"/j/{j}.wav";
            db.MediaItems.Add(new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = path, FilePathHash = RadioDbContext.HashPath(path), Title = $"Jingle {j}", Artist = "", DurationMs = 8000, SearchText = "j" });
        }
        db.SaveChanges();
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => new(_options);

    /// <summary>« Maintenant » fige pour le test (le chargeur le relit au moment de lire et de remplacer).</summary>
    private static Task<LoadedHourRegenerationDto> Regen(LogLoader loader, int station, PlaylistStore store, DateTime hour, DateTime now, bool confirmed, string? by = null, string? from = null,
        string? token = null, CancellationToken ct = default)
        => loader.RegenerateLoadedHourAsync(station, store, hour, () => now, confirmed, token, by, from, ct: ct);
    private SchedulingService Service() => new(Db);

    /// <summary>Deux heures generees (graine fixe) ; l'heure T0 chargee, puis l'heure suivante ; une playlist et son chargeur.</summary>
    private async Task<(SchedulingService Svc, PlaylistStore Store, LogLoader Loader, DurableWriter Writer)> OnAirAsync()
    {
        var svc = Service();
        await svc.CreateDefaultProgrammingAsync(_stationId);
        await svc.GenerateAsync(_stationId, T0, T0.AddHours(2), new GenerationOptions(Seed: 1));
        var writer = new DurableWriter(Db);
        var store = new PlaylistStore(_stationId, Db, writer);
        await store.LoadAsync();
        var loader = new LogLoader(Db, scheduling: svc);
        await loader.LoadDueHoursAsync(_stationId, store, T0, TimeSpan.FromMinutes(5));
        (await loader.LoadNextHourAsync(_stationId, store, T0.AddMinutes(10))).HourStartUtc.Should().Be(T0.AddHours(1));
        return (svc, store, loader, writer);
    }

    /// <summary>
    /// L'antenne a joue les <paramref name="played"/> premieres lignes de l'heure T0 et joue la suivante, partie a son heure prevue : rend l'instant
    /// « maintenant » (<paramref name="intoPlaying"/> apres son depart) et la ligne a l'antenne.
    /// </summary>
    private static (DateTime Now, PlaylistEntry Playing) Air(PlaylistStore store, int played, TimeSpan intoPlaying)
    {
        PlaylistEntry? playing = null;
        DateTime now = default;
        store.Playlist.Mutate(list =>
        {
            var hour = list.Where(e => e.LogHourUtc == T0).ToList();
            for (int i = 0; i < played; i++)
            {
                hour[i].Status = EntryStatus.Played;
                hour[i].StartedAtUtc = hour[i].ScheduledAtUtc;
                hour[i].EndedAtUtc = hour[i].ScheduledAtUtc + hour[i].AirLength;
            }
            playing = hour[played];
            playing.Status = EntryStatus.Playing;
            playing.StartedAtUtc = playing.ScheduledAtUtc;
            now = playing.ScheduledAtUtc!.Value + intoPlaying;
        });
        return (now, playing!);
    }

    private static PlaylistEntry Manual(string title, int seconds = 30) => new()
    {
        Title = title,
        Artist = "Animateur",
        FilePath = "/x/" + title + ".wav",
        DurationMs = seconds * 1000,
        Cues = new CuePointsDto(0, seconds * 1000, null, null, null, null, null, 0),
        Origin = EntryOrigin.Manual,
    };

    private static List<long> Ids(PlaylistStore store, Func<PlaylistEntry, bool> where) => store.Playlist.Snapshot().Where(where).Select(e => e.Id).ToList();

    [Fact]
    public async Task The_rest_of_the_hour_on_air_is_drawn_again_from_the_handover_and_nothing_else_moves()
    {
        var (svc, store, loader, writer) = await OnAirAsync();
        await using var _ = writer;
        var (now, playing) = Air(store, played: 4, intoPlaying: TimeSpan.FromSeconds(30));
        // Une annonce ajoutee a la main en fin d'heure, juste avant le top suivant : la suite s'arrete devant elle, elle garde sa place et son heure.
        int beforeNextHour = store.Playlist.With(l => l.FindIndex(e => e.LogHourUtc == T0.AddHours(1)));
        var manual = store.Playlist.Insert(beforeNextHour, Manual("Annonce concert"));
        var before = store.Playlist.Snapshot();
        var playedIds = before.Where(e => e.LogHourUtc == T0 && e.Status == EntryStatus.Played).Select(e => e.Id).ToList();
        var nextHour = before.Where(e => e.LogHourUtc == T0.AddHours(1)).Select(e => e.Id).ToList();
        var oldPending = before.Where(e => e.LogHourUtc == T0 && e.IsPending).Select(e => e.Id).ToList();
        int versionBefore = (await svc.GetHourAsync(_stationId, T0))!.Version;

        // Apercu : rien ne bouge, mais tout est dit.
        var preview = await Regen(loader, _stationId, store, T0, now, confirmed: false, "steven", "10.0.0.12");
        preview.Refusal.Should().BeNull();
        preview.Applied.Should().BeFalse();
        preview.Done.Should().Be(5, "quatre lignes jouees et celle a l'antenne");
        preview.Replaced.Select(l => l.PlaylistEntryId!.Value).Should().Equal(oldPending, "toutes les lignes a venir de l'heure, du log, non retouchees");
        preview.Kept.Should().ContainSingle(k => k.PlaylistEntryId == manual.Id && k.Reason == LoadedHourRegeneration.KeptManual);
        preview.FromUtc.Should().Be(playing.StartedAtUtc!.Value + playing.AirLength, "la suite part quand l'element a l'antenne laisse la place");
        preview.ClockName.Should().NotBeNullOrEmpty();
        preview.ConfirmQuestion.Should().Be("Régénérer la suite de l'heure 12:00 ?");
        preview.ConfirmDetail.Should().Contain("À partir de").And.Contain("Annonce concert").And.Contain("ajouté à la main").And.Contain("Les heures suivantes ne bougent pas");
        store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before.Select(e => e.Id), "l'apercu ne touche a rien");
        (await svc.GetHourAsync(_stationId, T0))!.Version.Should().Be(versionBefore);

        var res = await Regen(loader, _stationId, store, T0, now, confirmed: true, "steven", "10.0.0.12");
        res.Applied.Should().BeTrue(res.Refusal);
        res.Added.Should().NotBeEmpty();
        res.Replaced.Should().HaveCount(oldPending.Count);
        var after = store.Playlist.Snapshot();
        var onAir = after.Single(e => e.Id == playing.Id);
        onAir.Status.Should().Be(EntryStatus.Playing, "l'element a l'antenne n'est jamais touche");
        after.Where(e => e.Status == EntryStatus.Played).Select(e => e.Id).Should().Equal(playedIds, "le deja joue reste");
        after.Should().Contain(e => e.Id == manual.Id, "l'ajout a la main reste");
        after.Where(e => e.LogHourUtc == T0.AddHours(1)).Select(e => e.Id).Should().Equal(nextHour, "l'heure suivante n'est pas touchee");
        after.Select(e => e.Id).Should().NotIntersectWith(oldPending, "les lignes a venir de l'heure sont remplacees");
        var fresh = after.Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        fresh.Select(e => e.Id).Should().Equal(res.Added.Select(a => a.PlaylistEntryId!.Value).Where(id => fresh.Any(f => f.Id == id)));
        fresh.Should().OnlyContain(e => e.Origin == EntryOrigin.Log);
        // A sa place : apres l'element a l'antenne, la suite de l'heure, puis l'annonce ajoutee a la main, puis l'heure suivante.
        int iManual = after.ToList().FindIndex(e => e.Id == manual.Id);
        after.ToList().FindLastIndex(e => e.LogHourUtc == T0).Should().Be(iManual - 1, "la suite s'arrête juste devant l'annonce");
        after[iManual + 1].LogHourUtc.Should().Be(T0.AddHours(1));
        after.ToList().FindIndex(e => e.LogHourUtc == T0.AddHours(1)).Should().BeGreaterThan(after.ToList().FindLastIndex(e => e.LogHourUtc == T0));
        // Calee sur l'horloge : la premiere ligne tiree part a la reprise, les reperes souples de :20 et :40 sont la, l'heure tient ses 60 minutes.
        res.Added[0].StartUtc.Should().Be(res.FromUtc);
        fresh.Should().Contain(e => e.Timing == EntryTiming.Soft && e.FixedTimeUtc == T0.AddMinutes(20));
        fresh.Should().Contain(e => e.Timing == EntryTiming.Soft && e.FixedTimeUtc == T0.AddMinutes(40));
        // Les separations tiennent compte de ce qui est deja passe : aucun titre joue ou a l'antenne ne revient dans la suite.
        var aired = before.Where(e => e.LogHourUtc == T0 && (e.IsDone || e.Status == EntryStatus.Playing)).Select(e => e.MediaItemId).ToHashSet();
        fresh.Where(e => e.Kind == ItemKind.Music).Select(e => e.MediaItemId).Should().NotIntersectWith(aired);

        // Le log suit : passe garde, lignes remplacees retirees, suite chargee et reliee a la playlist, audit, duree.
        var hour = (await svc.GetHourAsync(_stationId, T0))!;
        hour.State.Should().Be(1);
        hour.Version.Should().Be(versionBefore + 1);
        hour.EditedBy.Should().Be("steven");
        hour.EditedFrom.Should().Be("10.0.0.12");
        hour.Entries.Select(e => e.Position).Should().Equal(Enumerable.Range(0, hour.Entries.Count));
        hour.Conflicts.Should().Contain(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Message.StartsWith("Suite de l'heure régénérée", StringComparison.Ordinal));
        hour.DeltaMs.Should().BeInRange(-30_000, 60_000, "la suite finit l'heure dans la fenetre du top");
        using (var db = Db())
        {
            var rows = await db.LogEntries.AsNoTracking().Where(r => r.LogHour!.StationId == _stationId && r.LogHour.HourStartUtc == T0 && r.LogHour.LogListId == 0).ToListAsync();
            rows.Where(r => r.PlaylistEntryId is { } p && playedIds.Contains(p)).Should().HaveCount(playedIds.Count, "les lignes jouees restent dans le log");
            rows.Should().Contain(r => r.PlaylistEntryId == playing.Id);
            rows.Should().NotContain(r => r.PlaylistEntryId != null && oldPending.Contains(r.PlaylistEntryId.Value));
            rows.Where(r => r.PlaylistEntryId is { } p && fresh.Any(f => f.Id == p)).Should().HaveCount(fresh.Count).And.OnlyContain(r => r.State == 1);
            (await db.LogEntries.AsNoTracking().CountAsync(r => r.LogHour!.HourStartUtc == T0.AddHours(1) && r.LogHour.LogListId == 0 && r.PlaylistEntryId != null))
                .Should().Be(nextHour.Count, "le log de l'heure suivante ne bouge pas");
        }

        // Une seconde fois : la suite d'avant est reconnue comme venant du log, elle se remplace a son tour.
        var again = await Regen(loader, _stationId, store, T0, now.AddSeconds(5), confirmed: true, "steven");
        again.Applied.Should().BeTrue(again.Refusal);
        again.Replaced.Select(r => r.PlaylistEntryId!.Value).Should().Equal(fresh.Select(e => e.Id));
    }

    [Fact]
    public async Task Lines_moved_retouched_or_tied_to_a_voice_stay_where_the_host_left_them()
    {
        var (_, store, loader, writer) = await OnAirAsync();
        await using var __ = writer;
        var (now, _) = Air(store, played: 2, intoPlaying: TimeSpan.FromSeconds(20));
        var hour = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending).ToList();
        hour.Count.Should().BeGreaterThan(12);
        // Deplacee : la neuvieme ligne a venir passe juste apres la deuxieme.
        var moved = hour[8];
        store.Playlist.Move(moved.Id, store.Playlist.With(l => l.FindIndex(e => e.Id == hour[1].Id)) + 1).Should().BeTrue();
        // Marqueurs retouches dans l'editeur de mix.
        var retouched = hour[5];
        store.Playlist.UpdateCues(retouched.Id, retouched.Cues with { SegueMs = (retouched.Cues.SegueMs ?? 200_000) - 2000 }).Should().BeTrue();
        // Voix posee pendant une ligne.
        var withVoice = hour[6];
        store.Playlist.SetOverlay(withVoice.Id, new VoiceOverlayDto(null, "/vt/a.wav", "Voix", 8000, 0, 8000, 5000)).Should().BeTrue();
        // Voice track pose a la main entre deux lignes : il est garde, ses deux voisines aussi.
        var vtBefore = hour[10];
        var vtAfter = hour[11];
        var vt = store.Playlist.Insert(store.Playlist.With(l => l.FindIndex(e => e.Id == vtAfter.Id)),
            new PlaylistEntry { Kind = ItemKind.Voicetrack, Title = "VT", Artist = "Voice track", FilePath = "/vt/b.wav", DurationMs = 12_000, Cues = new CuePointsDto(0, 12_000, null, null, null, null, null, 0), Origin = EntryOrigin.Manual });
        var order = Ids(store, e => e.IsPending && (e.Id == moved.Id || e.Id == retouched.Id || e.Id == withVoice.Id || e.Id == vtBefore.Id || e.Id == vt.Id || e.Id == vtAfter.Id));

        var preview = await Regen(loader, _stationId, store, T0, now, confirmed: false);
        preview.Refusal.Should().BeNull();
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == moved.Id && k.Reason == LoadedHourRegeneration.KeptMoved);
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == retouched.Id && k.Reason == LoadedHourRegeneration.KeptCues);
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == withVoice.Id && k.Reason == LoadedHourRegeneration.KeptVoice);
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == vtBefore.Id && k.Reason == LoadedHourRegeneration.KeptNextToVoice);
        preview.Kept.Should().Contain(k => k.PlaylistEntryId == vtAfter.Id && k.Reason == LoadedHourRegeneration.KeptNextToVoice);
        preview.Replaced.Should().NotContain(l => order.Contains(l.PlaylistEntryId!.Value));

        var res = await Regen(loader, _stationId, store, T0, now, confirmed: true);
        res.Applied.Should().BeTrue(res.Refusal);
        var after = store.Playlist.Snapshot();
        Ids(store, e => order.Contains(e.Id)).Should().Equal(order, "les lignes gardees restent, dans le meme ordre");
        after.Single(e => e.Id == retouched.Id).Cues.SegueMs.Should().Be((retouched.Cues.SegueMs ?? 200_000) - 2000);
        after.Single(e => e.Id == withVoice.Id).Overlay.Should().NotBeNull();
        // Le voice track reste entre ses deux voisines.
        var list = after.ToList();
        list.FindIndex(e => e.Id == vt.Id).Should().Be(list.FindIndex(e => e.Id == vtAfter.Id) - 1);
        list.FindIndex(e => e.Id == vtBefore.Id).Should().BeLessThan(list.FindIndex(e => e.Id == vt.Id));
    }

    [Fact]
    public async Task A_line_about_to_start_is_never_replaced_and_the_rest_resumes_after_it()
    {
        var (_, store, loader, writer) = await OnAirAsync();
        await using var __ = writer;
        var (_, playing) = Air(store, played: 3, intoPlaying: TimeSpan.Zero);
        // L'element a l'antenne laisse la place dans 8 s : la ligne suivante, deja prechargee, part.
        var now = playing.StartedAtUtc!.Value + playing.AirLength - TimeSpan.FromSeconds(8);
        var next = store.Playlist.Snapshot().First(e => e.IsPending);
        var res = await Regen(loader, _stationId, store, T0, now, confirmed: true);
        res.Applied.Should().BeTrue(res.Refusal);
        res.Kept.Should().ContainSingle(k => k.PlaylistEntryId == next.Id && k.Reason == LoadedHourRegeneration.KeptImminent);
        res.FromUtc.Should().Be(playing.StartedAtUtc!.Value + playing.AirLength + next.AirLength, "la suite part apres elle");
        store.Playlist.Snapshot().First(e => e.IsPending).Id.Should().Be(next.Id);
    }

    [Fact]
    public async Task Refusals_say_why_and_leave_everything_as_it_was()
    {
        var (svc, store, loader, writer) = await OnAirAsync();
        await using var __ = writer;
        var (now, _) = Air(store, played: 2, intoPlaying: TimeSpan.FromSeconds(10));
        var before = store.Playlist.Snapshot().Select(e => e.Id).ToList();

        (await Regen(loader, _stationId, store, T0.AddHours(5), now, true)).Refusal.Should().Contain("pas encore générée");
        await svc.GenerateAsync(_stationId, T0.AddHours(2), T0.AddHours(3), new GenerationOptions(Seed: 3));
        (await Regen(loader, _stationId, store, T0.AddHours(2), now, true)).Refusal.Should().Contain("pas chargée").And.Contain("Régénérer l'heure");
        (await Regen(loader, _stationId, store, T0, T0.AddHours(1).AddSeconds(1), true)).Refusal.Should().Contain("heure passée");
        (await Regen(new LogLoader(Db), _stationId, store, T0, now, true)).Refusal.Should().Contain("indisponible");

        // Grille videe : plus d'horloge pour cette heure, rien a tirer.
        var grid = await svc.GetGridAsync(_stationId);
        await svc.SetGridAsync(_stationId, grid.Select(g => g with { ClockId = 0 }).ToList());
        var noClock = await Regen(loader, _stationId, store, T0, now, true);
        noClock.Refusal.Should().Contain("pas d'horloge");
        noClock.Applied.Should().BeFalse();
        store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before, "un refus ne retire rien");
        await svc.SetGridAsync(_stationId, grid);

        // Une generation tient deja le verrou : refus net, rien ne bouge.
        await using (await GenerationLock.AcquireAsync(Db, _stationId, "génération de la nuit", TimeSpan.FromSeconds(1)))
        {
            var busy = () => Regen(loader, _stationId, store, T0, now, true);
            await busy.Should().ThrowAsync<GenerationBusyException>();
        }
        store.Playlist.Snapshot().Select(e => e.Id).Should().Equal(before);

        // Tout ce qui reste a venir est retouche : rien a regenerer.
        foreach (var e in store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0 && e.IsPending))
            store.Playlist.UpdateCues(e.Id, e.Cues with { CueInMs = e.Cues.CueInMs + 100 });
        var nothing = await Regen(loader, _stationId, store, T0, now, false);
        nothing.Refusal.Should().StartWith("rien à régénérer").And.Contain("gardé tel quel");
        nothing.Kept.Should().NotBeEmpty().And.OnlyContain(k => k.Reason == LoadedHourRegeneration.KeptCues);

        // Plus rien de l'heure a venir dans la playlist.
        store.Playlist.RemovePending(e => e.LogHourUtc == T0);
        (await Regen(loader, _stationId, store, T0, now, true)).Refusal.Should().Contain("plus aucune ligne").And.Contain("Charger une heure");
    }

    [Fact]
    public async Task An_upcoming_hour_already_loaded_is_drawn_again_from_its_top_and_the_hour_on_air_is_untouched()
    {
        var (_, store, loader, writer) = await OnAirAsync();
        await using var __ = writer;
        var (now, _) = Air(store, played: 6, intoPlaying: TimeSpan.FromSeconds(10));
        var current = Ids(store, e => e.LogHourUtc == T0);
        var res = await Regen(loader, _stationId, store, T0.AddHours(1), now, true);
        res.Applied.Should().BeTrue(res.Refusal);
        res.Done.Should().Be(0);
        Ids(store, e => e.LogHourUtc == T0).Should().Equal(current, "l'heure a l'antenne ne bouge pas");
        var next = store.Playlist.Snapshot().Where(e => e.LogHourUtc == T0.AddHours(1)).ToList();
        next.Select(e => e.Id).Should().Equal(res.Added.Select(a => a.PlaylistEntryId!.Value));
        next[0].Kind.Should().Be(ItemKind.Jingle, "l'heure repart de son top");
        res.Added[0].StartUtc.Should().Be(T0.AddHours(1));
    }

    [Fact]
    public async Task The_tail_respects_the_category_cap_counting_what_already_aired_in_the_hour()
    {
        var (svc, store, loader, writer) = await OnAirAsync();
        await using var __ = writer;
        var (now, _) = Air(store, played: 6, intoPlaying: TimeSpan.FromSeconds(10));
        int airedMusic = store.Playlist.Snapshot().Count(e => e.LogHourUtc == T0 && (e.IsDone || e.Status == EntryStatus.Playing) && e.Kind == ItemKind.Music);
        airedMusic.Should().BeGreaterThan(3);
        // Plafond deja atteint par ce qui est passe : chaque titre de la suite le depasse (il passe quand meme, au dernier palier, et c'est ecrit).
        await svc.SaveCategoryRuleAsync(new CategoryRuleDto(_musicCat, null, null, MaxPerHour: airedMusic));
        var res = await Regen(loader, _stationId, store, T0, now, true);
        res.Applied.Should().BeTrue(res.Refusal);
        int music = res.Added.Count(a => a.Kind == ItemKind.Music);
        music.Should().BeGreaterThan(0);
        res.Conflicts.Count(c => c.Kind == ScheduleConflictKind.RuleRelaxed && c.Message.Contains($"plafond de {airedMusic} par heure")).Should().Be(music,
            "le plafond de l'heure compte ce qui est deja passe, pas seulement la suite");
    }
}
