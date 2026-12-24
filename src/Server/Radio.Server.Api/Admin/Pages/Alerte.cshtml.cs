using Microsoft.AspNetCore.Mvc;
using Radio.Server.Core.Administration;
using Radio.Server.Core.Alerts;
using Radio.Server.Data;

using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Un webhook d'alerte (ADR-0053, administrateur de tout le serveur) : creation, modification, test, suppression. Adresse en ecriture seule, comme un mot de passe :
/// jamais renvoyee dans la page, champ vide = inchangee, le texte saisi n'est jamais reaffiche ni recopie dans un message, un journal ou l'audit.
/// </summary>
[Need(Perm.ServeurAlertes)]
public sealed class AlerteModel : AdminPageModel
{
    public override string Title => Existing is null ? "Nouveau webhook" : $"Webhook « {Existing.Name} »";
    public override string Nav => "alertes";
    public override (string Url, string Label)? BackLink => ("/admin/alertes", "Alertes");

    /// <summary>Champs du formulaire. Case decochee = champ absent : les valeurs d'un nouveau webhook sont posees par OnGet, jamais par defaut ici.</summary>
    public sealed class WebhookInput
    {
        public string Name { get; set; } = "";
        public string? Url { get; set; }
        public bool IsEnabled { get; set; }
        public string Scope { get; set; } = "all";
        public List<string> Stations { get; set; } = new();
        public List<string> Events { get; set; } = new();
        public AlertSeverity MinSeverity { get; set; } = AlertSeverity.Info;
        public int GroupSeconds { get; set; } = AlertWebhookService.DefaultGroupSeconds;
    }

    [BindProperty(SupportsGet = true)] public int Id { get; set; }
    [BindProperty] public WebhookInput Input { get; set; } = new();
    [BindProperty] public bool ConfirmDelete { get; set; }

    public AlertWebhookView? Existing { get; private set; }
    public List<StationInfo> AllStations { get; private set; } = new();
    public DiscordSendResult? TestResult { get; private set; }

    private AlertWebhookService Service => new(Api.Db);

    private async Task<IActionResult?> LoadAsync()
    {
        AllStations = await new StationAdminService(Api.Db).ListAsync(HttpContext.RequestAborted);
        if (Id > 0)
        {
            Existing = await Service.GetAsync(Id, HttpContext.RequestAborted);
            if (Existing is null) return NotFound();
        }
        return null;
    }

    public async Task<IActionResult> OnGetAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Existing is { } w)
            Input = new WebhookInput
            {
                Name = w.Name,
                IsEnabled = w.IsEnabled,
                Scope = w.Stations.Count == 0 ? "all" : "some",
                Stations = w.Stations.ToList(),
                Events = w.Events.ToList(),
                MinSeverity = w.MinSeverity,
                GroupSeconds = w.GroupSeconds,
            };
        else
        {
            Input.IsEnabled = true;
            Input.Events = AlertEvents.All.Select(e => e.Key).ToList();
        }
        return Page();
    }

    public async Task<IActionResult> OnPostSaveAsync()
    {
        if (await LoadAsync() is { } err) return err;
        string? url = TakeUrl();
        if (AddressInName()) return Page();
        if (Scope(Input.Scope, Input.Stations, AllStations, out var stations) is { } scopeError)
        {
            Error = scopeError;
            return Page();
        }
        var input = new AlertWebhookInput(Input.Name ?? "", url, Input.IsEnabled, stations ?? Array.Empty<string>(), Input.Events, Input.MinSeverity, Input.GroupSeconds);
        try
        {
            var (saved, urlChanged) = await Service.SaveAsync(Id, input, HttpContext.RequestAborted);
            await AuditAsync("alert.webhook.save", null, AlertWebhookService.AuditText(saved, urlChanged, Existing is null));
            Api.Alerts?.Refresh();
            string applied = Api.Alerts is null ? " Le serveur qui tient l'antenne le prend en compte sous 30 s." : "";
            return Done($"Webhook « {saved.Name} » enregistré.{applied}", "/admin/alertes/webhook?id=" + saved.Id);
        }
        catch (ArgumentException ex)
        {
            await AuditAsync("alert.webhook.save", null, $"{Input.Name} : {ex.Message}", success: false);
            Error = ex.Message;
            return Page();
        }
    }

    public async Task<IActionResult> OnPostTestAsync()
    {
        if (await LoadAsync() is { } err) return err;
        string? typed = TakeUrl();
        if (AddressInName()) return Page();
        string name = string.IsNullOrWhiteSpace(Input.Name) ? Existing?.Name ?? "essai" : Input.Name.Trim();
        DiscordWebhookUrl? url;
        if (string.IsNullOrWhiteSpace(typed))
        {
            url = Id > 0 ? await Service.ResolveUrlAsync(Id, HttpContext.RequestAborted) : null;
            if (url is null)
            {
                Error = Id > 0 ? "L'adresse enregistrée n'est pas valide : saisissez-la à nouveau." : "Saisissez l'adresse du webhook pour l'essayer.";
                return Page();
            }
        }
        else if (!DiscordWebhookUrl.TryParse(typed, out url))
        {
            // Rien n'est appele : c'est ici que s'arrete une adresse interne.
            await AuditAsync("alert.webhook.test", null, $"{name} : adresse refusée", success: false);
            Error = AlertWebhookService.InvalidUrlMessage;
            return Page();
        }
        TestResult = await AlertesModel.SendTestAsync(Api, name, url, HttpContext.RequestAborted);
        await AuditAsync("alert.webhook.test", null, $"{name} : {TestResult.Reason}", TestResult.Success);
        return Page();
    }

    public async Task<IActionResult> OnPostDeleteAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Existing is null) return NotFound();
        if (!ConfirmDelete) return Fail("Cochez la case de confirmation pour supprimer le webhook.", "/admin/alertes/webhook?id=" + Existing.Id);
        var removed = await Service.DeleteAsync(Existing.Id, HttpContext.RequestAborted);
        await AuditAsync("alert.webhook.delete", null, removed is null ? $"#{Existing.Id} inconnu" : removed.Name, removed is not null);
        if (removed is null) return Fail("Webhook introuvable : actualisez la page.", "/admin/alertes");
        Api.Alerts?.Refresh();
        return Done($"Webhook « {removed.Name} » supprimé.", "/admin/alertes");
    }

    /// <summary>Prend l'adresse saisie et la retire du modele : la page rendue apres une erreur ou un test ne peut pas la contenir.</summary>
    private string? TakeUrl()
    {
        string? url = Input.Url;
        Input.Url = null;
        ModelState.Remove("Input.Url");
        return url;
    }

    /// <summary>L'adresse collee dans le champ du nom ne se reaffiche pas et ne va ni a l'audit ni au journal.</summary>
    private bool AddressInName()
    {
        if (!AlertWebhookService.LooksLikeAddress(Input.Name)) return false;
        Input.Name = "";
        Error = AlertWebhookService.AddressInNameMessage;
        return true;
    }

    /// <summary>
    /// Stations choisies : « all » = toutes (liste vide en base), sinon les codes coches, connus du serveur. Rend un message d'erreur, ou null avec la liste a enregistrer.
    /// </summary>
    private static string? Scope(string scope, IReadOnlyList<string> selected, IReadOnlyList<StationInfo> stations, out IReadOnlyList<string>? result)
    {
        result = null;
        if (scope != "some") return null;
        var codes = selected.Select(c => stations.FirstOrDefault(s => s.Code.Equals(c, StringComparison.OrdinalIgnoreCase))?.Code).OfType<string>()
            .Distinct(StringComparer.OrdinalIgnoreCase).ToList();
        if (codes.Count == 0) return "Choisissez au moins une station, ou « Toutes les stations ».";
        result = codes;
        return null;
    }
}
