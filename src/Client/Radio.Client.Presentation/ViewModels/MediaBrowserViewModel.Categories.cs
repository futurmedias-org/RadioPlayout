using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Gerer les categories depuis le poste (complement ADR-0035 du 2026-11-08) : creer une categorie (contrat 1.14) et supprimer une categorie vide et
/// inutilisee (contrat 1.25). Le serveur dit, pour chaque categorie, ce qui l'empeche de partir (<see cref="CategoryDto.DeleteBlockers"/>, memes phrases que
/// l'administration web) : « Supprimer la catégorie… » reste grise avec ces raisons en infobulle ; il reverifie au moment du geste (409 avec la raison). Droit
/// mediatheque.classer. Rien ne touche aux fichiers.
/// </summary>
public sealed partial class MediaBrowserViewModel
{
    /// <summary>Infobulle de « Supprimer la catégorie… » face a un serveur de moins de 1.25 (DeleteBlockers absent) : il ne sait pas supprimer une categorie par l'API.</summary>
    public const string CategoryDeleteTooOldHint = "Ce serveur est trop ancien pour supprimer une catégorie (contrat 1.25 requis) : mettez-le à jour.";

    /// <summary>Le compte a le droit de classer la mediatheque de cette station (mediatheque.classer) : pose par l'ecran depuis la session ; faux par defaut (ancien client Windows, tests sans session).</summary>
    public bool CanClassify { get; init; }

    /// <summary>« Nouvelle catégorie… » et « Supprimer la catégorie… » se montrent : le droit, et un magasin qui sait le faire.</summary>
    public bool CanManageCategories => CanClassify && _store.CanManageCategories;

    public string ManageCategoriesDisabledReason => CanManageCategories ? "" : CanClassify ? "Indisponible sur ce poste" : "Votre compte n'a pas le droit de classer la médiathèque de cette station";

    /// <summary>La categorie choisie dans l'arbre, telle que la liste de la station la decrit ; null hors categorie.</summary>
    public CategoryDto? SelectedCategory => SelectedNode?.Dto.CategoryId is { } id ? _categories.GetValueOrDefault(id) : null;

    /// <summary>Le menu de l'arbre propose la suppression : le droit, sur une categorie.</summary>
    public bool ShowsCategoryDelete => CanManageCategories && SelectedNode is { IsCategory: true };

    public string DeleteCategoryLabel => SelectedNode is { IsCategory: true } node ? $"Supprimer la catégorie « {node.DisplayLabel} »…" : "Supprimer la catégorie…";

    /// <summary>
    /// Ce qui empeche de supprimer la categorie choisie : les raisons du serveur ; null face a un serveur de moins de 1.25 (il ne sait pas le faire) ; vide : elle peut
    /// partir. Si le serveur ne voyait rien mais que l'arbre, relu depuis, montre des sous-categories ou des elements (un geste de ce poste entre deux lectures), l'arbre l'emporte.
    /// </summary>
    public IReadOnlyList<string>? DeleteCategoryBlockers
    {
        get
        {
            if (SelectedNode is not { IsCategory: true } node || SelectedCategory is not { } category) return Array.Empty<string>();
            if (category.DeleteBlockers is not { } server) return null;
            if (server.Count > 0) return server;
            if (node.Children.Any(c => c.IsCategory)) return new[] { CategoryRules.HasChildren(category.Code) };
            if (node.Count > 0) return new[] { CategoryRules.HasItems(category.Code, node.Count) };
            return server;
        }
    }

    /// <summary>
    /// Pourquoi « Supprimer la catégorie… » est grise, ecrit sous le geste dans le menu (une infobulle sur un element grise se decouvre mal) : le serveur trop ancien, ou
    /// ce qui empeche, une raison par ligne ; vide quand la categorie peut partir.
    /// </summary>
    public string DeleteCategoryReason => !ShowsCategoryDelete || SelectedCategory is null ? "" : DeleteCategoryBlockers switch
    {
        null => CategoryDeleteTooOldHint,
        { Count: > 0 } reasons => string.Join(Environment.NewLine, reasons),
        _ => "",
    };

    public bool HasDeleteCategoryReason => DeleteCategoryReason.Length > 0;

    /// <summary>Infobulle de « Supprimer la catégorie… » : pourquoi c'est grise, ou ce que le geste fera.</summary>
    public string DeleteCategoryHint
    {
        get
        {
            if (!CanManageCategories) return ManageCategoriesDisabledReason;
            if (SelectedNode is not { IsCategory: true } node) return "Choisissez d'abord une catégorie dans l'arbre";
            if (SelectedCategory is null) return "Catégorie inconnue de ce poste : actualisez la médiathèque (F5)";
            return HasDeleteCategoryReason ? DeleteCategoryReason : $"Supprimer « {node.DisplayLabel} » : elle est vide et rien ne s'en sert (confirmation)";
        }
    }

    private bool CanDeleteCategory() => CanManageCategories && SelectedCategory is not null && DeleteCategoryBlockers is { Count: 0 };

    /// <summary>
    /// Clic droit sur une categorie vide et inutilisee : elle disparait apres confirmation. Un refus du serveur (remplie ou mise dans une horloge depuis la liste lue,
    /// par un autre poste ou l'administration) s'ecrit tel quel, et la liste se relit pour griser le geste.
    /// </summary>
    [RelayCommand(CanExecute = nameof(CanDeleteCategory))]
    private async Task DeleteCategory()
    {
        if (SelectedCategory is not { } category || SelectedNode is not { } node) return;
        string name = node.DisplayLabel;
        if (Dialogs is { } dlg && !await dlg.ConfirmAsync($"Supprimer la catégorie « {name} » ?",
                "Elle ne contient aucun élément et aucune horloge, séquence ni racine de scan ne s'en sert. Ses réglages de rotation propres partent avec elle. C'est définitif.",
                "Supprimer la catégorie", ConfirmSeverity.Destructive, "Garder la catégorie"))
            return;
        try { await _store.DeleteCategoryAsync(category.Id); }
        catch (Exception ex)
        {
            // La phrase du serveur est souvent longue, la barre d'etat etroite (1280 px) : elle s'ecrit aussi en entier, en reponse a la confirmation qui precede.
            string reason = ServerReason(ex);
            SetStatus($"Catégorie « {name} » non supprimée : {reason}", true);
            await ReloadSilentlyAsync();
            if (Dialogs is { } info) await info.InfoAsync($"Catégorie « {name} » non supprimée", reason);
            return;
        }
        if (ReferenceEquals(SelectedNode, node)) SelectedNode = Nodes.FirstOrDefault(n => n.Key == "all") ?? Nodes.FirstOrDefault();
        await ReloadSilentlyAsync();
        SetStatus($"Catégorie « {name} » supprimée", false);
    }

    /// <summary>
    /// Cree une categorie a la racine, relit categories, arbre et resultats (bande AJOUTS et « Déplacer vers… » la proposent aussitot) et la choisit dans l'arbre, vide,
    /// prete a recevoir des fichiers. Rend la categorie creee, ou le refus tel que le serveur l'ecrit (code deja pris, couleur mal ecrite…) : rien n'est cree alors.
    /// </summary>
    public async Task<(CategoryDto? Created, string? Refusal)> CreateCategoryAsync(CategoryCreateRequest request)
    {
        if (!CanManageCategories) return (null, ManageCategoriesDisabledReason);
        CategoryDto created;
        try { created = await _store.CreateCategoryAsync(request); }
        catch (Exception ex) { return (null, ServerReason(ex)); }
        await ReloadSilentlyAsync();
        if (Nodes.FirstOrDefault(n => n.Dto.CategoryId == created.Id) is { } node) SelectedNode = node;
        SetStatus($"Catégorie « {created.Name} » créée ({Wording.KindName(created.Kind)}) : glissez-y des fichiers ou des lignes", false);
        return (created, null);
    }

    /// <summary>Le refus tel que le serveur l'ecrit (le detail de son erreur : « La catégorie X existe déjà pour cette station. »), sinon le message de l'exception.</summary>
    public static string ServerReason(Exception ex)
        => ex is ApiException { Error: { } error } ? (string.IsNullOrWhiteSpace(error.Detail) ? error.Error : error.Detail) : ex.Message;

    private void NotifyCategoryActions()
    {
        OnPropertyChanged(nameof(SelectedCategory));
        OnPropertyChanged(nameof(ShowsCategoryDelete));
        OnPropertyChanged(nameof(DeleteCategoryLabel));
        OnPropertyChanged(nameof(DeleteCategoryBlockers));
        OnPropertyChanged(nameof(DeleteCategoryReason));
        OnPropertyChanged(nameof(HasDeleteCategoryReason));
        OnPropertyChanged(nameof(DeleteCategoryHint));
        DeleteCategoryCommand.NotifyCanExecuteChanged();
    }
}
