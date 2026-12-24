using Microsoft.AspNetCore.Mvc;
using Microsoft.Extensions.DependencyInjection;
using Radio.Contracts;
using Radio.Server.Core.Administration;

namespace Radio.Server.Api.Admin.Pages;

/// <summary>
/// Mediatheque (programmateur et plus, stations autorisees) : categories (creation, nom, nature, couleur, suppression si vide et inutilisee), racines de scan (sous la mediatheque
/// montee, <c>RADIO_MEDIA_ROOT</c>), scan des racines actives en tache de fond avec son etat et l'historique des passages. Memes regles que
/// <c>radio-server category add / root add / scan</c> (<see cref="MediaAdminService"/>, <see cref="Radio.Server.Data.Scanning.MediaScanner"/>).
/// </summary>
[Need(Perm.MediathequeSources, Perm.MediathequeClasser)]
public sealed class MediathequeModel : StationPageModel
{
    public override string Title => "Médiathèque";
    public override string Nav => "mediatheque";
    /// <summary>
    /// Un rechargement automatique efface ce qui est en train d'etre saisi : cette page, pleine de champs, ne se recharge jamais seule. Le suivi d'un scan (?suivi=true, ouvert en le
    /// lancant) ne montre que le scan, sans aucun champ : lui seul se recharge, et la page complete revient d'elle-meme a la fin du scan.
    /// </summary>
    public override int? RefreshSeconds => Following ? 5 : null;

    [BindProperty(SupportsGet = true, Name = "suivi")] public bool Follow { get; set; }
    public bool Following => Follow && Scan is { Running: true };
    public string FollowLink => Here + "&suivi=true";

    public List<CategoryInfo> Categories { get; private set; } = new();
    public List<ScanRootInfo> Roots { get; private set; } = new();
    public List<ScanRunInfo> Runs { get; private set; } = new();
    public ScanJobStatus? Scan { get; private set; }
    public bool CanAnalyze { get; private set; }
    public string? MediaRoot => Api.MediaRoot;

    [BindProperty(SupportsGet = true, Name = "categorie")] public int? EditCategoryId { get; set; }
    public CategoryInfo? EditCategory => EditCategoryId is { } id ? Categories.FirstOrDefault(c => c.Id == id) : null;
    /// <summary>
    /// Par categorie, ce qui empeche de la supprimer (<see cref="MediaAdminService.CategoryDeleteBlockersAsync"/>) : son bouton « Supprimer »
    /// est grise avec la raison. Absente : le bouton est actif.
    /// </summary>
    public Dictionary<int, List<string>> DeleteBlockers { get; private set; } = new();
    public List<string> BlockersOf(int categoryId) => DeleteBlockers.TryGetValue(categoryId, out var r) ? r : new();
    [BindProperty] public bool ConfirmDelete { get; set; }

    [BindProperty] public int CategoryId { get; set; }
    [BindProperty] public string? CategoryCode { get; set; }
    [BindProperty] public string? CategoryName { get; set; }
    [BindProperty] public ItemKind CategoryKind { get; set; } = ItemKind.Music;
    [BindProperty] public string? CategoryColor { get; set; }

    [BindProperty] public int RootId { get; set; }
    [BindProperty] public string? RootPath { get; set; }
    /// <summary>Coche par defaut ; decochee, seul le champ cache « false » qui suit la case part (premiere valeur retenue).</summary>
    [BindProperty] public bool RootRecursive { get; set; } = true;
    [BindProperty] public ItemKind RootKind { get; set; } = ItemKind.Music;
    [BindProperty] public string? RootCategory { get; set; }
    [BindProperty] public bool Enable { get; set; }

    private MediaAdminService Media => new(Api.Db);
    private ScanJobs Jobs => HttpContext.RequestServices.GetRequiredService<ScanJobs>();

    private async Task<IActionResult?> LoadAsync()
    {
        if (await LoadStationAsync() is { } err) return err;
        if (Station is null) return null;
        Categories = await Media.CategoriesAsync(Station.Id, HttpContext.RequestAborted);
        Roots = await Media.RootsAsync(Station.Id, HttpContext.RequestAborted);
        Runs = await Media.RecentScansAsync(Station.Id, 10, HttpContext.RequestAborted);
        Scan = Jobs.Status(Station.Id);
        CanAnalyze = Jobs.CanAnalyze;
        DeleteBlockers = await Media.CategoryDeleteBlockersAsync(Station.Id, HttpContext.RequestAborted);
        return null;
    }

    public async Task<IActionResult> OnGetAsync() => await LoadAsync() ?? Page();

    // ------------------------------------------------------------------ categories

    [Need(Perm.MediathequeClasser)]
    public async Task<IActionResult> OnPostCreateCategoryAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        try
        {
            var c = await Media.CreateCategoryAsync(Station.Id, CategoryCode ?? "", CategoryName, CategoryKind, CategoryColor, HttpContext.RequestAborted);
            await AuditAsync("category.create", Station.Id, $"{c.Code} « {c.Name} » ({c.Kind})");
            return Done($"Catégorie {c.Code} créée.", Here);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("category.create", Station.Id, $"{CategoryCode} : {ex.Message}", success: false);
            Error = ex.Message;
            return Page();
        }
    }

    [Need(Perm.MediathequeClasser)]
    public async Task<IActionResult> OnPostUpdateCategoryAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        try
        {
            var c = await Media.UpdateCategoryAsync(Station.Id, CategoryId, CategoryName, CategoryKind, CategoryColor, HttpContext.RequestAborted);
            await AuditAsync("category.update", Station.Id, $"{c.Code} « {c.Name} » ({c.Kind}{(c.Color is null ? "" : ", " + c.Color)})");
            return Done($"Catégorie {c.Code} enregistrée.", Here);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("category.update", Station.Id, $"#{CategoryId} : {ex.Message}", success: false);
            return Fail(ex.Message, Here + "&categorie=" + CategoryId);
        }
    }

    /// <summary>
    /// Supprime une categorie vide et inutilisee (memes regles que <see cref="MediaAdminService.DeleteCategoryAsync"/>) :
    /// refusee, avec ce qu'il faut faire d'abord, si elle porte encore des elements, des sous-categories, sert dans une horloge ou une sequence,
    /// ou est la categorie par defaut d'une racine de scan. Le bouton est grise dans ces cas ; la regle tient aussi cote serveur.
    /// </summary>
    [Need(Perm.MediathequeClasser)]
    public async Task<IActionResult> OnPostDeleteCategoryAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        var cat = Categories.FirstOrDefault(c => c.Id == CategoryId);
        if (cat is null) return Fail("Catégorie introuvable : actualisez la page.", Here);
        string back = Here + "&categorie=" + cat.Id;
        if (!ConfirmDelete) return Fail($"Cochez la case de confirmation pour supprimer la catégorie {cat.Code}.", back);
        try
        {
            if (!await Media.DeleteCategoryAsync(Station.Id, cat.Id, HttpContext.RequestAborted)) return Fail("Catégorie introuvable : actualisez la page.", Here);
            await AuditAsync("category.delete", Station.Id, $"{cat.Code} « {cat.Name} »");
            return Done($"Catégorie {cat.Code} supprimée.", Here);
        }
        catch (InvalidOperationException ex)
        {
            await AuditAsync("category.delete", Station.Id, $"{cat.Code} : {ex.Message}", success: false);
            return Fail(ex.Message, back);
        }
    }

    // ------------------------------------------------------------------ racines

    [Need(Perm.MediathequeSources)]
    public async Task<IActionResult> OnPostAddRootAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        if (MediaRoot is null) return Fail("RADIO_MEDIA_ROOT n'est pas défini sur ce serveur : ajoutez la racine en ligne de commande (radio-server root add).", Here);
        try
        {
            var root = await Media.AddRootAsync(Station.Id, RootPath ?? "", RootRecursive, RootKind, RootCategory, MediaRoot, HttpContext.RequestAborted);
            await AuditAsync("root.add", Station.Id, $"{root.Path} ({root.DefaultKind}{(root.DefaultCategoryCode is null ? "" : ", " + root.DefaultCategoryCode)}{(root.Recursive ? ", récursive" : "")})");
            return Done($"Racine {root.Path} ajoutée : lancez un scan pour l'indexer.", Here);
        }
        catch (Exception ex) when (ex is ArgumentException or InvalidOperationException)
        {
            await AuditAsync("root.add", Station.Id, $"{RootPath} : {ex.Message}", success: false);
            Error = ex.Message;
            return Page();
        }
    }

    [Need(Perm.MediathequeSources)]
    public async Task<IActionResult> OnPostToggleRootAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        var root = Roots.FirstOrDefault(r => r.Id == RootId);
        if (root is null || !await Media.SetRootEnabledAsync(Station.Id, RootId, Enable, HttpContext.RequestAborted)) return Fail("Racine introuvable : actualisez la page.", Here);
        await AuditAsync("root.update", Station.Id, $"{root.Path} : {(Enable ? "activée" : "désactivée")}");
        return Done($"Racine {root.Path} {(Enable ? "activée" : "désactivée")}.", Here);
    }

    [Need(Perm.MediathequeSources)]
    public async Task<IActionResult> OnPostRemoveRootAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        var removed = await Media.RemoveRootAsync(Station.Id, RootId, HttpContext.RequestAborted);
        if (removed is null) return Fail("Racine introuvable : actualisez la page.", Here);
        await AuditAsync("root.remove", Station.Id, removed.Path);
        return Done($"Racine {removed.Path} retirée de la liste (les éléments déjà indexés restent en médiathèque).", Here);
    }

    // ------------------------------------------------------------------ scan

    [Need(Perm.MediathequeSources)]
    public async Task<IActionResult> OnPostScanAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        var (started, message) = await Jobs.StartAsync(Station.Id, Station.Code, UserName, HttpContext.RequestAborted);
        await AuditAsync("scan.start", Station.Id, $"{message}", started);
        return started ? Done(message, FollowLink) : Fail(message, Here);
    }

    [Need(Perm.MediathequeSources)]
    public async Task<IActionResult> OnPostCancelScanAsync()
    {
        if (await LoadAsync() is { } err) return err;
        if (Station is null) return NotFound();
        bool cancelled = Jobs.Cancel(Station.Id);
        await AuditAsync("scan.cancel", Station.Id, cancelled ? "arrêt demandé" : "aucun scan en cours", cancelled);
        return cancelled ? Done("Arrêt du scan demandé : la racine en cours s'arrête proprement.", FollowLink) : Fail("Aucun scan en cours.", Here);
    }

    public static IEnumerable<ItemKind> Kinds => Enum.GetValues<ItemKind>();

    public string RootLabel(int? id) => id is { } i && Roots.FirstOrDefault(r => r.Id == i) is { } r ? r.Path : id is null ? "—" : $"#{id} (retirée)";
}
