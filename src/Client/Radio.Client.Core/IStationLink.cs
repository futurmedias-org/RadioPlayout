using Radio.Contracts;

namespace Radio.Client.Core;

/// <summary>
/// Liaison client -> serveur pour une station. Abstraction du transport : l'API REST + WebSocket (jalon 11)
/// et la liaison en memoire des tests d'integration implementent le meme contrat. Toute methode peut lever
/// (reseau coupe) : la session traite l'exception comme une perte de lien.
/// </summary>
public interface IStationLink
{
    Task<StationStateDto> GetStateAsync(CancellationToken ct = default);
    Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest request, CancellationToken ct = default);
    Task<LockResult> RequestControlAsync(string clientId, string clientName, bool force, CancellationToken ct = default);
    Task<bool> ReleaseControlAsync(string clientId, Guid token, CancellationToken ct = default);
    /// <summary>Retourne le nombre d'entrees acceptees (les doublons deja connus comptent comme acceptes cote client).</summary>
    Task<int> PushAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default);
}

/// <summary>Translation des chemins serveur (Linux, SMB) vers le poste client (lettre reseau).</summary>
public sealed record PathMapping(string ServerPrefix, string ClientPrefix)
{
    public string Map(string serverPath)
    {
        if (string.IsNullOrEmpty(ServerPrefix) || !serverPath.StartsWith(ServerPrefix, StringComparison.OrdinalIgnoreCase)) return serverPath;
        string rest = serverPath[ServerPrefix.Length..].TrimStart('/', '\\');
        char sep = ClientPrefix.Contains('\\') ? '\\' : '/';
        return ClientPrefix.TrimEnd('/', '\\') + sep + rest.Replace(sep == '\\' ? '/' : '\\', sep);
    }
}
