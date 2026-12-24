using Radio.Automation.Cartwall;

namespace Radio.Client.Core;

/// <summary>Disposition du cartwall d'une station : lue / ecrite via l'API (jalon 11) ou en fichier local (maquette, secours hors ligne).</summary>
public interface ICartwallStore
{
    Task<CartwallLayout> LoadAsync(int stationId, CancellationToken ct = default);
    Task SaveAsync(int stationId, CartwallLayout layout, CancellationToken ct = default);
}

/// <summary>Fichier JSON local par station. Sert de cache hors ligne : la verite reste la base du serveur.</summary>
public sealed class JsonFileCartwallStore : ICartwallStore
{
    private readonly string _directory;
    private readonly Func<int, CartwallLayout>? _defaultFactory;

    public JsonFileCartwallStore(string directory, Func<int, CartwallLayout>? defaultFactory = null)
    {
        _directory = directory;
        _defaultFactory = defaultFactory;
        Directory.CreateDirectory(directory);
    }

    private string PathFor(int stationId) => Path.Combine(_directory, $"cartwall-{stationId}.json");

    public async Task<CartwallLayout> LoadAsync(int stationId, CancellationToken ct = default)
    {
        string path = PathFor(stationId);
        if (File.Exists(path))
        {
            try { return CartwallLayout.FromJson(await File.ReadAllTextAsync(path, ct)); }
            catch (Exception) { /* fichier corrompu : disposition par defaut */ }
        }
        var layout = _defaultFactory?.Invoke(stationId) ?? CartwallLayout.Default();
        await SaveAsync(stationId, layout, ct);
        return layout;
    }

    public async Task SaveAsync(int stationId, CartwallLayout layout, CancellationToken ct = default)
    {
        string path = PathFor(stationId);
        string tmp = path + ".tmp";
        await File.WriteAllTextAsync(tmp, layout.ToJson(), ct);
        File.Move(tmp, path, overwrite: true);
    }
}
