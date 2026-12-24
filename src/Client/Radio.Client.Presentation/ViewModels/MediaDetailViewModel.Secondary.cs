using System.Collections.ObjectModel;
using System.Net;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core.Api;
using Radio.Client.Presentation.Services;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Une etiquette de la fiche : une categorie secondaire du titre, son chemin (infobulle) et son retrait d'un clic (✕).</summary>
public sealed class SecondaryCategoryTag
{
    public SecondaryCategoryTag(int id, string name, string path)
    {
        Id = id;
        Name = name;
        Path = path;
    }

    public int Id { get; }
    public string Name { get; }
    /// <summary>« Danse › Club » : distingue deux categories de meme nom.</summary>
    public string Path { get; }
    public string Tip => $"Aussi dans « {Path} » : la rotation peut aussi le tirer là.";
    public string RemoveTip => $"Retirer de « {Name} » : le titre reste dans sa catégorie principale.";
}

/// <summary>Une categorie proposee par le champ « + Ajouter une catégorie » : son nom, et le chemin de son parent pour distinguer deux homonymes.</summary>
public sealed partial class SecondaryCategorySuggestion : ObservableObject
{
    public SecondaryCategorySuggestion(CategoryDto category, string path)
    {
        Category = category;
        Path = path;
        int cut = path.LastIndexOf(CategoryOrder.Separator, StringComparison.Ordinal);
        ParentPath = cut < 0 ? "" : path[..cut];
        SearchKey = CategoryOrder.Fold(path);
    }

    public CategoryDto Category { get; }
    public string Name => Category.Name;
    public string Path { get; }
    /// <summary>« Musique › Danse » sous le nom « Club » ; vide pour une categorie de premier niveau.</summary>
    public string ParentPath { get; }
    public bool HasParent => ParentPath.Length > 0;
    public string ParentText => HasParent ? "dans " + ParentPath : "";
    internal string SearchKey { get; }
    /// <summary>La proposition qu'Entrée ajoute (mise en evidence).</summary>
    [ObservableProperty] private bool _isSelected;
}

/// <summary>
/// Categories secondaires en etiquettes dans la fiche (contrat 1.33 cote serveur) : une etiquette par categorie secondaire avec son ✕,
/// et un champ « + Ajouter une catégorie » qui propose, au fil de la frappe, les categories que la nature du titre admet
/// (<see cref="MediaCategoryRules.CanAlsoBelong"/>), avec le chemin du parent. Chaque geste part tout de suite au serveur
/// (<see cref="IMediaStore.SetSecondaryCategoryAsync"/>), sans passer par Enregistrer : l'enregistrement de la fiche n'y touche jamais. La categorie
/// principale reste a part (elle se change en deplacant le titre). Face a un serveur plus ancien, sans le droit de classer, ou sur une fiche hors
/// diffusion, les etiquettes sont en lecture seule et la raison est ecrite.
/// </summary>
public sealed partial class MediaDetailViewModel
{
    /// <summary>Les categories secondaires du titre, dans l'ordre de leur ajout.</summary>
    public ObservableCollection<SecondaryCategoryTag> SecondaryTags { get; } = new();
    /// <summary>Les categories proposees par le champ d'ajout (filtrees par la frappe, sans la principale ni celles deja en etiquette).</summary>
    public ObservableCollection<SecondaryCategorySuggestion> CategorySuggestions { get; } = new();

    /// <summary>Texte du champ « + Ajouter une catégorie ».</summary>
    [ObservableProperty] private string _newSecondaryText = "";
    /// <summary>La proposition qu'Entrée ajoute (la premiere des propositions des qu'on tape).</summary>
    [ObservableProperty] private SecondaryCategorySuggestion? _selectedSuggestion;
    /// <summary>Le champ d'ajout a le focus (pose par la vue) : la liste des propositions s'ouvre meme sans frappe.</summary>
    [ObservableProperty] private bool _isSecondaryFieldFocused;
    /// <summary>Un ajout ou un retrait est parti au serveur.</summary>
    [ObservableProperty] private bool _isSecondaryBusy;

    /// <summary>Une etiquette s'est ajoutee ou retiree (ou peut-etre, sans reponse) : l'ecran relit la liste et l'arbre.</summary>
    public event Action<long>? SecondaryCategoriesChanged;

    public const string SecondaryNoRight = "Votre compte n'a pas le droit de classer la médiathèque de cette station : les étiquettes sont en lecture seule.";
    public const string SecondaryDisabled = "Remettez d'abord la fiche en diffusion : une fiche hors diffusion ne se range pas.";
    public const string SecondaryNoPrimary = "Rangez d'abord le titre dans une catégorie principale (Déplacer vers…).";

    /// <summary>Les etiquettes se changent ici : serveur 1.33, droit de classer, fiche chargee, diffusable, rangee.</summary>
    public bool CanEditSecondary => IsLoaded && SecondaryReadOnlyReason.Length == 0;
    public bool ShowSecondaryAdd => CanEditSecondary;

    /// <summary>Pourquoi les etiquettes sont en lecture seule ; vide si elles se changent.</summary>
    public string SecondaryReadOnlyReason
    {
        get
        {
            if (!_store.HasSecondaryCategories) return MediaBrowserViewModel.SecondaryTooOld;
            if (!CanEdit || !_store.CanMoveMedia) return SecondaryNoRight;
            if (IsDeleted || _dto is null) return "";
            if (!IsEnabled) return SecondaryDisabled;
            if (_dto.CategoryId is null) return SecondaryNoPrimary;
            if (!Categories.Any(c => c.Id != _dto.CategoryId && MediaCategoryRules.CanAlsoBelong(_dto.Kind, c.Kind)))
                return $"Nature « {Wording.KindName(_dto.Kind)} » : ce titre n'entre dans aucune autre catégorie.";
            return "";
        }
    }

    public bool HasSecondaryReadOnlyReason => IsLoaded && SecondaryReadOnlyReason.Length > 0;
    /// <summary>« Aucune » quand le titre n'a pas de categorie secondaire et qu'on ne peut pas en ajouter.</summary>
    public bool ShowNoSecondary => SecondaryTags.Count == 0 && !CanEditSecondary;

    /// <summary>La liste des propositions est ouverte : le champ a le focus, ou du texte y est tape.</summary>
    public bool IsSuggesting => CanEditSecondary && (IsSecondaryFieldFocused || NewSecondaryText.Trim().Length > 0);
    public bool HasNoSuggestion => IsSuggesting && CategorySuggestions.Count == 0;
    public string NoSuggestionText => NewSecondaryText.Trim() is { Length: > 0 } f
        ? $"Aucune catégorie « {f} » ne peut accueillir ce titre en plus."
        : "Toutes les catégories possibles sont déjà là.";

    private IReadOnlyList<int> SecondaryIds() => _dto?.SecondaryCategoryIds ?? Array.Empty<int>();

    /// <summary>
    /// Change a chaque geste secondaire ecrit dans la fiche : une relecture commencee avant lui garde ses categories secondaires au lieu de remettre
    /// celles, plus anciennes, qu'elle a lues.
    /// </summary>
    private int _secondaryVersion;

    /// <summary>Etiquettes, propositions et textes quand les categories du titre ou la fiche changent.</summary>
    private void RefreshSecondaryTags()
    {
        var byId = new Dictionary<int, CategoryDto>();
        foreach (var c in Categories) byId.TryAdd(c.Id, c);
        SecondaryTags.Clear();
        foreach (int id in SecondaryIds())
            SecondaryTags.Add(byId.TryGetValue(id, out var c) ? new SecondaryCategoryTag(id, c.Name, CategoryOrder.Path(c, byId)) : new SecondaryCategoryTag(id, $"catégorie n° {id}", $"catégorie n° {id}"));
        RefreshSuggestions();
        RefreshCategoryChecks();
        foreach (var p in new[] { nameof(CanEditSecondary), nameof(ShowSecondaryAdd), nameof(SecondaryReadOnlyReason), nameof(HasSecondaryReadOnlyReason), nameof(ShowNoSecondary) })
            OnPropertyChanged(p);
        NotifySecondaryCommands();
    }

    /// <summary>
    /// Les categories que le champ propose : ni la principale, ni celles deja en etiquette, et seulement celles que la nature enregistree du titre admet
    /// (regle partagee avec le serveur). Avec du texte : celles dont le chemin contient tous les mots, les noms qui commencent par la frappe d'abord.
    /// </summary>
    private void RefreshSuggestions()
    {
        CategorySuggestions.Clear();
        if (_dto is { } dto && CanEditSecondary)
        {
            var byId = new Dictionary<int, CategoryDto>();
            foreach (var c in Categories) byId.TryAdd(c.Id, c);
            var tagged = SecondaryIds().ToHashSet();
            string filter = NewSecondaryText.Trim();
            string folded = CategoryOrder.Fold(filter);
            var all = Categories.Where(c => c.Id != dto.CategoryId && !tagged.Contains(c.Id) && MediaCategoryRules.CanAlsoBelong(dto.Kind, c.Kind))
                .Select(c => new SecondaryCategorySuggestion(c, CategoryOrder.Path(c, byId)));
            if (filter.Length > 0)
                all = all.Where(s => CategoryOrder.MatchesFilter(s.SearchKey, filter))
                    .OrderBy(s => CategoryOrder.Fold(s.Name).StartsWith(folded, StringComparison.Ordinal) ? 0 : 1); // tri stable : l'ordre de l'arbre ensuite
            foreach (var s in all) CategorySuggestions.Add(s);
            SelectedSuggestion = filter.Length == 0 ? null : CategorySuggestions.FirstOrDefault();
        }
        else SelectedSuggestion = null;
        OnPropertyChanged(nameof(IsSuggesting));
        OnPropertyChanged(nameof(HasNoSuggestion));
        OnPropertyChanged(nameof(NoSuggestionText));
    }

    partial void OnNewSecondaryTextChanged(string value) => RefreshSuggestions();
    partial void OnIsSecondaryFieldFocusedChanged(bool value) { OnPropertyChanged(nameof(IsSuggesting)); OnPropertyChanged(nameof(HasNoSuggestion)); }
    partial void OnSelectedSuggestionChanged(SecondaryCategorySuggestion? oldValue, SecondaryCategorySuggestion? newValue)
    {
        if (oldValue is not null) oldValue.IsSelected = false;
        if (newValue is not null) newValue.IsSelected = true;
    }
    partial void OnIsSecondaryBusyChanged(bool value) { NotifySecondaryCommands(); if (!value) ResumePendingChecks(); }

    private void NotifySecondaryCommands()
    {
        AddSecondaryCommand.NotifyCanExecuteChanged();
        RemoveSecondaryCommand.NotifyCanExecuteChanged();
    }

    /// <summary>↑ ↓ depuis le champ : la frappe reste au champ, la proposition choisie change.</summary>
    public void MoveSuggestion(int delta)
    {
        if (CategorySuggestions.Count == 0) return;
        int index = SelectedSuggestion is { } s ? CategorySuggestions.IndexOf(s) : delta > 0 ? -1 : CategorySuggestions.Count;
        SelectedSuggestion = CategorySuggestions[Math.Clamp(index + delta, 0, CategorySuggestions.Count - 1)];
    }

    private bool CanChangeSecondary() => CanEditSecondary && !IsSecondaryBusy && !IsBusy;

    /// <summary>Entrée dans le champ (la proposition choisie) ou clic sur une proposition : le titre entre aussi dans cette categorie.</summary>
    [RelayCommand(CanExecute = nameof(CanChangeSecondary))]
    private async Task AddSecondary(SecondaryCategorySuggestion? suggestion)
    {
        var s = suggestion ?? SelectedSuggestion;
        if (s is null)
        {
            if (NewSecondaryText.Trim().Length > 0) SetStatus(NoSuggestionText, true);
            return;
        }
        if (await ChangeSecondaryAsync(s.Category.Id, s.Name, remove: false)) NewSecondaryText = "";
    }

    /// <summary>✕ d'une etiquette : le titre sort de cette categorie et reste dans sa categorie principale.</summary>
    [RelayCommand(CanExecute = nameof(CanChangeSecondary))]
    private async Task RemoveSecondary(SecondaryCategoryTag? tag)
    {
        if (tag is not null) await ChangeSecondaryAsync(tag.Id, tag.Name, remove: true);
    }

    /// <summary>Un ajout ou un retrait, un appel au serveur. Vrai si le serveur a repondu sans refus.</summary>
    private async Task<bool> ChangeSecondaryAsync(int categoryId, string name, bool remove)
    {
        IsSecondaryBusy = true;
        try
        {
            MediaCategoryMembershipResultDto result;
            try { result = await _store.SetSecondaryCategoryAsync(new MediaCategoryMembershipRequest(new[] { MediaItemId }, categoryId, remove)); }
            catch (Exception ex) when (IsNoAnswer(ex))
            {
                // Sans reponse, le geste a peut-etre abouti : la fiche relue le dit, jamais « refusé ».
                bool reread = await RereadSecondaryAsync();
                bool there = SecondaryIds().Contains(categoryId);
                bool done = there != remove;
                string what = remove ? $"retiré de « {name} »" : $"ajouté à « {name} »";
                SetStatus(!reread ? $"Le serveur n'a pas répondu : le titre est peut-être {what}. La fiche n'a pas pu être relue ; rechargez-la avant de recommencer."
                    : done ? $"Le serveur n'a pas répondu à temps, mais la fiche relue le confirme : titre {what}."
                    : $"Le serveur n'a pas répondu à temps. La fiche relue montre le titre {(there ? "toujours dans" : "toujours hors de")} « {name} » : recommencez si besoin.", !reread || !done);
                SecondaryCategoriesChanged?.Invoke(MediaItemId);
                return false;
            }
            catch (Exception ex)
            {
                SetStatus((remove ? "Retrait impossible : " : "Ajout impossible : ") + ex.Message, true);
                return false;
            }
            string text = MediaCategoryRules.Summary(result, name, remove, WindowTitle);
            if (result.Ignored > 0)
            {
                // Le serveur ne connait plus ce titre (supprime ailleurs) : rien n'a change ici.
                SetStatus("Fiche introuvable sur le serveur : elle a peut-être été supprimée ailleurs. Rien n'a changé.", true);
                return false;
            }
            if (result.Refused.Count == 0)
            {
                // Ajoute (ou deja la) / retire (ou deja parti) : l'etat est connu sans relire.
                var ids = SecondaryIds().Where(i => i != categoryId).ToList();
                if (!remove) ids.Add(categoryId);
                if (_dto is not null) { _dto = _dto with { SecondaryCategoryIds = ids }; _secondaryVersion++; }
                NotifySecondaryCategories();
                OnPropertyChanged(nameof(SummaryText));
                if (result.Changed > 0) text += remove ? " : il reste dans sa catégorie principale." : ". Il garde sa catégorie principale.";
                else text += ".";
                SetStatus(text, false);
            }
            else
            {
                // Refus nomme (nature, categorie devenue principale ailleurs) : la fiche relit ses categories pour montrer l'etat du serveur.
                await RereadSecondaryAsync();
                SetStatus(text + ".", true);
            }
            if (result.Changed > 0) SecondaryCategoriesChanged?.Invoke(MediaItemId);
            return result.Refused.Count == 0;
        }
        finally { IsSecondaryBusy = false; }
    }

    /// <summary>Relit les categories secondaires du titre (les autres champs, peut-etre en cours d'edition, ne bougent pas). Faux si la lecture a echoue.</summary>
    private async Task<bool> RereadSecondaryAsync()
    {
        try
        {
            if (await _store.DetailAsync(MediaItemId) is not { } fresh || _dto is null) return false;
            _dto = _dto with { SecondaryCategoryIds = fresh.SecondaryCategoryIds };
            _secondaryVersion++;
            NotifySecondaryCategories();
            OnPropertyChanged(nameof(SummaryText));
            return true;
        }
        catch (Exception) { return false; }
    }

    /// <summary>Pas de reponse du serveur (delai, coupure, mandataire) : l'ecriture a peut-etre abouti.</summary>
    private static bool IsNoAnswer(Exception ex) => ex is HttpRequestException or IOException or TimeoutException
        || (ex is OperationCanceledException)
        || ex is ApiException { Status: HttpStatusCode.BadGateway or HttpStatusCode.GatewayTimeout }
        || ex is ApiException { Status: HttpStatusCode.ServiceUnavailable, Error: null };
}
