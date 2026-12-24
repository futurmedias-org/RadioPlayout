using System.Diagnostics;
using Microsoft.EntityFrameworkCore;
using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;
using Radio.Server.Data;

namespace Radio.Server.Core.Scheduling;

public sealed record GenerationOptions(
    /// <summary>
    /// Regenerer les heures deja planifiees (jamais celles deja chargees dans la playlist). Faux : seulement les heures manquantes, et les heures
    /// principales vides jamais retouchees quand la grille leur donne une horloge ou un modele.
    /// </summary>
    bool Overwrite = true,
    /// <summary>Graine du tirage (tests, reproduction d'un rapport). Null = aleatoire.</summary>
    int? Seed = null,
    /// <summary>Liste de log a generer (0 = principale).</summary>
    int LogListId = 0,
    /// <summary>Ne pas ecraser les heures modifiees a la main (elles sont comptees comme ignorees, avec une note).</summary>
    bool KeepManual = false,
    /// <summary>Audit (ADR-0031) : qui demande la generation et depuis quel poste (null = « génération »).</summary>
    string? RequestedBy = null,
    string? RequestedFrom = null,
    /// <summary>
    /// Toutes les listes de la station (complement ADR-0020 du 2026-09-30) : les ecrans d'abord, puis la liste principale, qui reserve
    /// leur place ; <see cref="LogListId"/> est alors ignore.
    /// </summary>
    bool AllLists = false,
    /// <summary>Attente maximale du verrou de generation (une seule generation a la fois par station) ; null = 15 s.</summary>
    TimeSpan? LockWait = null,
    /// <summary>
    /// Avancement (generation suivie, contrat 1.27) : appele sur le fil de la generation, a chaque etape et apres chaque heure tiree ; ne doit ni
    /// lever ni bloquer longtemps. Null : rien n'est rapporte.
    /// </summary>
    IProgress<GenerationStepReport>? Progress = null,
    /// <summary>Plage d'heures locales de la station appliquee a chaque jour (fin incluse, contrat 1.27) ; null = toute la journee.</summary>
    (int From, int To)? LocalHours = null);

/// <summary>
/// Avancement d'une generation (complement ADR-0011 du 2026-11-09) : etape, heures parcourues (tirees ou laissees telles quelles) sur heures a parcourir
/// (heures de la periode × listes), liste en cours (index a partir de 1), derniere heure tiree. Une liste ecrite (transaction validee) l'est pour de
/// bon : <paramref name="ListsWritten"/> en donne le nombre, dans l'ordre de la generation.
/// </summary>
public sealed record GenerationStepReport(GenerationStep Step, int HoursDone, int HoursTotal, string? ListName, int ListIndex, int ListCount, DateTime? HourUtc = null, int ListsWritten = 0);

/// <summary>
/// Heure simulee (<see cref="SchedulingService.SimulateAsync"/>) : horloge et sequence resolues, lignes (dont musique), duree d'antenne des
/// lignes, duree planifiee et ecart a l'heure, conflits du generateur.
/// </summary>
public sealed record SimulatedHour(DateTime HourStartUtc, string? Clock, string? Sequence, int Entries, int MusicEntries, int AirMs, int PlannedMs, int DeltaMs,
    IReadOnlyList<ScheduleConflictDto> Conflicts);

/// <summary>Deplacer cet ecran ferait couper une ligne par son heure fixe : rien n'est ecrit, l'appelant choisit (ScreenMoveTiming).</summary>
public sealed class ScreenMoveCutException : InvalidOperationException
{
    public ScreenMoveCutException(string message) : base(message) { }
}

/// <summary>Une generation est deja en cours pour la station (verrou de generation) : la demande est refusee, rien n'est ecrit.</summary>
public sealed class GenerationBusyException : InvalidOperationException
{
    public GenerationBusyException(string message) : base(message) { }
}

/// <summary>
/// Programmation musicale cote serveur : referentiel (horloges, modeles, grille, exceptions, regles), generation
/// des logs par heure avec rapport de conflits, editeur de log (remplacer, retirer, inserer, deplacer, regenerer).
/// Les heures deja chargees dans la playlist sont verrouillees : elles se modifient dans la playlist.
/// </summary>
public sealed partial class SchedulingService
{
    private readonly Func<RadioDbContext> _db;
    private readonly ILogger _log;

    public SchedulingService(Func<RadioDbContext> db, ILogger? log = null)
    {
        _db = db;
        _log = log ?? NullLogger.Instance;
    }

    // ------------------------------------------------------------------
    // Referentiel
    // ------------------------------------------------------------------

    /// <summary>
    /// Cree ou remplace une horloge et tous ses creneaux (les cas d'un creneau Condition compris). Une sequence citee par un creneau doit exister dans
    /// la station (relecture : un poste qui gardait a l'ecran une sequence supprimee depuis l'enregistrait, et l'heure generee sortait
    /// vide) ; les sequences citees sont verrouillees jusqu'a l'ecriture (<see cref="LockTemplatesAsync"/>), une suppression simultanee attend ou fait
    /// refuser l'enregistrement. <paramref name="callerContract"/> : le contrat annonce par le poste qui enregistre (en-tete X-Radio-Contract) ; null
    /// quand le serveur ecrit lui-meme (import, ligne de commande). Un appelant qui annonce moins de 1.30 ne connait pas les creneaux
    /// Condition (complement ADR-0011 du 2026-11-11) : il renverrait le creneau sans ses cas, ou l'horloge sans le creneau. Des que l'horloge en base
    /// ou l'horloge envoyee en contient un, tout l'enregistrement est refuse (InvalidOperationException, <see cref="ClockConditions.TooOldPoste"/>)
    /// avant toute ecriture. Il enregistre les autres horloges comme avant. Cette garde lit
    /// l'horloge en base dans la transaction de l'ecriture, sous le verrou de sa ligne (<see cref="StoredConditionAsync"/>).
    /// <para>Ordre des verrous (MariaDB, deuxieme relecture) : sequences citees, puis la ligne de l'horloge existante, pour
    /// <b>tout</b> appelant, avant toute lecture de l'horloge et avant le lot qui efface ses creneaux et met a jour sa ligne. Deux enregistrements de la
    /// meme horloge (deux postes) se suivent donc sur la ligne de l'horloge : le second attend, puis lit l'etat valide ; jamais
    /// d'interblocage. Avant, la garde prenait la ligne puis lisait les creneaux, a l'inverse du lot d'un poste (creneaux effaces puis ligne mise a
    /// jour) : MariaDB annulait l'un des deux et la strategie de reprise le rejouait. L'horloge est reperee par son numero avant la transaction
    /// (<see cref="ExistingClockIdAsync"/>) : la ligne est prise par sa cle, sans verrou d'intervalle, et aucune lecture ordinaire ne fige la
    /// transaction avant le verrou ; une horloge nouvelle n'a rien a verrouiller.</para>
    /// </summary>
    public async Task<ClockDto> SaveClockAsync(ClockDto dto, CancellationToken ct = default, string? callerContract = null)
    {
        int? existing = await ExistingClockIdAsync(dto, ct);
        return await WithSequencesLockedAsync(async db =>
    {
        // Le verrou d'abord, avant toute lecture (MariaDB : la lecture suivante voit ce qu'une suppression concurrente a valide).
        var known = await LockTemplatesAsync(db, dto.StationId, dto.Slots.Where(s => s.MusicTemplateId is not null).Select(s => s.MusicTemplateId!.Value), ct);
        // Puis la ligne de l'horloge, avant de la lire : un enregistrement simultane de la meme horloge attend celui-ci, ou celui-ci attend le sien et le voit.
        bool locked = existing is { } id && await LockClockRowAsync(db, dto.StationId, id, ct);
        bool oldPoste = callerContract is not null && !ClockConditions.Understands(callerContract);
        if (oldPoste && ClockConditions.HasCondition(dto.Slots)) throw new InvalidOperationException(ClockConditions.TooOldPoste);
        if (oldPoste && await StoredConditionAsync(db, dto, locked ? existing : null, ct) is not null)
            throw new InvalidOperationException(ClockConditions.TooOldPoste);
        var clock = dto.Id > 0
            ? await db.Clocks.Include(c => c.Slots).FirstOrDefaultAsync(c => c.Id == dto.Id && c.StationId == dto.StationId, ct)
            : await db.Clocks.Include(c => c.Slots).FirstOrDefaultAsync(c => c.StationId == dto.StationId && c.Code == dto.Code, ct);
        // Horloge apparue entre le reperage et la transaction (creee par son code au meme moment) : la garde la lit ici, chargee apres les verrous.
        if (oldPoste && !locked && clock?.Slots.Any(s => s.Kind == ClockSlotKind.Condition) == true)
            throw new InvalidOperationException(ClockConditions.TooOldPoste);
        if (clock is null) { clock = new Clock { StationId = dto.StationId }; db.Clocks.Add(clock); }
        SchedulingMapping.Apply(clock, dto);
        Validate(clock);
        if (clock.Slots.FirstOrDefault(s => s.MusicTemplateId is { } mt && !known.Contains(mt)) is { } orphan)
            throw new ArgumentException(UnknownSequenceInSlot(orphan.Position + 1, orphan.MusicTemplateId!.Value));
        await ValidateScreenSlotsAsync(db, clock, ct);
        await db.SaveChangesAsync(ct);
        return SchedulingMapping.ToDto(clock);
    }, ct);
    }

    /// <summary>
    /// Numero de l'horloge existante visee par <paramref name="dto"/> (son numero, sinon son code) sur MariaDB, lu hors de la transaction de l'ecriture
    /// (ou dans la transaction partagee de l'appelant) ; null sur SQLite, ou pour une horloge nouvelle. Sert seulement a prendre la ligne par sa cle.
    /// </summary>
    private async Task<int?> ExistingClockIdAsync(ClockDto dto, CancellationToken ct)
    {
        using var db = _db();
        if (!db.IsMySql) return null;
        if (dto.Id > 0) return dto.Id;
        return await db.Clocks.AsNoTracking().Where(c => c.StationId == dto.StationId && c.Code == dto.Code).Select(c => (int?)c.Id).FirstOrDefaultAsync(ct);
    }

    /// <summary>
    /// Horloges de la station, dans l'ordre des numeros ; MariaDB : leurs lignes sont prises FOR UPDATE par leur cle, dans cet ordre, jusqu'a la fin de
    /// la transaction. Pour les ecritures qui touchent les creneaux ou les lignes de plusieurs horloges
    /// (suppression d'une liste d'ecran, d'une station) : elles prennent les lignes avant les creneaux, comme <see cref="SaveClockAsync"/>. Les numeros
    /// sont lus d'abord, puis verrouilles par la cle primaire : une horloge creee pendant ce temps n'est pas couverte. Deux cas residuels (creation
    /// d'une horloge pendant la suppression d'une liste, plan de station contre suppression) peuvent encore s'interbloquer : MariaDB le detecte et
    /// EnableRetryOnFailure rejoue, sans ecrasement (ADR-0011, complement du 2026-11-12). SQLite : simple lecture, la transaction tient le verrou de
    /// la base des sa premiere ecriture.
    /// </summary>
    internal static async Task<List<int>> LockStationClocksAsync(RadioDbContext db, int stationId, CancellationToken ct)
    {
        var ids = await db.Clocks.Where(c => c.StationId == stationId).OrderBy(c => c.Id).Select(c => c.Id).ToListAsync(ct);
        if (!db.IsMySql || ids.Count == 0) return ids;
        string marks = string.Join(", ", ids.Select((_, i) => "{" + i + "}"));
        return await db.Database.SqlQueryRaw<int>("SELECT `Id` AS `Value` FROM `Clocks` WHERE `Id` IN (" + marks + ") ORDER BY `Id` FOR UPDATE", ids.Cast<object>().ToArray()).ToListAsync(ct);
    }

    /// <summary>
    /// Sequences de la station, MariaDB : prises FOR UPDATE par leur cle, dans l'ordre des numeros (celui de <see cref="LockTemplatesAsync"/>). Pour la
    /// suppression d'une station, qui les prend avant les horloges, comme toute ecriture d'horloge qui cite une sequence.
    /// </summary>
    internal static async Task LockStationTemplatesAsync(RadioDbContext db, int stationId, CancellationToken ct)
    {
        if (!db.IsMySql) return;
        var ids = await db.MusicTemplates.Where(t => t.StationId == stationId).Select(t => t.Id).ToListAsync(ct);
        await LockTemplatesAsync(db, stationId, ids, ct);
    }

    /// <summary>Verrou exclusif de la ligne de l'horloge (MariaDB, par sa cle) jusqu'a la fin de la transaction. Faux si elle n'existe plus.</summary>
    private static async Task<bool> LockClockRowAsync(RadioDbContext db, int stationId, int clockId, CancellationToken ct)
        => (await db.Database.SqlQueryRaw<int>("SELECT `Id` AS `Value` FROM `Clocks` WHERE `Id` = {0} AND `StationId` = {1} FOR UPDATE", clockId, stationId).ToListAsync(ct)).Count > 0;

    /// <summary>
    /// Code de l'horloge en base visee par <paramref name="dto"/> (par son numero, sinon par son code) si elle contient un creneau Condition, null sinon ;
    /// lu dans l'etat valide le plus recent, jusqu'a la fin de la transaction de l'ecriture. MariaDB : la ligne de l'horloge est deja prise
    /// (<paramref name="lockedId"/>, <see cref="LockClockRowAsync"/>) ; ses creneaux sont lus LOCK IN SHARE MODE (jamais l'instantane d'une transaction
    /// partagee) ; aucun autre enregistrement de l'horloge ne peut les changer sans cette ligne. Sans ligne prise (horloge
    /// nouvelle), rien en base. SQLite : une ecriture neutre sur la ligne prend le verrou d'ecriture de la base, les lectures suivantes sont a jour.
    /// </summary>
    private static async Task<string?> StoredConditionAsync(RadioDbContext db, ClockDto dto, int? lockedId, CancellationToken ct)
    {
        if (db.IsMySql)
        {
            if (lockedId is not { } locked) return null;
            long conditions = (await db.Database.SqlQueryRaw<long>(
                "SELECT COUNT(*) AS `Value` FROM `ClockSlots` WHERE `ClockId` = {0} AND `Kind` = {1} LOCK IN SHARE MODE", locked, (int)ClockSlotKind.Condition).ToListAsync(ct)).Single();
            if (conditions == 0) return null;
            return (await db.Database.SqlQueryRaw<string>("SELECT `Code` AS `Value` FROM `Clocks` WHERE `Id` = {0}", locked).ToListAsync(ct)).Single();
        }
        var target = dto.Id > 0 ? db.Clocks.Where(c => c.Id == dto.Id && c.StationId == dto.StationId) : db.Clocks.Where(c => c.StationId == dto.StationId && c.Code == dto.Code);
        await target.ExecuteUpdateAsync(u => u.SetProperty(c => c.Code, c => c.Code), ct);
        return await target.AsNoTracking().Where(c => db.ClockSlots.Any(s => s.ClockId == c.Id && s.Kind == ClockSlotKind.Condition)).Select(c => c.Code).FirstOrDefaultAsync(ct);
    }

    /// <summary>Refus d'un creneau d'horloge qui cite une sequence inconnue de la station (supprimee depuis, le plus souvent).</summary>
    public static string UnknownSequenceInSlot(int slot, int sequenceId)
        => $"Créneau {slot} : la séquence musicale n° {sequenceId} n'existe pas (ou plus) dans cette station, elle a peut-être été supprimée. Choisissez une autre séquence pour ce créneau.";

    public async Task<List<ClockDto>> GetClocksAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.Clocks.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == stationId).OrderBy(c => c.Code).ToListAsync(ct)).Select(SchedulingMapping.ToDto).ToList();
    }

    public async Task<bool> DeleteClockAsync(int stationId, int clockId, CancellationToken ct = default)
    {
        using var db = _db();
        var clock = await db.Clocks.FirstOrDefaultAsync(c => c.Id == clockId && c.StationId == stationId, ct);
        if (clock is null) return false;
        db.Clocks.Remove(clock);
        await db.SaveChangesAsync(ct);
        return true;
    }

    /// <summary>
    /// Cree (Id 0, ou code nouveau) ou remplace une sequence. Le numero d'une sequence qui n'existe plus est refuse (InvalidOperationException)
    /// au lieu de la recreer sous un autre numero : un poste qui l'avait encore a l'ecran apprend qu'elle a ete supprimee.
    /// </summary>
    public async Task<MusicTemplateDto> SaveTemplateAsync(MusicTemplateDto dto, CancellationToken ct = default)
    {
        using var db = _db();
        var t = dto.Id > 0
            ? await db.MusicTemplates.Include(x => x.Slots).FirstOrDefaultAsync(x => x.Id == dto.Id && x.StationId == dto.StationId, ct) ?? throw new InvalidOperationException(SequenceGone(dto))
            : await db.MusicTemplates.Include(x => x.Slots).FirstOrDefaultAsync(x => x.StationId == dto.StationId && x.Code == dto.Code, ct);
        if (t is null) { t = new MusicTemplate { StationId = dto.StationId }; db.MusicTemplates.Add(t); }
        SchedulingMapping.Apply(t, dto);
        if (t.Slots.Count == 0) throw new ArgumentException("Une séquence musicale doit avoir au moins un créneau.");
        if (t.Slots.Any(s => s.Source.IsEmpty)) throw new ArgumentException("Chaque créneau d'une séquence musicale doit avoir une source (catégorie ou dossier).");
        // Supprimee entre la lecture et l'ecriture : meme refus qu'au-dessus, jamais une erreur interne.
        try { await db.SaveChangesAsync(ct); }
        catch (DbUpdateConcurrencyException) { throw new InvalidOperationException(SequenceGone(dto)); }
        var blockers = await TemplateDeleteBlockersAsync(db, t.StationId, new[] { t }, ct);
        return WithBlockers(SchedulingMapping.ToDto(t), blockers);
    }

    private static string SequenceGone(MusicTemplateDto dto)
        => $"La séquence {dto.Code} (n° {dto.Id}) n'existe plus dans cette station : elle a été supprimée. Pour la garder, enregistrez-la comme une nouvelle séquence (Dupliquer).";

    /// <summary>Sequences de la station, chacune avec ce qui empeche aujourd'hui de la supprimer (contrat 1.28 : <see cref="MusicTemplateDto.DeleteBlockers"/>).</summary>
    public async Task<List<MusicTemplateDto>> GetTemplatesAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.MusicTemplates.AsNoTracking().Include(t => t.Slots).Where(t => t.StationId == stationId).OrderBy(t => t.Code).ToListAsync(ct);
        var blockers = await TemplateDeleteBlockersAsync(db, stationId, rows, ct);
        return rows.Select(t => WithBlockers(SchedulingMapping.ToDto(t), blockers)).ToList();
    }

    private static MusicTemplateDto WithBlockers(MusicTemplateDto dto, Dictionary<int, List<string>> blockers)
        => dto with { DeleteBlockers = blockers.TryGetValue(dto.Id, out var reasons) ? reasons : Array.Empty<string>() };

    /// <summary>
    /// Supprime une sequence musicale qui ne sert plus (complement ADR-0025 du 2026-11-01 ; route de l'API et poste :
    /// complement du 2026-11-11) : refusee (InvalidOperationException, avec ce qu'il faut changer d'abord) tant qu'un creneau
    /// d'horloge, une case de grille ou une exception de date la cite. La regle tient en un seul endroit
    /// (<see cref="TemplateDeleteBlockersAsync(int, CancellationToken)"/>) : le refus est la premiere des raisons affichees par le poste.
    /// Les heures deja generees gardent son nom (copie figee). Faux si elle est inconnue, ou deja supprimee par une demande simultanee.
    /// Verification et suppression se font sous le verrou de la sequence (<see cref="LockTemplatesAsync"/>) : une ecriture de grille, d'exception
    /// ou d'horloge qui la cite attend la fin de la suppression (et la refuse alors), ou la suppression attend la sienne (et voit la nouvelle
    /// reference). Deux suppressions de la meme sequence se suivent : la seconde la trouve partie.
    /// </summary>
    public Task<bool> DeleteTemplateAsync(int stationId, int templateId, CancellationToken ct = default) => WithSequencesLockedAsync(async db =>
    {
        if ((await LockTemplatesAsync(db, stationId, new[] { templateId }, ct)).Count == 0) return false;
        var t = await db.MusicTemplates.FirstOrDefaultAsync(x => x.Id == templateId && x.StationId == stationId, ct);
        if (t is null) return false;
        // Ce qui la cite, lu dans l'etat valide le plus recent : jamais dans l'instantane d'une transaction partagee qui a lu
        // avant le verrou. Memes phrases que la liste (SequenceDeletion.Blockers).
        var (clocks, cells, exceptions) = await CurrentUsesAsync(db, stationId, t.Id, ct);
        var reasons = SequenceDeletion.Blockers(t.Code, clocks, cells, exceptions);
        if (reasons.Count > 0) throw new InvalidOperationException(reasons[0]);
        db.MusicTemplates.Remove(t);
        try { await db.SaveChangesAsync(ct); }
        catch (DbUpdateConcurrencyException) { return false; } // partie entre-temps (base sans verrou de ligne) : deja supprimee
        return true;
    }, ct);

    /// <summary>
    /// Ce qui cite une sequence (codes des horloges, cases de grille, exceptions de date), dans l'etat valide le plus recent. MariaDB : lectures
    /// verrouillantes (LOCK IN SHARE MODE), qui ignorent l'instantane REPEATABLE READ d'une transaction deja commencee
    /// et voient ce qu'une autre transaction a valide avant que le verrou de la sequence ne soit pris. SQLite : la transaction
    /// tient deja le verrou d'ecriture, ses lectures sont a jour.
    /// </summary>
    private static async Task<(List<string> Clocks, int Cells, int Exceptions)> CurrentUsesAsync(RadioDbContext db, int stationId, int templateId, CancellationToken ct)
    {
        List<string> codes;
        long cells, exceptions;
        if (db.IsMySql)
        {
            codes = await db.Database.SqlQueryRaw<string>(
                "SELECT c.`Code` AS `Value` FROM `ClockSlots` s JOIN `Clocks` c ON c.`Id` = s.`ClockId` WHERE c.`StationId` = {0} AND s.`MusicTemplateId` = {1} LOCK IN SHARE MODE",
                stationId, templateId).ToListAsync(ct);
            cells = (await db.Database.SqlQueryRaw<long>(
                "SELECT COUNT(*) AS `Value` FROM `GridAssignments` WHERE `StationId` = {0} AND `MusicTemplateId` = {1} LOCK IN SHARE MODE", stationId, templateId).ToListAsync(ct)).Single();
            exceptions = (await db.Database.SqlQueryRaw<long>(
                "SELECT COUNT(*) AS `Value` FROM `GridExceptions` WHERE `StationId` = {0} AND `MusicTemplateId` = {1} LOCK IN SHARE MODE", stationId, templateId).ToListAsync(ct)).Single();
        }
        else
        {
            codes = await (from s in db.ClockSlots.AsNoTracking()
                           join c in db.Clocks.AsNoTracking() on s.ClockId equals c.Id
                           where c.StationId == stationId && s.MusicTemplateId == templateId
                           select c.Code).ToListAsync(ct);
            cells = await db.GridAssignments.AsNoTracking().CountAsync(g => g.StationId == stationId && g.MusicTemplateId == templateId, ct);
            exceptions = await db.GridExceptions.AsNoTracking().CountAsync(g => g.StationId == stationId && g.MusicTemplateId == templateId, ct);
        }
        return (codes.Distinct().Order(StringComparer.OrdinalIgnoreCase).ToList(), (int)cells, (int)exceptions);
    }

    /// <summary>
    /// Verrou des sequences citees ou supprimees, jusqu'a la fin de la transaction : une suppression et une
    /// ecriture qui cite la meme sequence se suivent, jamais en meme temps. Aucune cle etrangere n'est ajoutee : des references pendantes
    /// anciennes ne doivent pas faire echouer une migration. Rend les sequences citees qui existent dans la station, dans l'etat valide le plus
    /// recent :
    /// <list type="bullet">
    /// <item>MariaDB : SELECT … FOR UPDATE, verrou exclusif des lignes et lecture verrouillante, qui ignore l'instantane REPEATABLE READ d'une
    /// transaction deja commencee (elle a souvent lu avant) ;</item>
    /// <item>SQLite : une ecriture sur les lignes prend le verrou d'ecriture de la base (toutes les ecritures se suivent), puis une lecture.</item>
    /// </list>
    /// </summary>
    private static async Task<HashSet<int>> LockTemplatesAsync(RadioDbContext db, int stationId, IEnumerable<int> ids, CancellationToken ct)
    {
        var list = ids.Distinct().Order().ToList();
        if (list.Count == 0) return new HashSet<int>();
        if (db.IsMySql)
        {
            // Identifiants passes en parametres ({1}, {2}…), lignes prises dans l'ordre de la cle (pas d'interblocage entre deux ecritures).
            string marks = string.Join(", ", list.Select((_, i) => "{" + (i + 1) + "}"));
            var args = new object[] { stationId }.Concat(list.Cast<object>()).ToArray();
            // Seuls les reperes {n} entrent dans le texte : les valeurs restent des parametres.
            string sql = "SELECT `Id` AS `Value` FROM `MusicTemplates` WHERE `StationId` = {0} AND `Id` IN (" + marks + ") ORDER BY `Id` FOR UPDATE";
            return (await db.Database.SqlQueryRaw<int>(sql, args).ToListAsync(ct)).ToHashSet();
        }
        await db.MusicTemplates.Where(t => t.StationId == stationId && list.Contains(t.Id))
            .ExecuteUpdateAsync(u => u.SetProperty(t => t.UpdatedAtUtc, t => t.UpdatedAtUtc), ct);
        return (await db.MusicTemplates.AsNoTracking().Where(t => t.StationId == stationId && list.Contains(t.Id)).Select(t => t.Id).ToListAsync(ct)).ToHashSet();
    }

    /// <summary>
    /// Ecriture qui cite ou supprime des sequences, dans une transaction pour que leur verrou tienne jusqu'a l'ecriture : celle de l'appelant
    /// s'il en a une (plan de station, lot de l'agent : contextes partages), sinon une transaction propre, rejouee entiere par la strategie de
    /// reprise (MariaDB), le suivi d'EF vide a chaque essai.
    /// </summary>
    private async Task<T> WithSequencesLockedAsync<T>(Func<RadioDbContext, Task<T>> work, CancellationToken ct)
    {
        using var db = _db();
        if (db.Database.CurrentTransaction is not null) return await work(db);
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            db.ChangeTracker.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            var result = await work(db);
            await tx.CommitAsync(ct);
            return result;
        });
    }

    /// <summary>
    /// Pour chaque sequence de la station qui ne peut pas etre supprimee aujourd'hui, ce qui l'en empeche, dans l'ordre ou
    /// <see cref="DeleteTemplateAsync"/> le verifie (memes phrases) : horloges qui la citent dans un creneau (leurs codes), cases de grille et
    /// exceptions de date qui l'affectent (leur nombre, toutes listes et toutes rotations confondues, dates passees comprises). Une sequence
    /// absente du dictionnaire peut partir. Trois requetes, quel que soit le nombre de sequences.
    /// </summary>
    public async Task<Dictionary<int, List<string>>> TemplateDeleteBlockersAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.MusicTemplates.AsNoTracking().Where(t => t.StationId == stationId).ToListAsync(ct);
        return await TemplateDeleteBlockersAsync(db, stationId, rows, ct);
    }

    private static async Task<Dictionary<int, List<string>>> TemplateDeleteBlockersAsync(RadioDbContext db, int stationId, IReadOnlyCollection<MusicTemplate> templates, CancellationToken ct)
    {
        var result = new Dictionary<int, List<string>>();
        if (templates.Count == 0) return result;
        var clocks = await (from s in db.ClockSlots.AsNoTracking()
                            join c in db.Clocks.AsNoTracking() on s.ClockId equals c.Id
                            where c.StationId == stationId && s.MusicTemplateId != null
                            select new { c.Code, TemplateId = s.MusicTemplateId!.Value }).Distinct().ToListAsync(ct);
        var cells = await db.GridAssignments.AsNoTracking().Where(g => g.StationId == stationId && g.MusicTemplateId != null)
            .GroupBy(g => g.MusicTemplateId!.Value).Select(g => new { Id = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Id, x => x.Count, ct);
        var exceptions = await db.GridExceptions.AsNoTracking().Where(g => g.StationId == stationId && g.MusicTemplateId != null)
            .GroupBy(g => g.MusicTemplateId!.Value).Select(g => new { Id = g.Key, Count = g.Count() }).ToDictionaryAsync(x => x.Id, x => x.Count, ct);
        foreach (var t in templates)
        {
            var inClocks = clocks.Where(u => u.TemplateId == t.Id).Select(u => u.Code).Distinct().Order(StringComparer.OrdinalIgnoreCase).ToList();
            // Les phrases sont celles du contrat (SequenceDeletion) : la demonstration du poste repond avec les memes mots.
            var reasons = SequenceDeletion.Blockers(t.Code, inClocks, cells.GetValueOrDefault(t.Id), exceptions.GetValueOrDefault(t.Id));
            if (reasons.Count > 0) result[t.Id] = reasons;
        }
        return result;
    }

    /// <summary>Affecte des cases de la grille (jour de semaine, heure locale). Les cases non citees sont conservees.</summary>
    /// <summary>Ecrit des cases de grille (jour, heure, rotation, liste). ClockId = 0 efface la case.</summary>
    /// <remarks>Les sequences posees sont verrouillees jusqu'a l'ecriture (<see cref="LockTemplatesAsync"/>) : une suppression simultanee attend, ou fait refuser la case.</remarks>
    public async Task SetGridAsync(int stationId, IEnumerable<GridAssignmentDto> cells, CancellationToken ct = default)
    {
        var all = cells.ToList();
        await WithSequencesLockedAsync(async db =>
        {
            var templates = await LockTemplatesAsync(db, stationId, all.Where(c => c.ClockId != 0 && c.MusicTemplateId is not null).Select(c => c.MusicTemplateId!.Value), ct);
            await WriteGridAsync(db, stationId, all, templates, ct);
            return true;
        }, ct);
    }

    private static async Task WriteGridAsync(RadioDbContext db, int stationId, List<GridAssignmentDto> cells, HashSet<int> templates, CancellationToken ct)
    {
        var existing = await db.GridAssignments.Where(g => g.StationId == stationId).ToListAsync(ct);
        var clocks = (await db.Clocks.Where(c => c.StationId == stationId).Select(c => c.Id).ToListAsync(ct)).ToHashSet();
        var lists = (await db.LogLists.Where(l => l.StationId == stationId).Select(l => l.Id).ToListAsync(ct)).ToHashSet();
        foreach (var cell in cells)
        {
            if (cell.DayOfWeek is < 0 or > 6 || cell.Hour is < 0 or > 23) throw new ArgumentException($"Case de grille invalide : jour {cell.DayOfWeek}, heure {cell.Hour}");
            if (!GridRotation.IsValid(cell.Rotation)) throw new ArgumentException($"Rotation inconnue : {cell.Rotation}");
            if (cell.LogListId != 0 && !lists.Contains(cell.LogListId)) throw new ArgumentException($"Liste de log #{cell.LogListId} inconnue pour cette station");
            string rot = cell.Rotation.ToLowerInvariant();
            var row = existing.FirstOrDefault(g => g.DayOfWeek == cell.DayOfWeek && g.Hour == cell.Hour && g.LogListId == cell.LogListId && g.Rotation == rot);
            if (cell.ClockId == 0)
            {
                if (row is not null) { db.GridAssignments.Remove(row); existing.Remove(row); }
                continue;
            }
            if (!clocks.Contains(cell.ClockId)) throw new ArgumentException($"Horloge #{cell.ClockId} inconnue pour cette station");
            if (cell.MusicTemplateId is { } mt && !templates.Contains(mt)) throw new ArgumentException($"Séquence musicale #{mt} inconnue pour cette station");
            if (row is null) { row = new GridAssignment { StationId = stationId, DayOfWeek = cell.DayOfWeek, Hour = cell.Hour, Rotation = rot, LogListId = cell.LogListId }; db.GridAssignments.Add(row); existing.Add(row); }
            row.ClockId = cell.ClockId;
            row.MusicTemplateId = cell.MusicTemplateId;
        }
        await db.SaveChangesAsync(ct);
    }

    /// <summary>Cases de la grille d'une liste (null = toutes les listes), toutes rotations confondues.</summary>
    public async Task<List<GridAssignmentDto>> GetGridAsync(int stationId, int? logListId = 0, CancellationToken ct = default)
    {
        using var db = _db();
        var q = db.GridAssignments.AsNoTracking().Where(g => g.StationId == stationId);
        if (logListId is { } l) q = q.Where(g => g.LogListId == l);
        return await q.OrderBy(g => g.LogListId).ThenBy(g => g.DayOfWeek).ThenBy(g => g.Hour).ThenBy(g => g.Rotation)
            .Select(g => new GridAssignmentDto(g.DayOfWeek, g.Hour, g.ClockId, g.Rotation, g.LogListId, g.MusicTemplateId)).ToListAsync(ct);
    }

    /// <summary>Copie toutes les cases d'un jour de semaine vers un autre (memes rotations), pour une liste.</summary>
    public async Task CopyDayAsync(int stationId, int fromDay, int toDay, int logListId = 0, CancellationToken ct = default)
    {
        if (fromDay is < 0 or > 6 || toDay is < 0 or > 6) throw new ArgumentException("Jour de semaine invalide");
        var source = (await GetGridAsync(stationId, logListId, ct)).Where(g => g.DayOfWeek == fromDay).ToList();
        var cells = new List<GridAssignmentDto>();
        foreach (var rot in GridRotation.All) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(toDay, h, 0, rot, logListId));
        cells.AddRange(source.Select(g => g with { DayOfWeek = toDay }));
        await SetGridAsync(stationId, cells, ct);
    }

    // ------------------------------------------------------------------
    // Listes de log separees (0 = principale, jamais stockee)
    // ------------------------------------------------------------------

    public async Task<List<LogListDto>> GetListsAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var rows = await db.LogLists.AsNoTracking().Where(l => l.StationId == stationId).OrderBy(l => l.SortOrder).ThenBy(l => l.Code).ToListAsync(ct);
        var list = new List<LogListDto> { LogListDto.Main(stationId) };
        list.AddRange(rows.Select(l => new LogListDto(l.Id, l.StationId, l.Code, l.Name, l.InsertOffsetMin, l.SortOrder, l.TargetMs)));
        return list;
    }

    public async Task<LogListDto> SaveListAsync(LogListDto dto, CancellationToken ct = default)
    {
        if (dto.Id == LogListDto.MainId && dto.Code.Equals("MAIN", StringComparison.OrdinalIgnoreCase)) throw new ArgumentException("La liste principale ne se modifie pas.");
        if (string.IsNullOrWhiteSpace(dto.Code) || dto.Code.Length > 32) throw new ArgumentException("Code de liste obligatoire (32 caractères max).");
        if (dto.Code.Equals("MAIN", StringComparison.OrdinalIgnoreCase)) throw new ArgumentException("Le code MAIN est réservé à la liste principale.");
        if (dto.InsertOffsetMin is { } o && o is < 0 or > 59) throw new ArgumentException("La minute d'insertion doit être entre 0 et 59.");
        if (dto.TargetMs is { } tms && (tms <= 0 || tms > HourTiming.HourMs)) throw new ArgumentException("La durée cible d'un écran est entre 1 s et 60 min.");
        using var db = _db();
        var row = dto.Id > 0
            ? await db.LogLists.FirstOrDefaultAsync(l => l.Id == dto.Id && l.StationId == dto.StationId, ct)
            : await db.LogLists.FirstOrDefaultAsync(l => l.StationId == dto.StationId && l.Code == dto.Code, ct);
        if (row is null) { row = new LogList { StationId = dto.StationId }; db.LogLists.Add(row); }
        row.Code = dto.Code.Trim().ToUpperInvariant(); row.Name = string.IsNullOrWhiteSpace(dto.Name) ? row.Code : dto.Name.Trim(); row.InsertOffsetMin = dto.InsertOffsetMin; row.SortOrder = dto.SortOrder; row.TargetMs = dto.TargetMs;
        await db.SaveChangesAsync(ct);
        return new LogListDto(row.Id, row.StationId, row.Code, row.Name, row.InsertOffsetMin, row.SortOrder, row.TargetMs);
    }

    /// <summary>Supprime une liste et tout ce qui lui appartient (grille, exceptions, heures planifiees ; les horloges repassent en liste principale).</summary>
    public async Task<bool> DeleteListAsync(int stationId, int listId, CancellationToken ct = default)
    {
        if (listId == LogListDto.MainId) throw new ArgumentException("La liste principale ne se supprime pas.");
        using var db = _db();
        var row = await db.LogLists.FirstOrDefaultAsync(l => l.Id == listId && l.StationId == stationId, ct);
        if (row is null) return false;
        // Ecrans dans l'heure : les heures principales planifiees qui integrent cet ecran perdent ses lignes (duree recalculee ensuite).
        var copiedHours = await db.LogEntries.Where(e => e.StationId == stationId && e.ScreenListId == listId && e.LogHour!.State == 0).Select(e => e.LogHour!.HourStartUtc).Distinct().ToListAsync(ct);
        // MariaDB : la strategie de reprise (EnableRetryOnFailure) exige que les transactions explicites passent par elle.
        await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            // Les lignes des horloges d'abord, avant leurs creneaux et avant la mise a jour de leur liste : l'ordre d'un enregistrement d'horloge
            // (SaveClockAsync), sinon les deux s'interbloquent.
            var clockIds = await LockStationClocksAsync(db, stationId, ct);
            await db.LogEntries.Where(e => e.StationId == stationId && e.ScreenListId == listId && e.LogHour!.State == 0).ExecuteDeleteAsync(ct);
            await db.ClockSlots.Where(s => clockIds.Contains(s.ClockId) && s.Kind == ClockSlotKind.ListInsert && s.LogListId == listId).ExecuteDeleteAsync(ct);
            await db.GridAssignments.Where(g => g.StationId == stationId && g.LogListId == listId).ExecuteDeleteAsync(ct);
            await db.GridExceptions.Where(g => g.StationId == stationId && g.LogListId == listId).ExecuteDeleteAsync(ct);
            var hourIds = await db.LogHours.Where(h => h.StationId == stationId && h.LogListId == listId).Select(h => h.Id).ToListAsync(ct);
            await db.LogEntries.Where(e => hourIds.Contains(e.LogHourId)).ExecuteDeleteAsync(ct);
            await db.LogHours.Where(h => hourIds.Contains(h.Id)).ExecuteDeleteAsync(ct);
            await db.Clocks.Where(c => c.StationId == stationId && c.LogListId == listId).ExecuteUpdateAsync(u => u.SetProperty(c => c.LogListId, 0), ct);
            // ExecuteDelete / ExecuteUpdate ne passent pas par le suivi d'EF : les domaines touches sont signales a la main (ADR-0048).
            await SyncVersionStore.MarkChangedAsync(db, stationId, new[] { SyncDomains.Grid, SyncDomains.Clocks, SyncDomains.Log, SyncDomains.Voice }, ct);
            db.LogLists.Remove(row);
            await db.SaveChangesAsync(ct);
            await tx.CommitAsync(ct);
        });
        if (copiedHours.Count > 0) await RetimeMainHoursAsync(stationId, copiedHours.Min(), copiedHours.Max().AddHours(1), null, ct);
        return true;
    }

    /// <summary>Ajoute ou remplace une exception de date ; sa sequence est verrouillee jusqu'a l'ecriture, comme pour la grille.</summary>
    public Task<GridExceptionDto> AddExceptionAsync(int stationId, GridExceptionDto dto, CancellationToken ct = default) => WithSequencesLockedAsync(async db =>
    {
        var templates = await LockTemplatesAsync(db, stationId, dto.MusicTemplateId is { } cited ? new[] { cited } : Array.Empty<int>(), ct);
        if (!await db.Clocks.AnyAsync(c => c.Id == dto.ClockId && c.StationId == stationId, ct)) throw new ArgumentException($"Horloge #{dto.ClockId} inconnue pour cette station");
        if (dto.MusicTemplateId is { } mt && !templates.Contains(mt)) throw new ArgumentException($"Séquence musicale #{mt} inconnue pour cette station");
        var row = await db.GridExceptions.FirstOrDefaultAsync(g => g.StationId == stationId && g.LogListId == dto.LogListId && g.Date == dto.Date && g.Hour == dto.Hour, ct);
        if (row is null) { row = new GridException { StationId = stationId, Date = dto.Date, Hour = dto.Hour, LogListId = dto.LogListId }; db.GridExceptions.Add(row); }
        row.ClockId = dto.ClockId;
        row.MusicTemplateId = dto.MusicTemplateId;
        row.Note = dto.Note;
        await db.SaveChangesAsync(ct);
        return new GridExceptionDto(row.Id, row.Date, row.Hour, row.ClockId, row.Note, row.LogListId, row.MusicTemplateId);
    }, ct);

    public async Task<List<GridExceptionDto>> GetExceptionsAsync(int stationId, DateOnly? from = null, int? logListId = null, CancellationToken ct = default)
    {
        using var db = _db();
        var q = db.GridExceptions.AsNoTracking().Where(g => g.StationId == stationId);
        if (from is { } f) q = q.Where(g => g.Date >= f);
        if (logListId is { } l) q = q.Where(g => g.LogListId == l);
        return await q.OrderBy(g => g.Date).ThenBy(g => g.Hour).Select(g => new GridExceptionDto(g.Id, g.Date, g.Hour, g.ClockId, g.Note, g.LogListId, g.MusicTemplateId)).ToListAsync(ct);
    }

    public async Task<bool> DeleteExceptionAsync(int stationId, int exceptionId, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.GridExceptions.FirstOrDefaultAsync(g => g.Id == exceptionId && g.StationId == stationId, ct);
        if (row is null) return false;
        db.GridExceptions.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    public async Task<RotationRulesDto> GetRulesAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        return (await db.RotationRules.FindAsync(new object[] { stationId }, ct) ?? new RotationRules { StationId = stationId }).ToDto();
    }

    public async Task SaveRulesAsync(int stationId, RotationRulesDto dto, CancellationToken ct = default)
    {
        foreach (var v in new[] { dto.ArtistSeparationMin, dto.TitleSeparationMin, dto.AlbumSeparationMin, dto.TrackSeparationMin, dto.MaxPenalty, dto.TrackPenalty, dto.TitlePenalty, dto.ArtistPenalty, dto.AlbumPenalty, dto.EnergyPenalty, dto.HourToleranceSec })
            if (v < 0) throw new ArgumentException("Les séparations, pénalités et tolérances sont positives ou nulles.");
        if (dto.RandomWindowPercent is < 1 or > 100) throw new ArgumentException("La fenêtre de tirage est entre 1 et 100 %.");
        using var db = _db();
        var row = await db.RotationRules.FindAsync(new object[] { stationId }, ct);
        var fresh = RotationRules.From(stationId, dto);
        if (row is null) db.RotationRules.Add(fresh);
        else db.Entry(row).CurrentValues.SetValues(fresh);
        await db.SaveChangesAsync(ct);
    }

    /// <summary>Surcharges par categorie de la station (seulement celles qui existent).</summary>
    public async Task<List<CategoryRuleDto>> GetCategoryRulesAsync(int stationId, CancellationToken ct = default)
    {
        using var db = _db();
        var catIds = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).Select(c => c.Id).ToListAsync(ct);
        return (await db.CategoryRules.AsNoTracking().Where(r => catIds.Contains(r.CategoryId)).ToListAsync(ct)).Select(r => r.ToDto()).OrderBy(r => r.CategoryId).ToList();
    }

    /// <summary>Ecrit une surcharge (toutes valeurs nulles = la surcharge est retiree).</summary>
    public async Task SaveCategoryRuleAsync(CategoryRuleDto dto, CancellationToken ct = default)
    {
        foreach (var v in new[] { dto.TitleSeparationMin, dto.ArtistSeparationMin, dto.TrackSeparationMin, dto.AlbumSeparationMin, dto.MaxPenalty, dto.MaxPerHour })
            if (v is < 0) throw new ArgumentException("Les séparations, plafonds et budgets de pénalité sont positifs ou nuls.");
        using var db = _db();
        if (!await db.Categories.AnyAsync(c => c.Id == dto.CategoryId, ct)) throw new ArgumentException($"Catégorie #{dto.CategoryId} inconnue");
        var row = await db.CategoryRules.FindAsync(new object[] { dto.CategoryId }, ct);
        if (dto.IsEmpty) { if (row is not null) db.CategoryRules.Remove(row); await db.SaveChangesAsync(ct); return; }
        if (row is null) { row = new CategoryRule { CategoryId = dto.CategoryId }; db.CategoryRules.Add(row); }
        row.TitleSeparationMin = dto.TitleSeparationMin; row.ArtistSeparationMin = dto.ArtistSeparationMin; row.MaxPerHour = dto.MaxPerHour;
        row.TrackSeparationMin = dto.TrackSeparationMin; row.AlbumSeparationMin = dto.AlbumSeparationMin; row.MaxPenalty = dto.MaxPenalty;
        await db.SaveChangesAsync(ct);
    }

    // ------------------------------------------------------------------
    // Campagnes publicitaires
    // ------------------------------------------------------------------

    public async Task<List<AdCampaignDto>> GetCampaignsAsync(int stationId, bool includeEnded = false, CancellationToken ct = default)
    {
        using var db = _db();
        var cutoff = DateOnly.FromDateTime(DateTime.UtcNow).AddDays(-1);
        IQueryable<AdCampaign> q = db.AdCampaigns.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == stationId);
        if (!includeEnded) q = q.Where(c => c.EndDate >= cutoff);
        var rows = await q.OrderByDescending(c => c.IsActive).ThenBy(c => c.EndDate).ThenBy(c => c.Name).ToListAsync(ct);
        var mediaIds = rows.Select(r => r.MediaItemId).Distinct().ToList();
        var media = await db.MediaItems.AsNoTracking().Where(m => mediaIds.Contains(m.Id)).Select(m => new { m.Id, m.Title, m.DurationMs }).ToDictionaryAsync(m => m.Id, ct);
        return rows.Select(r => media.TryGetValue(r.MediaItemId, out var m) ? ToDto(r, m.Title, m.DurationMs) : ToDto(r, null, null)).ToList();
    }

    private static AdCampaignDto ToDto(AdCampaign c, string? mediaTitle, int? mediaDurationMs) => new(c.Id, c.StationId, c.Name, c.Advertiser, c.MediaItemId, c.StartDate, c.EndDate, c.Priority, c.IsActive, c.Notes,
        c.Slots.OrderBy(s => s.LogListId).ThenBy(s => s.DayOfWeek).ThenBy(s => s.Hour).Select(s => new AdCampaignSlotDto(s.DayOfWeek, s.Hour, s.LogListId, s.Count)).ToList(), mediaTitle, mediaDurationMs);

    /// <summary>Cree (Id 0) ou remplace une campagne et toute sa grille de passages.</summary>
    public async Task<AdCampaignDto> SaveCampaignAsync(AdCampaignDto dto, CancellationToken ct = default)
    {
        if (string.IsNullOrWhiteSpace(dto.Name)) throw new ArgumentException("Nom de campagne obligatoire.");
        if (dto.EndDate < dto.StartDate) throw new ArgumentException("La fin de campagne précède son début.");
        foreach (var s in dto.Slots)
        {
            if (s.DayOfWeek is < 0 or > 6 || s.Hour is < 0 or > 23) throw new ArgumentException($"Passage invalide : jour {s.DayOfWeek}, heure {s.Hour}.");
            if (s.Count is < 1 or > 10) throw new ArgumentException("Nombre de passages par écran entre 1 et 10.");
        }
        using var db = _db();
        var media = await db.MediaItems.AsNoTracking().Where(m => m.Id == dto.MediaItemId && m.StationId == dto.StationId).Select(m => new { m.Id, m.Title, m.DurationMs }).FirstOrDefaultAsync(ct)
            ?? throw new ArgumentException($"Spot #{dto.MediaItemId} introuvable dans la médiathèque de la station.");
        var listIds = dto.Slots.Select(s => s.LogListId).Where(l => l != 0).Distinct().ToList();
        if (listIds.Count > 0)
        {
            var known = await db.LogLists.AsNoTracking().Where(l => l.StationId == dto.StationId && listIds.Contains(l.Id)).Select(l => l.Id).ToListAsync(ct);
            var missing = listIds.Except(known).ToList();
            if (missing.Count > 0) throw new ArgumentException("Écran (liste de log) inconnu : #" + string.Join(", #", missing));
        }
        var row = dto.Id > 0 ? await db.AdCampaigns.Include(c => c.Slots).FirstOrDefaultAsync(c => c.Id == dto.Id && c.StationId == dto.StationId, ct) : null;
        if (row is null) { row = new AdCampaign { StationId = dto.StationId }; db.AdCampaigns.Add(row); }
        row.Name = dto.Name.Trim(); row.Advertiser = string.IsNullOrWhiteSpace(dto.Advertiser) ? null : dto.Advertiser.Trim(); row.MediaItemId = dto.MediaItemId;
        row.StartDate = dto.StartDate; row.EndDate = dto.EndDate; row.Priority = dto.Priority; row.IsActive = dto.IsActive; row.Notes = string.IsNullOrWhiteSpace(dto.Notes) ? null : dto.Notes.Trim();
        row.Slots.Clear();
        foreach (var g in dto.Slots.GroupBy(s => (s.LogListId, s.DayOfWeek, s.Hour)))
            row.Slots.Add(new AdCampaignSlot { DayOfWeek = g.Key.DayOfWeek, Hour = g.Key.Hour, LogListId = g.Key.LogListId, Count = Math.Min(10, g.Sum(s => s.Count)) });
        await db.SaveChangesAsync(ct);
        return ToDto(row, media.Title, media.DurationMs);
    }

    public async Task<bool> DeleteCampaignAsync(int stationId, int campaignId, CancellationToken ct = default)
    {
        using var db = _db();
        var row = await db.AdCampaigns.FirstOrDefaultAsync(c => c.Id == campaignId && c.StationId == stationId, ct);
        if (row is null) return false;
        db.AdCampaigns.Remove(row);
        await db.SaveChangesAsync(ct);
        return true;
    }

    /// <summary>Preuve de passage : reservations de la periode (grille × jours de la campagne, heure locale) et passages reels du spot d'apres l'as-run.</summary>
    public async Task<AdCampaignReportDto> CampaignReportAsync(int stationId, int campaignId, DateTime fromUtc, DateTime toUtc, CancellationToken ct = default)
    {
        using var db = _db();
        var c = await db.AdCampaigns.AsNoTracking().Include(x => x.Slots).FirstOrDefaultAsync(x => x.Id == campaignId && x.StationId == stationId, ct) ?? throw new ArgumentException($"Campagne #{campaignId} inconnue");
        var station = await db.Stations.AsNoTracking().FirstAsync(s => s.Id == stationId, ct);
        var tz = GridResolver.FindTimeZone(station.TimeZone);
        var title = await db.MediaItems.AsNoTracking().Where(m => m.Id == c.MediaItemId).Select(m => m.Title).FirstOrDefaultAsync(ct) ?? $"#{c.MediaItemId}";
        fromUtc = DateTime.SpecifyKind(fromUtc, DateTimeKind.Utc); toUtc = DateTime.SpecifyKind(toUtc, DateTimeKind.Utc);
        int booked = 0;
        foreach (var hour in GridResolver.HourStarts(GridResolver.FloorHour(fromUtc), toUtc))
        {
            var local = TimeZoneInfo.ConvertTimeFromUtc(hour, tz);
            var date = DateOnly.FromDateTime(local);
            if (date < c.StartDate || date > c.EndDate) continue;
            booked += c.Slots.Where(s => s.DayOfWeek == (int)local.DayOfWeek && s.Hour == local.Hour).Sum(s => s.Count);
        }
        var plays = await db.AsRun.AsNoTracking().Where(a => a.StationId == stationId && a.MediaItemId == c.MediaItemId && a.StartedAtUtc >= fromUtc && a.StartedAtUtc < toUtc)
            .OrderBy(a => a.StartedAtUtc).Select(a => new AdCampaignPlayDto(a.StartedAtUtc, a.PlayedMs, a.Source, a.Note)).ToListAsync(ct);
        return new AdCampaignReportDto(c.Id, c.Name, c.MediaItemId, title, fromUtc, toUtc, booked, plays.Count, plays);
    }

    private static void Validate(Clock clock)
    {
        if (string.IsNullOrWhiteSpace(clock.Code)) throw new ArgumentException("Code d'horloge obligatoire.");
        foreach (var s in clock.Slots)
        {
            if (s.OffsetMs is < 0 or > HourTiming.HourMs) throw new ArgumentException($"Créneau {s.Position + 1} : décalage hors de l'heure ({s.OffsetMs} ms).");
            if (s.Timing is < 0 or > 2) throw new ArgumentException($"Créneau {s.Position + 1} : timing invalide ({s.Timing}).");
            switch (s.Kind)
            {
                case ClockSlotKind.Item when s.MediaItemId is null: throw new ArgumentException($"Créneau {s.Position + 1} : élément fixe sans MediaItemId.");
                case ClockSlotKind.AutoHook when s.MaxItems is { } n && (n < 1 || n > 10): throw new ArgumentException($"Créneau {s.Position + 1} : extraits à venir, entre 1 et 10 titres.");
                case ClockSlotKind.Fill when s.FillUntilMs is { } f && (f <= 0 || f > HourTiming.HourMs): throw new ArgumentException($"Créneau {s.Position + 1} : cible de remplissage hors de l'heure.");
                case ClockSlotKind.ListInsert when s.LogListId is not > 0:
                    // Un poste plus ancien (contrat < 1.5) renvoie le creneau sans sa liste : refuse plutot que perdu en silence.
                    throw new ArgumentException($"Créneau {s.Position + 1} : écran sans liste (choisissez ECRAN15, ECRAN45… ; un poste antérieur à 0.2.12 ne sait pas enregistrer ce créneau, mettez-le à jour).");
                case ClockSlotKind.VoiceTrack when s.DurationMs is { } d && (d < VoiceSlotRules.MinNominalMs || d > VoiceSlotRules.MaxNominalMs):
                    throw new ArgumentException($"Créneau {s.Position + 1} : durée prévue d'un voice track entre {VoiceSlotRules.MinNominalMs / 1000} s et {VoiceSlotRules.MaxNominalMs / 60_000} min ({d} ms).");
                case ClockSlotKind.VoiceTrack when clock.LogListId != LogListDto.MainId:
                    throw new ArgumentException($"Créneau {s.Position + 1} : un emplacement voice track ne se place que dans une horloge de la liste principale.");
                case ClockSlotKind.Condition when clock.LogListId != LogListDto.MainId:
                    // Horloge d'un ecran : la condition y serait jugee au debut de l'heure, pas a la minute ou l'ecran passe.
                    throw new ArgumentException($"{ClockConditions.MainListOnly} (créneau {s.Position + 1})");
                case ClockSlotKind.Condition when ClockConditions.Problem(SchedulingMapping.ToDto(s)) is { } problem:
                    // Un creneau Condition sans cas (ce qu'un poste de moins de 1.30 renvoie) ou invalide : refuse plutot que muet a l'antenne.
                    // La regle et ses phrases sont celles du contrat (ClockConditions.Problem) : le poste dit la meme chose avant d'envoyer.
                    throw new ArgumentException($"Créneau {s.Position + 1} (condition), {problem}.");
            }
        }
    }

    /// <summary>
    /// Creneaux Ecran (complement ADR-0011 du 2026-09-30) : seulement dans une horloge de la liste principale, vers une liste separee de la
    /// station, chacune une seule fois.
    /// </summary>
    private static async Task ValidateScreenSlotsAsync(RadioDbContext db, Clock clock, CancellationToken ct)
    {
        var screens = clock.Slots.Where(s => s.Kind == ClockSlotKind.ListInsert).ToList();
        if (screens.Count == 0) return;
        if (clock.LogListId != LogListDto.MainId) throw new ArgumentException("Un créneau Écran (liste séparée) ne se place que dans une horloge de la liste principale.");
        var ids = screens.Select(s => s.LogListId!.Value).ToList();
        var known = await db.LogLists.AsNoTracking().Where(l => l.StationId == clock.StationId && ids.Contains(l.Id)).Select(l => l.Id).ToListAsync(ct);
        if (screens.FirstOrDefault(s => !known.Contains(s.LogListId!.Value)) is { } bad) throw new ArgumentException($"Créneau {bad.Position + 1} : liste d'écran #{bad.LogListId} inconnue pour cette station.");
        if (ids.GroupBy(i => i).FirstOrDefault(g => g.Count() > 1) is { } twice) throw new ArgumentException($"L'écran #{twice.Key} est placé deux fois dans l'horloge : un seul créneau Écran par liste.");
    }

    // ------------------------------------------------------------------
    // Generation
    // ------------------------------------------------------------------

    private sealed class Context
    {
        public required Station Station;
        public required TimeZoneInfo TimeZone;
        public required RotationRules Rules;
        public required Dictionary<int, CategoryRule> CategoryRules;
        public required Dictionary<int, MusicTemplate> Templates;
        public required Dictionary<int, Clock> Clocks;
        public required GridResolver Grid;
        public required MediaCatalog Catalog;
        public required SeparationIndex History;
        public required List<CampaignBooking> Campaigns;
        /// <summary>Duree cible de la liste generee (ecran pub) ; l'heure entiere pour la liste principale.</summary>
        public int TargetMs = HourTiming.HourMs;
        public Candidate? Previous;
        public TimeSpan Tolerance => TimeSpan.FromSeconds(Math.Max(0, Rules.HourToleranceSec));
    }

    /// <param name="excludePlaylistEntries">Lignes de playlist en attente qui vont etre remplacees (« Régénérer la suite ») : hors de l'historique.</param>
    private async Task<Context> LoadContextAsync(RadioDbContext db, int stationId, DateTime fromUtc, DateTime toUtc, IReadOnlyCollection<DateTime> hoursBeingGenerated, CancellationToken ct, int logListId = 0,
        IReadOnlyCollection<long>? excludePlaylistEntries = null)
    {
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == stationId, ct) ?? throw new ArgumentException($"Station #{stationId} inconnue");
        var rules = await db.RotationRules.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct) ?? new RotationRules { StationId = stationId };
        var categories = await db.Categories.AsNoTracking().Where(c => c.StationId == stationId).ToListAsync(ct);
        var catIds = categories.Select(c => c.Id).ToList();
        var catRules = await db.CategoryRules.AsNoTracking().Where(r => catIds.Contains(r.CategoryId)).ToDictionaryAsync(r => r.CategoryId, ct);
        var folders = await db.VirtualFolders.AsNoTracking().Where(f => f.StationId == stationId).ToListAsync(ct);
        var templates = await db.MusicTemplates.AsNoTracking().Include(t => t.Slots).Where(t => t.StationId == stationId).ToDictionaryAsync(t => t.Id, ct);
        var clocks = await db.Clocks.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == stationId).ToDictionaryAsync(c => c.Id, ct);
        var grid = await db.GridAssignments.AsNoTracking().Where(g => g.StationId == stationId && g.LogListId == logListId).ToListAsync(ct);
        var exceptions = await db.GridExceptions.AsNoTracking().Where(g => g.StationId == stationId && g.LogListId == logListId).ToListAsync(ct);
        var tz = GridResolver.FindTimeZone(station.TimeZone);

        // Ecran pub : duree cible de la liste et reservations des campagnes actives sur la periode.
        var listRow = logListId == 0 ? null : await db.LogLists.AsNoTracking().FirstOrDefaultAsync(l => l.Id == logListId && l.StationId == stationId, ct);
        var fromDate = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(fromUtc, DateTimeKind.Utc), tz)).AddDays(-1);
        var toDate = DateOnly.FromDateTime(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(toUtc, DateTimeKind.Utc), tz)).AddDays(1);
        var campaignRows = await db.AdCampaigns.AsNoTracking().Include(c => c.Slots).Where(c => c.StationId == stationId && c.IsActive && c.EndDate >= fromDate && c.StartDate <= toDate).ToListAsync(ct);
        var bookings = campaignRows.SelectMany(c => c.Slots.Where(s => s.LogListId == logListId)
            .Select(s => new CampaignBooking(c.Id, c.Name, c.MediaItemId, c.Priority, c.StartDate, c.EndDate, s.DayOfWeek, s.Hour, s.LogListId, s.Count))).ToList();

        // Catalogue : projection sans la forme d'onde (50 000 lignes restent legeres).
        var membership = (await db.VirtualFolderItems.AsNoTracking().Where(v => v.VirtualFolder!.StationId == stationId).Select(v => new { v.MediaItemId, v.VirtualFolderId }).ToListAsync(ct))
            .GroupBy(x => x.MediaItemId).ToDictionary(g => g.Key, g => g.Select(x => x.VirtualFolderId).ToArray());
        // Categories secondaires : une requete, comme les dossiers ; un titre sans ligne garde un tableau vide (meme tirage qu'avant).
        var secondary = (await db.MediaItemCategories.AsNoTracking().Where(s => s.Category!.StationId == stationId).Select(s => new { s.MediaItemId, s.CategoryId }).ToListAsync(ct))
            .GroupBy(x => x.MediaItemId).ToDictionary(g => g.Key, g => g.Select(x => x.CategoryId).Order().ToArray());
        var rows = await db.MediaItems.AsNoTracking()
            .Where(m => m.StationId == stationId && !m.IsMissing && m.IsEnabled && m.DuplicateOfId == null)
            .Select(m => new
            {
                m.Id,
                m.Kind,
                m.Title,
                m.Artist,
                m.Album,
                m.AlbumArtist,
                m.FilePath,
                m.DurationMs,
                m.CategoryId,
                m.Year,
                m.Energy,
                m.Genre,
                m.Mood,
                m.StartDate,
                m.EndDate,
                m.DaypartHoursMask,
                m.DaypartDaysMask,
                m.WeekMask,
                m.LastPlayedAt,
                m.ReplayGainDb,
                m.AutoCueInMs,
                m.AutoCueOutMs,
                m.AutoSegueMs,
                m.AutoOutroStartMs,
                m.AutoFadeInMs,
                m.CueInMs,
                m.CueOutMs,
                m.IntroEndMs,
                m.OutroStartMs,
                m.SegueMs,
                m.FadeInMs,
                m.FadeOutMs,
                m.GainOverrideDb,
                m.NoIntro,
                m.NoOutro,
                m.NoSegue,
            })
            .ToListAsync(ct);
        var candidates = new List<Candidate>(rows.Count);
        foreach (var r in rows)
        {
            // Memes valeurs effectives que MediaItem.EffectiveCues, « aucun » compris (contrat 1.37).
            var cues = new CuePointsDto(r.CueInMs ?? r.AutoCueInMs ?? 0, r.CueOutMs ?? r.AutoCueOutMs ?? (r.DurationMs > 0 ? r.DurationMs : null), CueNoneRules.Resolve(r.IntroEndMs, r.NoIntro, null),
                CueNoneRules.Resolve(r.OutroStartMs, r.NoOutro, r.AutoOutroStartMs), CueNoneRules.Resolve(r.SegueMs, r.NoSegue, r.AutoSegueMs), r.FadeInMs ?? r.AutoFadeInMs, r.FadeOutMs,
                (float)(r.GainOverrideDb ?? r.ReplayGainDb ?? 0));
            candidates.Add(new Candidate
            {
                Id = r.Id,
                Kind = r.Kind,
                Title = r.Title,
                Artist = r.Artist,
                Album = r.Album,
                TitleKey = Keys.Title(r.Artist, r.Title),
                ArtistKey = Keys.Artist(r.Artist),
                AlbumKey = Keys.Album(r.AlbumArtist ?? r.Artist, r.Album),
                FilePath = r.FilePath,
                DurationMs = r.DurationMs,
                Cues = cues,
                AirLengthMs = Candidate.AirLength(r.Kind, r.FilePath, cues, r.DurationMs),
                FadeOutMs = r.FadeOutMs ?? 3000,
                CategoryId = r.CategoryId,
                FolderIds = membership.GetValueOrDefault(r.Id) ?? Array.Empty<int>(),
                SecondaryCategoryIds = secondary.GetValueOrDefault(r.Id) ?? Array.Empty<int>(),
                Year = r.Year,
                Energy = r.Energy,
                Genre = r.Genre,
                Mood = r.Mood,
                StartDate = r.StartDate,
                EndDate = r.EndDate,
                DaypartHoursMask = r.DaypartHoursMask,
                DaypartDaysMask = r.DaypartDaysMask,
                WeekMask = r.WeekMask,
                LastRef = r.LastPlayedAt,
            });
        }
        var catalog = new MediaCatalog(candidates, categories, folders);

        // Historique : as-run, log planifie (hors heures regenerees, et hors copies de cet ecran dans les heures principales : elles vont etre remplacees), playlist en attente, dans la fenetre de separation.
        int maxSep = Math.Max(Math.Max(rules.TitleSeparationMin, rules.ArtistSeparationMin), rules.AlbumSeparationMin);
        foreach (var cr in catRules.Values) maxSep = Math.Max(maxSep, Math.Max(cr.TitleSeparationMin ?? 0, cr.ArtistSeparationMin ?? 0));
        var window = TimeSpan.FromMinutes(Math.Max(maxSep, 60));
        DateTime lo = fromUtc - window, hi = toUtc + window;
        var history = new SeparationIndex();
        var asRun = await db.AsRun.AsNoTracking().Where(a => a.StationId == stationId && a.MediaItemId != null && a.StartedAtUtc >= lo && a.StartedAtUtc < hi)
            .Select(a => new { Id = a.MediaItemId!.Value, At = a.StartedAtUtc }).ToListAsync(ct);
        var excluded = hoursBeingGenerated.ToList();
        var planned = await db.LogEntries.AsNoTracking().Where(e => e.StationId == stationId && e.MediaItemId != null && e.ScheduledAtUtc >= lo && e.ScheduledAtUtc < hi && !((e.LogHour!.LogListId == logListId || e.ScreenListId == logListId) && excluded.Contains(e.LogHour!.HourStartUtc)))
            .Select(e => new { Id = e.MediaItemId!.Value, At = e.ScheduledAtUtc }).ToListAsync(ct);
        var pendingQuery = db.PlaylistEntries.AsNoTracking().Where(p => p.StationId == stationId && p.MediaItemId != null && p.Status < 3);
        if (excludePlaylistEntries is { Count: > 0 } replaced)
        {
            var ids = replaced.ToList();
            pendingQuery = pendingQuery.Where(p => !ids.Contains(p.Id));
        }
        var pending = await pendingQuery.Select(p => new { Id = p.MediaItemId!.Value, At = p.ScheduledAtUtc ?? p.UpdatedAtUtc }).ToListAsync(ct);
        Candidate? previous = null;
        DateTime previousAt = DateTime.MinValue;
        foreach (var h in asRun.Concat(planned).Concat(pending))
        {
            var c = catalog.ById(h.Id);
            if (c is null) continue;
            history.Record(c, h.At);
            catalog.Touch(c, h.At);
            if (h.At < fromUtc && h.At > previousAt) { previous = c; previousAt = h.At; }
        }

        return new Context
        {
            Station = station,
            TimeZone = tz,
            Rules = rules,
            CategoryRules = catRules,
            Templates = templates,
            Clocks = clocks,
            Grid = new GridResolver(tz, grid, exceptions),
            Catalog = catalog,
            History = history,
            Previous = previous,
            Campaigns = bookings,
            TargetMs = listRow?.TargetMs is { } target && target > 0 ? target : HourTiming.HourMs,
        };
    }

    /// <summary>
    /// Genere (ou regenere) les heures de [fromUtc, toUtc[ et les persiste. Transactionnel par liste : tout ou rien. Une seule generation a
    /// la fois par station (verrou en base, <see cref="GenerationLock"/>) : une generation manuelle et la generation automatique de la nuit
    /// ne se croisent jamais (<see cref="GenerationBusyException"/> si le verrou n'est pas libre a temps). Toutes les listes
    /// (<see cref="GenerationOptions.AllLists"/>) : les ecrans d'abord, puis la liste principale qui reserve leur place ; un ecran genere
    /// seul recalcule la duree des heures principales deja planifiees (sans toucher a leurs lignes).
    /// </summary>
    public async Task<GenerationReportDto> GenerateAsync(int stationId, DateTime fromUtc, DateTime toUtc, GenerationOptions? options = null, CancellationToken ct = default)
    {
        options ??= new GenerationOptions();
        await using var lease = await GenerationLock.AcquireAsync(_db, stationId, Holder(options), options.LockWait ?? TimeSpan.FromSeconds(15), ct);
        return await GenerateHeldAsync(stationId, fromUtc, toUtc, options, ct);
    }

    /// <summary>Qui tient le verrou de generation, tel que le refus le dira : « admin (10.1.2.3) », « génération automatique », « génération ».</summary>
    public static string Holder(GenerationOptions options)
        => options.RequestedBy is null ? "génération" : options.RequestedBy + (options.RequestedFrom is null ? "" : $" ({options.RequestedFrom})");

    /// <summary>
    /// Comme <see cref="GenerateAsync"/>, pour un appelant qui tient deja le verrou de generation (generation suivie, complement ADR-0011 du 2026-11-09 :
    /// le verrou est pris avant de rendre la main au poste, pour que le refus d'une seconde generation soit immediat). L'avancement va a
    /// <see cref="GenerationOptions.Progress"/>. Annulation : la liste en cours n'est pas ecrite (transaction), les listes deja ecrites le restent.
    /// </summary>
    public async Task<GenerationReportDto> GenerateHeldAsync(int stationId, DateTime fromUtc, DateTime toUtc, GenerationOptions options, CancellationToken ct = default)
    {
        fromUtc = GridResolver.FloorHour(DateTime.SpecifyKind(fromUtc, DateTimeKind.Utc));
        toUtc = DateTime.SpecifyKind(toUtc, DateTimeKind.Utc);
        // Synchronisation des postes (ADR-0048) : toute la periode, toutes les listes et le recalage des heures principales incrementent une seule fois.
        await using var sync = SyncBatch.Begin(_db);
        // Plage d'heures de chaque jour (contrat 1.27) : les heures hors plage ne sont ni parcourues, ni generees, ni recalees.
        Func<DateTime, bool> keep = _ => true;
        if (options.LocalHours is { } window)
        {
            string? tzId;
            using (var db = _db()) tzId = await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct);
            var tz = GridResolver.FindTimeZone(tzId);
            keep = h => TrackedGeneration.InWindow(h, tz, window);
        }
        var outside = GridResolver.HourStarts(fromUtc, toUtc).Where(h => !keep(h)).ToHashSet();
        int perList = GridResolver.HourStarts(fromUtc, toUtc).Count(keep);
        var lists = await GetListsAsync(stationId, ct);
        if (!options.AllLists)
        {
            var one = lists.FirstOrDefault(l => l.Id == options.LogListId);
            var track = new ListTrack(options.Progress, one?.Name ?? $"liste {options.LogListId}", 1, 1, 0, perList);
            var (report, _) = await GenerateListAsync(stationId, fromUtc, toUtc, options, ct, track, keep);
            if (options.LogListId != LogListDto.MainId)
            {
                options.Progress?.Report(new GenerationStepReport(GenerationStep.Finishing, perList, perList, track.Name, 1, 1, null, 1));
                await RetimeMainHoursAsync(stationId, fromUtc, toUtc, outside.Count == 0 ? null : outside, ct);
            }
            return report;
        }
        var sw = Stopwatch.StartNew();
        // Ordre de la generation : les ecrans d'abord, puis la liste principale qui reserve leur place.
        var order = lists.Where(l => !l.IsMain).Append(lists.First(l => l.IsMain)).ToList();
        int total = perList * order.Count;
        var parts = new List<(LogListDto List, GenerationReportDto Report)>();
        HashSet<DateTime> mainHours = new();
        for (int i = 0; i < order.Count; i++)
        {
            var l = order[i];
            var track = new ListTrack(options.Progress, l.Name, i + 1, order.Count, perList * i, total);
            var (report, written) = await GenerateListAsync(stationId, fromUtc, toUtc, options with { LogListId = l.Id, AllLists = false }, ct, track, keep);
            if (l.IsMain) { parts.Insert(0, (l, report)); mainHours = written; }
            else parts.Add((l, report));
        }
        // Heures principales conservees (--keep, modifiees a la main) : leur duree est recalculee avec les ecrans qui viennent d'etre generes.
        if (parts.Count > 1)
        {
            options.Progress?.Report(new GenerationStepReport(GenerationStep.Finishing, total, total, null, order.Count, order.Count, null, order.Count));
            mainHours.UnionWith(outside);
            await RetimeMainHoursAsync(stationId, fromUtc, toUtc, mainHours, ct);
        }
        sw.Stop();
        var conflicts = parts.SelectMany(p => p.List.IsMain ? p.Report.Conflicts : p.Report.Conflicts.Select(c => c with { Message = $"{p.List.Name} : {c.Message}" })).ToList();
        return new GenerationReportDto(stationId, fromUtc, toUtc, parts.Sum(p => p.Report.HoursGenerated), parts.Sum(p => p.Report.HoursSkipped), parts.Sum(p => p.Report.Entries), conflicts, sw.Elapsed.TotalSeconds,
            parts.Select(p => new GenerationListReportDto(p.List.Id, p.List.Code, p.List.Name, p.Report.HoursGenerated, p.Report.HoursSkipped, p.Report.Entries)).ToList());
    }

    /// <summary>Avancement d'une liste dans une generation : son nom, son rang (a partir de 1) parmi <paramref name="Count"/>, les heures parcourues avant elle, le total.</summary>
    private sealed record ListTrack(IProgress<GenerationStepReport>? Progress, string Name, int Index, int Count, int Before, int Total)
    {
        public void Report(GenerationStep step, int doneInList, DateTime? hour = null)
            => Progress?.Report(new GenerationStepReport(step, Before + doneInList, Total, Name, Index, Count, hour, Index - 1));
    }

    /// <summary>Generation d'une liste (sans verrou : l'appelant le tient). Retourne le rapport et les heures ecrites.</summary>
    private async Task<(GenerationReportDto Report, HashSet<DateTime> Generated)> GenerateListAsync(int stationId, DateTime fromUtc, DateTime toUtc, GenerationOptions options, CancellationToken ct,
        ListTrack? track = null, Func<DateTime, bool>? keep = null)
    {
        var sw = Stopwatch.StartNew();
        var hours = GridResolver.HourStarts(fromUtc, toUtc).Where(keep ?? (_ => true)).ToList();
        var conflicts = new List<ScheduleConflictDto>();
        int generated = 0, skipped = 0, entries = 0;

        using var db = _db();
        int listId = options.LogListId;
        var existing = await db.LogHours.Where(h => h.StationId == stationId && h.LogListId == listId && h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc).ToDictionaryAsync(h => h.HourStartUtc, ct);
        // Heures principales vides, jamais retouchees ni chargees (generees avant que la grille ait des horloges, par exemple a la creation de la
        // station) : manquantes pour une generation qui n'ecrase rien (nuit, chargement), sinon elles bloqueraient la programmation pour de bon.
        var empty = !options.Overwrite && listId == LogListDto.MainId ? await EmptyHourIdsAsync(db, existing.Values, ct) : new HashSet<long>();
        // Voix enregistrees (complement ADR-0014 du 2026-11-02) : emplacements remplis, voix libres, voix posees. Une heure qui en porte n'est
        // jamais ecrasee, quelle que soit l'option « conserver les heures modifiées » : le travail de l'animateur ne se perd pas par une generation.
        var voices = await RecordedVoicesAsync(db, options.Overwrite ? existing.Values.Where(r => r.State != 1).Select(r => r.Id).ToList() : empty.ToList(), ct);
        var toGenerate = new List<DateTime>();
        var emptyRetried = new HashSet<DateTime>();
        foreach (var h in hours)
        {
            if (existing.TryGetValue(h, out var row))
            {
                if (row.State == 1)
                {
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourLocked, ConflictSeverity.Warning, h, null,
                        "Cette heure est déjà chargée dans la playlist d'antenne : elle n'a pas été regénérée.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourLocked, ConflictSeverity.Warning), $"état {row.State} (chargée) · liste {listId} · v{row.Version}"));
                    skipped++; continue;
                }
                if (!options.Overwrite && !empty.Contains(row.Id)) { skipped++; continue; }
                if (!options.Overwrite) emptyRetried.Add(h);
                if (voices.TryGetValue(row.Id, out var voice))
                {
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourLocked, ConflictSeverity.Info, h, null,
                        $"Cette heure contient {(voice.Count == 1 ? "une voix enregistrée" : $"{voice.Count} voix enregistrées")} ({voice.What}) : elle a été conservée telle quelle.",
                        "Rien à faire si la programmation de l'heure convient. Pour la regénérer, videz ses emplacements voice track et retirez ses voix (Programmation), puis relancez la génération.",
                        $"{voice.Count} voix enregistrée(s) · {voice.What} · liste {listId} · v{row.Version} · modifiée par {row.EditedBy ?? "génération"}"));
                    skipped++; continue;
                }
                if (options.KeepManual && row.IsManuallyEdited)
                {
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourLocked, ConflictSeverity.Info, h, null,
                        "Cette heure a été modifiée à la main : elle a été conservée telle quelle.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.HourLocked, ConflictSeverity.Info), $"modifiée par {row.EditedBy ?? "opérateur"} · v{row.Version} · option « conserver les heures modifiées à la main »"));
                    skipped++; continue;
                }
            }
            toGenerate.Add(h);
        }

        // Heures laissees telles quelles (chargees, gardees, voix) : parcourues des maintenant ; la lecture de la grille, de la mediatheque et de
        // l'historique qui suit peut prendre quelques secondes sur une grande mediatheque.
        int kept = hours.Count - toGenerate.Count;
        track?.Report(GenerationStep.Preparing, kept);
        var ctx = await LoadContextAsync(db, stationId, fromUtc, toUtc, toGenerate, ct, listId);
        // Liste principale : ecrans inseres dans chaque heure par leurs evenements (heure complete, ecrans compris).
        var screens = listId == LogListDto.MainId ? await LoadScreensAsync(db, stationId, ctx.TimeZone, toGenerate, ct) : new ScreenPlan();
        // Ecrans dans l'heure : les heures des ecrans (generees juste avant) que les creneaux Ecran recopient.
        var screenHours = listId == LogListDto.MainId ? await LoadScreenHoursAsync(db, stationId, toGenerate, ctx.Catalog, ct) : new Dictionary<(int, DateTime), ScreenHour>();
        var generator = new LogGenerator(new GenerationContext
        {
            Catalog = ctx.Catalog,
            History = ctx.History,
            Rules = ctx.Rules,
            CategoryRules = ctx.CategoryRules,
            Templates = ctx.Templates,
            TimeZone = ctx.TimeZone,
            Campaigns = ctx.Campaigns,
            Rng = options.Seed is { } seed ? new Random(seed) : new Random(),
            ScreenHours = screenHours,
        })
        { Previous = ctx.Previous, PreviousMusic = ctx.Previous?.Kind == ItemKind.Music ? ctx.Previous : null };
        int integratedScreens = 0;

        // MariaDB : transaction explicite sous la strategie de reprise ; en cas de relance, les compteurs repartent de leur valeur d'entree.
        int generated0 = generated, entries0 = entries, conflicts0 = conflicts.Count, stillEmpty = 0, refilled = 0;
        var written = new HashSet<DateTime>();
        await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            generated = generated0; entries = entries0; conflicts.RemoveRange(conflicts0, conflicts.Count - conflicts0); integratedScreens = 0; stillEmpty = 0; refilled = 0;
            written.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            int walked = kept;
            foreach (var hour in toGenerate)
            {
                // Une heure nouvelle ne touche pas la base avant l'ecriture de la liste : sans ce controle, un arret du serveur ne serait vu qu'a la fin de la
                // liste (des secondes, des minutes sur une longue periode), apres l'attente d'arret, verrou de generation toujours tenu (complement ADR-0011
                // du 2026-11-09). Annulee ici, la transaction n'est pas validee : la liste en cours reste telle qu'avant.
                ct.ThrowIfCancellationRequested();
                walked++;
                var (clockId, templateId) = ctx.Grid.ResolveBoth(hour, out _, out _);
                var clock = clockId is { } id ? ctx.Clocks.GetValueOrDefault(id) : null;
                var gridTemplate = templateId is { } tid ? ctx.Templates.GetValueOrDefault(tid) : null;
                // Heure vide reprise sans horloge ni modele dans la grille : elle resterait vide, elle n'est pas touchee (ni erreur chaque nuit).
                if (emptyRetried.Contains(hour) && clock is null && gridTemplate is null) { stillEmpty++; track?.Report(GenerationStep.Generating, walked, hour); continue; }
                if (emptyRetried.Contains(hour)) refilled++;
                written.Add(hour);
                var plan = generator.GenerateHour(hour, clock, gridTemplate, listId, ctx.TargetMs, screens.For(hour));
                var integrated = plan.Integrated.Select(x => x.ListId).ToList();
                plan.Conflicts.AddRange(screens.Conflicts(hour, ctx.TimeZone, integrated));
                if (listId == LogListDto.MainId) { await ApplyIntegrationAsync(db, stationId, hour, integrated, screenHours, ct); integratedScreens += integrated.Count; }
                if (existing.TryGetValue(hour, out var old))
                {
                    await db.LogEntries.Where(e => e.LogHourId == old.Id).ExecuteDeleteAsync(ct);
                    db.LogHours.Remove(old);
                    await db.SaveChangesAsync(ct);
                }
                var row = new LogHourRow
                {
                    StationId = stationId,
                    HourStartUtc = hour,
                    ClockId = clock?.Id,
                    ClockName = clock?.Name,
                    GeneratedAtUtc = DateTime.UtcNow,
                    LogListId = listId,
                    MusicTemplateId = gridTemplate?.Id,
                    MusicTemplateName = gridTemplate?.Name,
                    Version = existing.TryGetValue(hour, out var previous) ? previous.Version + 1 : 1,
                    EditedBy = options.RequestedBy ?? "génération",
                    EditedFrom = options.RequestedFrom,
                    EditedAtUtc = DateTime.UtcNow,
                    PlannedMs = plan.PlannedMs,
                    DeltaMs = plan.DeltaMs,
                    ScreensMs = plan.ScreensMs,
                    State = 0,
                    ConflictsJson = SchedulingMapping.ConflictsToJson(plan.Conflicts),
                };
                int pos = 0;
                foreach (var e in plan.Entries) row.Entries.Add(SchedulingMapping.ToRow(e, stationId, 0, pos++));
                db.LogHours.Add(row);
                conflicts.AddRange(plan.Conflicts);
                entries += plan.Entries.Count;
                generated++;
                track?.Report(GenerationStep.Generating, walked, hour);
            }
            // Une seule ecriture pour la liste (tout ou rien) : sur une longue periode, c'est l'etape la plus longue apres le tirage.
            track?.Report(GenerationStep.Saving, hours.Count);
            await db.SaveChangesAsync(ct);
            await tx.CommitAsync(ct);
        });
        sw.Stop();
        skipped += stillEmpty;
        _log.LogInformation("Génération station {Station} liste {List} : {Hours} heure(s), {Entries} élément(s), {Errors} erreur(s), {Warnings} avertissement(s) en {Sec:F2} s{Screens}{Refilled}",
            stationId, listId, generated, entries, conflicts.Count(c => c.Severity == ConflictSeverity.Error), conflicts.Count(c => c.Severity == ConflictSeverity.Warning), sw.Elapsed.TotalSeconds,
            integratedScreens > 0 ? $" ; {integratedScreens} écran(s) intégré(s) dans les heures" : "",
            refilled > 0 ? $" ; dont {refilled} heure(s) vide(s) regénérée(s)" : "");
        return (new GenerationReportDto(stationId, fromUtc, toUtc, generated, skipped, entries, conflicts, sw.Elapsed.TotalSeconds), written);
    }

    /// <param name="lockWait">Attente du verrou de generation ; null = 15 s. L'API attend moins que le delai ordinaire d'un poste (complement ADR-0011 du 2026-11-09).</param>
    public Task<GenerationReportDto> RegenerateHourAsync(int stationId, DateTime hourStartUtc, int? seed = null, int logListId = 0, CancellationToken ct = default, TimeSpan? lockWait = null)
    {
        var h = GridResolver.FloorHour(hourStartUtc);
        return GenerateAsync(stationId, h, h.AddHours(1), new GenerationOptions(true, seed, logListId, LockWait: lockWait), ct);
    }

    /// <summary>
    /// Ce qu'il faut savoir d'une heure chargee pour tirer sa suite (« Régénérer la suite », complement ADR-0011 du 2026-11-08, <see cref="PlanLoadedTailAsync"/>).
    /// <paramref name="AtMs"/> : depart de la suite depuis le debut de l'heure ; <paramref name="UntilMs"/> : son arret (depart de la premiere ligne a venir
    /// qui suit), null = la fin de l'heure. <paramref name="Aired"/> : elements diffuses, a l'antenne ou qui restent dans la playlist (element et instant) :
    /// ils comptent dans les separations et, dans l'heure, dans le plafond par categorie. <paramref name="ReplacedPlaylistIds"/> : lignes de playlist qui
    /// vont etre remplacees, hors de l'historique. <paramref name="PreviousMediaId"/> / <paramref name="PreviousMusicMediaId"/> : ce qui passe juste avant
    /// la suite. <paramref name="IntegrableScreens"/> : ecrans de l'heure entierement dans la suite, recopies a leur creneau. <paramref name="Obligations"/> :
    /// spots et infos remplaces (element, rang de l'element dans l'heure), a replacer (seul un spot ou une info tires dans une categorie peut ceder la place a
    /// un autre de la meme categorie, voir <see cref="TailPlan"/>). <paramref name="Elsewhere"/> : les autres spots et infos de
    /// l'heure, jamais tires une seconde fois. <paramref name="StopReserveMs"/> : temps garde avant l'arret pour des spots et infos (second tirage).
    /// <paramref name="NowMs"/> : l'instant present depuis le debut de l'heure : les ecrans que leur evenement inserera encore sont reserves.
    /// </summary>
    public sealed record TailRequest(int AtMs, int? UntilMs, IReadOnlyList<(long MediaItemId, DateTime AtUtc)> Aired, IReadOnlyCollection<long> ReplacedPlaylistIds,
        long? PreviousMediaId, long? PreviousMusicMediaId, IReadOnlySet<int> IntegrableScreens, IReadOnlySet<(long MediaId, int Rank)> Obligations,
        IReadOnlySet<(long MediaId, int Rank)> Elsewhere, int StopReserveMs = 0, int? Seed = null, int? NowMs = null);

    /// <summary>
    /// Suite tiree : plan (lignes de la suite, conflits), horloge et sequence que la grille donne a l'heure, tolerance de duree de la station ;
    /// <paramref name="MissingObligations"/> : spots et infos de la suite que l'horloge place a coup sur et que le tirage n'a pas replaces avant l'arret ;
    /// <paramref name="DroppedObligations"/> : spots et infos de la suite que la nouvelle horloge ne prevoit plus (ni element fixe, ni campagne, ni un autre
    /// de la meme categorie a leur place) ; <paramref name="MissingScreens"/> : ecrans de la suite que l'horloge recopie mais que le tirage n'a pas places
    /// avant l'arret ; <paramref name="DroppedScreens"/> : ceux que la nouvelle horloge ne recopie plus (aucun creneau Ecran) ; <paramref name="ScreensToCome"/> :
    /// ecrans que leur evenement inserera encore (pas encore dans la playlist), a leur instant de tir : la duree de l'heure les place comme l'antenne.
    /// </summary>
    public sealed record TailPlan(HourPlan Plan, int? ClockId, string? ClockName, int? SequenceId, string? SequenceName, TimeSpan Tolerance,
        IReadOnlyList<(long MediaId, int Rank)> MissingObligations, IReadOnlyList<(long MediaId, int Rank)> DroppedObligations, IReadOnlyList<int> MissingScreens,
        IReadOnlyList<int> DroppedScreens,
        IReadOnlyList<ScreenBreak> ScreensToCome);

    /// <summary>
    /// Tire la suite d'une heure principale deja chargee a partir de <see cref="TailRequest.AtMs"/> (« Régénérer la suite », complement ADR-0011 du
    /// 2026-11-08) : meme moteur, memes horloges, sequences, regles et historique qu'une generation, l'horloge que la grille donne maintenant a l'heure,
    /// deroulee a blanc jusqu'au point de reprise (<see cref="ResumePoint"/>). Rien n'est ecrit : l'appelant (<see cref="LogLoader"/>) verifie le
    /// resultat, remplace les lignes dans la playlist puis dans le log. L'appelant tient le verrou de generation.
    /// </summary>
    public async Task<TailPlan> PlanLoadedTailAsync(int stationId, DateTime hourStartUtc, TailRequest req, CancellationToken ct = default)
    {
        var hour = GridResolver.FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        using var db = _db();
        var ctx = await LoadContextAsync(db, stationId, hour, hour.AddHours(1), new[] { hour }, ct, LogListDto.MainId, req.ReplacedPlaylistIds);
        var counts = new Dictionary<int, int>();
        foreach (var (mediaId, at) in req.Aired)
        {
            if (ctx.Catalog.ById(mediaId) is not { } c) continue;
            ctx.History.Record(c, at);
            ctx.Catalog.Touch(c, at);
            // Plafond par categorie : seulement ce qui passe dans cette heure (pas un ajout a la main d'une heure suivante).
            if (at >= hour && at < hour.AddHours(1) && c.CategoryId is { } cat) counts[cat] = counts.GetValueOrDefault(cat) + 1;
        }
        var screens = await LoadScreensAsync(db, stationId, ctx.TimeZone, new[] { hour }, ct);
        // Ecrans dans l'heure : recopies seulement s'ils sont encore entierement a venir ; un ecran passe ou commence reste tel quel (etat « chargee »).
        var known = await LoadScreenHoursAsync(db, stationId, new[] { hour }, ctx.Catalog, ct);
        var screenHours = known.ToDictionary(kv => kv.Key, kv => kv.Value with { State = req.IntegrableScreens.Contains(kv.Key.Item1) ? ScreenIntegration.IntegratedState : 1 });
        // Deja dans l'heure ou deja inseres par leur evenement : jamais signales « non inseres ».
        var alreadyIn = known.Values.Where(s => s.State != 0).Select(s => s.ListId).ToList();
        var (clockId, templateId) = ctx.Grid.ResolveBoth(hour, out _, out _);
        var clock = clockId is { } id ? ctx.Clocks.GetValueOrDefault(id) : null;
        var gridTemplate = templateId is { } tid ? ctx.Templates.GetValueOrDefault(tid) : null;
        var generator = new LogGenerator(new GenerationContext
        {
            Catalog = ctx.Catalog,
            History = ctx.History,
            Rules = ctx.Rules,
            CategoryRules = ctx.CategoryRules,
            Templates = ctx.Templates,
            TimeZone = ctx.TimeZone,
            Campaigns = ctx.Campaigns,
            Rng = req.Seed is { } seed ? new Random(seed) : new Random(),
            ScreenHours = screenHours,
        });
        var previous = req.PreviousMediaId is { } pm ? ctx.Catalog.ById(pm) : null;
        var previousMusic = req.PreviousMusicMediaId is { } pmm ? ctx.Catalog.ById(pmm) : null;
        generator.Previous = previous ?? ctx.Previous;
        generator.PreviousMusic = previousMusic ?? (generator.Previous?.Kind == ItemKind.Music ? generator.Previous : null);
        // Spots et infos (hors ecrans) : chaque occurrence produite par le tirage prend le rang suivant de son element, dans l'ordre de l'horloge (le deroule
        // a blanc compris), comme dans le log de l'heure. Rang calcule une fois par ligne produite.
        var rankOf = new Dictionary<PlannedEntry, int>(ReferenceEqualityComparer.Instance);
        var nextRank = new Dictionary<long, int>();
        (long, int)? Occurrence(PlannedEntry e)
        {
            if (e.ScreenListId is not null || e.MediaItemId is not { } m || e.Kind is not (ItemKind.Ad or ItemKind.News)) return null;
            if (!rankOf.TryGetValue(e, out int rank))
            {
                rank = nextRank.GetValueOrDefault(m);
                nextRank[m] = rank + 1;
                rankOf[e] = rank;
            }
            return (m, rank);
        }
        // Spots et infos de la suite : a replacer (le deroule a blanc ne les laisse jamais au passe). Si le nouveau tirage ne replace pas l'un d'eux :
        //  - l'horloge le place a coup sur (element fixe d'un creneau, spot reserve par une campagne de la liste principale) : il n'a pas trouve sa place
        //    avant l'arret (MissingObligations : second tirage, sinon refus) ;
        //  - sinon, la nouvelle suite place un autre spot ou info de la meme categorie, tire dans la categorie (ni element fixe ni campagne) : rotation
        //    d'une categorie, pas une perte ;
        //  - sinon, la nouvelle horloge ne le prevoit plus (DroppedObligations) : refus, jamais de spot retire en silence.
        bool MustKeep(PlannedEntry e) => e.ScreenListId is { } list ? req.IntegrableScreens.Contains(list) : Occurrence(e) is { } o && req.Obligations.Contains(o);
        bool AlreadyThere(PlannedEntry e) => Occurrence(e) is { } o && req.Elsewhere.Contains(o);
        int atMs = Math.Clamp(req.AtMs, 0, HourTiming.HourMs);
        int? untilMs = req.UntilMs is { } u ? Math.Clamp(u, atMs, HourTiming.HourMs) : null;
        int nowMs = Math.Min(req.NowMs ?? atMs, atMs);
        var breaks = screens.For(hour, alreadyIn);
        var plan = generator.GenerateHour(hour, clock, gridTemplate, LogListDto.MainId, ctx.TargetMs, breaks,
            new ResumePoint(atMs, MustKeep, counts, untilMs, AlreadyThere, Math.Max(0, req.StopReserveMs), nowMs));
        plan.Conflicts.AddRange(screens.Conflicts(hour, ctx.TimeZone, plan.Integrated.Select(x => x.ListId).Concat(alreadyIn)));
        // Ce que l'horloge place a coup sur : les elements fixes de ses creneaux tels que l'heure les a deroules (plan.Slots : un creneau Condition y est
        // l'element fixe du cas retenu pour cette heure, complement ADR-0011 du 2026-11-11 ; un flash venu d'un cas n'est donc jamais « plus prévu par
        // l'horloge »), et les spots reserves par les campagnes de la liste principale.
        var booked = plan.Slots.Where(s => s.Kind == ClockSlotKind.Item && s.MediaItemId is not null).Select(s => s.MediaItemId!.Value)
            .Concat(ctx.Campaigns.Where(c => c.LogListId == LogListDto.MainId).Select(c => c.MediaItemId)).ToHashSet();
        var placed = plan.Entries.Select(Occurrence).OfType<(long, int)>().ToHashSet();
        var notPlaced = req.Obligations.Where(o => !placed.Contains(o)).ToList();
        var missing = notPlaced.Where(o => booked.Contains(o.MediaId)).ToList();
        var substitutes = plan.Entries
            .Where(e => e.ScreenListId is null && e.Kind is ItemKind.Ad or ItemKind.News && e.MediaItemId is { } m && !booked.Contains(m) && e.CategoryId is not null
                && Occurrence(e) is { } o && !req.Obligations.Contains(o))
            .GroupBy(e => e.CategoryId!.Value).ToDictionary(g => g.Key, g => g.Count());
        var dropped = new List<(long MediaId, int Rank)>();
        foreach (var o in notPlaced.Where(o => !booked.Contains(o.MediaId)))
        {
            if (ctx.Catalog.ById(o.MediaId)?.CategoryId is { } cat && substitutes.TryGetValue(cat, out int left) && left > 0) substitutes[cat] = left - 1;
            else dropped.Add(o);
        }
        var notCopied = req.IntegrableScreens.Where(s => plan.Integrated.All(i => i.ListId != s)).ToList();
        bool InClock(int list) => clock?.Slots.Any(s => s.Kind == ClockSlotKind.ListInsert && s.LogListId == list) == true;
        var missingScreens = notCopied.Where(InClock).ToList();
        var droppedScreens = notCopied.Where(s => !InClock(s)).ToList();
        // Ecrans que leur evenement inserera encore (tir a partir de maintenant), avant ou apres la reprise.
        var toCome = breaks.Where(b => b.OffsetMs >= nowMs).ToList();
        return new TailPlan(plan, clock?.Id, clock?.Name, gridTemplate?.Id, gridTemplate?.Name, ctx.Tolerance, missing, dropped, missingScreens, droppedScreens, toCome);
    }

    /// <summary>
    /// Horloge et sequence que la grille donne a une heure de la liste principale (noms), sans rien generer : apercu de « Régénérer la suite ». Stamp :
    /// empreinte de l'horloge et de la sequence (identifiants de leurs creneaux, recrees a chaque enregistrement) : une horloge modifiee entre l'apercu et
    /// la confirmation change le jeton de l'apercu.
    /// </summary>
    public async Task<(string? Clock, string? Sequence, string Stamp)> GridForHourAsync(int stationId, DateTime hourStartUtc, CancellationToken ct = default)
    {
        var hour = GridResolver.FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        var preview = await PreviewAsync(stationId, hour, hour.AddHours(1), LogListDto.MainId, ct);
        var row = preview.Hours.FirstOrDefault();
        using var db = _db();
        var clockSlots = row?.ClockId is { } cid ? await db.ClockSlots.AsNoTracking().Where(s => s.ClockId == cid).OrderBy(s => s.Id).Select(s => s.Id).ToListAsync(ct) : new List<int>();
        var templateSlots = row?.MusicTemplateId is { } tid ? await db.MusicTemplateSlots.AsNoTracking().Where(s => s.MusicTemplateId == tid).OrderBy(s => s.Id).Select(s => s.Id).ToListAsync(ct) : new List<int>();
        return (row?.ClockName, row?.MusicTemplateName, $"{row?.ClockId}:{string.Join(",", clockSlots)}|{row?.MusicTemplateId}:{string.Join(",", templateSlots)}");
    }

    /// <summary>
    /// Simulation d'une generation de la liste principale sur [fromUtc, toUtc[ : meme moteur, memes horloges, sequences, regles et historique, mais rien n'est ecrit, aucun verrou
    /// n'est pris et les heures existantes ne sont pas regardees. Les ecrans (listes separees) ne sont pas simules. La fabrique peut porter une
    /// transaction en cours (lot de modifications applique puis annule) : la simulation voit alors ce qu'il ecrirait.
    /// </summary>
    public async Task<List<SimulatedHour>> SimulateAsync(int stationId, DateTime fromUtc, DateTime toUtc, int? seed = null, CancellationToken ct = default)
    {
        fromUtc = GridResolver.FloorHour(DateTime.SpecifyKind(fromUtc, DateTimeKind.Utc));
        toUtc = DateTime.SpecifyKind(toUtc, DateTimeKind.Utc);
        var hours = GridResolver.HourStarts(fromUtc, toUtc).ToList();
        using var db = _db();
        var ctx = await LoadContextAsync(db, stationId, fromUtc, toUtc, hours, ct);
        var generator = new LogGenerator(new GenerationContext
        {
            Catalog = ctx.Catalog,
            History = ctx.History,
            Rules = ctx.Rules,
            CategoryRules = ctx.CategoryRules,
            Templates = ctx.Templates,
            TimeZone = ctx.TimeZone,
            Campaigns = ctx.Campaigns,
            Rng = seed is { } s ? new Random(s) : new Random(),
        })
        { Previous = ctx.Previous, PreviousMusic = ctx.Previous?.Kind == ItemKind.Music ? ctx.Previous : null };
        var result = new List<SimulatedHour>(hours.Count);
        foreach (var hour in hours)
        {
            var (clockId, templateId) = ctx.Grid.ResolveBoth(hour, out _, out _);
            var clock = clockId is { } id ? ctx.Clocks.GetValueOrDefault(id) : null;
            var gridTemplate = templateId is { } tid ? ctx.Templates.GetValueOrDefault(tid) : null;
            var plan = generator.GenerateHour(hour, clock, gridTemplate, LogListDto.MainId, ctx.TargetMs);
            result.Add(new SimulatedHour(hour, clock?.Code, gridTemplate?.Code, plan.Entries.Count, plan.Entries.Count(e => e.Kind == ItemKind.Music),
                plan.Entries.Sum(e => Math.Max(0, e.AirLengthMs)), plan.PlannedMs, plan.DeltaMs, plan.Conflicts.ToList()));
        }
        return result;
    }

    // ------------------------------------------------------------------
    // Ecrans inseres dans les heures principales (complement ADR-0011 / ADR-0020 du 2026-09-30)
    // ------------------------------------------------------------------

    /// <summary>
    /// Ecrans de chaque heure principale : listes separees, evenements actifs qui les inserent (InsertList, direct ou par RunList), heures
    /// des ecrans deja generees (leur duree planifiee), grille des listes (duree cible d'un ecran pas encore genere). Voir <see cref="ScreenPlanner"/>.
    /// </summary>
    private static async Task<ScreenPlan> LoadScreensAsync(RadioDbContext db, int stationId, TimeZoneInfo tz, IReadOnlyCollection<DateTime> hours, CancellationToken ct)
    {
        if (hours.Count == 0) return new ScreenPlan();
        var lists = await db.LogLists.AsNoTracking().Where(l => l.StationId == stationId).ToListAsync(ct);
        if (lists.Count == 0) return new ScreenPlan();
        DateTime lo = hours.Min(), hi = hours.Max().AddHours(1);
        var events = new List<Radio.Automation.Actions.ScheduledEvent>();
        foreach (var row in await db.Events.AsNoTracking().Where(e => e.StationId == stationId && e.IsEnabled).ToListAsync(ct))
        {
            try { events.Add(Actions.EventService.ToEvent(row)); }
            catch (Exception ex) when (ex is FormatException or System.Xml.XmlException or InvalidOperationException) { } // illisible : il ne part pas non plus a l'antenne
        }
        var named = new Dictionary<string, Radio.Automation.Actions.ActionList>(StringComparer.OrdinalIgnoreCase);
        foreach (var row in await db.ActionLists.AsNoTracking().Where(l => l.StationId == stationId).ToListAsync(ct))
        {
            try { named[row.Name] = Radio.Automation.Actions.ActionList.FromXml(row.Xml); }
            catch (Exception ex) when (ex is FormatException or System.Xml.XmlException or InvalidOperationException) { }
        }
        var listIds = lists.Select(l => l.Id).ToList();
        var screenHours = (await db.LogHours.AsNoTracking().Where(h => h.StationId == stationId && listIds.Contains(h.LogListId) && h.HourStartUtc >= lo && h.HourStartUtc < hi)
                .Select(h => new { h.LogListId, h.HourStartUtc, h.PlannedMs, Count = h.Entries.Count() }).ToListAsync(ct))
            .ToDictionary(h => (h.LogListId, h.HourStartUtc), h => (h.PlannedMs, h.Count));
        var grid = await db.GridAssignments.AsNoTracking().Where(g => g.StationId == stationId && listIds.Contains(g.LogListId)).ToListAsync(ct);
        var exceptions = await db.GridExceptions.AsNoTracking().Where(g => g.StationId == stationId && listIds.Contains(g.LogListId)).ToListAsync(ct);
        var resolvers = lists.ToDictionary(l => l.Id, l => new GridResolver(tz, grid.Where(g => g.LogListId == l.Id), exceptions.Where(x => x.LogListId == l.Id)));
        return ScreenPlanner.Plan(hours, tz, lists.Select(l => new ScreenList(l.Id, l.Code, l.Name, l.TargetMs)).ToList(), ScreenPlanner.FromEvents(events, named), screenHours,
            (listId, hour) => resolvers.TryGetValue(listId, out var r) && r.Resolve(hour, out _) is not null);
    }

    /// <summary>
    /// Heures des ecrans (listes separees) aux heures donnees, telles que les creneaux Ecran les recopient (complement ADR-0011 du 2026-09-30) :
    /// lignes dans l'ordre (avec leur candidat du catalogue si fourni), code et nom de la liste, etat de l'heure.
    /// </summary>
    private static async Task<Dictionary<(int, DateTime), ScreenHour>> LoadScreenHoursAsync(RadioDbContext db, int stationId, IReadOnlyCollection<DateTime> hours, MediaCatalog? catalog, CancellationToken ct)
    {
        var map = new Dictionary<(int, DateTime), ScreenHour>();
        if (hours.Count == 0) return map;
        var lists = await db.LogLists.AsNoTracking().Where(l => l.StationId == stationId).ToDictionaryAsync(l => l.Id, ct);
        if (lists.Count == 0) return map;
        DateTime lo = hours.Min(), hi = hours.Max().AddHours(1);
        var wanted = hours.ToHashSet();
        var rows = await db.LogHours.AsNoTracking().Include(h => h.Entries)
            .Where(h => h.StationId == stationId && h.LogListId != LogListDto.MainId && h.HourStartUtc >= lo && h.HourStartUtc < hi).ToListAsync(ct);
        foreach (var h in rows)
        {
            if (!wanted.Contains(h.HourStartUtc) || !lists.TryGetValue(h.LogListId, out var list)) continue;
            var entries = h.Entries.OrderBy(e => e.Position).Select(e => PlannedEntry.From(e, e.MediaItemId is { } mid ? catalog?.ById(mid) : null)).ToList();
            map[(h.LogListId, h.HourStartUtc)] = new ScreenHour(h.LogListId, list.Code, list.Name, entries, h.State,
                RemovedByHand(h) ? h.EditedBy ?? "opérateur" : null, RemovedByHand(h) ? h.EditedAtUtc : null);
        }
        return map;
    }

    /// <summary>
    /// Marque les heures d'ecran de <paramref name="hourStartUtc"/> : integrees (etat 2) celles dont les lignes sont dans l'heure principale,
    /// planifiees (0) les anciennes integrees qui n'y sont plus (horloge sans creneau Ecran, import, ecran retire) — leur evenement les
    /// insere alors comme avant. Une heure deja chargee (1) ne bouge pas.
    /// </summary>
    private static async Task ApplyIntegrationAsync(RadioDbContext db, int stationId, DateTime hourStartUtc, IReadOnlyCollection<int> integrated, IReadOnlyDictionary<(int, DateTime), ScreenHour>? known, CancellationToken ct)
    {
        var ids = integrated.ToList();
        if (known is not null)
        {
            // Rien a changer (cas courant) : pas de requete.
            var here = known.Where(kv => kv.Key.Item2 == hourStartUtc).Select(kv => kv.Value).ToList();
            bool needed = ids.Any(i => here.FirstOrDefault(s => s.ListId == i) is not { State: ScreenIntegration.IntegratedState })
                || here.Any(s => s.State == ScreenIntegration.IntegratedState && !ids.Contains(s.ListId));
            if (!needed) return;
        }
        await db.LogHours.Where(h => h.StationId == stationId && h.HourStartUtc == hourStartUtc && h.LogListId != LogListDto.MainId && h.State == ScreenIntegration.IntegratedState && !ids.Contains(h.LogListId))
            .ExecuteUpdateAsync(u => u.SetProperty(h => h.State, 0), ct);
        if (ids.Count > 0)
            await db.LogHours.Where(h => h.StationId == stationId && h.HourStartUtc == hourStartUtc && ids.Contains(h.LogListId) && h.State == 0)
                .ExecuteUpdateAsync(u => u.SetProperty(h => h.State, ScreenIntegration.IntegratedState), ct);
    }

    /// <summary>
    /// Voix enregistrees des heures donnees (complement ADR-0014 du 2026-11-02), par heure : nombre et resume lisible (« 2 emplacements remplis,
    /// 1 voix libre »). Une seule requete ; heures sans voix absentes.
    /// </summary>
    /// <summary>Heures sans aucune ligne, ni chargees ni modifiees a la main : a regenerer meme quand on n'ecrase rien.</summary>
    private static async Task<HashSet<long>> EmptyHourIdsAsync(RadioDbContext db, IEnumerable<LogHourRow> rows, CancellationToken ct)
    {
        var ids = rows.Where(r => r.State == 0 && !r.IsManuallyEdited).Select(r => r.Id).ToList();
        if (ids.Count == 0) return new HashSet<long>();
        var filled = await db.LogEntries.Where(e => ids.Contains(e.LogHourId)).Select(e => e.LogHourId).Distinct().ToListAsync(ct);
        return ids.Except(filled).ToHashSet();
    }

    private static async Task<Dictionary<long, (int Count, string What)>> RecordedVoicesAsync(RadioDbContext db, IReadOnlyCollection<long> hourIds, CancellationToken ct)
    {
        if (hourIds.Count == 0) return new Dictionary<long, (int, string)>();
        var rows = await db.LogEntries.AsNoTracking().Where(e => hourIds.Contains(e.LogHourId)).Where(VoiceSlotColumns.RecordedVoice)
            .Select(e => new { e.LogHourId, Slot = e.VoiceSlotMs != null, Voice = e.Kind == ItemKind.Voicetrack && e.MediaItemId != null, Over = e.OverlayFilePath != null && e.OverlayFilePath != "" })
            .ToListAsync(ct);
        return rows.GroupBy(r => r.LogHourId).ToDictionary(g => g.Key, g =>
        {
            int slots = g.Count(r => r.Slot), free = g.Count(r => !r.Slot && r.Voice), over = g.Count(r => r.Over);
            var parts = new List<string>(3);
            if (slots > 0) parts.Add(slots == 1 ? "1 emplacement rempli" : $"{slots} emplacements remplis");
            if (free > 0) parts.Add(free == 1 ? "1 voix libre" : $"{free} voix libres");
            if (over > 0) parts.Add(over == 1 ? "1 voix posée" : $"{over} voix posées");
            return (slots + free + over, string.Join(", ", parts));
        });
    }

    /// <summary>Listes d'ecran dont des lignes sont dans l'heure principale (creneaux Ecran).</summary>
    private static List<int> IntegratedLists(IEnumerable<PlannedEntry> lines) => lines.Where(e => e.ScreenListId is not null).Select(e => e.ScreenListId!.Value).Distinct().ToList();

    /// <summary>Reecrit les lignes d'une heure : lignes conservees mises a jour, nouvelles ajoutees, disparues supprimees.</summary>
    private static void Rewrite(RadioDbContext db, LogHourRow hour, IReadOnlyList<PlannedEntry> list, int stationId)
    {
        var byId = hour.Entries.ToDictionary(r => r.Id);
        int pos = 0;
        foreach (var e in list)
        {
            if (e.RowId is { } rid && byId.Remove(rid, out var row)) SchedulingMapping.Apply(row, e, pos++);
            else hour.Entries.Add(SchedulingMapping.ToRow(e, stationId, hour.Id, pos++));
        }
        foreach (var orphan in byId.Values) { hour.Entries.Remove(orphan); db.LogEntries.Remove(orphan); }
    }

    /// <summary>
    /// Recalcule la duree des heures principales planifiees (non chargees) de [fromUtc, toUtc[ avec les ecrans actuels, sans en changer la
    /// version : heures projetees, duree, ecart, conflits de duree et d'ecran. Les copies des ecrans integres par un creneau Ecran suivent leur
    /// ecran (regenere ou edite apres la principale : lignes remplacees ; ecran disparu : copies retirees, c'est ecrit) ; les autres lignes ne
    /// changent pas. Appele apres la generation ou l'edition d'un ecran : l'ecart affiche au poste dit alors la verite.
    /// </summary>
    public async Task<int> RetimeMainHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, IReadOnlySet<DateTime>? except = null, CancellationToken ct = default)
    {
        using var db = _db();
        return await RetimeMainHoursAsync(db, stationId, fromUtc, toUtc, except, ct);
    }

    /// <summary>Meme recalcul sur un contexte donne : dans la transaction d'une edition d'ecran (<see cref="EditAsync"/>), l'heure principale suit dans le meme commit.</summary>
    private static async Task<int> RetimeMainHoursAsync(RadioDbContext db, int stationId, DateTime fromUtc, DateTime toUtc, IReadOnlySet<DateTime>? except, CancellationToken ct)
    {
        var rows = await db.LogHours.Include(h => h.Entries)
            .Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.State == 0 && h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc).ToListAsync(ct);
        if (except is not null) rows.RemoveAll(h => except.Contains(h.HourStartUtc));
        if (rows.Count == 0) return 0;
        var station = await db.Stations.AsNoTracking().FirstAsync(s => s.Id == stationId, ct);
        var tz = GridResolver.FindTimeZone(station.TimeZone);
        var rules = await db.RotationRules.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct) ?? new RotationRules { StationId = stationId };
        var tolerance = TimeSpan.FromSeconds(Math.Max(0, rules.HourToleranceSec));
        var hourStarts = rows.Select(h => h.HourStartUtc).ToList();
        var screens = await LoadScreensAsync(db, stationId, tz, hourStarts, ct);
        var screenHours = await LoadScreenHoursAsync(db, stationId, hourStarts, null, ct);
        int changed = 0;
        var integrations = new List<(DateTime Hour, List<int> Lists)>();
        foreach (var hour in rows)
        {
            ct.ThrowIfCancellationRequested(); // rien n'est ecrit avant la fin de la boucle : un arret s'entend tout de suite
            var lines = hour.Entries.OrderBy(e => e.Position).ToList();
            var list = lines.Select(r => PlannedEntry.From(r)).ToList();
            var conflicts = SchedulingMapping.ConflictsFromJson(hour.ConflictsJson).Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun
                or ScheduleConflictKind.MarkerGap or ScheduleConflictKind.MarkerOverrun or ScheduleConflictKind.ScreenNotInserted)).ToList();
            // Copies des ecrans integres : a jour de leur ecran.
            bool linesChanged = false;
            foreach (int lid in IntegratedLists(list))
            {
                var screen = screenHours.GetValueOrDefault((lid, hour.HourStartUtc));
                string name = list.First(e => e.ScreenListId == lid).ScreenName ?? $"liste n° {lid}";
                if (!ScreenIntegration.Refresh(list, lid, screen)) continue;
                linesChanged = true;
                if (list.Any(e => e.ScreenListId == lid)) continue;
                if (screen is { State: not 1, Entries.Count: 0, EditedBy: { } by })
                {
                    // Retrait voulu (« Retirer l'écran de cette heure », dernier spot retire) : une information, pas un avertissement.
                    var at = TimeZoneInfo.ConvertTimeFromUtc(screen.EditedAtUtc ?? DateTime.UtcNow, tz);
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Info, hour.HourStartUtc, null,
                        $"Écran « {name} » retiré de l'heure à la main par {by} le {at:dd/MM} à {at:HH:mm} : sa place est rendue à l'heure.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Info), $"liste #{lid} · heure de l'écran vidée à la main · copies retirées"));
                }
                else
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Warning, hour.HourStartUtc, null,
                        $"L'écran « {name} » n'a plus de lignes à cette heure (vide, supprimé ou déjà passé à l'antenne) : ses lignes ont été retirées de l'heure.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ScreenMissing, ConflictSeverity.Warning), $"liste #{lid} · copies retirées au recalcul"));
            }
            var integrated = IntegratedLists(list);
            integrations.Add((hour.HourStartUtc, integrated));
            var mine = screens.For(hour.HourStartUtc, integrated);
            var (planned, delta) = HourTiming.Apply(hour.HourStartUtc, list, tolerance, conflicts, HourTiming.HourMs, tz, mine);
            if (hour.IsFree) FreeHourDuration(hour.HourStartUtc, planned, conflicts, tz);
            conflicts.AddRange(screens.Conflicts(hour.HourStartUtc, tz, integrated));
            int screensMs = ScreenTimeline.Total(mine);
            string json = SchedulingMapping.ConflictsToJson(conflicts);
            if (!linesChanged && planned == hour.PlannedMs && delta == hour.DeltaMs && screensMs == hour.ScreensMs && json == hour.ConflictsJson) continue;
            if (linesChanged) Rewrite(db, hour, list, stationId);
            else for (int i = 0; i < lines.Count; i++) lines[i].ScheduledAtUtc = list[i].ScheduledAtUtc;
            hour.PlannedMs = planned; hour.DeltaMs = delta; hour.ScreensMs = screensMs; hour.ConflictsJson = json;
            changed++;
        }
        if (changed > 0) await db.SaveChangesAsync(ct);
        // Les heures sont ecrites : les marques d'integration des ecrans suivent jusqu'au bout (un arret ici laisserait un ecran insere deux fois).
        foreach (var (h, lists) in integrations) await ApplyIntegrationAsync(db, stationId, h, lists, screenHours, CancellationToken.None);
        return changed;
    }

    /// <summary>Apercu avant generation : pour chaque heure de la periode, ce qui existe (etat, edition manuelle) et l'horloge que la grille donnerait.</summary>
    public async Task<GenerationPreviewDto> PreviewAsync(int stationId, DateTime fromUtc, DateTime toUtc, int logListId = 0, CancellationToken ct = default)
    {
        fromUtc = GridResolver.FloorHour(DateTime.SpecifyKind(fromUtc, DateTimeKind.Utc));
        toUtc = DateTime.SpecifyKind(toUtc, DateTimeKind.Utc);
        using var db = _db();
        var station = await db.Stations.AsNoTracking().FirstOrDefaultAsync(s => s.Id == stationId, ct) ?? throw new ArgumentException($"Station #{stationId} inconnue");
        var tz = GridResolver.FindTimeZone(station.TimeZone);
        var grid = await db.GridAssignments.AsNoTracking().Where(g => g.StationId == stationId && g.LogListId == logListId).ToListAsync(ct);
        var exceptions = await db.GridExceptions.AsNoTracking().Where(g => g.StationId == stationId && g.LogListId == logListId).ToListAsync(ct);
        var clocks = await db.Clocks.AsNoTracking().Where(c => c.StationId == stationId).ToDictionaryAsync(c => c.Id, c => c.Name, ct);
        var sequences = await db.MusicTemplates.AsNoTracking().Where(t => t.StationId == stationId).ToDictionaryAsync(t => t.Id, t => t.Name, ct);
        var existing = await db.LogHours.AsNoTracking().Where(h => h.StationId == stationId && h.LogListId == logListId && h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc)
            .Select(h => new { h.HourStartUtc, h.State, h.IsManuallyEdited }).ToDictionaryAsync(h => h.HourStartUtc, ct);
        var resolver = new GridResolver(tz, grid, exceptions);
        var rows = new List<GenerationPreviewHourDto>();
        foreach (var h in GridResolver.HourStarts(fromUtc, toUtc))
        {
            var (clockId, templateId) = resolver.ResolveBoth(h, out _, out var note);
            var ex = existing.GetValueOrDefault(h);
            rows.Add(new GenerationPreviewHourDto(h, clockId, clockId is { } c ? clocks.GetValueOrDefault(c) : null, ex is not null, ex?.State ?? -1, ex?.IsManuallyEdited ?? false, note,
                templateId, templateId is { } t ? sequences.GetValueOrDefault(t) : null));
        }
        return new GenerationPreviewDto(stationId, logListId, fromUtc, toUtc, rows);
    }

    // ------------------------------------------------------------------
    // Lecture
    // ------------------------------------------------------------------

    public async Task<LogHourDto?> GetHourAsync(int stationId, DateTime hourStartUtc, int logListId = 0, CancellationToken ct = default)
    {
        using var db = _db();
        var h = GridResolver.FloorHour(hourStartUtc);
        var row = await db.LogHours.AsNoTracking().Include(x => x.Entries).FirstOrDefaultAsync(x => x.StationId == stationId && x.LogListId == logListId && x.HourStartUtc == h, ct);
        return row is null ? null : SchedulingMapping.ToDto(row);
    }

    public async Task<List<LogHourDto>> GetHoursAsync(int stationId, DateTime fromUtc, DateTime toUtc, bool includeEntries = false, int logListId = 0, CancellationToken ct = default)
    {
        using var db = _db();
        var q = db.LogHours.AsNoTracking().Where(h => h.StationId == stationId && h.LogListId == logListId && h.HourStartUtc >= fromUtc && h.HourStartUtc < toUtc);
        if (includeEntries) q = q.Include(h => h.Entries);
        return (await q.OrderBy(h => h.HourStartUtc).ToListAsync(ct)).Select(h => SchedulingMapping.ToDto(h, includeEntries)).ToList();
    }

    // ------------------------------------------------------------------
    // Editeur de log (heures planifiees, non chargees)
    // ------------------------------------------------------------------

    /// <summary>Remplace une ligne : par un element precis, ou par un nouveau tirage dans la source du creneau (regles respectees vis-a-vis du reste du log).</summary>
    public Task<LogHourDto> ReplaceEntryAsync(int stationId, long entryId, long? mediaItemId = null, int? seed = null, CancellationToken ct = default, string? editedBy = null, string? editedFrom = null,
        LoadedHourEdit? loaded = null)
        => EditAsync(stationId, entryId, null, async (db, ctx, hour, list, index) =>
        {
            var old = list[index];
            Candidate? replacement;
            string? note;
            if (old.Candidate is { } oc) { ctx.History.Forget(oc, old.ScheduledAtUtc); }
            if (mediaItemId is { } mid)
            {
                replacement = ctx.Catalog.ById(mid) ?? throw new ArgumentException($"Élément #{mid} introuvable, désactivé ou en doublon");
                note = "remplacé à la main";
            }
            else
            {
                PickSource source = new();
                if (old.ClockSlotId is { } sid)
                {
                    var slot = await db.ClockSlots.AsNoTracking().FirstOrDefaultAsync(s => s.Id == sid, ct);
                    if (slot is not null && slot.Kind is ClockSlotKind.Pick or ClockSlotKind.Fill && !slot.Source.IsEmpty) source = slot.Source;
                    else if (slot is { Kind: ClockSlotKind.Condition }) source = await ConditionSourceAsync(db, slot, hour.HourStartUtc, ctx, ct) ?? source;
                }
                if (source.IsEmpty && old.CategoryId is { } cat) source = new PickSource { CategoryId = cat };
                var selector = new RotationSelector(ctx.Catalog, ctx.History, ctx.Rules, ctx.CategoryRules, seed is { } s ? new Random(s) : new Random());
                var at = old.ScheduledAtUtc;
                var previous = index > 0 ? list[index - 1].Candidate : null;
                var outcome = selector.Pick(new PickRequest(source, at, TimeZoneInfo.ConvertTimeFromUtc(at, ctx.TimeZone), null, previous, null, old.MediaItemId));
                if (!outcome.Success) throw new InvalidOperationException($"Aucun remplaçant : {outcome.Failure}");
                replacement = outcome.Item!;
                note = outcome.RelaxLevel > 0 ? "remplacé : " + outcome.RelaxedRules : "remplacé";
            }
            var e = PlannedEntry.From(replacement);
            if (hour.State == 1 && e.Kind == ItemKind.Voicetrack) throw new InvalidOperationException(LoadedHourEdit.NoVoice);
            e.Timing = old.Timing; e.FixedTimeUtc = old.FixedTimeUtc; e.ClockSlotId = old.ClockSlotId; e.SourceLabel = old.SourceLabel; e.Note = note;
            // La voix posee etait calee sur l'ancien titre (complement ADR-0014 du 2026-10-01) : elle ne suit pas le remplacant.
            if (old.Overlay is not null) e.Note = note + " · voix posée retirée";
            list[index] = e;
            PlannedEntry.RestoreRevised(list, old); // emplacement voice track remplace : son precedent retrouve ses marqueurs
        }, ct: ct, editedBy: editedBy, editedFrom: editedFrom, loaded: loaded);

    public Task<LogHourDto> RemoveEntryAsync(int stationId, long entryId, CancellationToken ct = default, string? editedBy = null, string? editedFrom = null, LoadedHourEdit? loaded = null)
        => EditAsync(stationId, entryId, null, (db, ctx, hour, list, index) =>
        {
            RemoveLine(list, index);
            return Task.CompletedTask;
        }, ct: ct, editedBy: editedBy, editedFrom: editedFrom, loaded: loaded);

    /// <summary>
    /// Retire la ligne d'indice <paramref name="index"/> (« Retirer », une ligne ou plusieurs) : un emplacement voice track rempli rend ses marqueurs a
    /// son precedent ; une heure fixe portee par la ligne retiree passe a la suivante (si elle n'en a pas) : le repere de l'horloge ne disparait pas.
    /// </summary>
    internal static PlannedEntry RemoveLine(List<PlannedEntry> list, int index)
    {
        var removed = list[index];
        list.RemoveAt(index);
        PlannedEntry.RestoreRevised(list, removed);
        if (removed.Timing != EntryTiming.Normal && index < list.Count && list[index].Timing == EntryTiming.Normal)
        {
            list[index].Timing = removed.Timing;
            list[index].FixedTimeUtc = removed.FixedTimeUtc;
        }
        return removed;
    }

    public Task<LogHourDto> InsertEntryAsync(int stationId, DateTime hourStartUtc, int position, long mediaItemId, int logListId = 0, CancellationToken ct = default, string? editedBy = null, string? editedFrom = null,
        LoadedHourEdit? loaded = null)
        => EditAsync(stationId, null, GridResolver.FloorHour(hourStartUtc), (db, ctx, hour, list, _) =>
        {
            var c = ctx.Catalog.ById(mediaItemId) ?? throw new ArgumentException($"Élément #{mediaItemId} introuvable, désactivé ou en doublon");
            var e = PlannedEntry.From(c);
            e.Note = "ajouté à la main";
            if (hour.State == 1 && e.Kind == ItemKind.Voicetrack) throw new InvalidOperationException(LoadedHourEdit.NoVoice);
            list.Insert(OutsideScreen(list, Math.Clamp(position, 0, list.Count)), e); // jamais au milieu d'un ecran integre
            return Task.CompletedTask;
        }, logListId, ct, editedBy, editedFrom, loaded: loaded);

    public Task<LogHourDto> MoveEntryAsync(int stationId, long entryId, int newPosition, CancellationToken ct = default, string? editedBy = null, string? editedFrom = null, LoadedHourEdit? loaded = null)
        => EditAsync(stationId, entryId, null, (db, ctx, hour, list, index) =>
        {
            var e = list[index];
            list.RemoveAt(index);
            // L'heure fixe reste attachee a la position, pas a l'element deplace.
            if (e.Timing != EntryTiming.Normal)
            {
                if (index < list.Count && list[index].Timing == EntryTiming.Normal) { list[index].Timing = e.Timing; list[index].FixedTimeUtc = e.FixedTimeUtc; }
                e.Timing = EntryTiming.Normal; e.FixedTimeUtc = null;
            }
            list.Insert(OutsideScreen(list, Math.Clamp(newPosition, 0, list.Count), before: newPosition < index), e);
            return Task.CompletedTask;
        }, ct: ct, editedBy: editedBy, editedFrom: editedFrom, loaded: loaded);

    // ------------------------------------------------------------------
    // Heure libre et retrait d'un ecran (contrat 1.29, complement ADR-0011 du 2026-11-11)
    // ------------------------------------------------------------------

    /// <summary>
    /// Marque (ou demarque) une heure planifiee de la liste principale comme heure libre : elle passera en entier, rien n'y sera coupe ni saute, meme
    /// au-dela de 60:00, et l'heure suivante reprendra calee sur l'heure a sa fin (<see cref="LogLoader"/>). Au marquage, ses heures fixes et souples
    /// internes sont retirees (sa premiere ligne garde son top) ; demarquee, elle redevient une heure ordinaire, les heures retirees ne reviennent pas.
    /// Son conflit de duree devient une information (« Heure libre : elle dure 63:20… »). Edition auditee comme les autres (version, auteur, poste).
    /// Refus (InvalidOperationException, 409) : heure chargee dans la playlist d'antenne, ou passee ; ArgumentException : heure pas encore generee.
    /// Deja dans l'etat demande : rien n'est ecrit.
    /// </summary>
    public async Task<LogHourDto> SetHourFreeAsync(int stationId, DateTime hourStartUtc, bool isFree, DateTime nowUtc, string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        var h = GridResolver.FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        using (var db = _db())
        {
            var row = await db.LogHours.AsNoTracking().Include(x => x.Entries)
                .FirstOrDefaultAsync(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h, ct)
                ?? throw new ArgumentException("Cette heure n'est pas encore générée : générez la programmation d'abord.");
            var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
            string label = TimeZoneInfo.ConvertTimeFromUtc(h, tz).ToString("HH", System.Globalization.CultureInfo.InvariantCulture) + " h";
            // Chargee : la station qui tient la playlist s'en charge (LogLoader.SetLoadedHourFreeAsync, contrat 1.31) ; sans elle, le refus d'avant.
            if (row.State == 1)
                throw new LoadedHourFreeException($"L'heure de {label} est déjà chargée dans la playlist d'antenne : elle ne peut plus être {(isFree ? "marquée" : "démarquée")} heure libre.");
            if (h.AddHours(1) <= nowUtc) throw new InvalidOperationException($"L'heure de {label} est passée : elle ne peut plus être {(isFree ? "marquée" : "démarquée")} heure libre.");
            if (row.IsFree == isFree) return SchedulingMapping.ToDto(row);
            // L'heure suivante deja chargee (« Charger une heure » en avance) : son chargement n'a pas pu tenir compte de l'heure libre. Refus plutot qu'un
            // recalage d'une heure que l'operateur a placee lui-meme.
            if (isFree && await db.LogHours.AsNoTracking().AnyAsync(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h.AddHours(1) && x.State == 1, ct))
                throw new InvalidOperationException($"L'heure qui suit celle de {label} est déjà chargée dans la playlist d'antenne : {label} ne peut plus être marquée heure libre. "
                    + "Retirez d'abord l'heure suivante de la playlist (elle reviendra à son heure), puis marquez celle-ci.");
        }
        return await EditAsync(stationId, null, h, (db, ctx, hour, list, _) =>
        {
            hour.IsFree = isFree; // EditAsync retire ensuite les heures fixes internes d'une heure libre et recalcule sa duree
            return Task.CompletedTask;
        }, LogListDto.MainId, ct, editedBy, editedFrom);
    }

    /// <summary>Ce que « Retirer l'écran de cette heure » a fait : l'heure principale a jour, le nom de l'ecran, ses lignes retirees (« Artiste - Titre »).</summary>
    public sealed record ScreenRemoval(LogHourDto Hour, string ScreenName, IReadOnlyList<string> Removed);

    /// <summary>
    /// « Retirer l'écran de cette heure » (toute heure planifiee, libre ou non) : l'heure de l'ecran <paramref name="listId"/> est videe dans sa liste
    /// (edition « modifiée à la main », comme l'editeur de l'ecran) ; le reste suit par le chemin habituel : les copies de l'ecran quittent l'heure
    /// principale (<see cref="RetimeMainHoursAsync"/>), son heure n'est plus integree, son evenement InsertList n'insere plus rien et le temps qui lui
    /// etait reserve est rendu. Vider seulement les copies de l'heure principale ne suffirait pas : l'ecran serait rendu a son evenement et reviendrait.
    /// Les autres heures de l'ecran et les campagnes ne changent pas (la reservation d'un spot retire reste, le releve compte un passage de moins).
    /// Refus (InvalidOperationException, 409) : heure principale chargee ou passee, ecran deja passe a l'antenne. Ecran deja vide : rien n'est ecrit.
    /// </summary>
    public async Task<ScreenRemoval> RemoveScreenFromHourAsync(int stationId, DateTime hourStartUtc, int listId, DateTime nowUtc, string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        if (listId == LogListDto.MainId) throw new ArgumentException("La liste principale n'est pas un écran.");
        var h = GridResolver.FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        string name;
        List<string> removed;
        using (var db = _db())
        {
            var list = await db.LogLists.AsNoTracking().FirstOrDefaultAsync(l => l.StationId == stationId && l.Id == listId, ct) ?? throw new ArgumentException($"Écran n° {listId} inconnu.");
            name = list.Name;
            var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
            string label = TimeZoneInfo.ConvertTimeFromUtc(h, tz).ToString("HH", System.Globalization.CultureInfo.InvariantCulture) + " h";
            var main = await db.LogHours.AsNoTracking().FirstOrDefaultAsync(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h, ct)
                ?? throw new ArgumentException($"L'heure de {label} n'est pas encore générée.");
            if (h.AddHours(1) <= nowUtc) throw new InvalidOperationException($"L'heure de {label} est passée.");
            var screen = await db.LogHours.AsNoTracking().Include(x => x.Entries).FirstOrDefaultAsync(x => x.StationId == stationId && x.LogListId == listId && x.HourStartUtc == h, ct);
            if (main.State == 1)
                throw new InvalidOperationException(screen?.State == ScreenIntegration.IntegratedState
                    ? $"L'heure de {label} est déjà chargée dans la playlist d'antenne : les lignes de l'écran « {name} » y sont déjà, retirez-les de la playlist d'antenne."
                    : $"L'heure de {label} est déjà chargée dans la playlist d'antenne : l'écran « {name} » ne se retire plus d'ici. S'il y est déjà inséré par son événement, "
                      + "retirez ses lignes de la playlist d'antenne.");
            if (screen is not null && screen.State == 1)
                throw new InvalidOperationException($"L'écran « {name} » de {label} est déjà passé à l'antenne (inséré par son événement) : il ne peut plus être retiré de l'heure.");
            removed = screen?.Entries.OrderBy(e => e.Position).Select(e => MediaDeleteRules.Label(e.Artist, e.Title)).ToList() ?? new List<string>();
        }
        // Ecran et heure principale ecrits d'un seul tenant : le chargeur ne peut plus charger l'heure entre les deux.
        if (removed.Count > 0)
            await EditAsync(stationId, null, h, (db, ctx, hour, lines, _) =>
            {
                lines.Clear();
                AddScreenRemovedNote(hour, ctx.TimeZone, editedBy);
                return Task.CompletedTask;
            }, listId, ct, editedBy, editedFrom, claimMain: true, markMain: true);
        var hourDto = await GetHourAsync(stationId, h, LogListDto.MainId, ct) ?? throw new ArgumentException("Heure principale introuvable.");
        _log.LogInformation("Écran {Screen} retiré de l'heure {Hour:HH:mm} UTC par {By} : {N} ligne(s)", name, h, editedBy ?? "opérateur", removed.Count);
        return new ScreenRemoval(hourDto, name, removed);
    }

    // ------------------------------------------------------------------
    // Ecrans dans une heure du LOG (contrat 1.34, complement ADR-0026 du 2026-11-17)
    // ------------------------------------------------------------------

    /// <summary>Ce que « Retirer de l'écran » a fait : l'heure principale a jour, l'ecran, la ligne retiree (« Artiste - Titre »), sa campagne, et si l'ecran est vide ensuite.</summary>
    public sealed record ScreenLineRemoval(LogHourDto Hour, string ScreenName, string Removed, string? Campaign, bool ScreenEmptied);

    /// <summary>
    /// Retire une ligne (un spot) d'un ecran integre depuis l'heure principale, sans passer par la liste de l'ecran. <paramref name="entryId"/> est la
    /// copie dans l'heure principale ; la ligne retiree dans l'heure de l'ecran est celle du MEME RANG (jamais une recherche par element : un spot peut
    /// figurer deux fois), apres verification que les copies sont a jour (<see cref="ScreenIntegration.SameContent"/>) : l'ordre des copies et de
    /// l'heure d'ecran reste identique, le rapprochement du chargeur (copie k = ligne k, facturation) reste juste. Ecran et heure principale sont ecrits
    /// d'un seul tenant (<see cref="EditAsync"/>, les deux heures prises) ; les deux passent « modifiées à la main ». Une heure fixe portee par la ligne
    /// passe a la suivante. La reservation de la campagne reste (le releve compte un passage de moins) ; une note est posee dans l'heure de l'ecran.
    /// Refus : ArgumentException (400) heure principale absente ; KeyNotFoundException (404) copie absente ou d'un autre ecran ; InvalidOperationException
    /// (409) heure passee ou chargee, ecran deja passe a l'antenne, copies differentes de l'ecran.
    /// </summary>
    public async Task<ScreenLineRemoval> RemoveScreenLineFromHourAsync(int stationId, DateTime hourStartUtc, int listId, long entryId, DateTime nowUtc, string? editedBy = null,
        string? editedFrom = null, CancellationToken ct = default)
    {
        var (h, name, label) = await ScreenInHourGuardAsync(stationId, hourStartUtc, listId, nowUtc, "retiré", ct);
        string removed = "";
        string? campaign = null;
        bool emptied = false;
        await EditAsync(stationId, null, h, async (db, ctx, hour, lines, _) =>
        {
            // Lu dans la transaction, apres la prise des deux heures : ce que le chargeur verrait.
            var copies = await db.LogEntries.AsNoTracking()
                .Where(e => e.StationId == stationId && e.ScreenListId == listId && e.LogHour!.LogListId == LogListDto.MainId && e.LogHour.HourStartUtc == h)
                .OrderBy(e => e.Position).ToListAsync(ct);
            int k = copies.FindIndex(e => e.Id == entryId);
            if (k < 0) throw new KeyNotFoundException($"Cette ligne n'est plus dans l'écran « {name} » de {label} : relisez l'heure.");
            if (!ScreenIntegration.SameContent(copies.ConvertAll(r => PlannedEntry.From(r)), lines))
                throw new InvalidOperationException($"L'écran « {name} » de {label} a changé depuis la dernière mise à jour de l'heure : relisez l'heure, puis recommencez.");
            var gone = lines[k];
            lines.RemoveAt(k);
            PlannedEntry.RestoreRevised(lines, gone);
            if (gone.Timing != EntryTiming.Normal && k < lines.Count && lines[k].Timing == EntryTiming.Normal)
            {
                lines[k].Timing = gone.Timing;
                lines[k].FixedTimeUtc = gone.FixedTimeUtc;
            }
            removed = MediaDeleteRules.Label(gone.Artist, gone.Title);
            campaign = CampaignOf(gone.SourceLabel);
            emptied = lines.Count == 0;
            if (emptied) AddScreenRemovedNote(hour, ctx.TimeZone, editedBy); // dernier spot : comme « Retirer l'écran de cette heure »
            // Note gardee dans l'heure de l'ecran (audit lisible au poste) : la reservation reste, ce passage ne sera pas diffuse.
            var at = TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, ctx.TimeZone);
            var notes = SchedulingMapping.ConflictsFromJson(hour.ConflictsJson);
            notes.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, h, null,
                $"« {removed} »{(campaign is null ? "" : $" (campagne « {campaign} »)")} retiré de l'écran depuis l'heure le {at:dd/MM} à {at:HH:mm} par {editedBy ?? "opérateur"} : "
                + (campaign is null ? "il ne sera pas diffusé." : "la réservation de la campagne reste, ce passage ne sera pas diffusé."),
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info),
                $"{ScreenLineNoteDetail} · rang {k + 1} · élément n° {gone.MediaItemId?.ToString(System.Globalization.CultureInfo.InvariantCulture) ?? "-"}"));
            hour.ConflictsJson = SchedulingMapping.ConflictsToJson(notes);
        }, listId, ct, editedBy, editedFrom, claimMain: true, markMain: true);
        var hourDto = await GetHourAsync(stationId, h, LogListDto.MainId, ct) ?? throw new ArgumentException("Heure principale introuvable.");
        _log.LogInformation("Ligne « {Line} » retirée de l'écran {Screen} depuis l'heure {Hour:HH:mm} UTC par {By}", removed, name, h, editedBy ?? "opérateur");
        return new ScreenLineRemoval(hourDto, name, removed, campaign, emptied);
    }

    /// <summary>Campagne d'une ligne placee par une reservation (libelle de source « PUB · {campagne} », <see cref="LogGenerator"/>), sinon null.</summary>
    internal static string? CampaignOf(string? sourceLabel)
        => sourceLabel is { } s && s.StartsWith("PUB · ", StringComparison.Ordinal) && s.Length > 6 ? s[6..] : null;

    /// <summary>
    /// Deplace un ecran integre entier dans son heure principale, habillage compris : son bloc (lignes consecutives de l'ecran, <see cref="ScreenBlocks"/>)
    /// va a <paramref name="position"/> (indice dans les lignes sans le bloc), ramene au bord d'un autre ecran s'il tombe au milieu (avant lui en
    /// remontant, apres en descendant : un ecran ne se coupe pas). L'heure de l'ecran ne change pas (meme ordre de ses lignes : rapprochement du
    /// chargeur intact). L'heure fixe ou souple de l'ecran reste au meme instant : la ligne ordinaire qui prend sa place en
    /// herite, comme pour une ligne deplacee ; sans elle, l'heure est retiree (jamais un repere au mauvais endroit). Si cette heure fixe heritee couperait
    /// la ligne d'avant (relecture : un ecran remonte, la musique qui precede le repere etait coupee), <paramref name="timing"/> decide :
    /// <see cref="ScreenMoveTiming.Ask"/> refuse (<see cref="ScreenMoveCutException"/>, 409, rien n'est ecrit), <see cref="ScreenMoveTiming.KeepFixed"/>
    /// garde la coupure, <see cref="ScreenMoveTiming.MakeSoft"/> rend l'heure souple (pas de coupure). <paramref name="expectedVersion"/> : version de
    /// l'heure lue par le poste (409 si elle a change). Refus : 400 heure absente, 404 ecran plus dans l'heure, 409 heure passee ou chargee, lignes de
    /// l'ecran separees.
    /// </summary>
    public async Task<LogHourDto> MoveScreenInHourAsync(int stationId, DateTime hourStartUtc, int listId, int position, int? expectedVersion, DateTime nowUtc, string? editedBy = null,
        string? editedFrom = null, CancellationToken ct = default, ScreenMoveTiming timing = ScreenMoveTiming.Ask)
    {
        var (h, name, label) = await ScreenInHourGuardAsync(stationId, hourStartUtc, listId, nowUtc, "déplacé", ct);
        return await EditAsync(stationId, null, h, (db, ctx, hour, list, _) =>
        {
            var plan = PlanScreenMove(list, listId, position, h, ctx.Tolerance, ctx.TimeZone, name, label);
            if (plan.CutMs > 0)
            {
                if (timing == ScreenMoveTiming.Ask) throw new ScreenMoveCutException(plan.CutText!);
                if (timing == ScreenMoveTiming.MakeSoft) list[plan.HeirIndex!.Value].Timing = EntryTiming.Soft;
            }
            return Task.CompletedTask;
        }, LogListDto.MainId, ct, editedBy, editedFrom, expectedVersion);
    }

    /// <summary>
    /// Apercu d'un deplacement d'ecran, sans rien ecrire : place finale, heure fixe de l'ecran, ligne qui en heriterait et la coupure qu'elle ferait (meme
    /// calcul que <see cref="MoveScreenInHourAsync"/>). Memes refus que lui (sauf la version, non verifiee ici).
    /// </summary>
    public async Task<ScreenMovePreviewDto> PreviewScreenMoveAsync(int stationId, DateTime hourStartUtc, int listId, int position, DateTime nowUtc, CancellationToken ct = default)
    {
        var (h, name, label) = await ScreenInHourGuardAsync(stationId, hourStartUtc, listId, nowUtc, "déplacé", ct);
        using var db = _db();
        var row = await db.LogHours.AsNoTracking().Include(x => x.Entries).FirstAsync(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h, ct);
        var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        var rules = await db.RotationRules.AsNoTracking().FirstOrDefaultAsync(r => r.StationId == stationId, ct) ?? new RotationRules { StationId = stationId };
        var list = row.Entries.OrderBy(e => e.Position).Select(r => PlannedEntry.From(r)).ToList();
        if (row.IsFree) StripFreeHourTimes(list);
        var plan = PlanScreenMove(list, listId, position, h, TimeSpan.FromSeconds(Math.Max(0, rules.HourToleranceSec)), tz, name, label);
        string? heir = plan.HeirIndex is { } i ? MediaDeleteRules.Label(list[i].Artist, list[i].Title) : null;
        return new ScreenMovePreviewDto(list.FindIndex(e => e.ScreenListId == listId), plan.FixedTimeUtc, heir, plan.CutTitle, plan.CutMs);
    }

    /// <summary>Ce que deplacer un ecran fait de son heure fixe : la ligne qui en herite (indice), la ligne qu'elle couperait et de combien (0 : aucune).</summary>
    private sealed record ScreenMovePlan(DateTime? FixedTimeUtc, int? HeirIndex, string? CutTitle, int CutMs, string? CutText);

    /// <summary>
    /// Deplace le bloc de l'ecran dans <paramref name="list"/> (heure fixe passee a la ligne qui prend sa place, ou retiree) et mesure, a blanc, la
    /// coupure que ce repere ferait : depart naturel de la ligne heritiere (lignes enchainees, sans son repere) moins l'instant du repere, au-dela de la
    /// tolerance de l'heure. Seule une heure fixe coupe ; une heure souple attend.
    /// </summary>
    private static ScreenMovePlan PlanScreenMove(List<PlannedEntry> list, int listId, int position, DateTime hourStartUtc, TimeSpan tolerance, TimeZoneInfo tz, string name, string label)
    {
        var at = ScreenBlocks.Lines(list, listId, e => e.ScreenListId);
        if (at.Count == 0) throw new KeyNotFoundException($"L'écran « {name} » n'est plus dans l'heure de {label} : relisez l'heure.");
        if (!ScreenBlocks.IsContiguous(list, listId, e => e.ScreenListId))
            throw new InvalidOperationException($"Les lignes de l'écran « {name} » ne se suivent plus dans l'heure de {label} : relisez l'heure.");
        int start = at[0];
        var block = list.GetRange(start, at.Count);
        list.RemoveRange(start, at.Count);
        int dest = ScreenBlocks.Snap(list, position, e => e.ScreenListId, before: position <= start);
        var timing = block[0].Timing;
        var fixedAt = block[0].FixedTimeUtc;
        PlannedEntry? heir = null;
        if (dest != start && timing != EntryTiming.Normal)
        {
            if (start < list.Count && list[start].Timing == EntryTiming.Normal) { heir = list[start]; heir.Timing = timing; heir.FixedTimeUtc = fixedAt; }
            block[0].Timing = EntryTiming.Normal;
            block[0].FixedTimeUtc = null;
        }
        list.InsertRange(dest, block);
        if (heir is null) return new ScreenMovePlan(timing == EntryTiming.Normal ? null : fixedAt, null, null, 0, null);
        int i = list.IndexOf(heir);
        if (timing != EntryTiming.Hard || i == 0 || fixedAt is not { } f) return new ScreenMovePlan(fixedAt, i, null, 0, null);
        // A blanc : la ligne heritiere sans son repere, toutes enchainees ; ou partirait-elle ?
        var dry = list.ConvertAll(e => e.Clone());
        dry[i].Timing = EntryTiming.Normal;
        dry[i].FixedTimeUtc = null;
        HourTiming.Apply(hourStartUtc, dry, tolerance, new List<ScheduleConflictDto>(), HourTiming.HourMs, tz);
        long cut = (long)(dry[i].ScheduledAtUtc - f).TotalMilliseconds;
        if (cut <= (long)tolerance.TotalMilliseconds) return new ScreenMovePlan(f, i, null, 0, null);
        var cutLine = list[i - 1];
        string cutTitle = MediaDeleteRules.Label(cutLine.Artist, cutLine.Title);
        string at2 = HourTiming.ToLocal(f, tz).ToString("HH:mm:ss", System.Globalization.CultureInfo.InvariantCulture);
        string text = $"L'écran « {name} » déplacé, son heure fixe de {at2} reste au même instant sur « {MediaDeleteRules.Label(heir.Artist, heir.Title)} » : "
            + $"elle couperait « {cutTitle} » de {HourTiming.Fmt(TimeSpan.FromMilliseconds(cut))}. Choisissez de garder l'heure fixe (coupure) ou de la rendre souple (pas de coupure).";
        return new ScreenMovePlan(f, i, cutTitle, (int)Math.Min(int.MaxValue, cut), text);
    }

    /// <summary>Gardes communes des gestes sur un ecran depuis l'heure principale : heure, nom de l'ecran, libelle de l'heure (« 13 h »).</summary>
    private async Task<(DateTime Hour, string Name, string Label)> ScreenInHourGuardAsync(int stationId, DateTime hourStartUtc, int listId, DateTime nowUtc, string verb, CancellationToken ct)
    {
        if (listId == LogListDto.MainId) throw new ArgumentException("La liste principale n'est pas un écran.");
        var h = GridResolver.FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        using var db = _db();
        var list = await db.LogLists.AsNoTracking().FirstOrDefaultAsync(l => l.StationId == stationId && l.Id == listId, ct) ?? throw new ArgumentException($"Écran n° {listId} inconnu.");
        var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        string label = TimeZoneInfo.ConvertTimeFromUtc(h, tz).ToString("HH", System.Globalization.CultureInfo.InvariantCulture) + " h";
        var main = await db.LogHours.AsNoTracking().Where(x => x.StationId == stationId && x.LogListId == LogListDto.MainId && x.HourStartUtc == h).Select(x => new { x.State }).FirstOrDefaultAsync(ct)
            ?? throw new ArgumentException($"L'heure de {label} n'est pas encore générée.");
        if (h.AddHours(1) <= nowUtc) throw new InvalidOperationException($"L'heure de {label} est passée : l'écran « {list.Name} » ne peut plus y être {verb}.");
        if (main.State == 1)
            throw new InvalidOperationException($"L'heure de {label} est déjà chargée dans la playlist d'antenne : l'écran « {list.Name} » s'y modifie dans la playlist (écran Antenne).");
        var screen = await db.LogHours.AsNoTracking().Where(x => x.StationId == stationId && x.LogListId == listId && x.HourStartUtc == h).Select(x => (int?)x.State).FirstOrDefaultAsync(ct)
            ?? throw new KeyNotFoundException($"L'écran « {list.Name} » n'a pas d'heure à {label} : relisez l'heure.");
        if (screen == 1) throw new InvalidOperationException($"L'écran « {list.Name} » de {label} est déjà passé à l'antenne (inséré par son événement) : il ne peut plus être {verb}.");
        return (h, list.Name, label);
    }

    /// <summary>
    /// Ecrans pub que leur evenement inserera encore dans l'heure principale <paramref name="hourStartUtc"/> (heure libre) : ni integres a
    /// l'heure (creneau Ecran), ni deja inseres (heure d'ecran chargee), tir a venir apres <paramref name="nowUtc"/>. Meme planification que la duree de
    /// l'heure (<see cref="ScreenPlanner"/>) : la fin projetee d'une heure libre les compte comme l'antenne les jouera.
    /// </summary>
    public async Task<IReadOnlyList<ScreenBreak>> ScreensToComeAsync(int stationId, DateTime hourStartUtc, DateTime nowUtc, CancellationToken ct = default)
    {
        var h = GridResolver.FloorHour(DateTime.SpecifyKind(hourStartUtc, DateTimeKind.Utc));
        using var db = _db();
        if (!await db.LogLists.AnyAsync(l => l.StationId == stationId, ct)) return Array.Empty<ScreenBreak>();
        var tz = GridResolver.FindTimeZone(await db.Stations.AsNoTracking().Where(s => s.Id == stationId).Select(s => s.TimeZone).FirstOrDefaultAsync(ct));
        var screens = await LoadScreensAsync(db, stationId, tz, new[] { h }, ct);
        var integrated = await db.LogEntries.AsNoTracking().Where(e => e.StationId == stationId && e.ScreenListId != null && e.LogHour!.LogListId == LogListDto.MainId && e.LogHour.HourStartUtc == h)
            .Select(e => e.ScreenListId!.Value).Distinct().ToListAsync(ct);
        var inserted = await db.LogHours.AsNoTracking().Where(x => x.StationId == stationId && x.LogListId != LogListDto.MainId && x.HourStartUtc == h && x.State == 1)
            .Select(x => x.LogListId).ToListAsync(ct);
        return screens.For(h, integrated.Concat(inserted)).Where(b => h.AddMilliseconds(b.OffsetMs) > nowUtc).ToList();
    }

    /// <summary>Heure libre : heures fixes et souples des lignes d'indice 1 et plus retirees (la premiere garde son top). Rend le nombre de lignes touchees.</summary>
    internal static int StripFreeHourTimes(IList<PlannedEntry> list)
    {
        int n = 0;
        for (int i = 1; i < list.Count; i++)
        {
            if (list[i].Timing == EntryTiming.Normal) continue;
            list[i].Timing = EntryTiming.Normal;
            list[i].FixedTimeUtc = null;
            n++;
        }
        return n;
    }

    /// <summary>
    /// Duree d'une heure libre : au-dela de 60:00 ce n'est pas un defaut, elle passera en entier. Le conflit « heure trop longue » devient une
    /// information qui dit quand l'heure suivante reprendra (heure locale de la station) ; une heure libre plus courte garde son conflit (le top suivant
    /// part a son heure).
    /// </summary>
    internal static void FreeHourDuration(DateTime hourStartUtc, int plannedMs, List<ScheduleConflictDto> conflicts, TimeZoneInfo tz)
    {
        conflicts.RemoveAll(c => c.Kind == ScheduleConflictKind.HourOverrun);
        if (plannedMs <= HourTiming.HourMs) return;
        var length = TimeSpan.FromMilliseconds(plannedMs);
        string resume = HourTiming.ToLocal(hourStartUtc.AddMilliseconds(plannedMs), tz).ToString("HH:mm:ss", System.Globalization.CultureInfo.InvariantCulture);
        conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.HourOverrun, ConflictSeverity.Info, hourStartUtc, null, FreeHourRules.Overrun(length, resume), FreeHourRules.OverrunAdvice,
            $"heure libre · planifié {FreeHourRules.Length(length)} · cible 60:00 · fin prévue à {resume}"));
    }

    /// <summary>Ce que la suppression d'elements a fait dans les heures a venir : lignes remplacees, lignes retirees (ou videes), et ce qui n'a pas pu se faire.</summary>
    public sealed record DeletedItemsReport(int Replaced, int Removed, IReadOnlyList<string> Problems);

    /// <summary>
    /// Elements supprimes de la mediatheque (complement ADR-0035 du 2026-11-07) : leurs lignes dans les heures planifiees de l'heure en cours et des suivantes, jamais
    /// dans une heure chargee dans la playlist ni dans une heure passee. Une ligne d'un creneau de l'horloge est remplacee par un nouveau tirage (source du creneau titre
    /// ou remplissage, sinon la categorie de l'element supprime), regles respectees, comme « Remplacer » ; une ligne sans tirage possible (ajoutee a la main, importee,
    /// voix libre, aucun remplacant) est retiree, son heure fixe passe a la suivante, comme « Retirer » ; un emplacement voice track rempli redevient vide ; une voix
    /// posee pendant une ligne est retiree. Les lignes d'un ecran integre suivent leur ecran. Chaque heure touchee passe « modifiée à la main » (audit ADR-0031).
    /// A appeler apres la suppression des fiches : le catalogue ne les connait plus, aucun tirage ne peut les reprendre. <paramref name="deleted"/> : element
    /// supprime et sa categorie.
    /// </summary>
    public async Task<DeletedItemsReport> ReplaceDeletedItemsAsync(int stationId, IReadOnlyDictionary<long, int?> deleted, DateTime nowUtc, string? editedBy = null, string? editedFrom = null, CancellationToken ct = default)
    {
        if (deleted.Count == 0) return new DeletedItemsReport(0, 0, Array.Empty<string>());
        var floor = GridResolver.FloorHour(nowUtc);
        var hours = new HashSet<(DateTime Hour, int ListId)>();
        using (var db = _db())
        {
            foreach (var chunk in deleted.Keys.Chunk(1000))
            {
                var list = chunk.ToList();
                var rows = await db.LogEntries.AsNoTracking()
                    .Where(e => e.StationId == stationId && e.ScreenListId == null
                                && ((e.MediaItemId != null && list.Contains(e.MediaItemId.Value)) || (e.OverlayMediaItemId != null && list.Contains(e.OverlayMediaItemId.Value)))
                                && (e.LogHour!.State != 1 || (e.State == 0 && e.LogHour.LogListId == LogListDto.MainId && e.LogHour.LoadedVersion != null)) && e.LogHour.HourStartUtc >= floor)
                    .Select(e => new { e.LogHour!.HourStartUtc, e.LogHour.LogListId }).Distinct().ToListAsync(ct);
                foreach (var r in rows) hours.Add((r.HourStartUtc, r.LogListId));
            }
        }
        int replaced = 0, removed = 0;
        var problems = new List<string>();
        // Les ecrans d'abord : leurs copies dans les heures principales suivent avant que celles-ci ne soient relues.
        foreach (var (hour, listId) in hours.OrderBy(h => h.ListId == LogListDto.MainId ? 1 : 0).ThenBy(h => h.Hour))
        {
            int r = 0, x = 0;
            try
            {
                await EditAsync(stationId, null, hour, async (db, ctx, hourRow, list, _) =>
                {
                    r = 0; x = 0; // une relance de la transaction (MariaDB) rejoue la mutation : les compteurs repartent de zero
                    for (int i = 0; i < list.Count; i++)
                    {
                        var old = list[i];
                        if (old.ScreenListId is not null) continue;
                        // Heure chargee : seulement les lignes ajoutees au log depuis le chargement, jamais ce que la playlist joue deja.
                        if (hourRow.State == 1 && hourRow.Entries.FirstOrDefault(r => r.Id == old.RowId)?.State != 0) continue;
                        bool line = old.MediaItemId is { } mid && deleted.ContainsKey(mid);
                        if (!line)
                        {
                            if (old.Overlay?.MediaItemId is { } vid && deleted.ContainsKey(vid))
                            {
                                old.Overlay = null;
                                old.Note = string.IsNullOrEmpty(old.Note) ? "voix posée retirée : supprimée de la médiathèque" : old.Note + " · voix posée retirée : supprimée de la médiathèque";
                                x++;
                            }
                            continue;
                        }
                        if (old.VoiceSlotMs is not null)
                        {
                            // Emplacement prevu par l'horloge : il redevient « à enregistrer », comme « Vider ».
                            int ms = VoiceSlotRules.Nominal(old.VoiceSlotMs);
                            list[i] = new PlannedEntry
                            {
                                RowId = old.RowId,
                                MediaItemId = null,
                                Kind = ItemKind.Voicetrack,
                                Title = VoiceSlotRules.Title(old.SourceLabel),
                                Artist = VoiceTrackConventions.Artist,
                                FilePath = "",
                                DurationMs = ms,
                                Cues = new CuePointsDto(0, ms, null, null, ms, null, 0, 0),
                                FadeOutMs = 0,
                                AirLengthMs = ms,
                                Timing = old.Timing,
                                FixedTimeUtc = old.FixedTimeUtc,
                                ScheduledAtUtc = old.ScheduledAtUtc,
                                ClockSlotId = old.ClockSlotId,
                                SourceLabel = old.SourceLabel,
                                Note = VoiceSlotRules.PendingNote,
                                VoiceSlotMs = old.VoiceSlotMs,
                            };
                            PlannedEntry.RestoreRevised(list, old);
                            x++;
                            continue;
                        }
                        Candidate? replacement = null;
                        if (old.ClockSlotId is { } sid && old.Kind != ItemKind.Voicetrack)
                        {
                            var slot = await db.ClockSlots.AsNoTracking().FirstOrDefaultAsync(s => s.Id == sid, ct);
                            var source = slot is { Kind: ClockSlotKind.Pick or ClockSlotKind.Fill } && !slot.Source.IsEmpty ? slot.Source : new PickSource();
                            if (slot is { Kind: ClockSlotKind.Condition }) source = await ConditionSourceAsync(db, slot, hour, ctx, ct) ?? source;
                            if (source.IsEmpty && deleted.GetValueOrDefault(old.MediaItemId!.Value) is { } category) source = new PickSource { CategoryId = category };
                            if (!source.IsEmpty)
                            {
                                var selector = new RotationSelector(ctx.Catalog, ctx.History, ctx.Rules, ctx.CategoryRules, new Random());
                                var at = old.ScheduledAtUtc;
                                var outcome = selector.Pick(new PickRequest(source, at, TimeZoneInfo.ConvertTimeFromUtc(at, ctx.TimeZone), null, i > 0 ? list[i - 1].Candidate : null));
                                if (outcome.Success) replacement = outcome.Item;
                            }
                        }
                        if (replacement is not null)
                        {
                            var e = PlannedEntry.From(replacement);
                            e.Timing = old.Timing; e.FixedTimeUtc = old.FixedTimeUtc; e.ClockSlotId = old.ClockSlotId; e.SourceLabel = old.SourceLabel;
                            e.Note = "remplacé : élément supprimé de la médiathèque" + (old.Overlay is not null ? " · voix posée retirée" : "");
                            e.ScheduledAtUtc = old.ScheduledAtUtc;
                            list[i] = e;
                            ctx.History.Record(replacement, old.ScheduledAtUtc); // deux remplacants d'une meme heure respectent la separation entre eux
                            PlannedEntry.RestoreRevised(list, old);
                            r++;
                            continue;
                        }
                        list.RemoveAt(i);
                        PlannedEntry.RestoreRevised(list, old);
                        if (old.Timing != EntryTiming.Normal && i < list.Count && list[i].Timing == EntryTiming.Normal)
                        {
                            list[i].Timing = old.Timing;
                            list[i].FixedTimeUtc = old.FixedTimeUtc;
                        }
                        x++;
                        i--;
                    }
                }, listId, ct, editedBy, editedFrom, loaded: new LoadedHourEdit(null, nowUtc) { NotLoadedRowsOnly = true });
                replaced += r;
                removed += x;
            }
            catch (Exception ex) when (ex is InvalidOperationException or ArgumentException or DbUpdateException)
            {
                problems.Add($"heure du {hour:yyyy-MM-dd HH:mm} UTC{(listId == LogListDto.MainId ? "" : $" (liste n° {listId})")} : {ex.Message}");
                _log.LogWarning("Suppression dans la médiathèque : heure {Hour:u} (liste {List}) non mise à jour : {Error}", hour, listId, ex.Message);
            }
        }
        return new DeletedItemsReport(replaced, removed, problems);
    }

    /// <summary>
    /// Source du cas « titre tiré » qu'un creneau Condition a retenu pour l'heure (complement ADR-0011 du 2026-11-11) : « Remplacer » une ligne venue
    /// d'un tel cas tire dans la meme source, filtres compris, comme pour un creneau Titre ordinaire. Le creneau n'existe encore que si l'horloge n'a
    /// pas ete enregistree depuis la generation (ses creneaux sont recrees a chaque enregistrement) : le jugement rejoue ici est donc celui de la
    /// generation. Null si le cas retenu n'est pas un tirage (element fixe, rien, condition abimee) : l'appelant se replie sur la categorie de la ligne.
    /// </summary>
    private static async Task<PickSource?> ConditionSourceAsync(RadioDbContext db, ClockSlot slot, DateTime hourStartUtc, Context ctx, CancellationToken ct)
    {
        var slots = await db.ClockSlots.AsNoTracking().Where(s => s.ClockId == slot.ClockId).OrderBy(s => s.Position).ToListAsync(ct);
        int index = slots.FindIndex(s => s.Id == slot.Id);
        if (index < 0) return null;
        if (ClockConditions.Resolve(slots.ConvertAll(SchedulingMapping.ToDto), hourStartUtc, ctx.TimeZone, ctx.TargetMs)[index] is not { Branch: >= 0 } judged) return null;
        var chosen = slots[index].Branches.OrderBy(b => b.Position).ElementAtOrDefault(judged.Branch);
        return chosen is { Kind: ClockSlotKind.Pick } && !chosen.Source.IsEmpty ? chosen.Source : null;
    }

    private delegate Task Mutation(RadioDbContext db, Context ctx, LogHourRow hour, List<PlannedEntry> entries, int index);

    /// <summary>
    /// Position d'insertion ramenee au bord d'un ecran integre si elle tombe au milieu de ses lignes (un groupe d'ecran reste d'un seul tenant) : apres
    /// lui par defaut (insertion, ligne qui descend), avant lui pour une ligne qui remonte (<paramref name="before"/> : « Monter » la
    /// ligne qui suit un ecran la fait passer devant lui au lieu de la laisser sur place).
    /// </summary>
    private static int OutsideScreen(List<PlannedEntry> list, int position, bool before = false) => ScreenBlocks.Snap(list, position, e => e.ScreenListId, before);

    /// <summary>Point d'injection des tests : appele apres les lectures d'une edition d'heure, juste avant la transaction qui ecrit.</summary>
    internal Func<Task>? BeforeWriteForTests { get; set; }

    /// <summary>Quelle heure une edition peut prendre (<see cref="ClaimHourAsync"/>).</summary>
    internal enum HourClaim
    {
        /// <summary>Heure planifiee : etat 0, ou 2 (heure d'ecran integree). Toute edition, sauf celle d'une heure chargee par les routes du LOG.</summary>
        Planned,
        /// <summary>
        /// Heure chargee dans la playlist d'antenne (routes du LOG seulement, LoadedHourEdit) : etat 1, liste principale,
        /// pas une heure libre, et la version lue obligatoire (une edition sur une lecture perimee est refusee).
        /// </summary>
        Loaded,
    }

    /// <summary>
    /// Edition du log d'une heure deja chargee dans la playlist d'antenne (contrat 1.35, complement ADR-0011 du 2026-11-17) : seules les
    /// routes du log la donnent (jamais l'agent, l'import, les voix ni le retrait d'un ecran), avec une copie de la playlist de ce serveur
    /// (<see cref="Playlist"/>, null : la station ne tourne pas ici) et l'instant. La playlist d'antenne ne change pas : « Recharger l'heure »
    /// (<see cref="LogLoader.ReloadLoadedHourAsync"/>) y applique le log. <see cref="NotLoadedRowsOnly"/> : suppression dans la mediatheque, qui ne touche
    /// que les lignes ajoutees au log depuis le chargement (etat 0), jamais ce que la playlist joue deja.
    /// </summary>
    public sealed record LoadedHourEdit(IReadOnlyList<PlaylistEntry>? Playlist, DateTime NowUtc)
    {
        public const string NoVoice = "Heure déjà chargée : les voix ne se posent pas dans son LOG. Posez-la dans la playlist d'antenne.";
        public const string Frozen = "Cette ligne est déjà préparée à l'antenne (préchargée, ou elle part dans quelques secondes) : elle ne se modifie plus dans le LOG. Modifiez-la dans la playlist d'antenne.";
        public bool NotLoadedRowsOnly { get; init; }
        public EntryStatus? StatusOf(long id) => Playlist?.FirstOrDefault(e => e.Id == id)?.Status;
    }

    /// <summary>
    /// Le log d'une heure chargee se modifie-t-il ici ? Refus (InvalidOperationException) : heure chargee sans <paramref name="loaded"/> (agent, import…), autre
    /// liste que la principale, heure libre, heure qui suit une heure libre encore a l'antenne (la garde de recalage lit les heures prevues de son log) ;
    /// ligne visee sautee, deja passee, a l'antenne ou figee (meme regle que l'ancre du rechargement, <see cref="LoadedHourReconciliation.Anchor"/>), ou voix.
    /// </summary>
    private static async Task CheckLoadedEditAsync(RadioDbContext db, LogHourRow hour, LoadedHourEdit? loaded, LogEntryRow? target, CancellationToken ct)
    {
        if (hour.State != 1) return;
        if (loaded is null || hour.LogListId != LogListDto.MainId)
            throw new InvalidOperationException($"L'heure {hour.HourStartUtc:u} est déjà chargée dans la playlist : modifiez la playlist.");
        if (hour.IsFree)
            throw new InvalidOperationException("Cette heure libre est déjà chargée dans la playlist d'antenne : elle passe en entier telle qu'elle est. Retouchez-la dans la playlist d'antenne.");
        if (loaded.NotLoadedRowsOnly) return;
        if (loaded.Playlist is { } playlist)
        {
            var before = playlist.Where(e => (e.IsPending || e.Status == EntryStatus.Playing) && e.LogHourUtc is { } h && h < hour.HourStartUtc).Select(e => e.LogHourUtc!.Value).Distinct().ToList();
            if (before.Count > 0 && await db.LogHours.AsNoTracking().AnyAsync(h => h.StationId == hour.StationId && h.LogListId == LogListDto.MainId && h.IsFree && before.Contains(h.HourStartUtc), ct))
                throw new InvalidOperationException("L'heure libre qui précède est encore à l'antenne : cette heure reprendra à sa fin, calée sur l'heure. Son LOG se modifie une fois l'heure libre terminée.");
        }
        if (target is null) return;
        if (target.State == 3)
            throw new InvalidOperationException("Cette ligne n'est pas passée à l'antenne (sautée ou trop tardive) : elle ne se modifie plus.");
        if (target.State == 1 && target.PlaylistEntryId is { } pid && loaded.StatusOf(pid) is { } status && status is not (EntryStatus.Queued or EntryStatus.Loaded))
            throw new InvalidOperationException(status == EntryStatus.Playing ? "Cette ligne est à l'antenne : elle ne se modifie plus." : "Cette ligne est déjà passée à l'antenne : elle ne se modifie plus.");
        if (target.Kind == ItemKind.Voicetrack || target.ReadOverlay() is not null)
            throw new InvalidOperationException("Heure déjà chargée : les voix de son LOG ne se modifient plus. Retouchez-les dans la playlist d'antenne.");
        if (target.State == 1 && target.PlaylistEntryId is { } line && loaded.Playlist is { } list
            && LoadedHourReconciliation.FrozenIds(list, hour.HourStartUtc, hour.Entries, loaded.NowUtc).Contains(line))
            throw new InvalidOperationException(LoadedHourEdit.Frozen);
    }

    /// <summary>
    /// Prend une heure de log pour une edition, dans la transaction ouverte (complement ADR-0026 du 2026-11-17), par une seule
    /// mise a jour conditionnelle qui augmente sa version :
    /// <list type="bullet">
    /// <item><see cref="HourClaim.Planned"/> : <c>UPDATE LogHours SET Version = Version + 1 WHERE Id = @id AND State IN (0, 2) [AND Version = @attendue]</c> ;
    /// jamais 1 (chargee). Le chargeur passe l'heure a l'etat 1 par sa propre mise a jour conditionnelle (<c>WHERE State = @lu AND Version = @lue</c>,
    /// LogLoader.TakeHourAsync) : s'il l'a fait avant, rien n'est pris et l'edition est refusee ; s'il l'a lue avant cette prise, la version a change et
    /// il ne la charge pas (il la relit au tour suivant) ; sinon il attend la fin de la transaction (verrou SQLite, verrou de ligne MariaDB).</item>
    /// <item><see cref="HourClaim.Loaded"/> : <c>… WHERE Id = @id AND State = 1 AND LogListId = 0 AND NOT IsFree AND Version = @attendue</c>.</item>
    /// </list>
    /// Rend faux si aucune ligne n'est prise. Reutilisable par toute ecriture d'une heure.
    /// </summary>
    internal static async Task<bool> ClaimHourAsync(RadioDbContext db, long hourId, int? expectedVersion, CancellationToken ct, HourClaim kind = HourClaim.Planned)
    {
        var q = db.LogHours.Where(h => h.Id == hourId);
        if (kind == HourClaim.Loaded)
        {
            if (expectedVersion is not { } v) throw new ArgumentException("Une heure chargée ne se prend qu'à la version lue.");
            q = q.Where(h => h.State == 1 && h.LogListId == LogListDto.MainId && !h.IsFree && h.Version == v);
        }
        else q = q.Where(h => (h.State == 0 || h.State == ScreenIntegration.IntegratedState) && (expectedVersion == null || h.Version == expectedVersion));
        return await q.ExecuteUpdateAsync(u => u.SetProperty(h => h.Version, h => h.Version + 1), ct) == 1;
    }

    /// <summary><see cref="ClaimHourAsync"/>, ou le refus (409) qui dit pourquoi : heure chargee entre-temps, ou modifiee depuis la lecture du poste.</summary>
    private static async Task ClaimOrRefuseAsync(RadioDbContext db, long hourId, int? expectedVersion, string what, CancellationToken ct, HourClaim kind = HourClaim.Planned)
    {
        if (await ClaimHourAsync(db, hourId, expectedVersion, ct, kind)) return;
        var now = await db.LogHours.AsNoTracking().Where(h => h.Id == hourId).Select(h => new { h.State, h.Version }).FirstOrDefaultAsync(ct)
            ?? throw new ArgumentException($"{what} n'existe plus : relisez le LOG.");
        if (now.State == 1 && kind == HourClaim.Planned) throw new InvalidOperationException($"{what} vient d'être chargée dans la playlist d'antenne : rien n'a été modifié ici, modifiez la playlist (écran Antenne).");
        throw new InvalidOperationException($"{what} a été modifiée entre-temps (version {now.Version}) : relisez-la, puis recommencez.");
    }

    /// <summary>
    /// Travail dans une transaction : celle du contexte s'il en a deja une (fabrique partagee), sinon une nouvelle, sous la strategie de
    /// reprise (MariaDB : une relance rejoue tout, suivi des entites vide).
    /// </summary>
    private static async Task<T> InTransactionAsync<T>(RadioDbContext db, Func<Task<T>> work, CancellationToken ct)
    {
        if (db.Database.CurrentTransaction is not null) return await work();
        return await db.Database.CreateExecutionStrategy().ExecuteAsync(async () =>
        {
            db.ChangeTracker.Clear();
            await using var tx = await db.Database.BeginTransactionAsync(ct);
            var result = await work();
            await tx.CommitAsync(ct);
            return result;
        });
    }

    /// <summary>Detail des notes d'un spot retire depuis l'heure (conflit ManualEdit d'une heure d'ecran) : elles restent apres les editions suivantes.</summary>
    private const string ScreenLineNoteDetail = "retiré depuis l'heure principale";

    /// <summary>Detail de la note posee par les deux gestes de retrait (ecran entier, dernier spot) : seul un ecran vide ainsi devient une information dans l'heure principale.</summary>
    private const string ScreenRemovedNoteDetail = "écran retiré de l'heure à la main";

    /// <summary>Note d'information dans l'heure d'un ecran vide par un geste de retrait ; lue par le recalcul de l'heure principale (<see cref="RemovedByHand"/>).</summary>
    private static void AddScreenRemovedNote(LogHourRow hour, TimeZoneInfo tz, string? by)
    {
        var at = TimeZoneInfo.ConvertTimeFromUtc(DateTime.UtcNow, tz);
        var notes = SchedulingMapping.ConflictsFromJson(hour.ConflictsJson);
        notes.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour.HourStartUtc, null,
            $"Écran retiré de l'heure à la main le {at:dd/MM} à {at:HH:mm} par {by ?? "opérateur"} : il ne passera pas à cette heure.",
            ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info), $"{ScreenRemovedNoteDetail} · {by ?? "opérateur"}"));
        hour.ConflictsJson = SchedulingMapping.ConflictsToJson(notes);
    }

    /// <summary>Heure d'ecran videe par un geste de retrait (note dediee), pas par une autre edition (suppression d'un media, editeur de la liste).</summary>
    private static bool RemovedByHand(LogHourRow h) => h.IsManuallyEdited && h.Entries.Count == 0
        && SchedulingMapping.ConflictsFromJson(h.ConflictsJson).Any(c => c.Kind == ScheduleConflictKind.ManualEdit && c.Detail?.StartsWith(ScreenRemovedNoteDetail, StringComparison.Ordinal) == true);

    /// <summary>
    /// Edition d'une heure planifiee, d'un seul tenant (complement ADR-0026 du 2026-11-17) : dans une transaction, l'heure est prise par
    /// <see cref="ClaimHourAsync"/> (jamais une heure chargee), modifiee, recalculee ; pour une heure d'ecran, l'heure principale qui l'integre est prise
    /// avant elle (meme condition, ordre fixe principale puis ecran, celui du chargeur) et ses copies suivent dans le meme commit : le chargeur ne voit
    /// jamais un ecran retouche avec des copies perimees. <paramref name="claimMain"/> : prendre l'heure principale meme si l'ecran n'y est pas integre
    /// (retrait d'un ecran ou d'un spot) ; <paramref name="markMain"/> : la marquer aussi « modifiée à la main » (gestes faits depuis l'heure). <paramref name="expectedVersion"/> : version lue par le poste, 409 si elle a change.
    /// </summary>
    private async Task<LogHourDto> EditAsync(int stationId, long? entryId, DateTime? hourStartUtc, Mutation mutate, int logListId = 0, CancellationToken ct = default, string? editedBy = null,
        string? editedFrom = null, int? expectedVersion = null, bool claimMain = false, bool markMain = false, LoadedHourEdit? loaded = null)
    {
        using var db = _db();
        long hourId;
        if (entryId is { } eid)
        {
            var entry = await db.LogEntries.AsNoTracking().FirstOrDefaultAsync(e => e.Id == eid && e.StationId == stationId, ct) ?? throw new ArgumentException($"Ligne de log #{eid} inconnue");
            hourId = entry.LogHourId;
        }
        else
        {
            hourId = await db.LogHours.AsNoTracking().Where(h => h.StationId == stationId && h.LogListId == logListId && h.HourStartUtc == hourStartUtc).Select(h => (long?)h.Id).FirstOrDefaultAsync(ct)
                ?? throw new ArgumentException($"Aucune heure de log à {hourStartUtc:u}");
        }
        var head = await db.LogHours.AsNoTracking().Where(h => h.Id == hourId).Select(h => new { h.State, h.HourStartUtc, h.LogListId }).FirstAsync(ct);
        // Heure chargee : seulement par les routes du log (loaded), sur la liste principale ; jugee de nouveau dans la transaction.
        if (head.State == 1 && (loaded is null || head.LogListId != LogListDto.MainId))
            throw new InvalidOperationException($"L'heure {head.HourStartUtc:u} est déjà chargée dans la playlist : modifiez la playlist.");
        // Contexte de tirage (catalogue, regles, horloges, historique des AUTRES heures : celle-ci est exclue) : lectures seules, independantes de
        // l'etat pris, faites hors de la transaction pour ne pas tenir le verrou d'ecriture SQLite pendant le chargement du catalogue (relecture de
        // retrait groupe : une fois par heure). Un historique un peu ancien etait deja la regle avant la prise.
        Context? preloaded = await LoadContextAsync(db, stationId, head.HourStartUtc, head.HourStartUtc.AddHours(1), new[] { head.HourStartUtc }, ct, head.LogListId);
        if (BeforeWriteForTests is { } hook) await hook();

        return await InTransactionAsync(db, async () =>
        {
            // Heure d'ecran integree (etat 2) ou retrait depuis l'heure : l'heure principale qui porte ses copies est prise d'abord.
            long? claimedMain = null;
            if (head.LogListId != LogListDto.MainId)
            {
                var main = await db.LogHours.AsNoTracking().Where(h => h.StationId == stationId && h.LogListId == LogListDto.MainId && h.HourStartUtc == head.HourStartUtc)
                    .Select(h => (long?)h.Id).FirstOrDefaultAsync(ct);
                int screenState = await db.LogHours.AsNoTracking().Where(h => h.Id == hourId).Select(h => h.State).FirstAsync(ct);
                if (main is { } mainId && (claimMain || screenState == ScreenIntegration.IntegratedState))
                {
                    await ClaimOrRefuseAsync(db, mainId, null, "L'heure principale qui intègre cet écran", ct);
                    claimedMain = mainId;
                }
            }
            // Version et etat de l'heure AVANT la prise, lus dans la transaction et exiges par la prise (rien ne s'intercale entre les deux). Heure chargee
            // : prise par HourClaim.Loaded (etat 1, liste principale, pas libre, version lue), seulement par les routes du log (loaded) ;
            // toute autre ecriture prend la forme Planned et refuse une heure chargee.
            var before = await db.LogHours.AsNoTracking().Where(h => h.Id == hourId).Select(h => new { h.Version, h.State, h.IsFree }).FirstAsync(ct);
            int versionBeforeClaim = before.Version;
            var claim = loaded is not null && before.State == 1 ? HourClaim.Loaded : HourClaim.Planned;
            if (claim == HourClaim.Loaded && before.IsFree)
                throw new InvalidOperationException("Cette heure libre est déjà chargée dans la playlist d'antenne : elle passe en entier telle qu'elle est. Retouchez-la dans la playlist d'antenne.");
            if (expectedVersion is { } asked && asked != versionBeforeClaim)
                throw new InvalidOperationException($"L'heure a été modifiée entre-temps (version {versionBeforeClaim}) : relisez-la, puis recommencez.");
            await ClaimOrRefuseAsync(db, hourId, versionBeforeClaim, "L'heure", ct, claim);

            var hour = await db.LogHours.Include(h => h.Entries).FirstAsync(h => h.Id == hourId, ct);
            // Heure chargee : jugee sur la ligne relue apres la prise (ligne visee figee, passee, voix, heure libre qui precede, etc.) ; un refus annule la prise.
            await CheckLoadedEditAsync(db, hour, loaded, entryId is { } target ? hour.Entries.FirstOrDefault(e => e.Id == target) : null, ct);
            bool loadedHour = hour.State == 1;
            // Version jouee : celle d'avant cette edition (jamais la version apres la prise : l'edition paraitrait deja a l'antenne).
            if (loadedHour) hour.LoadedVersion ??= versionBeforeClaim;
            hour.IsManuallyEdited = true;
            hour.EditedBy = editedBy ?? "opérateur"; hour.EditedFrom = editedFrom; hour.EditedAtUtc = DateTime.UtcNow; // audit (ADR-0031) ; version deja augmentee par la prise

            // Contexte lu avant la transaction (premier essai) ; une relance (MariaDB) le relit : la mutation l'a modifie (historique).
            var ctx = Interlocked.Exchange(ref preloaded, null) ?? await LoadContextAsync(db, stationId, hour.HourStartUtc, hour.HourStartUtc.AddHours(1), new[] { hour.HourStartUtc }, ct, hour.LogListId);
            var rows = hour.Entries.OrderBy(e => e.Position).ToList();
            var list = rows.Select(r => PlannedEntry.From(r, r.MediaItemId is { } mid ? ctx.Catalog.ById(mid) : null)).ToList();
            foreach (var e in list) if (e.Candidate is { } c) ctx.History.Record(c, e.ScheduledAtUtc);
            int index = -1;
            if (entryId is { } id2)
            {
                index = list.FindIndex(e => e.RowId == id2);
                if (index < 0) throw new ArgumentException($"Ligne de log #{id2} inconnue");
            }
            // Ecran integre (creneau Ecran) : ses lignes sont une copie de la liste de l'ecran, elles se modifient la-bas (la copie suit).
            if (index >= 0 && list[index].ScreenListId is not null)
                throw new InvalidOperationException($"Cette ligne fait partie de l'écran « {list[index].ScreenName ?? "écran"} » intégré à l'heure : modifiez-la dans la liste de l'écran (sélecteur LISTE), l'heure principale suivra.");

            await mutate(db, ctx, hour, list, index);
            // Heure libre : aucune heure fixe ou souple interne, quelle que soit l'edition (import, deplacement compris) ; elle part a son top.
            if (hour.IsFree) StripFreeHourTimes(list);

            // Conflits recalcules a chaque edition (jetes puis reecrits) : durees et reperes, lignes hors masque, note d'edition manuelle.
            var conflicts = SchedulingMapping.ConflictsFromJson(hour.ConflictsJson)
                .Where(c => c.Kind is not (ScheduleConflictKind.HourOverrun or ScheduleConflictKind.HourUnderrun or ScheduleConflictKind.MarkerGap or ScheduleConflictKind.MarkerOverrun or ScheduleConflictKind.ScreenNotInserted))
                // Notes gardees : spots retires depuis l'heure ; retrait de l'ecran, tant que l'heure de l'ecran reste vide.
                .Where(c => !(c.Kind == ScheduleConflictKind.ManualEdit && c.Detail?.StartsWith(ScreenLineNoteDetail, StringComparison.Ordinal) != true
                    && !(list.Count == 0 && c.Detail?.StartsWith(ScreenRemovedNoteDetail, StringComparison.Ordinal) == true)))
                .Where(c => !(c.Kind == ScheduleConflictKind.ItemUnavailable && c.Severity == ConflictSeverity.Warning))
                .Where(c => !(c.Kind == ScheduleConflictKind.RuleRelaxed && c.Severity == ConflictSeverity.Info && (c.Message.StartsWith("Heure modifiée à la main", StringComparison.Ordinal) || c.Message.StartsWith("Voice track inséré à la main", StringComparison.Ordinal)))) // notes d'edition ecrites avant ManualEdit
                .Select(c => c with { Position = null })
                .ToList();
            // Liste principale : les ecrans de l'heure restent reserves (heure complete, ecrans compris).
            var screens = hour.LogListId == LogListDto.MainId ? await LoadScreensAsync(db, stationId, ctx.TimeZone, new[] { hour.HourStartUtc }, ct) : new ScreenPlan();
            var integrated = hour.LogListId == LogListDto.MainId ? IntegratedLists(list) : new List<int>();
            var mine = screens.For(hour.HourStartUtc, integrated);
            (hour.PlannedMs, hour.DeltaMs) = HourTiming.Apply(hour.HourStartUtc, list, ctx.Tolerance, conflicts, ctx.TargetMs, ctx.TimeZone, mine);
            if (hour.IsFree) FreeHourDuration(hour.HourStartUtc, hour.PlannedMs, conflicts, ctx.TimeZone);
            hour.ScreensMs = ScreenTimeline.Total(mine);
            conflicts.AddRange(screens.Conflicts(hour.HourStartUtc, ctx.TimeZone, integrated));
            // Masque de diffusion / periode : une ligne placee a la main hors de son masque est signalee, jamais refusee.
            for (int i = 0; i < list.Count; i++)
            {
                if (list[i].Candidate is not { } cand) continue;
                var local = TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(list[i].ScheduledAtUtc, DateTimeKind.Utc), ctx.TimeZone);
                if (!cand.IsAvailableAt(local))
                    conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Warning, hour.HourStartUtc, i,
                        $"{RotationSelector.Name(cand)} est hors masque de diffusion ou hors dates de validité {RotationSelector.DayAt(local)} : placé à la main, il passera quand même.",
                        ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ItemUnavailable, ConflictSeverity.Warning),
                        $"élément n° {cand.Id} · {local:ddd dd/MM HH:mm:ss} (heure locale) · position {i + 1}"));
            }
            var editedLocal = TimeZoneInfo.ConvertTimeFromUtc(hour.EditedAtUtc ?? DateTime.UtcNow, ctx.TimeZone);
            conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour.HourStartUtc, null,
                $"Heure modifiée à la main le {editedLocal:dd/MM} à {editedLocal:HH:mm} par {hour.EditedBy}{(editedFrom is null ? "" : " (" + editedFrom + ")")} · v{hour.Version}",
                ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info),
                $"v{hour.Version} · {hour.EditedBy}{(editedFrom is null ? "" : " @ " + editedFrom)} · {hour.EditedAtUtc:u}"));
            hour.ConflictsJson = SchedulingMapping.ConflictsToJson(conflicts);

            if (loadedHour)
            {
                // Heure chargee : la playlist ne suit pas avant « Recharger l'heure » ; les lignes de playlist dont la ligne de log
                // disparait (retiree, remplacee, ou ligne non chargee au lien en attente) sortiront au rechargement, elles seules.
                conflicts.Add(new ScheduleConflictDto(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info, hour.HourStartUtc, null, LoadedHourReload.EditedWhileLoaded,
                    ScheduleConflictText.DefaultAdvice(ScheduleConflictKind.ManualEdit, ConflictSeverity.Info), $"v{hour.Version} · jouée : v{hour.LoadedVersion}"));
                hour.ConflictsJson = SchedulingMapping.ConflictsToJson(conflicts);
                var keptRows = list.Where(e => e.RowId is not null).Select(e => e.RowId!.Value).ToHashSet();
                var dropped = rows.Where(r => !keptRows.Contains(r.Id) && r.State is 0 or 1 && r.PlaylistEntryId is not null).Select(r => r.PlaylistEntryId!.Value).ToList();
                if (dropped.Count > 0) hour.DroppedEntryIds = DroppedIds.Write(DroppedIds.Read(hour.DroppedEntryIds).Concat(dropped));
            }

            // Reecriture : lignes conservees mises a jour, nouvelles ajoutees, disparues supprimees.
            Rewrite(db, hour, list, stationId);
            await db.SaveChangesAsync(ct);
            // Heure principale : les ecrans dont les lignes y sont (ou n'y sont plus, apres un import) changent d'etat ; ecran retouche : la copie
            // de l'heure principale suit et sa duree est recalculee avec la nouvelle duree de l'ecran, dans la meme transaction.
            if (hour.LogListId == LogListDto.MainId) await ApplyIntegrationAsync(db, stationId, hour.HourStartUtc, integrated, null, ct);
            else
            {
                await RetimeMainHoursAsync(db, stationId, hour.HourStartUtc, hour.HourStartUtc.AddHours(1), null, ct);
                // Geste fait depuis l'heure (retirer un spot, retirer l'ecran : markMain) : l'heure principale passe « modifiée à la main » elle aussi, avec
                // l'auteur (audit ADR-0031). Pas pour une retouche dans la liste de l'ecran (trafic, suppression d'un media) : l'heure principale reste
                // regenerable et rechargeable (RefillEmptyHoursAsync) ; ses copies suivent l'ecran sans la figer.
                if (markMain && claimedMain is { } m)
                    await db.LogHours.Where(h => h.Id == m).ExecuteUpdateAsync(u => u.SetProperty(h => h.IsManuallyEdited, true).SetProperty(h => h.EditedBy, hour.EditedBy)
                        .SetProperty(h => h.EditedFrom, hour.EditedFrom).SetProperty(h => h.EditedAtUtc, hour.EditedAtUtc), ct);
            }
            return SchedulingMapping.ToDto(hour);
        }, ct);
    }

    // ------------------------------------------------------------------
    // Import / export d'une heure (XML Radio, M3U)
    // ------------------------------------------------------------------

    /// <summary>Exporte une heure planifiee : « xml » (format Radio, reimportable) ou « m3u » (chemins, pour un autre logiciel).</summary>
    public async Task<string> ExportHourAsync(int stationId, DateTime hourStartUtc, string format = "xml", int logListId = 0, CancellationToken ct = default)
    {
        var hour = await GetHourAsync(stationId, hourStartUtc, logListId, ct) ?? throw new ArgumentException($"Aucune heure de log à {hourStartUtc:u}");
        return LogHourExchange.Export(hour, format);
    }

    /// <summary>
    /// Remplace le contenu d'une heure planifiee par un fichier XML Radio ou M3U (l'heure est creee si elle n'existe pas).
    /// Les elements sont retrouves par identifiant puis par chemin ; un chemin inconnu devient un element « Other » joue tel quel.
    /// </summary>
    public async Task<LogHourDto> ImportHourAsync(int stationId, DateTime hourStartUtc, string content, int logListId = 0, CancellationToken ct = default, string? editedBy = null, string? editedFrom = null)
    {
        var h = GridResolver.FloorHour(hourStartUtc);
        var imported = LogHourExchange.Import(content, h);
        using (var db = _db())
        {
            if (!await db.LogHours.AnyAsync(x => x.StationId == stationId && x.LogListId == logListId && x.HourStartUtc == h, ct))
            {
                db.LogHours.Add(new LogHourRow { StationId = stationId, LogListId = logListId, HourStartUtc = h, ClockName = "import", State = 0 });
                await db.SaveChangesAsync(ct);
            }
        }
        return await EditAsync(stationId, null, h, async (db, ctx, hour, list, _) =>
        {
            list.Clear();
            foreach (var item in imported)
            {
                Candidate? c = item.MediaItemId is { } mid ? ctx.Catalog.ById(mid) : null;
                if (c is null && !string.IsNullOrEmpty(item.FilePath))
                {
                    string hash = RadioDbContext.HashPath(item.FilePath);
                    var m = await db.MediaItems.AsNoTracking().Where(x => x.StationId == stationId && x.FilePathHash == hash).Select(x => new { x.Id }).FirstOrDefaultAsync(ct);
                    if (m is not null) c = ctx.Catalog.ById(m.Id);
                }
                PlannedEntry e;
                if (c is not null) { e = PlannedEntry.From(c); e.Note = "importé"; }
                else
                {
                    int dur = Math.Max(0, item.DurationMs);
                    var cues = new CuePointsDto(0, dur > 0 ? dur : null, null, null, null, null, null, 0);
                    e = new PlannedEntry { Kind = item.Kind, Title = item.Title, Artist = item.Artist, FilePath = item.FilePath, DurationMs = dur, AirLengthMs = Candidate.AirLength(item.Kind, item.FilePath, cues, dur), Cues = cues, Note = "importé (hors médiathèque)" };
                }
                e.Timing = item.Timing;
                e.FixedTimeUtc = item.Timing == EntryTiming.Normal ? null : h.AddMilliseconds(item.OffsetMs);
                e.SourceLabel = item.SourceLabel ?? "import";
                list.Add(e);
            }
        }, logListId, ct, editedBy, editedFrom);
    }

    // ------------------------------------------------------------------
    // Programmation par defaut (demo, tests, premiere mise en service)
    // ------------------------------------------------------------------

    /// <summary>
    /// Cree une horloge standard « musique + habillage » (heure fixe a :00, jingle, remplissage jusqu'a :20, repere souple,
    /// jingle, remplissage jusqu'a :40, jingle, remplissage jusqu'a la fin) et l'affecte a toute la grille.
    /// Le jingle est le premier element de type Jingle de la station, s'il existe.
    /// </summary>
    public async Task<ClockDto> CreateDefaultProgrammingAsync(int stationId, string code = "STD", CancellationToken ct = default)
    {
        long? jingle;
        int? musicCat;
        using (var db = _db())
        {
            jingle = await db.MediaItems.Where(m => m.StationId == stationId && m.Kind == ItemKind.Jingle && !m.IsMissing && m.IsEnabled).OrderBy(m => m.Id).Select(m => (long?)m.Id).FirstOrDefaultAsync(ct);
            musicCat = await db.Categories.Where(c => c.StationId == stationId && c.Kind == ItemKind.Music && c.ParentId == null).OrderBy(c => c.SortOrder).ThenBy(c => c.Id).Select(c => (int?)c.Id).FirstOrDefaultAsync(ct);
        }
        var music = new PickSourceDto(musicCat, null, null, null, null, null, null, null);
        var none = new PickSourceDto(null, null, null, null, null, null, null, null);
        var slots = new List<ClockSlotDto>();
        int p = 0;
        void Marker(int offsetMs, int timing) => slots.Add(new ClockSlotDto(0, p++, ClockSlotKind.Marker, null, offsetMs, timing, null, null, none, null, null));
        void Jingle() { if (jingle is { } j) slots.Add(new ClockSlotDto(0, p++, ClockSlotKind.Item, "Jingle", 0, 0, j, null, none, null, null)); }
        void Fill() => slots.Add(new ClockSlotDto(0, p++, ClockSlotKind.Fill, "Musique", 0, 0, null, null, music, null, null));
        Marker(0, 1); Jingle(); Fill();
        Marker(20 * 60_000, 2); Jingle(); Fill();
        Marker(40 * 60_000, 2); Jingle(); Fill();
        var clock = await SaveClockAsync(new ClockDto(0, stationId, code, "Standard musique + habillage", "#4A90E2", "Horloge par défaut créée automatiquement", slots), ct);
        var cells = new List<GridAssignmentDto>();
        for (int d = 0; d < 7; d++) for (int h = 0; h < 24; h++) cells.Add(new GridAssignmentDto(d, h, clock.Id));
        await SetGridAsync(stationId, cells, ct);
        return clock;
    }

    // ------------------------------------------------------------------
    // Tirage hors generation (bouche-trou, secours)
    // ------------------------------------------------------------------

    /// <summary>
    /// Rotation de la station autour d'un instant, pour un tirage hors generation (bouche-trou avant une heure fixe, reprise de secours :
    /// complements ADR-0011 et ADR-0015 du 2026-09-29) : le meme catalogue, le meme historique (as-run, log planifie, playlist en attente,
    /// dans la fenetre des separations) et les memes regles que la generation, plus l'horloge et la sequence de l'heure de l'instant.
    /// Rien n'est ecrit.
    /// </summary>
    public async Task<RotationSnapshot> LoadRotationAsync(int stationId, DateTime atUtc, CancellationToken ct = default)
    {
        using var db = _db();
        var hour = GridResolver.FloorHour(atUtc);
        var ctx = await LoadContextAsync(db, stationId, hour, hour.AddHours(1), Array.Empty<DateTime>(), ct);
        var (clockId, templateId) = ctx.Grid.ResolveBoth(hour, out _, out _);
        return new RotationSnapshot(ctx.Catalog, ctx.History, ctx.Rules, ctx.CategoryRules, ctx.TimeZone,
            clockId is { } c ? ctx.Clocks.GetValueOrDefault(c) : null, templateId is { } t ? ctx.Templates.GetValueOrDefault(t) : null, ctx.Templates);
    }
}
