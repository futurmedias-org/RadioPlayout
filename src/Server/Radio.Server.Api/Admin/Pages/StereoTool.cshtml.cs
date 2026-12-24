using System.Globalization;
using Microsoft.AspNetCore.Http;
using Microsoft.AspNetCore.Mvc;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Core.Encoders;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Stereo Tool integre (administrateur, ADR-0041) de la station tenue par ce serveur : etat, activation, bypass, reduction du niveau du traite, licence en ecriture seule,
/// presets .sts (envoi, historique, reactivation, telechargement) et ouverture de l'interface web relayee par l'API, avec la meme session
/// (ticket a usage unique echange contre le cookie du mandataire). Memes operations que <c>S/stereotool/…</c> (<see cref="StereoToolService"/>).
/// Les fichiers (licence, presets) vivent sur le volume du serveur qui tient la station : une station tenue ailleurs se regle depuis le sien.
/// </summary>
[Need(Perm.TraitementRegler, Perm.TraitementBypass, Perm.TraitementLicence)]
public sealed class StereoToolModel : StationPageModel
{
    public override string Title => "Stereo Tool";
    public override string Nav => "stereotool";

    public StereoToolService? Service => HostedRuntime?.StereoTool;
    public StereoToolStatusDto? Status { get; private set; }
    public IReadOnlyList<StereoToolStsDto> History { get; private set; } = Array.Empty<StereoToolStsDto>();
    /// <summary>Interface publiee par l'ingress d'administration (RADIO_STEREOTOOL_UI_URL), seulement une adresse https.</summary>
    public string? ExternalUiUrl => Uri.TryCreate(Api.StereoToolUiUrl, UriKind.Absolute, out var u) && u.Scheme == Uri.UriSchemeHttps ? u.ToString() : null;

    [BindProperty] public bool Value { get; set; }
    [BindProperty] public string? LicenceKey { get; set; }
    [BindProperty] public IFormFile? StsFile { get; set; }
    [BindProperty] public string? StsName { get; set; }
    /// <summary>Reduction du niveau du traite en dB, saisie positive (« 6 » = -6 dB) ; un signe moins est admis.</summary>
    [BindProperty] public string? Reduction { get; set; }

    /// <summary>« 3,5 dB » (virgule decimale, comme le reste de l'administration).</summary>
    public static string Db(double db) => (db == 0 ? "0" : db.ToString("0.#", CultureInfo.InvariantCulture).Replace('.', ',')) + " dB";

    private async Task<IActionResult?> LoadAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Service is { } stt)
        {
            Status = stt.Status;
            History = stt.Store.History();
        }
        return null;
    }

    public async Task<IActionResult> OnGetAsync() => await LoadAsync() ?? Page();

    private IActionResult Unavailable() => Fail(HostedRuntime is null
        ? "Cette station n'est pas tenue par ce serveur : Stereo Tool se règle sur le serveur qui la tient."
        : "Traitement intégré indisponible : ce serveur tourne sans encodeurs.", Here);

    [Need(Perm.TraitementBypass)]
    public async Task<IActionResult> OnPostEnableAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        if (!Value && stt.ForcedByEnvironment) return Fail("RADIO_STEREOTOOL_CMD est posé (chart : stereoTool.enabled) : le traitement reste actif tant que cette variable l'impose.", Here);
        await stt.SetEnabledAsync(Value, HttpContext.RequestAborted);
        await AuditAsync("stereotool.enable", Station!.Id, Value ? "traitement intégré activé" : "traitement intégré désactivé : les sorties prennent le bus, au niveau réglé");
        return Done(Value ? "Traitement intégré activé : Stereo Tool démarre (son brut aligné le temps de calibrer sa latence)." : "Traitement intégré désactivé : les sorties prennent le bus, au niveau réglé.", Here);
    }

    [Need(Perm.TraitementBypass)]
    public async Task<IActionResult> OnPostBypassAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        await stt.SetBypassAsync(Value, HttpContext.RequestAborted);
        await AuditAsync("stereotool.bypass", Station!.Id, AdminOperations.BypassAuditText(Value));
        return Done(Value ? "Bypass activé : le son brut (aligné) part à l'antenne, Stereo Tool continue de tourner." : "Bypass retiré : retour au son traité.", Here);
    }

    [Need(Perm.TraitementRegler)]
    public async Task<IActionResult> OnPostReductionAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        string text = (Reduction ?? "").Trim().Replace(',', '.').Replace('−', '-');
        if (!double.TryParse(text, NumberStyles.Float, CultureInfo.InvariantCulture, out double reduction) || !double.IsFinite(reduction))
            return Fail($"Réduction illisible : un nombre de décibels entre 0 et {Db(-StereoToolSettings.MinOutputGainDb)} est attendu (ex. 3 ou 4,5).", Here);
        double before = stt.OutputGainDb;
        double kept = await stt.SetOutputGainAsync(-Math.Abs(reduction), HttpContext.RequestAborted);
        await AuditAsync("stereotool.level", Station!.Id, $"réduction du traité : {Db(-kept)} (avant {Db(-before)})");
        return Done(kept == 0
            ? "Aucune réduction : les sorties « traité » partent à plein niveau."
            : $"Sorties « traité » réduites de {Db(-kept)}, tout de suite et en fondu court, brut de remplacement compris (démarrage, panne, bypass). Les sorties « brut » ne changent pas.", Here);
    }

    [Need(Perm.TraitementLicence)]
    public async Task<IActionResult> OnPostLicenceAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        string key = LicenceKey ?? "";
        LicenceKey = null;
        if (StereoToolStore.LicenceError(key) is { } invalid)
        {
            await AuditAsync("stereotool.licence", Station!.Id, "clé refusée (forme)", success: false);
            return Fail("Clé refusée : " + invalid, Here);
        }
        await stt.SetLicenceAsync(key, HttpContext.RequestAborted);
        // La cle n'apparait jamais : ni dans la page, ni dans l'audit, ni dans le journal (seulement sa fin).
        await AuditAsync("stereotool.licence", Station!.Id, AdminOperations.LicenceAuditText(key));
        return Done("Licence enregistrée : Stereo Tool redémarre avec elle, sans couture.", Here);
    }

    [Need(Perm.TraitementLicence)]
    public async Task<IActionResult> OnPostClearLicenceAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        bool removed = await stt.ClearLicenceAsync(HttpContext.RequestAborted);
        await AuditAsync("stereotool.licence", Station!.Id, removed ? "licence retirée" : "aucune licence à retirer");
        return Done(removed ? "Licence retirée : Stereo Tool ajoutera son annonce." : "Aucune licence à retirer.", Here);
    }

    [Need(Perm.TraitementRegler)]
    public async Task<IActionResult> OnPostUploadAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        if (StsFile is null || StsFile.Length == 0) return Fail("Choisissez un fichier .sts à envoyer.", Here);
        string name = StereoToolStore.SafeName(StsFile.FileName);
        try
        {
            await using var stream = StsFile.OpenReadStream();
            var result = await stt.UploadStsAsync(stream, name, StsFile.Length, UserName, HttpContext.RequestAborted);
            await AuditAsync("stereotool.sts.upload", Station!.Id, AdminOperations.StsAuditText(result));
            return Done(result.Message + (result.Warnings.Count > 0 ? " Avertissements : " + string.Join(" ; ", result.Warnings) : ""), Here);
        }
        catch (ArgumentException ex)
        {
            await AuditAsync("stereotool.sts.upload", Station!.Id, $"{name} : {ex.Message}", success: false);
            return Fail("Preset refusé : " + ex.Message, Here);
        }
    }

    [Need(Perm.TraitementRegler)]
    public async Task<IActionResult> OnPostActivateAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        try
        {
            var sts = await stt.ActivateStsAsync(StsName ?? "", HttpContext.RequestAborted);
            await AuditAsync("stereotool.sts.activate", Station!.Id, StsName);
            return Done($"Preset « {sts.Name} » réactivé : Stereo Tool redémarre avec lui.", Here);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException or FileNotFoundException)
        {
            await AuditAsync("stereotool.sts.activate", Station!.Id, $"{StsName} : {ex.Message}", success: false);
            return Fail(ex.Message, Here);
        }
    }

    [Need(Perm.TraitementRegler)]
    public async Task<IActionResult> OnGetDownloadAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Service is not { } stt) return Unavailable();
        if (stt.Store.Active() is not { } sts || stt.Store.ActiveFilePath is not { } path || !System.IO.File.Exists(path)) return Fail("Aucun preset actif à télécharger.", Here);
        await AuditAsync("stereotool.sts.download", Station!.Id, $"{sts.Name} ({sts.SizeBytes} octets)");
        return PhysicalFile(path, "application/octet-stream", sts.Name);
    }

    /// <summary>Interface web de Stereo Tool : ticket a usage unique (60 s) du mandataire de l'API, ouvert dans un nouvel onglet.</summary>
    [Need(Perm.TraitementRegler)]
    public async Task<IActionResult> OnPostOpenUiAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (HostedRuntime is not { } r || (r.StereoTool is null && r.StereoToolUiPort is null)) return Unavailable();
        var proxy = HttpContext.RequestServices.GetRequiredService<StereoToolUiProxy>();
        var ticket = proxy.IssueTicket(UserName, Station!.Code);
        return Redirect(ticket.Url);
    }
}
