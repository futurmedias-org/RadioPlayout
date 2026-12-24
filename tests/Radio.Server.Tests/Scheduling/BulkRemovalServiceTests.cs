using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Xunit;
using static Radio.Server.Tests.Scheduling.SchedulingTestData;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Retrait groupe de lignes du log cote service (contrat 1.32, complement ADR-0011 du 2026-11-17), sur SQLite : plusieurs lignes de
/// plusieurs heures partent en une ecriture par heure (version +1, auteur), l'heure fixe d'une ligne retiree passe a la premiere ligne restante ;
/// chaque ligne protegee reste avec sa raison (heure chargee, ecran pub, deja passee, voix enregistree, inconnue) et les autres partent ; une heure
/// dont rien ne part n'est pas ecrite.
/// </summary>
public sealed class BulkRemovalServiceTests : IAsyncLifetime
{
    private GenerationStation _st = null!;
    private SchedulingService _svc = null!;
    private static readonly DateTime Before = T0.AddHours(-1);

    public async Task InitializeAsync()
    {
        _st = await GenerationStation.CreateAsync();
        _svc = new SchedulingService(_st.Db);
        await _svc.GenerateAsync(_st.StationId, T0, T0.AddHours(3), new GenerationOptions(Seed: 7));
    }

    public Task DisposeAsync()
    {
        _st.Dispose();
        return Task.CompletedTask;
    }

    private async Task<LogHourDto> Hour(DateTime h) => (await _svc.GetHourAsync(_st.StationId, h))!;

    [Fact]
    public async Task Lines_of_two_hours_leave_in_one_write_per_hour_and_a_fixed_time_moves_to_the_first_remaining_line()
    {
        var a = await Hour(T0);
        var b = await Hour(T0.AddHours(1));
        var c = await Hour(T0.AddHours(2));
        a.Entries.Count.Should().BeGreaterThan(8);
        var top = a.Entries[0];
        top.Timing.Should().NotBe(0, "la première ligne de l'heure porte le top");
        a.Entries[1].Timing.Should().Be(0);
        a.Entries[2].Timing.Should().Be(0);
        var ids = new List<long> { a.Entries[0].Id, a.Entries[1].Id };
        ids.AddRange(a.Entries.TakeLast(3).Select(e => e.Id));
        ids.AddRange(new[] { b.Entries[2].Id, b.Entries[3].Id });

        var done = await _svc.RemoveEntriesAsync(_st.StationId, ids, Before, "prog", "studio-1");

        done.Removed.Select(r => r.EntryId).Should().Equal(ids, "tout part, dans l'ordre de la demande");
        done.Kept.Should().BeEmpty();
        done.Hours.Select(h => h.HourStartUtc).Should().Equal(T0, T0.AddHours(1));
        done.Removed.Should().OnlyContain(r => r.Title.Length > 0 && r.HourStartUtc != null);
        var a2 = await Hour(T0);
        var b2 = await Hour(T0.AddHours(1));
        a2.Version.Should().Be(a.Version + 1, "une seule écriture pour l'heure, quel que soit le nombre de lignes");
        b2.Version.Should().Be(b.Version + 1);
        (a2.EditedBy, a2.EditedFrom).Should().Be(("prog", "studio-1"));
        a2.Entries.Should().HaveCount(a.Entries.Count - 5);
        b2.Entries.Should().HaveCount(b.Entries.Count - 2);
        a2.Entries.Select(e => e.Id).Should().NotIntersectWith(ids);
        a2.Entries[0].Id.Should().Be(a.Entries[2].Id);
        (a2.Entries[0].Timing, a2.Entries[0].FixedTimeUtc).Should().Be((top.Timing, top.FixedTimeUtc), "le top passe à la première ligne qui reste, par-dessus la ligne retirée avec lui");
        a2.Entries.Select(e => e.Position).Should().Equal(Enumerable.Range(0, a2.Entries.Count));
        (await Hour(T0.AddHours(2))).Version.Should().Be(c.Version, "les autres heures ne bougent pas");
    }

    [Fact]
    public async Task Protected_lines_stay_with_their_reason_and_the_others_leave()
    {
        var a = await Hour(T0);
        var b = await Hour(T0.AddHours(1));
        using (var db = _st.Db())
        {
            var rows = await db.LogEntries.Where(e => e.LogHour!.HourStartUtc == T0).OrderBy(e => e.Position).ToListAsync();
            rows[2].Kind = ItemKind.Voicetrack; rows[2].Title = "Voix de l'animateur"; // voix enregistree inseree
            rows[3].OverlayFilePath = "/vt/voix.wav"; rows[3].OverlayTitle = "Voix posée"; rows[3].OverlayDurationMs = 5000; rows[3].OverlayCueOutMs = 5000; // voix posee
            rows[4].VoiceSlotMs = 20_000; rows[4].MediaItemId = null; rows[4].Kind = ItemKind.Voicetrack; rows[4].Title = "Voix à enregistrer"; // emplacement vide : il part
            (await db.LogHours.SingleAsync(h => h.HourStartUtc == T0.AddHours(1) && h.LogListId == 0)).State = 1; // chargee
            await db.SaveChangesAsync();
        }
        a = await Hour(T0);
        var now = a.Entries[1].ScheduledAtUtc; // les deux premieres lignes sont passees ou commencees
        var ids = new List<long> { a.Entries[0].Id, a.Entries[1].Id, a.Entries[2].Id, a.Entries[3].Id, a.Entries[4].Id, a.Entries[5].Id, b.Entries[0].Id, 987_654_321 };

        var done = await _svc.RemoveEntriesAsync(_st.StationId, ids, now, "prog");

        done.Removed.Select(r => r.EntryId).Should().Equal(a.Entries[4].Id, a.Entries[5].Id);
        done.Kept.Select(k => (k.EntryId, k.Reason)).Should().Equal(
            (a.Entries[0].Id, LogBulkRemoval.KeptPast), (a.Entries[1].Id, LogBulkRemoval.KeptPast),
            (a.Entries[2].Id, LogBulkRemoval.KeptVoice), (a.Entries[3].Id, LogBulkRemoval.KeptVoice),
            (b.Entries[0].Id, LogBulkRemoval.KeptLoaded), (987_654_321L, LogBulkRemoval.KeptUnknown));
        done.Kept.Single(k => k.EntryId == b.Entries[0].Id).HourStartUtc.Should().Be(T0.AddHours(1));
        done.Kept.Single(k => k.EntryId == 987_654_321).HourStartUtc.Should().BeNull();
        done.Hours.Should().ContainSingle().Which.HourStartUtc.Should().Be(T0);
        (await Hour(T0.AddHours(1))).Entries.Should().HaveCount(b.Entries.Count, "l'heure chargée n'est pas touchée");
        var a2 = await Hour(T0);
        a2.Entries.Should().HaveCount(a.Entries.Count - 2);
        a2.Entries.Select(e => e.Id).Should().Contain(new[] { a.Entries[0].Id, a.Entries[1].Id, a.Entries[2].Id, a.Entries[3].Id });
    }

    [Fact]
    public async Task A_line_of_an_integrated_screen_stays()
    {
        var a = await Hour(T0);
        using (var db = _st.Db())
        {
            var row = await db.LogEntries.SingleAsync(e => e.Id == a.Entries[3].Id);
            row.ScreenListId = 4242; row.ScreenName = "Écran test";
            await db.SaveChangesAsync();
        }
        var done = await _svc.RemoveEntriesAsync(_st.StationId, new[] { a.Entries[3].Id, a.Entries[6].Id }, Before);
        done.Kept.Should().ContainSingle().Which.Should().Be(new LogEntryRemovalLineDto(a.Entries[3].Id, T0, a.Entries[3].Artist, a.Entries[3].Title, LogBulkRemoval.KeptScreen));
        done.Removed.Select(r => r.EntryId).Should().Equal(a.Entries[6].Id);
    }

    [Fact]
    public async Task An_hour_where_nothing_can_leave_is_not_written()
    {
        var a = await Hour(T0);
        var now = a.Entries[3].ScheduledAtUtc;
        var done = await _svc.RemoveEntriesAsync(_st.StationId, new[] { a.Entries[0].Id, a.Entries[2].Id }, now, "prog");
        done.Removed.Should().BeEmpty();
        done.Hours.Should().BeEmpty();
        done.Kept.Should().OnlyContain(k => k.Reason == LogBulkRemoval.KeptPast).And.HaveCount(2);
        var a2 = await Hour(T0);
        (a2.Version, a2.EditedBy, a2.Entries.Count).Should().Be((a.Version, a.EditedBy, a.Entries.Count), "ni version, ni auteur, ni ligne");
    }


    [Fact]
    public async Task A_failure_on_the_second_hour_keeps_its_lines_with_the_reason_and_the_first_hour_stays_removed()
    {
        var a = await Hour(T0);
        var b = await Hour(T0.AddHours(1));
        var attempts = new List<(DateTime, int)>();
        _svc.BulkHourHook = (h, attempt, sorted) =>
        {
            if (!sorted) return Task.CompletedTask;
            attempts.Add((h, attempt));
            return h == T0.AddHours(1) ? throw new DbUpdateException("base verrouillée") : Task.CompletedTask;
        };
        var ids = new[] { a.Entries[3].Id, a.Entries[4].Id, b.Entries[3].Id };

        var done = await _svc.RemoveEntriesAsync(_st.StationId, ids, Before, "prog");

        done.Removed.Select(r => r.EntryId).Should().Equal(a.Entries[3].Id, a.Entries[4].Id);
        done.Kept.Should().ContainSingle().Which.Should().Be(new LogEntryRemovalLineDto(b.Entries[3].Id, T0.AddHours(1), b.Entries[3].Artist, b.Entries[3].Title, LogBulkRemoval.KeptServerError));
        done.Hours.Select(h => h.HourStartUtc).Should().Equal(T0);
        attempts.Should().Equal(new[] { (T0, 1), (T0.AddHours(1), 1), (T0.AddHours(1), 2) }, "l'heure en panne est rejouée une fois, pas plus");
        (await Hour(T0)).Entries.Should().HaveCount(a.Entries.Count - 2);
        var b2 = await Hour(T0.AddHours(1));
        (b2.Version, b2.Entries.Count).Should().Be((b.Version, b.Entries.Count), "rien n'est écrit dans l'heure en panne");
    }

    [Fact]
    public async Task A_failure_before_the_write_is_read_again_and_replayed_once()
    {
        var a = await Hour(T0);
        // Panne avant l'ecriture : relue et rejouee une fois. Un autre poste ecrit l'heure juste avant la prise (BeforeWriteForTests ; avec la prise
        // d'heure, plus personne ne l'ecrit pendant l'edition), puis le premier essai echoue : l'heure est relue et rejouee une fois.
        bool once = false;
        _svc.BeforeWriteForTests = async () =>
        {
            if (once) return;
            once = true;
            await new SchedulingService(_st.Db).MoveEntryAsync(_st.StationId, a.Entries[8].Id, 9, default, "julie");
        };
        _svc.BulkHourHook = (h, attempt, sorted) => attempt > 1 || !sorted ? Task.CompletedTask : throw new DbUpdateConcurrencyException("l'heure a changé");
        var done = await _svc.RemoveEntriesAsync(_st.StationId, new[] { a.Entries[3].Id, a.Entries[4].Id }, Before, "prog");
        done.Removed.Should().HaveCount(2);
        done.Kept.Should().BeEmpty();
        var a2 = await Hour(T0);
        a2.Version.Should().Be(a.Version + 2, "l'écriture de l'autre poste, puis le retrait rejoué");
        a2.Entries.Should().HaveCount(a.Entries.Count - 2);
        a2.EditedBy.Should().Be("prog");
    }

    [Fact]
    public async Task Another_post_removing_one_of_our_lines_meanwhile_is_not_counted_as_ours_and_the_other_line_is_replayed()
    {
        var a = await Hour(T0);
        long x = a.Entries[3].Id, y = a.Entries[5].Id;
        // Aucune panne simulee : un autre poste retire X entre la lecture de l'heure et son ecriture par ce retrait (juste avant la prise de l'heure,) ;
        //  l'edition, qui relit l'heure une fois prise, ne trouve plus X.
        bool once = false;
        _svc.BeforeWriteForTests = async () =>
        {
            if (once) return;
            once = true;
            await new SchedulingService(_st.Db).RemoveEntryAsync(_st.StationId, x, default, "julie");
        };
        var done = await _svc.RemoveEntriesAsync(_st.StationId, new[] { x, y }, Before, "prog");

        done.Removed.Select(r => r.EntryId).Should().Equal(new[] { y }, "seule Y est partie par ce retrait, rejoué après relecture");
        done.Kept.Should().ContainSingle().Which.Should().Match<LogEntryRemovalLineDto>(k => k.EntryId == x && k.Reason == LogBulkRemoval.KeptUnknown);
        var a2 = await Hour(T0);
        a2.Entries.Select(e => e.Id).Should().NotContain(new[] { x, y });
        (a2.Version, a2.EditedBy).Should().Be((a.Version + 2, "prog"));
    }

    [Fact]
    public async Task A_failure_before_the_lines_are_sorted_still_classifies_every_line()
    {
        var a = await Hour(T0);
        _svc.BulkHourHook = (h, attempt, sorted) => sorted ? Task.CompletedTask : throw new DbUpdateException("lecture du contexte impossible");
        var ids = new[] { a.Entries[3].Id, a.Entries[4].Id, 987_654_320L };
        var done = await _svc.RemoveEntriesAsync(_st.StationId, ids, Before, "prog");
        done.Removed.Should().BeEmpty();
        done.Kept.Select(k => (k.EntryId, k.Reason)).Should().Equal(
            (a.Entries[3].Id, LogBulkRemoval.KeptServerError), (a.Entries[4].Id, LogBulkRemoval.KeptServerError), (987_654_320L, LogBulkRemoval.KeptUnknown));
        (await Hour(T0)).Version.Should().Be(a.Version);
    }
    [Fact]
    public async Task An_empty_or_oversized_request_is_refused()
    {
        await ((Func<Task>)(() => _svc.RemoveEntriesAsync(_st.StationId, Array.Empty<long>(), Before))).Should().ThrowAsync<ArgumentException>();
        var many = Enumerable.Range(1, LogBulkRemoval.MaxLines + 1).Select(i => (long)i).ToList();
        await ((Func<Task>)(() => _svc.RemoveEntriesAsync(_st.StationId, many, Before))).Should().ThrowAsync<ArgumentException>().WithMessage("*au plus*");
    }

    [Fact]
    public async Task Removing_one_line_alone_keeps_carrying_its_fixed_time()
    {
        // Regle commune extraite de « Retirer » (RemoveLine) : le retrait d'une ligne seule n'a pas change.
        var a = await Hour(T0);
        var after = await _svc.RemoveEntryAsync(_st.StationId, a.Entries[0].Id);
        (after.Entries[0].Id, after.Entries[0].Timing).Should().Be((a.Entries[1].Id, a.Entries[0].Timing));
    }
}
