using Radio.Client.Core;
using Radio.Contracts;
using Radio.Server.Core;

namespace Radio.Integration.Tests;

/// <summary>
/// Liaison client -> serveur en memoire, avec injection de panne reseau. Le meme contrat sera porte
/// par l'API REST / WebSocket (jalon 11) ; ici on teste la logique de resilience sans transport.
/// </summary>
public sealed class InProcessStationLink : IStationLink
{
    private readonly StationPlayoutService _server;

    public InProcessStationLink(StationPlayoutService server) => _server = server;

    /// <summary>true = lien coupe : toute operation leve, comme un socket ferme.</summary>
    public volatile bool Down;
    public int Calls;

    private void Check()
    {
        Interlocked.Increment(ref Calls);
        if (Down) throw new IOException("lien reseau coupe (simulation)");
    }

    public Task<StationStateDto> GetStateAsync(CancellationToken ct = default) { Check(); return Task.FromResult(_server.GetState()); }
    public Task<HeartbeatResponse> HeartbeatAsync(HeartbeatRequest request, CancellationToken ct = default) { Check(); return _server.HeartbeatAsync(request, ct); }
    public Task<LockResult> RequestControlAsync(string clientId, string clientName, bool force, CancellationToken ct = default) { Check(); return _server.RequestClientControlAsync(clientId, clientName, force, ct); }
    public Task<bool> ReleaseControlAsync(string clientId, Guid token, CancellationToken ct = default) { Check(); return _server.ReleaseClientControlAsync(clientId, token, ct); }
    public Task<int> PushAsRunAsync(IReadOnlyList<AsRunDto> items, CancellationToken ct = default) { Check(); return _server.AcceptAsRunAsync(items, ct); }
}
