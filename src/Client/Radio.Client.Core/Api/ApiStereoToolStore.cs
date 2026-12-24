using System.Net;
using System.Text.Json;
using Radio.Contracts;

namespace Radio.Client.Core.Api;

/// <summary>
/// Traitement Stereo Tool integre par l'API (S/stereotool, contrat 1.7, ADR-0041) : etat (tous), bypass, preset, licence et ticket de
/// l'interface web (administrateur). Chaque erreur HTTP devient une <see cref="StereoToolException"/> en francais. Le poste ne s'en sert
/// plus depuis 0.3.4 (ces reglages sont dans l'administration web du serveur) : client type des tests d'integration de l'API.
/// </summary>
public sealed class ApiStereoToolStore
{
    private readonly ApiClient _api;
    private readonly string _base;

    public ApiStereoToolStore(ApiClient api, string stationCode)
    {
        _api = api;
        _base = $"/api/stations/{Uri.EscapeDataString(stationCode)}/stereotool";
    }

    public Task<StereoToolStatusDto> GetStatusAsync(CancellationToken ct = default) => Guard(() => _api.GetAsync<StereoToolStatusDto>(_base, ct), ct);

    public Task<StereoToolStatusDto> SetBypassAsync(bool bypass, CancellationToken ct = default)
        => Guard(() => _api.PostAsync<StereoToolStatusDto>(_base + "/bypass", new StereoToolBypassRequest(bypass), ct), ct);

    public async Task<StereoToolStsUploadResultDto> UploadStsAsync(string localPath, IProgress<double>? progress = null, CancellationToken ct = default)
    {
        var info = new FileInfo(localPath);
        if (!info.Exists) throw new StereoToolException($"Fichier introuvable : {localPath}");
        return await Guard(async () =>
        {
            await using var fs = info.OpenRead();
            return await _api.PostStreamAsync<StereoToolStsUploadResultDto>($"{_base}/sts?fileName={Uri.EscapeDataString(info.Name)}&length={info.Length}", fs, info.Length, progress, ct: ct);
        }, ct);
    }

    public Task DownloadActiveStsAsync(string localPath, CancellationToken ct = default)
        => Guard(async () => { await _api.DownloadFileAsync(_base + "/sts", localPath, null, ct); return true; }, ct);

    public Task<StereoToolStatusDto> SetLicenceAsync(string key, CancellationToken ct = default)
        => Guard(() => _api.PutAsync<StereoToolStatusDto>(_base + "/licence", new StereoToolLicenceRequest(key), ct), ct);

    public Task<StereoToolStatusDto> ClearLicenceAsync(CancellationToken ct = default) => Guard(() => _api.DeleteAsync<StereoToolStatusDto>(_base + "/licence", ct), ct);

    public async Task<Uri> OpenUiAsync(CancellationToken ct = default)
    {
        var ticket = await Guard(() => _api.PostAsync<StereoToolUiTicketDto>(_base + "/ui-ticket", null, ct), ct);
        return new Uri(_api.BaseAddress, ticket.Url);
    }

    internal static async Task<T> Guard<T>(Func<Task<T>> call, CancellationToken ct)
    {
        try { return await call(); }
        catch (ApiException ex) { throw new StereoToolException(Describe(ex), ex, (int)ex.Status); }
        catch (CertificateRejectedException ex) { throw new StereoToolException(ex.Message, ex); }
        catch (HttpRequestException ex) { throw new StereoToolException("Serveur injoignable : " + ex.Message, ex); }
        catch (JsonException ex) { throw new StereoToolException("Réponse du serveur illisible : " + ex.Message, ex); }
        catch (TaskCanceledException ex) when (!ct.IsCancellationRequested) { throw new StereoToolException("Le serveur ne répond pas (délai dépassé).", ex); }
    }

    /// <summary>Phrase francaise pour une erreur du traitement integre ou des sorties.</summary>
    public static string Describe(ApiException ex)
    {
        string detail = ex.Error?.Detail ?? ex.Error?.Error ?? ex.Message;
        return ex.Status switch
        {
            HttpStatusCode.Forbidden => "Accès refusé : votre compte n'a pas le droit de régler le traitement.",
            HttpStatusCode.Unauthorized => "Session expirée : reconnectez-vous.",
            HttpStatusCode.NotFound when ex.Error?.Error is { } e && e.Contains("station non tenue") => "Ce serveur ne tient pas cette station à l'antenne.",
            HttpStatusCode.NotFound when ex.Error is null => "Ce serveur ne connaît pas encore cette fonction : mettez-le à jour.",
            HttpStatusCode.NotFound => detail.Length > 0 ? char.ToUpper(detail[0]) + detail[1..] + "." : "Introuvable sur le serveur.",
            HttpStatusCode.Conflict => "Opération refusée : " + detail,
            HttpStatusCode.BadRequest => (ex.Error?.Error is { Length: > 0 } title ? char.ToUpper(title[0]) + title[1..] + " : " : "Requête refusée : ") + detail,
            HttpStatusCode.UpgradeRequired => "Mettez à jour le poste : le contrat de l'API a changé.",
            _ => "Erreur du serveur : " + ex.Message,
        };
    }
}

/// <summary>Sorties de diffusion par l'API (S/outputs, contrat 1.7, administrateur) ; client type des tests d'integration de l'API.</summary>
public sealed class ApiBroadcastOutputStore
{
    private readonly ApiClient _api;
    private readonly string _base;

    public ApiBroadcastOutputStore(ApiClient api, string stationCode)
    {
        _api = api;
        _base = $"/api/stations/{Uri.EscapeDataString(stationCode)}/outputs";
    }

    public async Task<IReadOnlyList<BroadcastOutputDto>> ListAsync(CancellationToken ct = default)
        => await ApiStereoToolStore.Guard(() => _api.GetAsync<List<BroadcastOutputDto>>(_base, ct), ct);

    public Task<BroadcastOutputDto> SaveAsync(BroadcastOutputUpsertDto output, CancellationToken ct = default)
        => ApiStereoToolStore.Guard(() => _api.PutAsync<BroadcastOutputDto>(_base, output, ct), ct);

    public Task<bool> DeleteAsync(long id, CancellationToken ct = default) => ApiStereoToolStore.Guard(() => _api.DeleteAsync<bool>($"{_base}/{id}", ct), ct);

    public Task<OutputTestResultDto> TestAsync(BroadcastOutputUpsertDto output, CancellationToken ct = default)
        => ApiStereoToolStore.Guard(() => _api.PostAsync<OutputTestResultDto>(_base + "/test", output, ct), ct);
}
