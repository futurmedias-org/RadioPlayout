using Radio.Audio;
using Radio.Audio.Backends;

namespace Radio.Client.NativeAudio;

/// <summary>
/// Backend composite : chaque ouverture va au backend de son <see cref="AudioOutputSettings.Api"/> (par exemple ASIO vers NAudio sous
/// Windows), tout le reste au backend principal (miniaudio). L'enumeration reunit les peripheriques du principal et, pour chaque route, ceux
/// de son API ; une route qui echoue a enumerer n'efface pas les autres.
/// </summary>
public sealed class ApiRoutingBackend : IAudioBackend
{
    private readonly IAudioBackend _primary;
    private readonly List<ApiRoute> _routes = new();

    private sealed record ApiRoute(AudioApi Api, IAudioBackend Backend, Func<IReadOnlyList<AudioDeviceInfo>> Devices);

    public ApiRoutingBackend(IAudioBackend primary)
    {
        _primary = primary ?? throw new ArgumentNullException(nameof(primary));
    }

    /// <summary>
    /// Confie <paramref name="api"/> a <paramref name="backend"/>. <paramref name="devices"/> : ses peripheriques (par defaut ceux de son
    /// enumeration, filtres sur l'API). A appeler a la composition, avant tout usage.
    /// </summary>
    public ApiRoutingBackend Route(AudioApi api, IAudioBackend backend, Func<IReadOnlyList<AudioDeviceInfo>>? devices = null)
    {
        ArgumentNullException.ThrowIfNull(backend);
        _routes.RemoveAll(r => r.Api == api);
        _routes.Add(new ApiRoute(api, backend, devices ?? (() => backend.EnumerateOutputDevices().Where(d => d.Api == api).ToList())));
        return this;
    }

    public IAudioBackend Primary => _primary;

    /// <summary>Backend qui ouvre <paramref name="api"/>.</summary>
    public IAudioBackend BackendFor(AudioApi api) => _routes.FirstOrDefault(r => r.Api == api)?.Backend ?? _primary;

    public string Name => _routes.Count == 0 ? _primary.Name : _primary.Name + " + " + string.Join(" + ", _routes.Select(r => $"{r.Api} : {r.Backend.Name}"));

    public IReadOnlyList<AudioDeviceInfo> EnumerateOutputDevices()
    {
        var list = new List<AudioDeviceInfo>();
        try { list.AddRange(_primary.EnumerateOutputDevices().Where(d => _routes.All(r => r.Api != d.Api))); }
        catch (Exception) { /* pilote principal indisponible : les routes restent proposees */ }
        foreach (var route in _routes)
        {
            try { list.AddRange(route.Devices()); }
            catch (Exception) { /* pilote de la route absent (aucun ASIO installe...) */ }
        }
        return list;
    }

    public IAudioOutput OpenOutput(AudioOutputSettings settings, IAudioRenderCallback callback)
    {
        ArgumentNullException.ThrowIfNull(settings);
        return BackendFor(settings.Api).OpenOutput(settings, callback);
    }
}
