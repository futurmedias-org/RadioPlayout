using System.Text.Json;
using Radio.Automation.VoiceTracking;
using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Depot d'un voice track valide : envoi du fichier WAV et insertion cote serveur (API du jalon 11).
/// Retourne l'identifiant attribue au voice track. Le bouchon local sert a la maquette.
/// </summary>
public interface IVoiceTrackStore
{
    Task<long> CommitAsync(int stationId, long previousEntryId, VoiceTrackPlanResult plan, CancellationToken ct = default);

    /// <summary>
    /// Voix avant / apres une ligne d'une heure planifiee (complement ADR-0014 du 2026-10-01) : depot du fichier et, cote serveur, insertion
    /// apres <paramref name="afterLogEntryId"/> ou avant <paramref name="beforeLogEntryId"/>. Heure rendue null quand le magasin ne sait pas
    /// inserer (bouchon local : l'appelant insere par son magasin de log).
    /// </summary>
    Task<VoiceTrackPlacementDto> CommitToLogAsync(int stationId, VoiceTrackPlanResult plan, long? afterLogEntryId, long? beforeLogEntryId, CancellationToken ct = default)
        => throw new NotSupportedException("voice track dans une heure planifiée non pris en charge par ce magasin");

    /// <summary>
    /// Voix posee pendant un element : depot du fichier seul ; la voix rendue porte l'identifiant du voice track et son chemin durable (serveur,
    /// ou copie locale). Une voix deja deposee (MediaItemId renseigne) est rendue telle quelle.
    /// </summary>
    Task<VoiceOverlayDto> CommitOverlayAsync(int stationId, VoiceOverlayDto overlay, CancellationToken ct = default)
        => throw new NotSupportedException("voix posée non prise en charge par ce magasin");

    /// <summary>
    /// Emplacement voice track prevu par l'horloge (contrat 1.13) : depot du fichier et remplissage de l'emplacement <paramref name="slotLogEntryId"/>
    /// en un appel ; les marqueurs revises du precedent (plan.PreviousCues) s'appliquent a la ligne jouable qui precede l'emplacement.
    /// </summary>
    Task<VoiceTrackPlacementDto> CommitToSlotAsync(int stationId, VoiceTrackPlanResult plan, long slotLogEntryId, CancellationToken ct = default)
        => throw new NotSupportedException("emplacements voice track non pris en charge par ce magasin");
}

/// <summary>Ligne du journal local : ce qui a ete valide, ou est le fichier, quels marqueurs ont ete poses.</summary>
public sealed record VoiceTrackJournalEntry(
    long Id,
    DateTime CommittedAtUtc,
    int StationId,
    long PreviousEntryId,
    string FilePath,
    string OriginalFilePath,
    int DurationMs,
    CuePointsDto VoiceTrackCues,
    /// <summary>Marqueurs revises du precedent ; null quand la voix se pose seulement avant le suivant.</summary>
    CuePointsDto? PreviousCues,
    VoiceTrackTimeline Timeline,
    IReadOnlyList<string> Warnings);

/// <summary>
/// Bouchon local : copie le WAV dans &lt;dir&gt;/vt/&lt;yyyyMMdd-HHmmss&gt;.wav, journalise le plan en JSON Lines a cote
/// (voicetracks.jsonl) et retourne un identifiant croissant. Le chemin du voice track dans le plan est mis a jour vers
/// la copie durable, pour que la playlist pointe un fichier qui survit au nettoyage de %TEMP%.
/// </summary>
public sealed class LocalVoiceTrackStore : IVoiceTrackStore
{
    private readonly object _gate = new();
    private long _nextId;

    public LocalVoiceTrackStore(string directory)
    {
        Directory = Path.Combine(Path.GetFullPath(directory), "vt");
        JournalPath = Path.Combine(Directory, "voicetracks.jsonl");
        System.IO.Directory.CreateDirectory(Directory);
        _nextId = ReadAll().Select(e => e.Id).DefaultIfEmpty(0).Max() + 1;
    }

    public string Directory { get; }
    public string JournalPath { get; }

    public Task<long> CommitAsync(int stationId, long previousEntryId, VoiceTrackPlanResult plan, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(plan);
        return Task.Run(() => Commit(stationId, previousEntryId, plan, ct), ct);
    }

    private long Commit(int stationId, long previousEntryId, VoiceTrackPlanResult plan, CancellationToken ct)
    {
        ct.ThrowIfCancellationRequested();
        string source = plan.VoiceTrack.FilePath;
        if (!File.Exists(source)) throw new FileNotFoundException("Fichier du voice track introuvable", source);
        lock (_gate)
        {
            string target = UniqueTarget(DateTime.Now);
            File.Copy(source, target, overwrite: false);
            long id = _nextId++;
            var entry = new VoiceTrackJournalEntry(id, DateTime.UtcNow, stationId, previousEntryId, target, source, plan.VoiceTrack.DurationMs,
                plan.VoiceTrack.Cues, plan.PreviousCues, plan.Timeline, plan.Warnings);
            File.AppendAllText(JournalPath, JsonSerializer.Serialize(entry, ClientJournalJson.Default.VoiceTrackJournalEntry) + "\n");
            plan.VoiceTrack.FilePath = target;
            return id;
        }
    }

    /// <summary>Copie durable et journal ; l'heure n'est pas touchee ici (Hour null) : le magasin de log de demonstration insere la ligne.</summary>
    public async Task<VoiceTrackPlacementDto> CommitToLogAsync(int stationId, VoiceTrackPlanResult plan, long? afterLogEntryId, long? beforeLogEntryId, CancellationToken ct = default)
    {
        long id = await CommitAsync(stationId, afterLogEntryId ?? beforeLogEntryId ?? 0, plan, ct);
        var vt = plan.VoiceTrack;
        return new VoiceTrackPlacementDto(new VoiceTrackDto(id, vt.FilePath, vt.DurationMs, vt.Cues, DateTime.UtcNow, "", vt.Title), null);
    }

    /// <summary>
    /// Emplacement voice track (contrat 1.13, demonstration) : copie durable et journal, comme <see cref="CommitToLogAsync"/> ; l'heure n'est pas
    /// touchee ici (Hour null) : l'appelant remplit l'emplacement par son magasin de log (<see cref="ILogStore.FillVoiceSlotAsync"/>).
    /// </summary>
    public async Task<VoiceTrackPlacementDto> CommitToSlotAsync(int stationId, VoiceTrackPlanResult plan, long slotLogEntryId, CancellationToken ct = default)
    {
        long id = await CommitAsync(stationId, slotLogEntryId, plan, ct);
        var vt = plan.VoiceTrack;
        return new VoiceTrackPlacementDto(new VoiceTrackDto(id, vt.FilePath, vt.DurationMs, vt.Cues, DateTime.UtcNow, "", vt.Title), null);
    }

    /// <summary>Voix posee : copie durable du fichier (prise ou import) dans le dossier des voice tracks, journalisee ; MediaItemId = numero local.</summary>
    public Task<VoiceOverlayDto> CommitOverlayAsync(int stationId, VoiceOverlayDto overlay, CancellationToken ct = default)
    {
        ArgumentNullException.ThrowIfNull(overlay);
        if (overlay.MediaItemId is not null) return Task.FromResult(overlay);
        return Task.Run(() =>
        {
            ct.ThrowIfCancellationRequested();
            if (!File.Exists(overlay.FilePath)) throw new FileNotFoundException("Fichier de la voix introuvable", overlay.FilePath);
            lock (_gate)
            {
                string target = UniqueTarget(DateTime.Now);
                File.Copy(overlay.FilePath, target, overwrite: false);
                long id = _nextId++;
                var cues = new CuePointsDto(overlay.CueInMs, overlay.CueOutMs, null, null, null, null, 0, 0);
                var entry = new VoiceTrackJournalEntry(id, DateTime.UtcNow, stationId, 0, target, overlay.FilePath, overlay.DurationMs, cues, null,
                    new VoiceTrackTimeline(null, null, overlay.DurationMs), Array.Empty<string>());
                File.AppendAllText(JournalPath, JsonSerializer.Serialize(entry, ClientJournalJson.Default.VoiceTrackJournalEntry) + "\n");
                return overlay with { MediaItemId = id, FilePath = target };
            }
        }, ct);
    }

    private string UniqueTarget(DateTime now)
    {
        string stem = now.ToString("yyyyMMdd-HHmmss", System.Globalization.CultureInfo.InvariantCulture);
        string path = Path.Combine(Directory, stem + ".wav");
        for (int i = 2; File.Exists(path); i++) path = Path.Combine(Directory, $"{stem}-{i}.wav");
        return path;
    }

    /// <summary>Relit le journal (lignes tronquees ignorees). Pour les tests et le diagnostic.</summary>
    public IReadOnlyList<VoiceTrackJournalEntry> ReadAll()
    {
        lock (_gate)
        {
            if (!File.Exists(JournalPath)) return Array.Empty<VoiceTrackJournalEntry>();
            var list = new List<VoiceTrackJournalEntry>();
            foreach (var line in File.ReadAllLines(JournalPath))
            {
                if (string.IsNullOrWhiteSpace(line)) continue;
                try { var e = JsonSerializer.Deserialize(line, ClientJournalJson.Default.VoiceTrackJournalEntry); if (e is not null) list.Add(e); }
                catch (JsonException) { /* ligne tronquee (coupure pendant l'ecriture) : ignoree */ }
            }
            return list;
        }
    }
}
