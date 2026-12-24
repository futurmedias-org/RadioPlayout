using System.Net;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>
/// Comptes via les points d'entree d'administration de l'API (GET / PUT /api/users, DELETE /api/users/{nom} ; role Admin, audites cote
/// serveur). Chaque erreur HTTP devient une <see cref="UserAdminException"/> en francais : 403 = role administrateur requis, 409 = regle
/// metier du serveur (dernier administrateur, propre compte), 400 = requete refusee, 401 = session expiree.
/// </summary>
public sealed class ApiUserAdminStore : IUserAdminStore
{
    private readonly ApiClient _api;

    public ApiUserAdminStore(ApiClient api) => _api = api;

    public async Task<IReadOnlyList<UserDto>> ListAsync(CancellationToken ct = default)
        => await GuardAsync(() => _api.GetAsync<List<UserDto>>("/api/users", ct), ct);

    public Task<UserDto> UpsertAsync(UserUpsertRequest request, CancellationToken ct = default)
        => GuardAsync(() => _api.PutAsync<UserDto>("/api/users", request, ct), ct);

    public Task<bool> DeleteAsync(string username, CancellationToken ct = default)
        => GuardAsync(() => _api.DeleteAsync<bool>("/api/users/" + Uri.EscapeDataString(username), ct), ct);

    private static async Task<T> GuardAsync<T>(Func<Task<T>> call, CancellationToken ct)
    {
        try { return await call(); }
        catch (ApiException ex) { throw new UserAdminException(Describe(ex), ex, (int)ex.Status); }
        catch (HttpRequestException ex) { throw new UserAdminException("Serveur injoignable : " + ex.Message, ex); }
        catch (TaskCanceledException ex) when (!ct.IsCancellationRequested) { throw new UserAdminException("Le serveur ne répond pas (délai dépassé).", ex); }
    }

    /// <summary>Phrase francaise pour une erreur de l'API d'administration.</summary>
    public static string Describe(ApiException ex)
    {
        string detail = ex.Error?.Detail ?? ex.Error?.Error ?? ex.Message;
        return ex.Status switch
        {
            HttpStatusCode.Forbidden => "Accès refusé : votre compte n'a pas le droit de gérer les comptes.",
            HttpStatusCode.Unauthorized => "Session expirée : reconnectez-vous pour gérer les comptes.",
            HttpStatusCode.Conflict => "Opération refusée : " + detail,
            HttpStatusCode.BadRequest => "Requête refusée par le serveur : " + detail,
            HttpStatusCode.NotFound => "Compte introuvable sur le serveur : actualisez la liste (F5).",
            HttpStatusCode.UpgradeRequired => "Mettez à jour le client : le contrat de l'API a changé.",
            _ => "Erreur du serveur : " + ex.Message,
        };
    }
}
