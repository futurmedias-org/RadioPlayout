using Microsoft.AspNetCore.Mvc;
using Radio.Server.Core.Airchecks;

using Radio.Contracts;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Stockage S3 des piges (ADR-0057, administrateur de tout le serveur : le bucket couvre toutes les stations). Cle secrete en ecriture seule, comme un mot de passe : jamais renvoyee dans la page, champ vide = inchangee,
/// le texte saisi n'est jamais reaffiche ni recopie dans un message, un journal ou l'audit. Pris a chaud : le processus qui tient l'antenne relit les reglages, tout de suite s'il est celui-ci, sous 30 s sinon.
/// </summary>
[Need(Perm.ServeurStockage)]
public sealed class PigesS3Model : AdminPageModel
{
    public override string Title => "Stockage S3 des piges";
    public override string Nav => "piges-s3";

    /// <summary>Champs du formulaire. Case decochee = champ absent : les valeurs d'un nouveau reglage sont posees par OnGet.</summary>
    public sealed class SettingsInput
    {
        public bool Enabled { get; set; }
        public string? Endpoint { get; set; }
        public string? Region { get; set; }
        public string? Bucket { get; set; }
        public string? Prefix { get; set; }
        public string? AccessKey { get; set; }
        public string? SecretKey { get; set; }
        public bool PathStyle { get; set; }
        public int LocalKeepHours { get; set; } = AircheckS3Settings.DefaultLocalKeepHours;
        public int MaxUploadMbps { get; set; } = AircheckS3Settings.DefaultMaxUploadMbps;
    }

    [BindProperty] public SettingsInput Input { get; set; } = new();
    [BindProperty] public bool ConfirmRemove { get; set; }

    public AircheckS3Loaded Stored { get; private set; } = new(null, null);
    public IReadOnlyList<AircheckArchiveStatus> Statuses { get; private set; } = Array.Empty<AircheckArchiveStatus>();
    public AircheckS3TestResult? TestResult { get; private set; }
    /// <summary>Heures encore connues en base : ce qui devient inaccessible quand les reglages sont retires.</summary>
    public (int Hours, long Bytes) KnownHours { get; private set; }
    public AircheckArchiveService? Archive => Api.AircheckArchive;
    public string? SecretsProblem => Store.SecretsProblem;

    private AircheckS3SettingsStore Store => new(Api.Db, Api.Secrets);
    private const string Here = "/admin/piges/s3";

    private async Task LoadAsync()
    {
        Stored = await Store.LoadAsync(HttpContext.RequestAborted);
        Statuses = Archive?.Statuses() ?? Array.Empty<AircheckArchiveStatus>();
        KnownHours = await AircheckArchiveService.KnownHoursAsync(Api.Db, HttpContext.RequestAborted);
    }

    public async Task OnGetAsync()
    {
        await LoadAsync();
        if (Stored.Settings is { } s)
            Input = new SettingsInput
            {
                Enabled = s.Enabled,
                Endpoint = s.Endpoint,
                Region = s.Region,
                Bucket = s.Bucket,
                Prefix = s.Prefix,
                AccessKey = s.AccessKey,
                PathStyle = s.PathStyle,
                LocalKeepHours = s.LocalKeepHours,
                MaxUploadMbps = s.MaxUploadMbps,
            };
        else
        {
            Input.PathStyle = true;
            Input.Region = AircheckS3SettingsStore.DefaultRegion;
        }
    }

    public async Task<IActionResult> OnPostSaveAsync()
    {
        string? secret = TakeSecret();
        try
        {
            var (settings, audit) = await Store.SaveAsync(ToInput(secret), HttpContext.RequestAborted);
            await AuditAsync("airchecks.s3.save", null, audit);
            Archive?.Refresh();
            string applied = Archive is null ? " Le serveur qui tient l'antenne le prend en compte sous 30 s." : "";
            return Done((settings.Enabled ? "Stockage S3 activé : les piges en attente partent en tâche de fond, sans redémarrage." : "Réglages enregistrés. L'envoi est désactivé : rien n'est effacé, ni ici ni dans le bucket.") + applied, Here);
        }
        catch (ArgumentException ex)
        {
            await AuditAsync("airchecks.s3.save", null, ex.Message, success: false);
            Error = ex.Message;
            await LoadAsync();
            return Page();
        }
    }

    /// <summary>Essaie la saisie telle qu'elle est (cle secrete vide : celle enregistree), sans rien enregistrer.</summary>
    public async Task<IActionResult> OnPostTestAsync()
    {
        string? secret = TakeSecret();
        await LoadAsync();
        AircheckS3Settings settings;
        try { settings = Store.Resolve(ToInput(secret), Stored); }
        catch (ArgumentException ex)
        {
            Error = ex.Message;
            return Page();
        }
        if (settings.SecretKey.Length == 0)
        {
            Error = Stored.SecretProblem ?? "Saisissez la clé secrète pour essayer.";
            return Page();
        }
        try { TestResult = await S3ObjectStore.TestAsync(settings, null, HttpContext.RequestAborted); }
        catch (OperationCanceledException)
        {
            Error = "Essai interrompu.";
            return Page();
        }
        await AuditAsync("airchecks.s3.test", null, $"{settings.Bucket} : {TestResult.Summary}", TestResult.Success);
        return Page();
    }

    /// <summary>Retire les reglages et la cle secrete. Rien n'est efface, ni du bucket ni du disque ; ce qui n'est plus que dans le bucket n'est simplement plus accessible d'ici, et la page le dit.</summary>
    public async Task<IActionResult> OnPostRemoveAsync()
    {
        if (!ConfirmRemove) return Fail("Cochez la case de confirmation pour retirer la configuration.", Here);
        bool removed = await Store.RemoveAsync(HttpContext.RequestAborted);
        await AuditAsync("airchecks.s3.remove", null, removed ? "configuration retirée, rien n'est effacé du bucket" : "aucune configuration", removed);
        Archive?.Refresh();
        return Done("Configuration retirée : rien n'est effacé du bucket.", Here);
    }

    private AircheckS3Input ToInput(string? secret) => new(Input.Enabled, Input.Endpoint, Input.Region, Input.Bucket, Input.Prefix, Input.AccessKey, secret, Input.PathStyle, Input.LocalKeepHours, Input.MaxUploadMbps);

    /// <summary>Prend la cle saisie et la retire du modele : la page rendue apres une erreur ou un test ne peut pas la contenir.</summary>
    private string? TakeSecret()
    {
        string? secret = Input.SecretKey;
        Input.SecretKey = null;
        ModelState.Remove("Input.SecretKey");
        return secret;
    }
}
