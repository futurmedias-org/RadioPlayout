


namespace Radio.Client.Presentation.Services;

/// <summary>
/// Horloge unique de rafraichissement de l'UI (20-30 Hz). Tous les compteurs s'y abonnent :
/// jamais un DispatcherTimer par controle. Interface sans dependance a un framework d'interface pour les tests de ViewModels.
/// </summary>
public interface IUiClock
{
    /// <summary>Delta depuis le tick precedent, et heure courante.</summary>
    event Action<TimeSpan, DateTime>? Tick;
}


/// <summary>
/// Horloge d'une antenne ouverte : relaie celle du poste tant que la session vit. Les ecrans s'y abonnent sans jamais se desabonner, ce qui ne posait pas de probleme tant qu'une antenne
/// durait autant que le processus ; fermer celle-ci coupe d'un coup tous ces abonnes, qui ne tournent plus sur une session liberee.
/// </summary>
public sealed class SessionUiClock : IUiClock, IDisposable
{
    private readonly IUiClock _source;

    public SessionUiClock(IUiClock source)
    {
        _source = source;
        _source.Tick += Forward;
    }

    public event Action<TimeSpan, DateTime>? Tick;

    private void Forward(TimeSpan delta, DateTime now) => Tick?.Invoke(delta, now);

    public void Dispose()
    {
        _source.Tick -= Forward;
        Tick = null;
    }
}

/// <summary>Horloge pilotee a la main : tests de ViewModels sans UI.</summary>
public sealed class ManualUiClock : IUiClock
{
    public event Action<TimeSpan, DateTime>? Tick;
    public void Advance(TimeSpan delta, DateTime? now = null) => Tick?.Invoke(delta, now ?? DateTime.Now);
}
