using System.Net;
using System.Net.Http.Headers;
using System.Net.Http.Json;
using System.Text.Json;
using FluentAssertions;
using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using Radio.Client.Core.Api;
using Radio.Contracts;
using Radio.Server.Api;
using Radio.Server.Api.Security;
using Radio.Server.Core.Scheduling;
using Radio.Server.Data;
using Radio.Server.Tests.Scheduling;
using Xunit;

namespace Radio.Server.Tests.Api;

/// <summary>
/// Suppression d'une sequence musicale par l'API (contrat 1.28) sur un vrai Kestrel : GET S/templates dit ce qui bloque chaque
/// sequence, DELETE S/templates/{id} rend la sequence supprimee (200), la raison lisible tant qu'elle sert (409, pour chaque nature d'usage),
/// 404 quand elle est inconnue ; memes droits que PUT S/templates ; chaque tentative est auditee ; les heures deja generees ne changent pas.
/// </summary>
public sealed class SequenceDeleteApiTests : IAsyncLifetime
{
    private const string S = "/api/stations/RADIO";
    private static readonly PickSourceDto None = new(null, null, null, null, null, null, null, null);
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-seqdel-api-" + Guid.NewGuid().ToString("N"));
    private GenerationStation _st = null!;
    private ApiServer _api = null!;
    private int _music;

    public async Task InitializeAsync()
    {
        _st = await GenerationStation.CreateAsync();
        using (var db = _st.Db())
        {
            _music = await db.Categories.Where(c => c.StationId == _st.StationId && c.Kind == ItemKind.Music).Select(c => c.Id).FirstAsync();
            db.Stations.Add(new Station { Code = "AUTRE", Name = "Autre radio", TimeZone = "Europe/Paris" });
            await db.SaveChangesAsync();
        }
        var users = new UserService(_st.Db);
        await users.UpsertAsync(new UserUpsertRequest("prog", "Programmateur", "motdepasse6", UserRole.Programmer, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("julie", "Julie", "motdepasse2", UserRole.Host, true, new[] { "RADIO" }));
        await users.UpsertAsync(new UserUpsertRequest("visiteur", "Visiteur", "motdepasse3", UserRole.Observer, true, null));
        // Droits par compte (ADR-0059) : la grille sans les horloges, puis les horloges seules.
        await users.UpsertAsync(new UserUpsertRequest("grille", "Grille seulement", "motdepasse7", UserRole.Observer, true, new[] { "RADIO" },
            Rules: new[] { new PermissionRuleDto(Perm.ProgrammationVoir, "RADIO"), new PermissionRuleDto(Perm.ProgrammationGrille, "RADIO"), new PermissionRuleDto(Perm.ProgrammationGenerer, "RADIO") }));
        await users.UpsertAsync(new UserUpsertRequest("horloger", "Horloges seulement", "motdepasse8", UserRole.Observer, true, new[] { "RADIO" },
            Rules: new[] { new PermissionRuleDto(Perm.ProgrammationVoir, "RADIO"), new PermissionRuleDto(Perm.ProgrammationHorloges, "RADIO") }));
        _api = await ApiServer.StartAsync(new ApiOptions("127.0.0.1", 0, "secret-de-test-suffisamment-long"), new ApiContext { Db = _st.Db, VoiceTrackRoot = Path.Combine(_dir, "vt"), ServerVersion = "test" });
    }

    public async Task DisposeAsync()
    {
        await _api.DisposeAsync();
        _st.Dispose();
        SqliteConnection.ClearAllPools();
        try { Directory.Delete(_dir, true); } catch (Exception) { }
    }

    private async Task<ApiClient> LoginAsync(string user, string password)
    {
        var client = new ApiClient(_api.BaseAddress);
        await client.LoginAsync(user, password, "test");
        return client;
    }

    private MusicTemplateDto Sequence(string code, string? name = null)
        => new(0, 0, code, name ?? "Séquence " + code, null, new[] { new MusicTemplateSlotDto(0, 0, "Musique", new PickSourceDto(_music, null, null, null, null, null, null, null)) });

    private static Task<List<MusicTemplateDto>> ListAsync(ApiClient api) => api.GetAsync<List<MusicTemplateDto>>($"{S}/templates");

    private async Task<List<bool>> AuditAsync()
    {
        using var db = _st.Db();
        return await db.Audit.AsNoTracking().Where(a => a.Action == "sequence.delete").OrderBy(a => a.Id).Select(a => a.Success).ToListAsync();
    }

    [Fact]
    public async Task An_unused_sequence_is_deleted_and_returned_then_unknown()
    {
        ContractVersion.Minor.Should().BeGreaterThanOrEqualTo(SequenceDeletion.FirstContractMinor);
        using var prog = await LoginAsync("prog", "motdepasse6");
        var saved = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("LIBRE", "Jamais posée"));
        saved.DeleteBlockers.Should().NotBeNull().And.BeEmpty("l'enregistrement dit déjà qu'elle peut partir");
        await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("AUTRE"));
        (await ListAsync(prog)).Should().HaveCount(2).And.OnlyContain(t => t.DeleteBlockers != null && t.DeleteBlockers.Count == 0);
        long before = (await prog.GetAsync<SyncVersionsDto>($"{S}/sync")).Versions[SyncDomains.Sequences];

        var deleted = await prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{saved.Id}");
        (deleted.Id, deleted.Code, deleted.Name).Should().Be((saved.Id, "LIBRE", "Jamais posée"));
        deleted.Slots.Should().ContainSingle("la séquence supprimée est rendue entière");
        (await ListAsync(prog)).Select(t => t.Code).Should().Equal("AUTRE");
        (await prog.GetAsync<SyncVersionsDto>($"{S}/sync")).Versions[SyncDomains.Sequences].Should().BeGreaterThan(before, "les autres postes relisent leurs séquences");

        // Inconnue : deja supprimee, jamais existe, ou d'une autre station ; 404 ecrit par le serveur, avec son corps d'erreur.
        var again = await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{saved.Id}"));
        again.Status.Should().Be(HttpStatusCode.NotFound);
        again.Error!.Error.Should().Be("séquence inconnue");
        (await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/987654"))).Status.Should().Be(HttpStatusCode.NotFound);
        int otherStation;
        using (var db = _st.Db()) otherStation = await db.Stations.Where(s => s.Code == "AUTRE").Select(s => s.Id).SingleAsync();
        var foreign = await new SchedulingService(_st.Db).SaveTemplateAsync(Sequence("AILLEURS") with { StationId = otherStation });
        (await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{foreign.Id}"))).Status.Should().Be(HttpStatusCode.NotFound, "la séquence d'une autre station n'est pas de celle-ci");
        (await new SchedulingService(_st.Db).GetTemplatesAsync(otherStation)).Should().ContainSingle("elle n'a pas bougé");

        (await AuditAsync()).Should().Equal(new[] { true }, "une suppression auditée ; une séquence inconnue n'a rien à auditer");
        using (var db = _st.Db())
        {
            var line = await db.Audit.AsNoTracking().SingleAsync(a => a.Action == "sequence.delete");
            (line.User, line.StationId).Should().Be(("prog", (int?)_st.StationId));
            line.Details.Should().Contain("LIBRE").And.Contain("Jamais posée");
        }
    }

    [Fact]
    public async Task A_sequence_still_in_use_is_refused_with_the_reason_for_each_kind_of_use()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var seq = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("JOUR"));
        var grid = await prog.GetAsync<List<GridAssignmentDto>>($"{S}/grid?list=0");
        int std = grid[0].ClockId;

        async Task<string> RefusedAsync()
        {
            var refused = await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}"));
            refused.Status.Should().Be(HttpStatusCode.Conflict);
            refused.Error!.Error.Should().Be("opération refusée");
            refused.Error.Detail.Should().NotBeNullOrWhiteSpace();
            // La raison du refus est celle que la liste affichait deja a cote du bouton grise.
            (await ListAsync(prog)).Single(t => t.Id == seq.Id).DeleteBlockers.Should().ContainSingle().Which.Should().Be(refused.Error.Detail);
            return refused.Error.Detail!;
        }

        // 1. Un creneau d'horloge la cite : les codes des horloges sont nommes.
        var clock = await prog.PutAsync<ClockDto>($"{S}/clocks", new ClockDto(0, 0, "MATIN", "Matinale", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Template, "Bloc", 0, 0, null, seq.Id, None, null, null) }));
        (await RefusedAsync()).Should().Be("La séquence JOUR sert dans les horloges MATIN : changez ces créneaux d'abord.");
        await prog.PutAsync<ClockDto>($"{S}/clocks", clock with { Slots = new[] { clock.Slots[0] with { MusicTemplateId = null } } });
        (await ListAsync(prog)).Single(t => t.Id == seq.Id).DeleteBlockers.Should().BeEmpty();

        // 2. Des cases de grille l'affectent : leur nombre est dit.
        await prog.PutAsync<bool>($"{S}/grid", new List<GridAssignmentDto> { new(1, 8, std, GridRotation.Default, 0, seq.Id), new(1, 9, std, GridRotation.Default, 0, seq.Id), new(3, 20, std, GridRotation.Default, 0, seq.Id) });
        (await RefusedAsync()).Should().Be("La séquence JOUR est affectée à 3 case(s) de grille : affectez-leur une autre séquence (ou aucune) d'abord.");
        await prog.PutAsync<bool>($"{S}/grid", new List<GridAssignmentDto> { new(1, 8, std), new(1, 9, std), new(3, 20, std) });

        // 3. Des exceptions de date l'affectent : leur nombre est dit.
        var exception = await prog.PostAsync<GridExceptionDto>($"{S}/grid/exceptions", new GridExceptionDto(0, new DateOnly(2099, 12, 25), null, std, "Jour férié", 0, seq.Id));
        (await RefusedAsync()).Should().Be("La séquence JOUR sert dans 1 exception(s) de date : supprimez-les ou changez-les d'abord.");
        (await ListAsync(prog)).Select(t => t.Code).Should().Contain("JOUR", "un refus ne supprime rien");
        (await prog.DeleteAsync<bool>($"{S}/grid/exceptions/{exception.Id}")).Should().BeTrue();

        // Plus rien ne la cite : elle part.
        (await prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}")).Code.Should().Be("JOUR");
        (await ListAsync(prog)).Should().BeEmpty();
        (await AuditAsync()).Should().Equal(false, false, false, true);
    }

    [Fact]
    public async Task Deleting_needs_the_same_right_as_saving_a_sequence()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var seq = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("JOUR"));
        var second = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("NUIT"));

        // Animateur, observateur, compte qui tient la grille sans les horloges : ils lisent les sequences, ni ne les enregistrent ni ne les suppriment.
        foreach (var (user, password) in new[] { ("julie", "motdepasse2"), ("visiteur", "motdepasse3"), ("grille", "motdepasse7") })
        {
            using var api = await LoginAsync(user, password);
            if (user != "julie") (await ListAsync(api)).Should().HaveCount(2, $"{user} voit la programmation");
            var save = await Assert.ThrowsAsync<ApiException>(() => api.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("INTERDITE")));
            var delete = await Assert.ThrowsAsync<ApiException>(() => api.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}"));
            (save.Status, delete.Status).Should().Be((HttpStatusCode.Forbidden, HttpStatusCode.Forbidden), user);
            delete.Error!.Permission.Should().Be(Perm.ProgrammationHorloges, $"{user} : le droit manquant est celui de l'enregistrement");
            delete.Error.Permission.Should().Be(save.Error!.Permission);
        }
        (await ListAsync(prog)).Should().HaveCount(2, "aucun refus de droit ne supprime");
        (await AuditAsync()).Should().BeEmpty("un refus de droit s'arrête avant la route");

        // Le droit programmation.horloges seul suffit, comme pour enregistrer.
        using var horloger = await LoginAsync("horloger", "motdepasse8");
        (await horloger.PutAsync<MusicTemplateDto>($"{S}/templates", second with { Name = "Nuit douce" })).Name.Should().Be("Nuit douce");
        (await horloger.DeleteAsync<MusicTemplateDto>($"{S}/templates/{second.Id}")).Code.Should().Be("NUIT");

        // Sans session : 401, rien n'est supprime.
        using var anonymous = new HttpClient { BaseAddress = _api.BaseAddress };
        anonymous.DefaultRequestHeaders.Add("X-Radio-Contract", ContractVersion.Full);
        (await anonymous.DeleteAsync($"{S}/templates/{seq.Id}")).StatusCode.Should().Be(HttpStatusCode.Unauthorized);
        (await ListAsync(prog)).Select(t => t.Code).Should().Equal("JOUR");
    }

    /// <summary>
    /// Relecture : un poste qui gardait a l'ecran une horloge citant la sequence l'enregistre apres la suppression. Refus 400 avec la phrase, rien
    /// n'est ecrit, et la generation ne sort jamais d'heure vide a cause d'elle. De meme, la sequence supprimee renvoyee telle quelle n'est pas recreee.
    /// </summary>
    [Fact]
    public async Task After_the_deletion_a_clock_or_a_save_still_citing_the_sequence_is_refused_with_a_readable_reason()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var seq = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("PARTIE"));
        (await prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}")).Code.Should().Be("PARTIE");
        int clocks = (await prog.GetAsync<List<ClockDto>>($"{S}/clocks")).Count;

        var refused = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<ClockDto>($"{S}/clocks", new ClockDto(0, 0, "ORPHELINE", "Orpheline", null, null, new[]
        {
            new ClockSlotDto(0, 0, ClockSlotKind.Template, "Bloc", 0, 0, null, seq.Id, None, null, null),
            new ClockSlotDto(0, 1, ClockSlotKind.Fill, "Suite", 0, 0, null, seq.Id, None, null, null),
        })));
        refused.Status.Should().Be(HttpStatusCode.BadRequest);
        refused.Error!.Detail.Should().Be(SchedulingService.UnknownSequenceInSlot(1, seq.Id));
        (await prog.GetAsync<List<ClockDto>>($"{S}/clocks")).Should().HaveCount(clocks, "rien n'est écrit");

        var resurrected = await Assert.ThrowsAsync<ApiException>(() => prog.PutAsync<MusicTemplateDto>($"{S}/templates", seq with { Name = "Revenue" }));
        resurrected.Status.Should().Be(HttpStatusCode.Conflict);
        resurrected.Error!.Detail.Should().Contain("n'existe plus").And.Contain("Dupliquer");
        (await ListAsync(prog)).Should().BeEmpty("la séquence supprimée ne revient pas sous un autre numéro");
    }

    /// <summary>Relecture : deux suppressions de la meme sequence en meme temps (double clic, deux postes) : 200 et 404, jamais 500.</summary>
    [Fact]
    public async Task Two_simultaneous_deletions_answer_200_and_404_never_an_internal_error()
    {
        using var one = await LoginAsync("prog", "motdepasse6");
        using var two = await LoginAsync("prog", "motdepasse6");
        var seen = new List<string>();
        for (int i = 0; i < 25; i++)
        {
            var seq = await one.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence($"D{i:00}"));
            async Task<string> Delete(ApiClient api)
            {
                try { await api.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}"); return "200"; }
                catch (ApiException ex) { return $"{(int)ex.Status} {ex.Error?.Detail}"; }
            }
            var gate = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
            var a = Task.Run(async () => { await gate.Task; return await Delete(one); });
            var b = Task.Run(async () => { await gate.Task; return await Delete(two); });
            gate.SetResult();
            var codes = await Task.WhenAll(a, b);
            codes.Count(c => c == "200").Should().Be(1, string.Join(" / ", codes));
            var other = codes.Single(c => c != "200");
            other.Should().StartWith("404 ", "la seconde la trouve partie");
            if (other.Contains("déjà")) other.Should().Be($"404 La séquence D{i:00} a déjà été supprimée.");
            seen.Add(other);
        }
        (await ListAsync(one)).Should().BeEmpty();
        using var db = _st.Db();
        var audit = await db.Audit.AsNoTracking().Where(a => a.Action == "sequence.delete").Select(a => new { a.Success, a.Details }).ToListAsync();
        audit.Count(a => !a.Details!.Contains("déjà supprimée")).Should().Be(25, "une suppression réelle par séquence");
        audit.Should().OnlyContain(a => a.Success, "le perdant d'un double clic n'est pas audité comme un échec");
        audit.Count(a => a.Details!.EndsWith(" : déjà supprimée par une autre demande")).Should().Be(seen.Count(s => s.Contains("déjà")));
    }

    [Fact]
    public async Task A_station_post_of_the_previous_contract_still_reads_and_saves_its_sequences()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        using var http = new HttpClient { BaseAddress = _api.BaseAddress };
        http.DefaultRequestHeaders.Authorization = new AuthenticationHeaderValue("Bearer", prog.Token);
        http.DefaultRequestHeaders.Add("X-Radio-Contract", "1.27");

        // Un poste 1.27 envoie une sequence sans deleteBlockers : elle s'enregistre comme avant.
        string body = JsonSerializer.Serialize(new { id = 0, stationId = 0, code = "ANCIEN", name = "Poste ancien", notes = (string?)null, slots = new[] { new { id = 0, position = 0, label = "Musique", source = new { categoryId = _music }, block = 1 } } });
        using var put = await http.PutAsync($"{S}/templates", new StringContent(body, System.Text.Encoding.UTF8, "application/json"));
        put.StatusCode.Should().Be(HttpStatusCode.OK, await put.Content.ReadAsStringAsync());

        // Il lit la liste : le champ nouveau s'ajoute, les anciens ne changent pas.
        using var list = JsonDocument.Parse(await http.GetStringAsync($"{S}/templates"));
        var one = list.RootElement.EnumerateArray().Single();
        (one.GetProperty("code").GetString(), one.GetProperty("name").GetString(), one.GetProperty("slots").GetArrayLength()).Should().Be(("ANCIEN", "Poste ancien", 1));
        one.GetProperty("deleteBlockers").GetArrayLength().Should().Be(0);

        // Un poste 1.28 qui renvoie la sequence telle qu'il l'a lue (deleteBlockers compris) : le champ est ignore a l'ecriture.
        var read = (await ListAsync(prog)).Single();
        var forged = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", read with { Name = "Renommée", DeleteBlockers = new[] { "raison inventée par le poste" } });
        forged.Name.Should().Be("Renommée");
        forged.DeleteBlockers.Should().BeEmpty("ce qui bloque se calcule sur le serveur, jamais d'après l'envoi");
        (await prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{read.Id}")).Code.Should().Be("ANCIEN");
    }

    [Fact]
    public async Task Hours_already_generated_are_untouched_by_the_deletion()
    {
        using var prog = await LoginAsync("prog", "motdepasse6");
        var structure = await prog.PutAsync<ClockDto>($"{S}/clocks", new ClockDto(0, 0, "STRUCT", "Structure", null, null, new[] { new ClockSlotDto(0, 0, ClockSlotKind.Fill, "Musique", 0, 0, null, null, None, null, null, 1) }));
        var seq = await prog.PutAsync<MusicTemplateDto>($"{S}/templates", Sequence("JOURNEE", "Journée"));
        var day = new DateTime(2026, 10, 5, 0, 0, 0, DateTimeKind.Utc); // lundi 02:00 a Paris
        var cells = new List<GridAssignmentDto> { new(1, 2, structure.Id, GridRotation.Default, 0, seq.Id), new(1, 3, structure.Id, GridRotation.Default, 0, seq.Id) };
        await prog.PutAsync<bool>($"{S}/grid", cells);
        var report = await prog.PostAsync<GenerationReportDto>($"{S}/log/generate", new GenerationRequestDto(day, day.AddHours(2), Overwrite: true, Seed: 1, LogListId: 0, AllLists: false));
        report.HoursGenerated.Should().Be(2);
        string route = $"{S}/log/hours?from={Uri.EscapeDataString(day.ToString("O"))}&to={Uri.EscapeDataString(day.AddHours(2).ToString("O"))}&entries=true&list=0";
        var before = await prog.GetAsync<List<LogHourDto>>(route);
        before.Should().HaveCount(2).And.OnlyContain(h => h.MusicTemplateName == "Journée" && h.Entries.Count > 0);

        (await Assert.ThrowsAsync<ApiException>(() => prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}"))).Status.Should().Be(HttpStatusCode.Conflict);
        await prog.PutAsync<bool>($"{S}/grid", cells.Select(c => c with { MusicTemplateId = null }).ToList());
        (await prog.DeleteAsync<MusicTemplateDto>($"{S}/templates/{seq.Id}")).Code.Should().Be("JOURNEE");

        var after = await prog.GetAsync<List<LogHourDto>>(route);
        after.Should().HaveCount(2);
        for (int i = 0; i < 2; i++)
        {
            (after[i].MusicTemplateName, after[i].Version, after[i].GeneratedAtUtc, after[i].State).Should().Be(("Journée", before[i].Version, before[i].GeneratedAtUtc, before[i].State));
            after[i].Entries.Select(e => (e.Id, e.Position, e.MediaItemId, e.Title)).Should().Equal(before[i].Entries.Select(e => (e.Id, e.Position, e.MediaItemId, e.Title)));
        }
    }
}
