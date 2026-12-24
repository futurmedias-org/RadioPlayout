using System.Data.Common;
using FluentAssertions;
using Microsoft.EntityFrameworkCore;
using Microsoft.EntityFrameworkCore.Diagnostics;
using Radio.Contracts;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Xunit;

namespace Radio.Server.Tests.Scheduling;

/// <summary>
/// Suppression d'une sequence musicale (contrat 1.28, complement ADR-0025 du 2026-11-11) cote service : ce qui bloque (creneau
/// d'horloge, case de grille, exception de date) est nomme, pour toutes les sequences de la station en trois requetes ; le refus de la
/// suppression est la premiere de ces raisons (une seule regle) ; les heures deja generees ne changent pas et gardent le nom de la sequence.
/// </summary>
public sealed class SequenceDeletionTests : IAsyncLifetime
{
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private GenerationStation _st = null!;
    private int _music;

    public async Task InitializeAsync()
    {
        _st = await GenerationStation.CreateAsync();
        using var db = _st.Db();
        _music = await db.Categories.Where(c => c.StationId == _st.StationId && c.Kind == ItemKind.Music).Select(c => c.Id).FirstAsync();
    }

    public Task DisposeAsync() { _st.Dispose(); return Task.CompletedTask; }

    private SchedulingService Service() => new(_st.Db);

    private Task<MusicTemplateDto> SequenceAsync(SchedulingService svc, string code, int? stationId = null)
        => svc.SaveTemplateAsync(new MusicTemplateDto(0, stationId ?? _st.StationId, code, "Séquence " + code, null, new[] { new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(_music, null, null, null, null, null, null, null)) }));

    /// <summary>Horloge dont un creneau « Bloc de séquence » cite la sequence.</summary>
    private Task<ClockDto> ClockCitingAsync(SchedulingService svc, string code, int sequenceId)
        => svc.SaveClockAsync(new ClockDto(0, _st.StationId, code, "Horloge " + code, null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Template, "Bloc", 0, 0, null, sequenceId, None, null, null) }));

    [Fact]
    public async Task Each_use_is_named_and_the_refusal_is_the_first_of_the_reasons()
    {
        var svc = Service();
        var libre = await SequenceAsync(svc, "LIBRE");
        var horloge = await SequenceAsync(svc, "HORLOGE");
        var grille = await SequenceAsync(svc, "GRILLE");
        var exception = await SequenceAsync(svc, "EXCEPTION");
        var tout = await SequenceAsync(svc, "TOUT");
        libre.DeleteBlockers.Should().NotBeNull().And.BeEmpty("l'enregistrement rend déjà ce qui bloque : rien pour une séquence neuve");

        // Deux horloges citent HORLOGE (codes rendus tries), une cite TOUT.
        await ClockCitingAsync(svc, "SOIR", horloge.Id);
        await ClockCitingAsync(svc, "MATIN", horloge.Id);
        var special = await ClockCitingAsync(svc, "SPECIALE", tout.Id);
        // Grille : deux cases de la liste principale, une case d'une autre rotation, une case d'un ecran ; toutes comptent.
        var main = await svc.GetGridAsync(_st.StationId);
        int std = main[0].ClockId;
        var screen = (await svc.GetGridAsync(_st.StationId, null)).First(g => g.LogListId != 0);
        await svc.SetGridAsync(_st.StationId, new[]
        {
            new GridAssignmentDto(1, 8, std, GridRotation.Default, 0, grille.Id),
            new GridAssignmentDto(1, 9, std, GridRotation.Default, 0, grille.Id),
            new GridAssignmentDto(1, 8, std, "w1of2", 0, grille.Id),
            screen with { MusicTemplateId = grille.Id },
            new GridAssignmentDto(2, 10, std, GridRotation.Default, 0, tout.Id),
        });
        // Exceptions de date : une passee et une a venir comptent toutes les deux.
        await svc.AddExceptionAsync(_st.StationId, new GridExceptionDto(0, new DateOnly(2020, 1, 1), null, std, "Jour férié passé", 0, exception.Id));
        var future = await svc.AddExceptionAsync(_st.StationId, new GridExceptionDto(0, new DateOnly(2099, 12, 25), 9, std, "Émission spéciale", 0, exception.Id));
        var toutException = await svc.AddExceptionAsync(_st.StationId, new GridExceptionDto(0, new DateOnly(2099, 7, 14), null, std, null, 0, tout.Id));

        var blockers = await svc.TemplateDeleteBlockersAsync(_st.StationId);
        blockers.Keys.Should().BeEquivalentTo(new[] { horloge.Id, grille.Id, exception.Id, tout.Id });
        blockers[horloge.Id].Should().Equal("La séquence HORLOGE sert dans les horloges MATIN, SOIR : changez ces créneaux d'abord.");
        blockers[grille.Id].Should().Equal("La séquence GRILLE est affectée à 4 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.");
        blockers[exception.Id].Should().Equal("La séquence EXCEPTION sert dans 2 exception(s) de date : supprimez-les ou changez-les d'abord.");
        blockers[tout.Id].Should().HaveCount(3, "chaque usage est dit, dans l'ordre où la suppression le vérifie");
        blockers[tout.Id][0].Should().Contain("horloges SPECIALE");
        blockers[tout.Id][1].Should().Contain("1 case(s) de grille");
        blockers[tout.Id][2].Should().Contain("1 exception(s) de date");

        // La liste des sequences porte les memes raisons ; vide (jamais null) pour celle qui peut partir.
        var listed = await svc.GetTemplatesAsync(_st.StationId);
        listed.Should().OnlyContain(t => t.DeleteBlockers != null);
        listed.Single(t => t.Id == libre.Id).DeleteBlockers.Should().BeEmpty();
        foreach (var (id, reasons) in blockers) listed.Single(t => t.Id == id).DeleteBlockers.Should().Equal(reasons);

        // Une seule regle : le refus de la suppression est la premiere raison affichee, et rien n'est supprime.
        foreach (var (id, reasons) in blockers)
            (await FluentActions.Awaiting(() => svc.DeleteTemplateAsync(_st.StationId, id)).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Be(reasons[0]);
        (await svc.GetTemplatesAsync(_st.StationId)).Select(t => t.Code).Should().Contain(new[] { "LIBRE", "HORLOGE", "GRILLE", "EXCEPTION", "TOUT" });

        // TOUT se libere usage par usage : la raison suivante prend la tete, puis la sequence part.
        await svc.SaveClockAsync(special with { Slots = new[] { special.Slots[0] with { MusicTemplateId = null } } });
        (await svc.TemplateDeleteBlockersAsync(_st.StationId))[tout.Id].Should().HaveCount(2).And.OnlyContain(r => !r.Contains("horloges"));
        (await FluentActions.Awaiting(() => svc.DeleteTemplateAsync(_st.StationId, tout.Id)).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain("1 case(s) de grille");
        await svc.SetGridAsync(_st.StationId, new[] { new GridAssignmentDto(2, 10, std, GridRotation.Default, 0, null) });
        (await FluentActions.Awaiting(() => svc.DeleteTemplateAsync(_st.StationId, tout.Id)).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain("1 exception(s) de date");
        (await svc.DeleteExceptionAsync(_st.StationId, toutException.Id)).Should().BeTrue();
        (await svc.TemplateDeleteBlockersAsync(_st.StationId)).Should().NotContainKey(tout.Id);
        (await svc.DeleteTemplateAsync(_st.StationId, tout.Id)).Should().BeTrue();

        // Une exception retiree sur deux : EXCEPTION reste bloquee par celle du passe.
        (await svc.DeleteExceptionAsync(_st.StationId, future.Id)).Should().BeTrue();
        (await svc.TemplateDeleteBlockersAsync(_st.StationId))[exception.Id].Should().ContainSingle().Which.Should().Contain("1 exception(s) de date");

        (await svc.DeleteTemplateAsync(_st.StationId + 1000, libre.Id)).Should().BeFalse("une autre station ne voit pas la séquence");
        (await svc.DeleteTemplateAsync(_st.StationId, libre.Id)).Should().BeTrue();
        (await svc.DeleteTemplateAsync(_st.StationId, libre.Id)).Should().BeFalse("déjà supprimée");
        (await svc.GetTemplatesAsync(_st.StationId)).Select(t => t.Code).Should().BeEquivalentTo("HORLOGE", "GRILLE", "EXCEPTION");
    }

    [Fact]
    public async Task What_another_station_does_with_its_own_sequences_never_blocks_this_one()
    {
        var svc = Service();
        int other;
        using (var db = _st.Db())
        {
            var st = new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            other = st.Id;
        }
        var mine = await SequenceAsync(svc, "COMMUNE");
        var theirs = await SequenceAsync(svc, "COMMUNE", other);
        var theirClock = await svc.SaveClockAsync(new ClockDto(0, other, "STD", "Standard", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Template, "Bloc", 0, 0, null, theirs.Id, None, null, null) }));
        await svc.SetGridAsync(other, new[] { new GridAssignmentDto(1, 8, theirClock.Id, GridRotation.Default, 0, theirs.Id) });

        (await svc.TemplateDeleteBlockersAsync(_st.StationId)).Should().BeEmpty();
        (await svc.TemplateDeleteBlockersAsync(other))[theirs.Id].Should().HaveCount(2);
        (await svc.DeleteTemplateAsync(_st.StationId, theirs.Id)).Should().BeFalse("la séquence d'une autre station est inconnue ici");
        (await svc.DeleteTemplateAsync(_st.StationId, mine.Id)).Should().BeTrue();
        (await svc.GetTemplatesAsync(other)).Should().ContainSingle().Which.DeleteBlockers.Should().HaveCount(2);
    }

    [Fact]
    public async Task The_reasons_of_every_sequence_are_read_in_grouped_queries()
    {
        var svc = Service();
        var first = await SequenceAsync(svc, "S00");
        await ClockCitingAsync(svc, "CITE", first.Id);
        var counter = new CommandCounter();
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.Sqlite, _st.Database.ConnectionString);
        b.AddInterceptors(counter);
        var counted = new SchedulingService(() => new RadioDbContext(b.Options));

        (await counted.GetTemplatesAsync(_st.StationId)).Should().ContainSingle();
        int withOne = counter.Reads;
        withOne.Should().BeGreaterThan(0);

        var grid = await svc.GetGridAsync(_st.StationId);
        for (int i = 1; i <= 12; i++)
        {
            var seq = await SequenceAsync(svc, $"S{i:00}");
            await ClockCitingAsync(svc, $"C{i:00}", seq.Id);
            await svc.SetGridAsync(_st.StationId, new[] { grid[i] with { MusicTemplateId = seq.Id } });
            await svc.AddExceptionAsync(_st.StationId, new GridExceptionDto(0, new DateOnly(2099, 1, i), null, grid[0].ClockId, null, 0, seq.Id));
        }
        counter.Reads = 0;
        var all = await counted.GetTemplatesAsync(_st.StationId);
        all.Should().HaveCount(13);
        all.Where(t => t.Code != "S00").Should().OnlyContain(t => t.DeleteBlockers!.Count == 3);
        counter.Reads.Should().Be(withOne, "treize séquences se lisent avec autant de requêtes qu'une seule");

        counter.Reads = 0;
        (await counted.TemplateDeleteBlockersAsync(_st.StationId)).Should().HaveCount(13);
        counter.Reads.Should().Be(4, "les séquences, puis une requête par nature d'usage : horloges, cases de grille, exceptions de date");
    }

    [Fact]
    public async Task Hours_already_generated_keep_their_lines_and_the_name_of_the_deleted_sequence()
    {
        var svc = Service();
        // Horloge « structure » : un remplissage sans source, qui tire dans la sequence de la case de grille.
        var structure = await svc.SaveClockAsync(new ClockDto(0, _st.StationId, "STRUCT", "Structure", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Musique", 0, 0, null, null, None, null, null, 1) }));
        var journee = await svc.SaveTemplateAsync(new MusicTemplateDto(0, _st.StationId, "JOURNEE", "Journée", null, new[] { new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(_music, null, null, null, null, null, null, null), 1) }));
        var soiree = await svc.SaveTemplateAsync(new MusicTemplateDto(0, _st.StationId, "SOIREE", "Soirée", null, new[] { new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(_music, null, null, null, null, null, null, null), 1) }));
        List<GridAssignmentDto> Cells(int sequenceId) => Enumerable.Range(0, 7).SelectMany(d => Enumerable.Range(0, 24).Select(h => new GridAssignmentDto(d, h, structure.Id, GridRotation.Default, 0, sequenceId))).ToList();
        await svc.SetGridAsync(_st.StationId, Cells(journee.Id));

        var day = new DateTime(2026, 10, 5, 0, 0, 0, DateTimeKind.Utc);
        var report = await svc.GenerateAsync(_st.StationId, day, day.AddHours(2), new GenerationOptions(true, 1, 0));
        report.HoursGenerated.Should().Be(2);
        var before = await svc.GetHoursAsync(_st.StationId, day, day.AddHours(2), includeEntries: true);
        before.Should().HaveCount(2).And.OnlyContain(h => h.MusicTemplateName == "Journée" && h.Entries.Count > 0);

        // Tant que la grille la cite, elle ne part pas ; la grille passe a une autre sequence, elle part.
        (await FluentActions.Awaiting(() => svc.DeleteTemplateAsync(_st.StationId, journee.Id)).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain("168 case(s) de grille");
        await svc.SetGridAsync(_st.StationId, Cells(soiree.Id));
        (await svc.DeleteTemplateAsync(_st.StationId, journee.Id)).Should().BeTrue();

        var after = await svc.GetHoursAsync(_st.StationId, day, day.AddHours(2), includeEntries: true);
        after.Should().HaveCount(2);
        for (int i = 0; i < 2; i++)
        {
            after[i].MusicTemplateName.Should().Be("Journée", "l'heure garde le nom de la séquence qui l'a produite");
            (after[i].GeneratedAtUtc, after[i].Version, after[i].State, after[i].PlannedMs, after[i].ClockName).Should().Be((before[i].GeneratedAtUtc, before[i].Version, before[i].State, before[i].PlannedMs, before[i].ClockName));
            after[i].Entries.Select(e => (e.Id, e.Position, e.MediaItemId, e.Title, e.ScheduledAtUtc)).Should().Equal(before[i].Entries.Select(e => (e.Id, e.Position, e.MediaItemId, e.Title, e.ScheduledAtUtc)));
        }
        using (var db = _st.Db())
            (await db.LogHours.AsNoTracking().Where(h => h.StationId == _st.StationId && h.LogListId == 0 && h.HourStartUtc >= day && h.HourStartUtc < day.AddHours(2)).Select(h => h.MusicTemplateId).ToListAsync())
                .Should().Equal(new int?[] { journee.Id, journee.Id }, "la trace de la séquence reste telle quelle");

        // Une heure generee ensuite suit la grille du moment ; les deux premieres ne bougent toujours pas.
        var next = await svc.GenerateAsync(_st.StationId, day.AddHours(2), day.AddHours(3), new GenerationOptions(true, 1, 0));
        next.Conflicts.Where(c => c.Severity == ConflictSeverity.Error).Should().BeEmpty();
        (await svc.GetHourAsync(_st.StationId, day.AddHours(2)))!.MusicTemplateName.Should().Be("Soirée");
        (await svc.GetHourAsync(_st.StationId, day))!.MusicTemplateName.Should().Be("Journée");
    }

    // ------------------------------------------------------------------ relecture : references pendantes et demandes simultanees

    [Fact]
    public async Task A_clock_slot_citing_a_sequence_that_no_longer_exists_is_refused_and_nothing_is_written()
    {
        var svc = Service();
        var gone = await SequenceAsync(svc, "PARTIE");
        (await svc.DeleteTemplateAsync(_st.StationId, gone.Id)).Should().BeTrue();
        int other;
        using (var db = _st.Db())
        {
            var st = new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" };
            db.Stations.Add(st);
            await db.SaveChangesAsync();
            other = st.Id;
        }
        var foreign = await SequenceAsync(svc, "AILLEURS", other);
        int clocksBefore = (await svc.GetClocksAsync(_st.StationId)).Count;

        // Le cas du poste qui gardait l'horloge a l'ecran : un creneau « Bloc de séquence » puis un remplissage citent la sequence supprimee.
        foreach (var (kind, id) in new[] { (ClockSlotKind.Template, gone.Id), (ClockSlotKind.Fill, gone.Id), (ClockSlotKind.Template, foreign.Id) })
        {
            var save = () => svc.SaveClockAsync(new ClockDto(0, _st.StationId, "ORPHELINE", "Orpheline", null, null, new[]
            {
                new ClockSlotDto(0, 0, ClockSlotKind.Marker, "Top", 0, 1, null, null, None, null, null),
                new ClockSlotDto(0, 1, kind, "Bloc", 0, 0, null, id, None, null, null),
            }));
            (await save.Should().ThrowAsync<ArgumentException>()).Which.Message.Should().Be(SchedulingService.UnknownSequenceInSlot(2, id), $"{kind}, séquence n° {id}");
        }
        (await svc.GetClocksAsync(_st.StationId)).Should().HaveCount(clocksBefore, "rien n'est écrit");

        // Une horloge existante qu'on retouche pour lui faire citer la sequence supprimee : refusee, elle reste telle quelle.
        var std = (await svc.GetClocksAsync(_st.StationId)).First(c => c.Code == "STD");
        var touched = () => svc.SaveClockAsync(std with { Slots = std.Slots.Select(s => s.Kind == ClockSlotKind.Fill ? s with { Source = None, MusicTemplateId = gone.Id } : s).ToList() });
        await touched.Should().ThrowAsync<ArgumentException>().WithMessage("*n'existe pas (ou plus) dans cette station*");
        (await svc.GetClocksAsync(_st.StationId)).Single(c => c.Code == "STD").Should().BeEquivalentTo(std);
        // Une sequence qui existe passe toujours.
        var kept = await SequenceAsync(svc, "GARDEE");
        (await ClockCitingAsync(svc, "CITE", kept.Id)).Slots.Single().MusicTemplateId.Should().Be(kept.Id);
    }

    /// <summary>
    /// Une ecriture qui cite la sequence arrive pendant que la suppression verifie (autre poste) : elle attend la fin de la suppression, puis
    /// est refusee parce que la sequence n'existe plus. Entrelacement force : la suppression est retenue sur sa derniere verification.
    /// </summary>
    [Theory]
    [InlineData("grille")]
    [InlineData("exception")]
    [InlineData("horloge")]
    public async Task A_write_citing_the_sequence_during_its_deletion_waits_and_is_then_refused(string writer)
    {
        var plain = Service();
        var seq = await SequenceAsync(plain, "COURSE");
        var std = (await plain.GetGridAsync(_st.StationId))[0].ClockId;
        Task? write = null;
        var hook = new Interleave(c => c.Contains("GridExceptions") && c.Contains("COUNT(*)"), async () =>
        {
            write = Task.Run(() => Write(plain, writer, seq.Id, std));
            await Task.Delay(400);
            write.IsCompleted.Should().BeFalse($"l'écriture ({writer}) attend la fin de la suppression qui tient la séquence");
        });
        (await Locked(hook).DeleteTemplateAsync(_st.StationId, seq.Id)).Should().BeTrue("rien ne la citait au moment de la vérification");
        hook.Fired.Should().BeTrue();
        var refused = await FluentActions.Awaiting(() => write!).Should().ThrowAsync<ArgumentException>();
        refused.Which.Message.Should().Contain(writer == "horloge" ? "n'existe pas (ou plus)" : $"Séquence musicale #{seq.Id} inconnue");
        await AssertNoDanglingReferenceAsync(seq.Id);
    }

    /// <summary>L'inverse : la suppression arrive pendant qu'une ecriture pose la sequence ; elle attend, puis voit la nouvelle reference et refuse.</summary>
    [Theory]
    [InlineData("grille", "GridAssignments", "case(s) de grille")]
    [InlineData("exception", "GridExceptions", "exception(s) de date")]
    [InlineData("horloge", "Clocks", "horloges CITE")]
    public async Task A_deletion_during_a_write_citing_the_sequence_waits_and_is_then_refused(string writer, string table, string reason)
    {
        var plain = Service();
        var seq = await SequenceAsync(plain, "COURSE");
        var std = (await plain.GetGridAsync(_st.StationId))[0].ClockId;
        Task<bool>? delete = null;
        var hook = new Interleave(c => (c.Contains("INSERT INTO") || c.Contains("UPDATE ")) && c.Contains($"\"{table}\""), async () =>
        {
            delete = Task.Run(() => plain.DeleteTemplateAsync(_st.StationId, seq.Id));
            await Task.Delay(400);
            delete.IsCompleted.Should().BeFalse($"la suppression attend la fin de l'écriture ({writer}) qui tient la séquence");
        });
        await Write(Locked(hook), writer, seq.Id, std);
        hook.Fired.Should().BeTrue();
        (await FluentActions.Awaiting(() => delete!).Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain(reason);
        (await plain.GetTemplatesAsync(_st.StationId)).Should().Contain(t => t.Id == seq.Id, "elle sert : elle reste");
    }

    [Fact]
    public async Task Writes_and_deletions_racing_freely_never_leave_a_reference_to_a_deleted_sequence()
    {
        var svc = Service();
        var std = (await svc.GetGridAsync(_st.StationId))[0].ClockId;
        int deleted = 0, placed = 0;
        for (int i = 0; i < 40; i++)
        {
            var seq = await SequenceAsync(svc, $"R{i:00}");
            var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var place = Task.Run(async () => { await gate.Task; await svc.SetGridAsync(_st.StationId, new[] { new GridAssignmentDto(2, 5, std, GridRotation.Default, 0, seq.Id) }); });
            var delete = Task.Run(async () => { await gate.Task; return await svc.DeleteTemplateAsync(_st.StationId, seq.Id); });
            gate.SetResult();
            // L'une des deux passe, l'autre est refusee avec sa phrase ; jamais les deux, jamais une erreur interne.
            var outcomes = await Task.WhenAll(Outcome(place), Outcome(delete));
            outcomes.Count(o => o == "ok").Should().Be(1, string.Join(" / ", outcomes));
            outcomes.Should().OnlyContain(o => o == "ok" || o.StartsWith(nameof(ArgumentException)) || o.StartsWith(nameof(InvalidOperationException)), string.Join(" / ", outcomes));
            if (outcomes[0] == "ok") placed++; else deleted++;
            await AssertNoDanglingReferenceAsync(seq.Id);
            await svc.SetGridAsync(_st.StationId, new[] { new GridAssignmentDto(2, 5, std, GridRotation.Default, 0, null) });
        }
        (deleted + placed).Should().Be(40);
    }

    [Fact]
    public async Task Two_deletions_of_the_same_sequence_at_once_give_one_deletion_and_one_already_gone()
    {
        var svc = Service();
        for (int i = 0; i < 30; i++)
        {
            var seq = await SequenceAsync(svc, $"D{i:00}");
            var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var a = Task.Run(async () => { await gate.Task; return await svc.DeleteTemplateAsync(_st.StationId, seq.Id); });
            var b = Task.Run(async () => { await gate.Task; return await svc.DeleteTemplateAsync(_st.StationId, seq.Id); });
            gate.SetResult();
            (await Task.WhenAll(a, b)).Should().BeEquivalentTo(new[] { true, false }, "la seconde la trouve partie, sans erreur");
        }
        (await svc.GetTemplatesAsync(_st.StationId)).Should().BeEmpty();
    }

    [Fact]
    public async Task Saving_a_sequence_deleted_meanwhile_is_refused_instead_of_bringing_it_back_under_another_number()
    {
        var svc = Service();
        var seq = await SequenceAsync(svc, "FANTOME");
        (await svc.DeleteTemplateAsync(_st.StationId, seq.Id)).Should().BeTrue();
        var save = () => svc.SaveTemplateAsync(seq with { Name = "Revenue" });
        (await save.Should().ThrowAsync<InvalidOperationException>()).Which.Message.Should().Contain("FANTOME").And.Contain("n'existe plus").And.Contain("Dupliquer");
        (await svc.GetTemplatesAsync(_st.StationId)).Should().BeEmpty("rien n'est recréé");
        (await svc.SaveTemplateAsync(seq with { Id = 0 })).Code.Should().Be("FANTOME", "comme une nouvelle séquence, elle revient");
    }

    private static async Task<string> Outcome(Task task)
    {
        try { await task; return task is Task<bool> { Result: false } ? "false" : "ok"; }
        catch (Exception ex) { return ex.GetType().Name + " : " + ex.Message; }
    }

    private Task Write(SchedulingService svc, string writer, int sequenceId, int clockId) => writer switch
    {
        "grille" => svc.SetGridAsync(_st.StationId, new[] { new GridAssignmentDto(1, 2, clockId, GridRotation.Default, 0, sequenceId) }),
        "exception" => svc.AddExceptionAsync(_st.StationId, new GridExceptionDto(0, new DateOnly(2099, 12, 25), null, clockId, "Noël", 0, sequenceId)),
        _ => svc.SaveClockAsync(new ClockDto(0, _st.StationId, "CITE", "Cite la séquence", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Template, "Bloc", 0, 0, null, sequenceId, None, null, null) })),
    };

    private async Task AssertNoDanglingReferenceAsync(int sequenceId)
    {
        using var db = _st.Db();
        if (await db.MusicTemplates.AnyAsync(t => t.Id == sequenceId)) return;
        (await db.GridAssignments.CountAsync(g => g.MusicTemplateId == sequenceId)).Should().Be(0, "aucune case ne cite une séquence supprimée");
        (await db.GridExceptions.CountAsync(g => g.MusicTemplateId == sequenceId)).Should().Be(0, "aucune exception ne cite une séquence supprimée");
        (await db.ClockSlots.CountAsync(s => s.MusicTemplateId == sequenceId)).Should().Be(0, "aucun créneau ne cite une séquence supprimée");
    }

    /// <summary>Service dont les contextes passent par <paramref name="hook"/>.</summary>
    private SchedulingService Locked(Interleave hook)
    {
        var b = new DbContextOptionsBuilder<RadioDbContext>();
        RadioDbOptions.Configure(b, DbProvider.Sqlite, _st.Database.ConnectionString);
        b.AddInterceptors(hook);
        return new SchedulingService(() => new RadioDbContext(b.Options));
    }

    /// <summary>Retient une fois la commande qui repond a <c>when</c> le temps de <c>meanwhile</c> (entrelacement force de deux demandes).</summary>
    private sealed class Interleave : DbCommandInterceptor
    {
        private readonly Func<string, bool> _when;
        private Func<Task>? _meanwhile;
        public Interleave(Func<string, bool> when, Func<Task> meanwhile) { _when = when; _meanwhile = meanwhile; }
        public bool Fired { get; private set; }

        public override async ValueTask<InterceptionResult<DbDataReader>> ReaderExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result, CancellationToken cancellationToken = default)
        {
            await HoldAsync(command);
            return result;
        }

        public override async ValueTask<InterceptionResult<int>> NonQueryExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<int> result, CancellationToken cancellationToken = default)
        {
            await HoldAsync(command);
            return result;
        }

        private async Task HoldAsync(DbCommand command)
        {
            if (_meanwhile is not { } run || !_when(command.CommandText)) return;
            _meanwhile = null;
            Fired = true;
            await run();
        }
    }

    /// <summary>Compte les lectures (SELECT) envoyees a la base.</summary>
    private sealed class CommandCounter : DbCommandInterceptor
    {
        public int Reads;

        public override InterceptionResult<DbDataReader> ReaderExecuting(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result)
        {
            if (command.CommandText.TrimStart().StartsWith("SELECT", StringComparison.OrdinalIgnoreCase)) Interlocked.Increment(ref Reads);
            return result;
        }

        public override ValueTask<InterceptionResult<DbDataReader>> ReaderExecutingAsync(DbCommand command, CommandEventData eventData, InterceptionResult<DbDataReader> result, CancellationToken cancellationToken = default)
        {
            if (command.CommandText.TrimStart().StartsWith("SELECT", StringComparison.OrdinalIgnoreCase)) Interlocked.Increment(ref Reads);
            return ValueTask.FromResult(result);
        }
    }
}
