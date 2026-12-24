using Radio.Automation;
using Radio.Automation.Actions;
using Radio.Contracts;

namespace Radio.Server.Core.Health;

/// <summary>
/// Securite d'antenne branchee sur le service d'antenne du serveur : automation, reprise de secours et bouche-trous tires par
/// <see cref="AirFillService"/> (musique seulement, rotation respectee, jamais d'emission longue), declencheur Silence.
/// </summary>
public sealed class ServerAirSafetyActions : IAirSafetyActions
{
    private readonly StationPlayoutService _service;
    private readonly AirFillService _fill;
    private readonly ActionEngine? _actions;

    public ServerAirSafetyActions(StationPlayoutService service, AirFillService fill, ActionEngine? actions)
    {
        _service = service;
        _fill = fill;
        _actions = actions;
    }

    public bool HoldsAir => _service.State == ServerAirState.OnAir;
    public PlayoutMode Mode => _service.Engine.Mode;
    public bool HasPendingEntries => _service.Store.Playlist.With(list => list.Any(e => e.IsPending));
    public bool IsPlaying => _service.Engine.Current is not null;
    public void PlayNext() => _service.Engine.PlayNext();
    public void Resume() => _service.Engine.ResumeAtCurrentTime(TimeSpan.FromMilliseconds(500));

    /// <summary>Reprise de secours (complement ADR-0015 du 2026-09-29) : categorie de secours, puis musique de l'heure, puis toute la musique.</summary>
    public Task<int> EmergencyFillAsync(int count, CancellationToken ct) => _fill.EmergencyFillAsync(count, ct);

    /// <summary>
    /// Bouche-trou avant une heure fixe : a brancher sur <see cref="AutomationEngine.GapFiller"/> (complement ADR-0011 du 2026-09-29 :
    /// comblages courts, musique de l'heure, secours, plusieurs titres si le trou le demande).
    /// </summary>
    public Task<GapFill?> PickGapFillerAsync(GapFillRequest request, CancellationToken ct) => _fill.PickGapFillerAsync(request, ct);

    public void Incident(string kind, string message) => _service.RaiseIncident(new IncidentDto(DateTime.UtcNow, kind, message, null, "server"));

    public Task TriggerSilenceActionsAsync(CancellationToken ct) => _actions is null ? Task.CompletedTask : _actions.TriggerAsync(TriggerKind.Silence, "*", ct);
}
