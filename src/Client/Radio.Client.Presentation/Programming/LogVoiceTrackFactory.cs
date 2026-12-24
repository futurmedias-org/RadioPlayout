using Radio.Automation;
using Radio.Automation.VoiceTracking;
using Radio.Client.Core;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;

namespace Radio.Client.Presentation.Programming;

/// <summary>
/// Voice track libre depuis la Programmation (complement ADR-0014 du 2026-10-01), sans interface : « avant » / « après » une ligne donnent
/// un <see cref="VoiceTrackViewModel"/> sur la ligne seule (voix avant B / apres A) qui depose la voix dans l'heure planifiee ; « pendant »
/// donne un <see cref="VoiceOverViewModel"/> qui pose la voix sur la ligne (ou deplace, regle, retire la voix existante). Le fichier part par
/// le magasin de voice tracks (serveur, ou copie locale en demonstration), l'heure revient par le magasin de log.
/// Porte depuis le LogVoiceTrackOpener de l'ancien client Windows (qui l'utilise pour ses fenetres) ; le poste Avalonia ouvre ces ViewModels dans l'ecran
/// Voice track du lot 2.
/// </summary>
public sealed class LogVoiceTrackFactory
{
    private readonly int _stationId;
    private readonly ILogStore _log;
    private readonly IVoiceTrackStore _voiceTracks;
    private readonly IUiClock _clock;
    private readonly IDialogService _dialogs;
    private readonly Func<PlaylistEntry?, PlaylistEntry?, IVoiceTrackSession> _sessionFactory;
    private readonly Func<PlaylistEntry, IVoiceOverSession> _overSessionFactory;
    private readonly Func<LogEntryDto, Task<(PlaylistEntry Entry, WaveformDto? Wave)>> _toEntry;
    private readonly Func<VoiceOverlayDto, Task<(VoiceOverlayDto Overlay, WaveformDto? Wave)>>? _localizeVoice;
    private readonly Action<string>? _errorLog;
    private readonly Func<VoiceTrackContextDto, Task<(PlaylistEntry Entry, WaveformDto? Wave)>>? _contextToEntry;

    /// <param name="toEntry">Ligne de log en element jouable sur ce poste (fichier rendu lisible) et son onde (magasin de cues).</param>
    /// <param name="localizeVoice">Voix deja posee : son fichier rendu lisible sur ce poste et son onde ; null = telle quelle.</param>
    /// <param name="log">Journal des incidents (voix posee non rapatriee) ; null = rien.</param>
    /// <param name="contextToEntry">Precedent / suivant d'un emplacement voice track (contrat 1.13) en element jouable sur ce poste et son onde ; null = marqueurs seuls, sans fichier.</param>
    public LogVoiceTrackFactory(int stationId, ILogStore log, IVoiceTrackStore voiceTracks, IUiClock clock, IDialogService dialogs,
        Func<PlaylistEntry?, PlaylistEntry?, IVoiceTrackSession> sessionFactory, Func<PlaylistEntry, IVoiceOverSession> overSessionFactory,
        Func<LogEntryDto, Task<(PlaylistEntry Entry, WaveformDto? Wave)>> toEntry,
        Func<VoiceOverlayDto, Task<(VoiceOverlayDto Overlay, WaveformDto? Wave)>>? localizeVoice = null, Action<string>? logError = null,
        Func<VoiceTrackContextDto, Task<(PlaylistEntry Entry, WaveformDto? Wave)>>? contextToEntry = null)
    {
        _stationId = stationId;
        _log = log;
        _voiceTracks = voiceTracks;
        _clock = clock;
        _dialogs = dialogs;
        _sessionFactory = sessionFactory;
        _overSessionFactory = overSessionFactory;
        _toEntry = toEntry;
        _localizeVoice = localizeVoice;
        _errorLog = logError;
        _contextToEntry = contextToEntry;
    }

    /// <summary>
    /// Voix avant / apres la ligne : voice track sur la ligne seule. A la validation, depot du fichier puis insertion dans l'heure (cote
    /// serveur en une requete ; en demonstration, par le magasin de log) ; l'heure modifiee part a <paramref name="applied"/>.
    /// </summary>
    public async Task<VoiceTrackViewModel> CreateVoiceTrackAsync(LogVoiceTrackRequest request, Action<LogHourDto, string> applied)
    {
        if (request.Placement == LogVoicePlacement.Over) throw new ArgumentException("Voix posée : CreateVoiceOverAsync", nameof(request));
        var line = request.Line;
        bool before = request.Placement == LogVoicePlacement.Before;
        var (entry, wave) = await _toEntry(line);
        var vm = new VoiceTrackViewModel(_sessionFactory, _voiceTracks, _clock, _dialogs, _stationId);
        string where = (before ? "avant " : "après ") + TimeText.ItemQuoted(line.Artist, line.Title);
        vm.CommitHandler = async plan =>
        {
            var placed = await _voiceTracks.CommitToLogAsync(_stationId, plan, before ? null : line.Id, before ? line.Id : null);
            var hour = placed.Hour ?? await _log.InsertVoiceTrackAsync(_stationId, line.Id, before, placed.Track, plan.PreviousCues, plan.VoiceTrack.Duck);
            string message = $"Voice track posé {where} (heure {request.HourLabel}).";
            if (plan.Warnings.Count > 0) message += " " + string.Join(" · ", plan.Warnings);
            applied(hour, message);
            return message;
        };
        if (before) vm.Open(null, entry, line.Id, line.Id, null, wave);
        else vm.Open(entry, null, line.Id, null, wave, null);
        return vm;
    }

    /// <summary>
    /// Emplacement voice track prevu par l'horloge (contrat 1.13, complement ADR-0014 du 2026-11-02) : voice track entre ce qui s'entend avant
    /// et apres l'emplacement (contexte de la liste des voix ; pour un emplacement deja rempli, le precedent porte ses marqueurs d'avant la prise :
    /// la nouvelle prise se cale sur eux). A la validation, depot et remplissage en un appel cote serveur ; en demonstration, depot local puis
    /// remplissage par le magasin de log. L'heure modifiee part a <paramref name="applied"/>.
    /// </summary>
    public async Task<VoiceTrackViewModel> CreateSlotVoiceTrackAsync(VoiceTrackScheduleItemDto slot, string hourLabel, Action<LogHourDto, string> applied)
    {
        if (slot.Kind != VoiceTrackScheduleKind.Slot) throw new ArgumentException("Seul un emplacement prévu par l'horloge se remplit ici.", nameof(slot));
        (PlaylistEntry Entry, WaveformDto? Wave)? previous = slot.Previous is { } p ? await ContextAsync(p) : null;
        (PlaylistEntry Entry, WaveformDto? Wave)? next = slot.Next is { } n ? await ContextAsync(n) : null;
        if (previous is null && next is null) throw new InvalidOperationException("rien ne s'entend autour de cet emplacement : la voix n'a rien sur quoi se caler.");
        var vm = new VoiceTrackViewModel(_sessionFactory, _voiceTracks, _clock, _dialogs, _stationId);
        bool retake = slot.State == VoiceTrackScheduleState.Recorded;
        string label = slot.Label is { Length: > 0 } l ? $" « {l} »" : "";
        vm.CommitHandler = async plan =>
        {
            var placed = await _voiceTracks.CommitToSlotAsync(_stationId, plan, slot.LogEntryId);
            var hour = placed.Hour ?? await _log.FillVoiceSlotAsync(_stationId, slot.LogEntryId, new VoiceSlotFillRequest(placed.Track.MediaItemId, plan.PreviousCues, plan.VoiceTrack.Duck));
            var line = hour.Entries.FirstOrDefault(e => e.Id == slot.LogEntryId);
            string at = line is null ? hourLabel : TimeText.HourMinute(TimeZoneInfo.ConvertTimeFromUtc(DateTime.SpecifyKind(line.ScheduledAtUtc, DateTimeKind.Utc), TimeZoneInfo.Local));
            string message = $"Voix {(retake ? "réenregistrée" : "enregistrée")}{label} à {at} (heure {hourLabel}).";
            if (plan.Warnings.Count > 0) message += " " + string.Join(" · ", plan.Warnings);
            applied(hour, message);
            return message;
        };
        vm.Open(previous?.Entry, next?.Entry, slot.LogEntryId, next?.Entry.Id, previous?.Wave, next?.Wave);
        return vm;
    }

    /// <summary>Ligne voisine d'un emplacement en element jouable : fichier rendu lisible et onde par la racine, sinon ses marqueurs seuls.</summary>
    private async Task<(PlaylistEntry Entry, WaveformDto? Wave)> ContextAsync(VoiceTrackContextDto c)
    {
        if (_contextToEntry is { } convert) return await convert(c);
        return (new PlaylistEntry
        {
            Id = c.LogEntryId,
            MediaItemId = c.MediaItemId,
            Kind = c.Kind,
            Title = c.Title,
            Artist = c.Artist,
            DurationMs = c.DurationMs,
            Cues = c.Cues,
            FadeOutMs = c.Cues.FadeOutMs ?? 3000,
        }, null);
    }

    /// <summary>
    /// Voix pendant la ligne : voix posee, sur la voix existante s'il y en a une. A la validation, depot du fichier (une seule fois meme si la
    /// pose est refusee puis revalidee) puis pose sur la ligne ; « Retirer la voix… » la retire de la ligne.
    /// </summary>
    public async Task<VoiceOverViewModel> CreateVoiceOverAsync(LogVoiceTrackRequest request, Action<LogHourDto, string> applied)
    {
        var line = request.Line;
        var (host, hostWave) = await _toEntry(line);
        VoiceOverlayDto? existing = line.Overlay;
        WaveformDto? voiceWave = null;
        if (existing is not null && _localizeVoice is not null)
        {
            try { (existing, voiceWave) = await _localizeVoice(existing); }
            catch (Exception ex) { _errorLog?.Invoke("Voix posée non rapatriée : " + ex.Message); }
        }
        string quoted = TimeText.ItemQuoted(line.Artist, line.Title);
        var vm = new VoiceOverViewModel(_overSessionFactory, _clock, _dialogs);
        (string Source, VoiceOverlayDto Committed)? uploaded = null;
        vm.CommitHandler = async plan =>
        {
            var overlay = plan.Overlay;
            if (overlay.MediaItemId is null && uploaded is { } up && up.Source == overlay.FilePath)
                overlay = overlay with { MediaItemId = up.Committed.MediaItemId, FilePath = up.Committed.FilePath };
            else if (overlay.MediaItemId is null)
            {
                var committed = await _voiceTracks.CommitOverlayAsync(_stationId, overlay);
                uploaded = (overlay.FilePath, committed);
                overlay = overlay with { MediaItemId = committed.MediaItemId, FilePath = committed.FilePath };
            }
            var hour = await _log.SetOverlayAsync(_stationId, line.Id, overlay);
            string message = $"Voix posée pendant {quoted} : {VoiceOverlayText.Badge(overlay)}.";
            applied(hour, message);
            return message;
        };
        if (existing is not null)
        {
            vm.RemoveHandler = async () =>
            {
                var hour = await _log.SetOverlayAsync(_stationId, line.Id, null);
                string message = $"Voix retirée de {quoted}.";
                applied(hour, message);
                return message;
            };
        }
        vm.Open(host, hostWave, existing, voiceWave);
        return vm;
    }
}
