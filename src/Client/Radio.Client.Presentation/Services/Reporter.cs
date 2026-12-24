namespace Radio.Client.Presentation.Services;

/// <summary>Rapport d'avancement immediat (sur le thread de l'appelant : la boucle d'interrogation tourne deja sur celui de l'interface).</summary>
internal sealed class Reporter<T> : IProgress<T>
{
    private readonly Action<T> _report;
    public Reporter(Action<T> report) => _report = report;
    public void Report(T value) => _report(value);
}
