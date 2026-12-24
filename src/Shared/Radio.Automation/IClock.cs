namespace Radio.Automation;

/// <summary>Horloge injectable : temps reel en production, pilotee a la main dans les tests.</summary>
public interface IClock
{
    DateTime UtcNow { get; }
}

public sealed class SystemClock : IClock
{
    public static readonly SystemClock Instance = new();
    public DateTime UtcNow => DateTime.UtcNow;
}

public sealed class ManualClock : IClock
{
    private long _ticks;
    public ManualClock(DateTime start) => _ticks = start.Ticks;
    public DateTime UtcNow => new(Interlocked.Read(ref _ticks), DateTimeKind.Utc);
    public void Advance(TimeSpan delta) => Interlocked.Add(ref _ticks, delta.Ticks);
    public void Set(DateTime utc) => Interlocked.Exchange(ref _ticks, utc.Ticks);
}
