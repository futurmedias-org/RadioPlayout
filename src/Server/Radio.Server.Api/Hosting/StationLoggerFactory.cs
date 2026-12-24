using System.Collections;
using Microsoft.Extensions.Logging;

namespace Radio.Server.Api.Hosting;

/// <summary>
/// Journal d'une station quand un processus en heberge plusieurs (ADR-0049) : chaque message commence par « [CODE] » et porte la propriete
/// structuree <c>Station</c> (journal JSON du cluster). Le gabarit du message est prolonge, pas seulement le texte : Serilog (qui lit le gabarit
/// « {OriginalFormat} ») comme tout autre fournisseur (qui lit le texte formate) affichent le prefixe. En mode une station, le journal n'est
/// pas enveloppe : rien ne change.
/// </summary>
public sealed class StationLoggerFactory : ILoggerFactory
{
    private readonly ILoggerFactory _inner;
    private readonly string _code;

    public StationLoggerFactory(ILoggerFactory inner, string stationCode)
    {
        _inner = inner;
        _code = stationCode;
    }

    public ILogger CreateLogger(string categoryName) => new StationLogger(_inner.CreateLogger(categoryName), _code);

    public void AddProvider(ILoggerProvider provider) => _inner.AddProvider(provider);

    /// <summary>La fabrique enveloppee appartient au processus : elle n'est pas liberee ici.</summary>
    public void Dispose() { }

    private sealed class StationLogger : ILogger
    {
        private readonly ILogger _inner;
        private readonly string _code;

        public StationLogger(ILogger inner, string code)
        {
            _inner = inner;
            _code = code;
        }

        public IDisposable? BeginScope<TState>(TState state) where TState : notnull => _inner.BeginScope(state);

        public bool IsEnabled(LogLevel logLevel) => _inner.IsEnabled(logLevel);

        public void Log<TState>(LogLevel logLevel, EventId eventId, TState state, Exception? exception, Func<TState, Exception?, string> formatter)
        {
            if (!_inner.IsEnabled(logLevel)) return;
            string text = "[" + _code + "] " + formatter(state, exception);
            if (state is IReadOnlyList<KeyValuePair<string, object?>> structured)
            {
                var values = new List<KeyValuePair<string, object?>>(structured.Count + 1);
                foreach (var kv in structured)
                    values.Add(kv.Key == "{OriginalFormat}" && kv.Value is string format ? new(kv.Key, "[{Station}] " + format) : kv);
                values.Add(new("Station", _code));
                _inner.Log(logLevel, eventId, new Prefixed(values, text), exception, static (s, _) => s.Text);
            }
            else _inner.Log(logLevel, eventId, new Prefixed(new[] { new KeyValuePair<string, object?>("Station", _code) }, text), exception, static (s, _) => s.Text);
        }
    }

    private sealed class Prefixed : IReadOnlyList<KeyValuePair<string, object?>>
    {
        private readonly IReadOnlyList<KeyValuePair<string, object?>> _values;

        public Prefixed(IReadOnlyList<KeyValuePair<string, object?>> values, string text)
        {
            _values = values;
            Text = text;
        }

        public string Text { get; }
        public int Count => _values.Count;
        public KeyValuePair<string, object?> this[int index] => _values[index];
        public IEnumerator<KeyValuePair<string, object?>> GetEnumerator() => _values.GetEnumerator();
        IEnumerator IEnumerable.GetEnumerator() => GetEnumerator();
        public override string ToString() => Text;
    }
}
