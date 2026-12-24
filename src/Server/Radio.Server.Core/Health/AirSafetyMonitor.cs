using Microsoft.Extensions.Logging;
using Microsoft.Extensions.Logging.Abstractions;
using Radio.Automation;
using Radio.Contracts;

namespace Radio.Server.Core.Health;

/// <summary>Ce que la securite d'antenne peut faire ; implemente sur le service d'antenne, bouchonne dans les tests.</summary>
public interface IAirSafetyActions
{
    /// <summary>Le serveur tient l'antenne (sinon un silence est l'affaire du studio qui la tient).</summary>
    bool HoldsAir { get; }
    PlayoutMode Mode { get; }
    bool HasPendingEntries { get; }
    bool IsPlaying { get; }
    void PlayNext();
    void Resume();
    /// <summary>Insere des elements de secours (categorie de secours, sinon les moins recemment diffuses). Retourne le nombre insere.</summary>
    Task<int> EmergencyFillAsync(int count, CancellationToken ct);
    void Incident(string kind, string message);
    /// <summary>Declencheur Silence du moteur d'actions (liaisons configurees par l'exploitant).</summary>
    Task TriggerSilenceActionsAsync(CancellationToken ct);
}

public sealed record AirSafetyOptions(
    /// <summary>Apres le silence declare, delai avant la premiere action automatique (laisse le temps aux actions configurees).</summary>
    TimeSpan? GraceBeforeAction = null,
    /// <summary>Entre deux paliers d'escalade.</summary>
    TimeSpan? Escalation = null,
    int EmergencyItems = 5,
    /// <summary>Playlist vide et rien a tirer : les essais s'espacent en doublant depuis <see cref="Escalation"/>, jusqu'a ce plafond.</summary>
    TimeSpan? EmptyRetryMax = null,
    /// <summary>Playlist vide et rien a tirer : le premier echec est un incident, puis un rappel a cette periode.</summary>
    TimeSpan? EmptyReminder = null)
{
    public TimeSpan GraceValue => GraceBeforeAction ?? TimeSpan.FromSeconds(5);
    public TimeSpan EscalationValue => Escalation ?? TimeSpan.FromSeconds(15);
    public TimeSpan EmptyRetryMaxValue => EmptyRetryMax ?? TimeSpan.FromMinutes(2);
    public TimeSpan EmptyReminderValue => EmptyReminder ?? TimeSpan.FromHours(1);
}

/// <summary>
/// Securite d'antenne : quand le silence est declare et que le serveur tient l'antenne en AUTO, escalade bornee :
/// 1) declencheur Silence du moteur d'actions (l'exploitant a pu configurer quoi faire) ; 2) apres la grace, si toujours
/// silencieux : PlayNext (ou Resume si rien n'est en cours) ; 3) au palier suivant, si la playlist est vide : remplissage
/// de secours puis PlayNext ; 4) puis on recommence a chaque palier. Chaque etape est un incident. Le retour du son
/// arrete l'escalade et journalise la duree du trou. En ASSIST / LIVE ou quand un studio tient l'antenne : incident seulement.
/// Station sans rien a diffuser (playlist vide, aucun element de secours) : essais espaces et incident unique avec un rappel, au lieu d'un passage
/// complet du catalogue et d'une ligne d'incident toutes les 15 s ; une ligne qui arrive dans la playlist est servie au tour suivant (1 s).
/// </summary>
public sealed class AirSafetyMonitor
{
    private readonly IAirSafetyActions _actions;
    private readonly AirSafetyOptions _opt;
    private readonly ILogger _log;
    private readonly object _gate = new();
    private DateTime? _silentSince;
    private DateTime? _nextStepUtc;
    private int _step;
    private int _emptyFails;
    private DateTime? _lastEmptyIncidentUtc;

    public AirSafetyMonitor(IAirSafetyActions actions, AirSafetyOptions? options = null, ILogger? log = null)
    {
        _actions = actions;
        _opt = options ?? new AirSafetyOptions();
        _log = log ?? NullLogger.Instance;
    }

    public int Interventions { get; private set; }
    public bool IsEscalating => _silentSince is not null;

    /// <summary>A brancher sur SilenceDetector.SilenceStarted.</summary>
    public void OnSilenceStarted(DateTime sinceUtc)
    {
        lock (_gate)
        {
            _silentSince = sinceUtc;
            _step = 0;
            _emptyFails = 0;
            _lastEmptyIncidentUtc = null;
            _nextStepUtc = DateTime.UtcNow + _opt.GraceValue;
        }
        _actions.Incident("silence", $"Silence à l'antenne depuis {sinceUtc:HH:mm:ss} UTC" + (_actions.HoldsAir ? "" : " (antenne tenue par un studio : pas d'action automatique)"));
        _ = SafeAsync(() => _actions.TriggerSilenceActionsAsync(CancellationToken.None));
    }

    /// <summary>A brancher sur SilenceDetector.SilenceEnded.</summary>
    public void OnSilenceEnded(DateTime sinceUtc, TimeSpan duration)
    {
        int steps;
        lock (_gate) { steps = _step; _silentSince = null; _nextStepUtc = null; _step = 0; _emptyFails = 0; _lastEmptyIncidentUtc = null; }
        _actions.Incident("silence-fin", $"Retour du son après {duration:mm\\:ss} de silence" + (steps > 0 ? $" ({steps} intervention(s) automatique(s))" : ""));
    }

    /// <summary>A appeler regulierement (1 s) : execute le palier d'escalade du en cas de silence persistant.</summary>
    public async Task TickAsync(DateTime nowUtc, CancellationToken ct = default)
    {
        int step;
        // Station vide qui attend son prochain essai : une ligne arrivee dans la playlist n'attend pas.
        bool contentArrived = Volatile.Read(ref _emptyFails) > 0 && _actions.HasPendingEntries;
        lock (_gate)
        {
            if (_silentSince is null || _nextStepUtc is null || (nowUtc < _nextStepUtc && !contentArrived)) return;
            step = ++_step;
            _nextStepUtc = nowUtc + _opt.EscalationValue;
            if (contentArrived) { _emptyFails = 0; _lastEmptyIncidentUtc = null; }
        }
        if (!_actions.HoldsAir || _actions.Mode != PlayoutMode.Auto)
        {
            if (step == 1) _actions.Incident("silence", _actions.HoldsAir ? $"Silence persistant en mode {_actions.Mode} : aucune action automatique (l'animateur a la main)" : "Silence persistant : l'antenne est tenue par un studio");
            return;
        }
        Interventions++;
        try
        {
            if (!_actions.HasPendingEntries)
            {
                int n = await _actions.EmergencyFillAsync(_opt.EmergencyItems, ct);
                if (n == 0) { NoteNothingToDraw(nowUtc); return; }
                lock (_gate) { _emptyFails = 0; _lastEmptyIncidentUtc = null; }
                _actions.Incident("silence-secours", $"Playlist vide : {n} élément(s) de secours insérés");
            }
            if (_actions.IsPlaying) { _actions.PlayNext(); _actions.Incident("silence-action", $"Palier {step} : passage à l'élément suivant"); }
            else { _actions.Resume(); _actions.Incident("silence-action", $"Palier {step} : reprise de l'antenne à l'heure courante"); }
        }
        catch (Exception ex)
        {
            _actions.Incident("silence-action", $"Palier {step} en échec : {ex.Message}");
        }
    }

    /// <summary>Rien a tirer : prochain essai plus tard (double a chaque echec, borne), incident au premier echec puis en rappel seulement.</summary>
    private void NoteNothingToDraw(DateTime nowUtc)
    {
        int fails;
        bool report;
        lock (_gate)
        {
            if (_silentSince is null) return; // le son est revenu pendant l'essai
            fails = ++_emptyFails;
            double wait = _opt.EscalationValue.TotalSeconds * Math.Pow(2, Math.Min(fails, 16));
            _nextStepUtc = nowUtc + TimeSpan.FromSeconds(Math.Min(wait, _opt.EmptyRetryMaxValue.TotalSeconds));
            report = _lastEmptyIncidentUtc is not { } last || nowUtc - last >= _opt.EmptyReminderValue;
            if (report) _lastEmptyIncidentUtc = nowUtc;
        }
        if (report) _actions.Incident("silence-secours", "Playlist vide et aucun élément de secours disponible" + (fails > 1 ? $" (toujours rien après {fails} essais)" : ""));
    }

    private async Task SafeAsync(Func<Task> action)
    {
        try { await action(); }
        catch (Exception ex) { _log.LogWarning("Actions de silence : {Error}", ex.Message); }
    }
}
