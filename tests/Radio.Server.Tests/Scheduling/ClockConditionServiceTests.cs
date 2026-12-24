using System.Text.RegularExpressions;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Creneau d'horloge « Condition » (contrat 1.30, complement ADR-0011 du 2026-11-11) cote referentiel, sur SQLite : les cas
/// s'enregistrent et se relisent dans l'ordre, « Sinon » est ajoute s'il manque, chaque condition invalide est refusee sans rien ecrire, un appelant
/// de moins de 1.30 ne peut pas ecraser une horloge qui en contient une, et la table des cas existe sur une base d'avant.
/// </summary>
public sealed class ClockConditionServiceTests : IDisposable
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private const int WeekDays = 0b0111110;
    private const int Friday = 1 << (int)DayOfWeek.Friday;

    private readonly TestDatabase _database = new();
    private readonly int _stationId;
    private readonly int _music;
    private readonly long _jingle;

    public ClockConditionServiceTests()
    {
        using var db = Db();
        var st = new Station { Code = "RADIO", Name = "Ma radio", TimeZone = "Europe/Paris" };
        db.Stations.Add(st);
        db.SaveChanges();
        _stationId = st.Id;
        var mus = new Category { StationId = st.Id, Code = "MUS", Name = "Musique", Kind = ItemKind.Music };
        var jin = new Category { StationId = st.Id, Code = "JIN", Name = "Jingles", Kind = ItemKind.Jingle };
        db.Categories.AddRange(mus, jin);
        db.SaveChanges();
        _music = mus.Id;
        var jingle = new MediaItem { StationId = st.Id, CategoryId = jin.Id, Kind = ItemKind.Jingle, FilePath = "/j/0.wav", FilePathHash = RadioDbContext.HashPath("/j/0.wav"), Title = "Jingle matin", Artist = "", DurationMs = 8000, SearchText = "j" };
        db.MediaItems.Add(jingle);
        db.SaveChanges();
        _jingle = jingle.Id;
    }

    public void Dispose() => _database.Dispose();

    private RadioDbContext Db() => _database.Db();
    private SchedulingService Service() => new(Db);

    private PickSourceDto Music => new(_music, null, null, null, null, null, null, null);
    private ClockSlotBranchDto Morning => new(WeekDays, 6 * 60 + 30, 9 * 60 + 15, ClockSlotKind.Item, _jingle, null, "Matin");
    private ClockSlotBranchDto FridayNight => new(Friday, 23 * 60, 2 * 60, ClockSlotKind.Pick, null, Music);

    private static ClockSlotDto Marker(int position, int offsetMs = 0, int timing = 1) => new(0, position, ClockSlotKind.Marker, null, offsetMs, timing, null, null, None, null, null);
    private ClockSlotDto Fill(int position) => new(0, position, ClockSlotKind.Fill, "Musique", 0, 0, null, null, Music, null, null);
    private static ClockSlotDto Condition(int position, params ClockSlotBranchDto[] branches)
        => new(0, position, ClockSlotKind.Condition, "Selon l'heure", 30 * 60_000, 2, null, null, None, null, null, 1, null, null, branches);

    private ClockDto Clock(string code, params ClockSlotDto[] slots) => new(0, _stationId, code, "Horloge " + code, null, null, slots);

    private async Task<int> BranchRowsAsync()
    {
        using var db = Db();
        return await db.ClockSlotBranches.CountAsync();
    }

    [Fact]
    public async Task A_condition_slot_is_saved_and_read_back_with_its_cases_in_order_and_otherwise_added()
    {
        var svc = Service();
        // Envoye sans « Sinon », la fin du premier cas saisie 00:00, et des champs du creneau qui ne le concernent pas.
        var sent = Condition(1, Morning with { FromMinute = 22 * 60, ToMinute = 0 }, FridayNight) with { MediaItemId = 987_654, MusicTemplateId = 12, Source = Music, FillUntilMs = 60_000, MaxItems = 3, Block = 4, LogListId = 7, DurationMs = 5000 };
        var saved = await svc.SaveClockAsync(Clock("JOUR", Marker(0), sent, Fill(2)));

        var slot = saved.Slots[1];
        (slot.Kind, slot.Label, slot.OffsetMs, slot.Timing).Should().Be((ClockSlotKind.Condition, "Selon l'heure", 30 * 60_000, 2), "le créneau garde sa place, son heure et son libellé");
        (slot.MediaItemId, slot.MusicTemplateId, slot.FillUntilMs, slot.MaxItems, slot.Block, slot.LogListId, slot.DurationMs).Should().Be(((long?)null, (int?)null, (int?)null, (int?)null, 1, (int?)null, (int?)null));
        slot.Source.Should().Be(None, "le contenu est dans les cas, jamais sur le créneau");
        slot.Branches.Should().Equal(
            new ClockSlotBranchDto(WeekDays, 22 * 60, 1440, ClockSlotKind.Item, _jingle, null, "Matin"),
            new ClockSlotBranchDto(Friday, 23 * 60, 2 * 60, ClockSlotKind.Pick, null, Music),
            ClockConditions.Otherwise());
        saved.Slots[0].Branches.Should().BeNull("seul un créneau Condition porte des cas");
        saved.Slots[2].Branches.Should().BeNull();

        // Relu par la lecture des horloges (celle de l'API), sans Include a ecrire : memes cas, meme ordre.
        var read = (await svc.GetClocksAsync(_stationId)).Single();
        read.Slots.Select(s => s.Kind).Should().Equal(ClockSlotKind.Marker, ClockSlotKind.Condition, ClockSlotKind.Fill);
        read.Slots[1].Branches.Should().Equal(slot.Branches);
        read.Slots[1].Id.Should().Be(slot.Id);

        using var db = Db();
        var rows = await db.ClockSlotBranches.AsNoTracking().OrderBy(b => b.Position).ToListAsync();
        rows.Select(b => (b.ClockSlotId, b.Position, b.DaysMask, b.FromMinute, b.ToMinute, b.Kind)).Should().Equal(
            (slot.Id, 0, WeekDays, 22 * 60, 1440, ClockSlotKind.Item), (slot.Id, 1, Friday, 23 * 60, 2 * 60, ClockSlotKind.Pick), (slot.Id, 2, 127, 0, 1440, (ClockSlotKind?)null));
        rows.Select(b => (b.MediaItemId, b.Source.CategoryId)).Should().Equal((_jingle, (int?)null), ((long?)null, _music), ((long?)null, (int?)null));
        (await db.ClockSlots.AsNoTracking().SingleAsync(s => s.Id == slot.Id)).MediaItemId.Should().BeNull("un contrôle de référence ne doit rien trouver sur le créneau lui-même");
    }

    [Fact]
    public async Task A_slot_read_through_any_query_comes_with_its_cases()
    {
        var saved = await Service().SaveClockAsync(Clock("JOUR", Condition(0, Morning, FridayNight)));
        int slotId = saved.Slots[0].Id;
        using var db = Db();
        // Aucun Include des cas dans ces requetes : c'est le modele qui les charge (AutoInclude).
        (await db.ClockSlots.AsNoTracking().SingleAsync(s => s.Id == slotId)).Branches.Should().HaveCount(3);
        (await db.ClockSlots.SingleAsync(s => s.Id == slotId)).Branches.Select(b => b.Position).Should().BeEquivalentTo(new[] { 0, 1, 2 });
        (await db.Clocks.AsNoTracking().Include(c => c.Slots).SingleAsync()).Slots.Single().Branches.Should().HaveCount(3);
        (await db.Clocks.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == _stationId).ToDictionaryAsync(c => c.Id)).Values.Single().Slots.Single().Branches
            .OrderBy(b => b.Position).Select(b => b.Source.IsEmpty).Should().Equal(new[] { true, false, true }, "la source d'un cas sans source se lit vide, jamais null");
    }

    [Fact]
    public async Task Saving_again_replaces_the_cases_and_deleting_the_clock_leaves_no_row()
    {
        var svc = Service();
        var first = await svc.SaveClockAsync(Clock("JOUR", Marker(0), Condition(1, Morning, FridayNight), Fill(2)));
        (await BranchRowsAsync()).Should().Be(3);

        // Un cas retire, « Sinon » change de contenu : les anciennes lignes partent, aucune ne reste orpheline.
        var second = await svc.SaveClockAsync(first with { Slots = new[] { first.Slots[0], first.Slots[1] with { Branches = new[] { FridayNight, ClockConditions.Otherwise(ClockSlotKind.Item, _jingle) } }, first.Slots[2] } });
        second.Id.Should().Be(first.Id);
        second.Slots[1].Branches.Should().Equal(FridayNight, ClockConditions.Otherwise(ClockSlotKind.Item, _jingle));
        (await BranchRowsAsync()).Should().Be(2);

        // Le creneau change de nature : ses cas partent avec lui.
        var third = await svc.SaveClockAsync(second with { Slots = new[] { second.Slots[0], second.Slots[2] } });
        third.Slots.Should().HaveCount(2);
        (await BranchRowsAsync()).Should().Be(0);

        await svc.SaveClockAsync(third with { Slots = new[] { third.Slots[0], Condition(1, Morning), third.Slots[1] } });
        (await BranchRowsAsync()).Should().Be(2);
        (await svc.DeleteClockAsync(_stationId, first.Id)).Should().BeTrue();
        (await BranchRowsAsync()).Should().Be(0, "les cas suivent leur créneau, qui suit son horloge");
    }

    [Fact]
    public async Task Deleting_the_station_removes_the_cases_of_its_clocks()
    {
        await Service().SaveClockAsync(Clock("JOUR", Condition(0, Morning, FridayNight)));
        (await BranchRowsAsync()).Should().Be(3);
        await new StationAdminService(Db).DeleteAsync("RADIO");
        (await BranchRowsAsync()).Should().Be(0);
        using var db = Db();
        (await db.ClockSlots.CountAsync()).Should().Be(0);
    }

    public static IEnumerable<object[]> InvalidCases()
    {
        ClockSlotBranchDto Ok() => new(WeekDays, 60, 120, null, null, null);
        yield return new object[] { "sans cas", Array.Empty<ClockSlotBranchDto>(), "aucun cas" };
        yield return new object[] { "aucun jour", new[] { Ok() with { DaysMask = 0 } }, "cas 1 : cochez au moins un jour" };
        yield return new object[] { "jours hors bornes", new[] { Ok() with { DaysMask = 128 } }, "cas 1 : jours invalides" };
        yield return new object[] { "fin egale au debut", new[] { Ok(), Ok() with { FromMinute = 300, ToMinute = 300 } }, "cas 2 : la fin doit différer du début" };
        yield return new object[] { "debut negatif", new[] { Ok() with { FromMinute = -1 } }, "cas 1 : les heures vont de 00:00 à minuit" };
        yield return new object[] { "debut a minuit du soir", new[] { Ok() with { FromMinute = 1440 } }, "cas 1 : les heures vont de 00:00 à minuit" };
        yield return new object[] { "fin apres minuit", new[] { Ok() with { ToMinute = 1441 } }, "cas 1 : les heures vont de 00:00 à minuit" };
        yield return new object[] { "toujours vrai ailleurs qu'en dernier", new[] { ClockConditions.Otherwise(), Ok() }, "cas 1 : un cas valable tous les jours, toute la journée" };
        yield return new object[] { "element fixe sans element", new[] { Ok() with { Kind = ClockSlotKind.Item } }, "cas 1 : choisissez un élément" };
        yield return new object[] { "titre tire sans source", new[] { Ok() with { Kind = ClockSlotKind.Pick, Source = None } }, "cas 1 : choisissez une catégorie" };
        yield return new object[] { "contenu d'une autre nature", new[] { Ok() with { Kind = ClockSlotKind.Fill } }, "cas 1 : contenu non pris en charge" };
        yield return new object[] { "sinon sans element", new[] { Ok(), ClockConditions.Otherwise(ClockSlotKind.Item) }, "cas « Sinon » : choisissez un élément" };
        yield return new object[] { "trop de cas", Enumerable.Range(0, 12).Select(i => Ok() with { FromMinute = i * 60, ToMinute = i * 60 + 30 }).ToArray(), "12 cas au plus" };
    }

    [Theory]
    [MemberData(nameof(InvalidCases))]
    public async Task An_invalid_condition_is_refused_with_its_slot_and_case_and_nothing_is_written(string what, ClockSlotBranchDto[] branches, string reason)
    {
        var svc = Service();
        var act = () => svc.SaveClockAsync(Clock("JOUR", Marker(0), Condition(1, branches), Fill(2)));
        (await act.Should().ThrowAsync<ArgumentException>(what)).Which.Message.Should().StartWith("Créneau 2 (condition), ").And.Contain(reason);
        (await svc.GetClocksAsync(_stationId)).Should().BeEmpty("un refus n'enregistre rien");
        (await BranchRowsAsync()).Should().Be(0);

        // Sur une horloge qui existe : elle reste telle qu'elle etait.
        var existing = await svc.SaveClockAsync(Clock("JOUR", Marker(0), Condition(1, Morning), Fill(2)));
        var again = () => svc.SaveClockAsync(existing with { Name = "Renommée", Slots = new[] { existing.Slots[0], Condition(1, branches), existing.Slots[2] } });
        await again.Should().ThrowAsync<ArgumentException>(what);
        var kept = (await svc.GetClocksAsync(_stationId)).Single();
        kept.Name.Should().Be(existing.Name);
        kept.Slots[1].Branches.Should().Equal(existing.Slots[1].Branches);
    }

    [Fact]
    public async Task A_caller_below_1_30_can_neither_overwrite_nor_create_a_clock_with_a_condition()
    {
        var svc = Service();
        var withCondition = await svc.SaveClockAsync(Clock("JOUR", Marker(0), Condition(1, Morning, FridayNight), Fill(2)));
        var plain = await svc.SaveClockAsync(Clock("NUIT", Marker(0), Fill(1)));

        // Ce qu'un poste 1.29 renvoie apres une retouche : le creneau sans ses cas, ou change en une nature qu'il connait.
        var withoutCases = withCondition with { Name = "Retouchée", Slots = withCondition.Slots.Select(s => s with { Branches = null }).ToList() };
        var asPick = withCondition with { Name = "Retouchée", Slots = new[] { withCondition.Slots[0], withCondition.Slots[1] with { Kind = ClockSlotKind.Pick, Source = Music, Branches = null }, withCondition.Slots[2] } };
        var removed = withCondition with { Name = "Retouchée", Slots = new[] { withCondition.Slots[0], withCondition.Slots[2] } };
        var duplicate = withoutCases with { Id = 0, Code = "COPIE" };
        var byCode = removed with { Id = 0 }; // le meme code : la meme horloge
        foreach (var (attempt, why) in new[] { (withoutCases, "sans ses cas"), (asPick, "changé en titre tiré"), (removed, "créneau retiré"), (duplicate, "dupliquée"), (byCode, "retrouvée par son code") })
        {
            foreach (string contract in new[] { "1.29", "1.28", "1.0", "", "illisible" })
            {
                var act = () => svc.SaveClockAsync(attempt, default, contract);
                (await act.Should().ThrowAsync<InvalidOperationException>($"{why}, contrat « {contract} »")).Which.Message.Should().Be(ClockConditions.TooOldPoste);
            }
        }
        var clocks = await svc.GetClocksAsync(_stationId);
        clocks.Select(c => (c.Code, c.Name)).Should().Equal(("JOUR", withCondition.Name), ("NUIT", plain.Name));
        clocks[0].Slots[1].Branches.Should().Equal(withCondition.Slots[1].Branches, "rien n'a été écrit");
        (await BranchRowsAsync()).Should().Be(3);

        // Le meme poste enregistre toujours une horloge sans condition, et peut supprimer celle qui en a une.
        (await svc.SaveClockAsync(plain with { Name = "Nuit douce" }, default, "1.29")).Name.Should().Be("Nuit douce");
        (await svc.SaveClockAsync(Clock("SOIR", Marker(0), Fill(1)), default, "1.29")).Id.Should().BeGreaterThan(0);
        // Un poste a jour, et le serveur lui-meme (aucun contrat annonce), ecrivent la condition.
        (await svc.SaveClockAsync(withCondition with { Name = "À jour" }, default, "1.30")).Name.Should().Be("À jour");
        (await svc.SaveClockAsync(withCondition with { Name = "Serveur" })).Slots[1].Branches.Should().HaveCount(3);
        (await svc.DeleteClockAsync(_stationId, withCondition.Id)).Should().BeTrue();
    }

    [Fact]
    public async Task Changing_only_a_case_tells_the_posts_to_read_their_clocks_again()
    {
        var svc = Service();
        var saved = await svc.SaveClockAsync(Clock("JOUR", Condition(0, Morning)));
        async Task<long> VersionAsync() { using var db = Db(); return (await SyncVersionStore.ReadAsync(db, _stationId))[SyncDomains.Clocks]; }
        long before = await VersionAsync();
        await svc.SaveClockAsync(saved with { Slots = new[] { saved.Slots[0] with { Branches = new[] { Morning with { ToMinute = 10 * 60 } } } } });
        (await VersionAsync()).Should().BeGreaterThan(before);
    }

    [Fact]
    public async Task An_sqlite_database_from_before_1_30_gets_the_table_of_cases()
    {
        using (var db = Db())
        {
            // Une base SQLite d'avant : sans la table. EnsureCreated ne complete pas un schema existant : InitializeSchemaAsync le fait.
            await db.Database.ExecuteSqlRawAsync("DROP TABLE \"ClockSlotBranches\"");
            await db.InitializeSchemaAsync();
            await db.InitializeSchemaAsync(); // idempotent
        }
        var saved = await Service().SaveClockAsync(Clock("JOUR", Condition(0, Morning, FridayNight)));
        (await Service().GetClocksAsync(_stationId)).Single().Slots[0].Branches.Should().Equal(saved.Slots[0].Branches).And.HaveCount(3);
        (await Service().DeleteClockAsync(_stationId, saved.Id)).Should().BeTrue();
        (await BranchRowsAsync()).Should().Be(0, "la clé étrangère en cascade est là aussi");
    }

    [Fact]
    public void The_sqlite_statements_create_what_a_new_database_gets()
    {
        static string Flat(string sql) => Regex.Replace(sql, @"\s+", " ").Replace("( ", "(").Replace(" )", ")").Trim().TrimEnd(';');
        using var db = Db();
        var created = Regex.Split(db.Database.GenerateCreateScript(), @";\s*\r?\n").Select(Flat).Where(s => s.Contains("\"ClockSlotBranches\"", StringComparison.Ordinal) && !s.Contains("CREATE TABLE \"ClockSlots\"", StringComparison.Ordinal)).ToList();
        created.Should().HaveCount(2, "la table et son index");
        RadioDbContext.SqliteCreateClockSlotBranches.Select(s => Flat(s.Replace(" IF NOT EXISTS", ""))).Should().Equal(created);
    }
}
