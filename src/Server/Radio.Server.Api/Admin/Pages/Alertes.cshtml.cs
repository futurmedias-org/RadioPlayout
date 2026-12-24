using Microsoft.AspNetCore.Mvc;
using Radio.Server.Core.Alerts;
using Radio.Server.Data;

using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Alertes Discord (ADR-0053, administrateur de tout le serveur) : liste des webhooks, adresse masquee, etat d'envoi vu de ce processus, bouton « Envoyer un test »,
/// catalogue des evenements. Modification et suppression : <see cref="AlerteModel"/>.
/// </summary>
[Need(Perm.ServeurAlertes)]
public sealed class AlertesModel : AdminPageModel
{
    public override string Title => "Alertes";
    public override string Nav => "alertes";

    public List<AlertWebhookView> Webhooks { get; private set; } = new();
    public AlertHub? Hub => Api.Alerts;

    [BindProperty] public int Id { get; set; }

    public async Task OnGetAsync() => Webhooks = await new AlertWebhookService(Api.Db).ListAsync(HttpContext.RequestAborted);

    public async Task<IActionResult> OnPostTestAsync()
    {
        var service = new AlertWebhookService(Api.Db);
        var webhook = await service.GetAsync(Id, HttpContext.RequestAborted);
        if (webhook is null) return Fail("Webhook introuvable : actualisez la page.", Here);
        var url = await service.ResolveUrlAsync(Id, HttpContext.RequestAborted);
        var result = await SendTestAsync(Api, webhook.Name, url, HttpContext.RequestAborted);
        await AuditAsync("alert.webhook.test", null, $"{webhook.Name} : {result.Reason}", result.Success);
        return result.Success ? Done($"Test envoyé sur « {webhook.Name} » : regardez le salon Discord.", Here) : Fail($"Test en échec sur « {webhook.Name} » : {result.Reason}.", Here);
    }

    private const string Here = "/admin/alertes";

    /// <summary>Un seul essai, le temps d'une requete : le resultat s'affiche tel quel, sans tache de fond ni nouvel essai.</summary>
    internal static async Task<DiscordSendResult> SendTestAsync(ApiContext api, string name, DiscordWebhookUrl? url, CancellationToken ct)
    {
        if (url is null) return new DiscordSendResult(DiscordSendOutcome.Rejected, "l'adresse enregistrée n'est pas valide");
        var client = api.AlertClient ?? api.Alerts?.Client ?? DiscordWebhookClient.Shared;
        try { return await client.SendAsync(url, DiscordAlertMessage.TestPayload(name, DateTime.UtcNow), ct); }
        catch (OperationCanceledException) { return new DiscordSendResult(DiscordSendOutcome.Failed, "requête interrompue"); }
    }

    public static string SeverityTone(AlertSeverity severity) => severity switch
    {
        AlertSeverity.Critical => "error",
        AlertSeverity.Warning => "warning",
        _ => "info",
    };
}
