using System.Collections.ObjectModel;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>
/// Une ligne de l'arbre des categories a cocher de la fiche : une categorie que la nature du titre admet (case), la categorie
/// principale (marquee PRINCIPALE, sans case : elle ne se coche pas comme secondaire), ou un parent montre pour situer ses enfants (texte seul).
/// </summary>
public sealed partial class SecondaryCategoryCheck : ObservableObject
{
    internal SecondaryCategoryCheck(CategoryTreeRow node, bool isPrimary, bool isCheckable, bool isChecked)
    {
        Node = node;
        IsPrimary = isPrimary;
        IsCheckable = isCheckable;
        _isChecked = isChecked;
    }

    internal CategoryTreeRow Node { get; }
    public int Id => Node.Id;
    public string Name => Node.Name;
    /// <summary>« Gold › Club » : nom accessible de la case, distingue deux homonymes.</summary>
    public string Path => Node.Path;
    public double Indent => Node.Indent;
    public bool IsPrimary { get; }
    public bool IsCheckable { get; }
    /// <summary>Parent montre pour situer ses enfants : ni case, ni principale.</summary>
    public bool IsContext => !IsPrimary && !IsCheckable;

    /// <summary>
    /// Case cochee : le titre est aussi dans cette categorie. La vue l'ecrit au clic (TwoWay) ; la fiche la remet ensuite a l'etat que le serveur a
    /// dit (refus, reponse perdue), jamais a ce que l'operateur esperait.
    /// </summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(Hint))] private bool _isChecked;

    public string Hint => IsPrimary ? $"« {Path} » : catégorie principale du titre. Elle se change dans la liste « Catégorie principale », pas ici."
        : IsContext ? $"« {Path} » : ce titre n'y entre pas (nature), seulement dans les catégories cochables en dessous."
        : IsChecked ? $"Aussi dans « {Path} ». Décocher l'en retire tout de suite, sans Enregistrer."
        : $"Cocher pour ajouter aussi le titre à « {Path} », tout de suite, sans Enregistrer.";

    /// <summary>Remet la case a l'etat connu de la fiche (la vue suit : elle avait ecrit l'etat espere).</summary>
    internal void Sync(bool isChecked) => IsChecked = isChecked;
}

/// <summary>
/// Categories a cocher dans la fiche (demande « comme dans mAirList ») : l'arbre des categories (<see cref="CategoryTreePickerViewModel"/>,
/// ordre et chemins de la mediatheque) reduit a celles que la nature enregistree du titre admet, leurs parents en contexte et la categorie principale.
/// Chaque case est un geste immediat, le meme que les etiquettes (<see cref="ChangeSecondaryAsync"/>) : un appel, sans Enregistrer, memes refus,
/// meme « peut-être » sans reponse, meme garde contre une relecture concurrente. En lecture seule, l'arbre ne se montre pas et la
/// raison est ecrite (les etiquettes restent lisibles).
/// </summary>
public sealed partial class MediaDetailViewModel
{
    /// <summary>Lignes de l'arbre a cocher, dans l'ordre de l'arbre (parents d'abord).</summary>
    public ObservableCollection<SecondaryCategoryCheck> CategoryChecks { get; } = new();

    /// <summary>L'arbre se montre : on peut changer les categories secondaires, la fiche n'attend pas une autre principale ou nature, et au moins une case existe.</summary>
    public bool ShowCategoryChecks => CanEditSecondary && CategoryChecksReason.Length == 0 && CategoryChecks.Any(c => c.IsCheckable);

    public const string ChecksPrimaryPending = "Enregistrez d'abord la nouvelle catégorie principale : les cases suivent la catégorie enregistrée.";
    public const string ChecksKindPending = "Enregistrez d'abord la nouvelle nature : les catégories possibles en dépendent.";

    /// <summary>
    /// Pourquoi l'arbre est cache alors que les etiquettes se changent : une principale ou une nature choisies mais pas encore enregistrees
    /// (l'arbre suit l'etat enregistre ; cocher la future principale l'enverrait en secondaire). Vide sinon.
    /// </summary>
    public string CategoryChecksReason => !CanEditSecondary || _dto is not { } dto ? ""
        : Category?.Id != dto.CategoryId ? ChecksPrimaryPending
        : Kind != dto.Kind ? ChecksKindPending
        : "";
    public bool HasCategoryChecksReason => CategoryChecksReason.Length > 0;

    partial void OnCategoryChanged(CategoryDto? value) => NotifyCategoryChecks();
    partial void OnKindChanged(ItemKind value) => NotifyCategoryChecks();

    private void NotifyCategoryChecks()
    {
        OnPropertyChanged(nameof(CategoryChecksReason));
        OnPropertyChanged(nameof(HasCategoryChecksReason));
        OnPropertyChanged(nameof(ShowCategoryChecks));
    }

    /// <summary>Forme de l'arbre (lignes, principale, cases) : tant qu'elle ne change pas, les cases se mettent a jour sur place et gardent le focus.</summary>
    private string _checksShape = "";

    /// <summary>
    /// Cases cochees ou decochees pendant une relecture, un enregistrement ou un autre geste : l'etat voulu, par categorie. La case le montre et
    /// le geste part des que la fiche est libre (<see cref="ChecksSent"/>), dans l'ordre des clics (un nouveau clic sur une case la remet en fin
    /// de file avec son dernier etat) ; un double clic qui revient a l'etat du serveur n'envoie rien.
    /// </summary>
    private readonly List<(int Id, bool Wanted)> _pendingChecks = new();

    private void SetPending(int id, bool wanted)
    {
        _pendingChecks.RemoveAll(p => p.Id == id);
        _pendingChecks.Add((id, wanted));
    }

    private bool? PendingFor(int id) => _pendingChecks.FindIndex(p => p.Id == id) is var i and >= 0 ? _pendingChecks[i].Wanted : null;

    private string PendingNames() => string.Join(", ", _pendingChecks.Select(p => $"« {Categories.FirstOrDefault(c => c.Id == p.Id)?.Name ?? $"catégorie n° {p.Id}"} »"));

    /// <summary>Des cases attendent d'etre envoyees (fermer la fiche le demande).</summary>
    public bool HasPendingChecks => _pendingChecks.Count > 0;

    /// <summary>Case partie au serveur et pas encore repondue (nom), null sinon : fermer la fiche le dit, sa reponse ne s'afficherait plus.</summary>
    public string? SendingCheck { get; private set; }
    /// <summary>« « Club », « Récurrents » » : les cases en attente, pour la confirmation de fermeture.</summary>
    public string PendingChecksText => PendingNames();

    /// <summary>
    /// Abandonne les cases en attente (fermeture confirmee, « Recharger » demande par l'operateur) : rien ne part apres, les cases reprennent l'etat
    /// connu. Renvoie les noms abandonnes (vide s'il n'y en avait pas).
    /// </summary>
    public string DropPendingChecks()
    {
        if (_pendingChecks.Count == 0) return "";
        string names = PendingNames();
        _pendingChecks.Clear();
        RefreshCategoryChecks();
        return names;
    }
    private Task? _drain;
    private bool _draining;

    /// <summary>Fin des gestes en attente (tests) ; deja termine s'il n'y en a pas.</summary>
    public Task ChecksSent => _drain ?? Task.CompletedTask;

    /// <summary>Recalcule l'arbre a cocher (appele avec les etiquettes).</summary>
    private void RefreshCategoryChecks()
    {
        var secondary = SecondaryIds().ToHashSet();
        var rows = new List<(CategoryTreeRow Node, bool Primary, bool Checkable)>();
        if (_dto is { } dto && CanEditSecondary)
        {
            var tree = new CategoryTreePickerViewModel();
            tree.SetCategories(Categories);
            var keep = new HashSet<CategoryTreeRow>();
            foreach (var r in tree.AllRows)
            {
                bool primary = r.Id == dto.CategoryId;
                // Une categorie deja secondaire reste cochable meme si la nature ne l'admet plus : on doit pouvoir l'en retirer.
                bool checkable = !primary && (MediaCategoryRules.CanAlsoBelong(dto.Kind, r.Kind) || secondary.Contains(r.Id));
                if (primary || checkable) for (var p = r; p is not null && keep.Add(p); p = p.Parent) { }
            }
            foreach (var r in tree.AllRows.Where(keep.Contains))
            {
                bool primary = r.Id == dto.CategoryId;
                rows.Add((r, primary, !primary && (MediaCategoryRules.CanAlsoBelong(dto.Kind, r.Kind) || secondary.Contains(r.Id))));
            }
        }
        bool Shown(int id) => PendingFor(id) ?? secondary.Contains(id);
        string shape = string.Join(";", rows.Select(r => $"{r.Node.Id}:{r.Node.Path}:{r.Primary}:{r.Checkable}"));
        if (shape == _checksShape && rows.Count == CategoryChecks.Count)
        {
            foreach (var c in CategoryChecks) c.Sync(c.IsCheckable && Shown(c.Id));
        }
        else
        {
            _checksShape = shape;
            CategoryChecks.Clear();
            foreach (var r in rows) CategoryChecks.Add(new SecondaryCategoryCheck(r.Node, r.Primary, r.Checkable, r.Checkable && Shown(r.Node.Id)));
        }
        NotifyCategoryChecks();
    }

    /// <summary>
    /// Clic ou Espace sur une case : la vue l'a deja basculee (<see cref="SecondaryCategoryCheck.IsChecked"/> = l'etat voulu). Fiche libre : le geste
    /// part tout de suite (ajout ou retrait selon l'etat connu du serveur), puis la case reprend l'etat que la fiche connait. Fiche occupee (relecture,
    /// enregistrement, autre geste) : l'etat voulu est note, la case le montre, la fiche le dit, et le geste part des qu'elle est libre.
    /// Concurrence permise : la commande ne se desactive jamais (une case desactivee perdrait le focus clavier).
    /// </summary>
    [RelayCommand(AllowConcurrentExecutions = true)]
    private async Task ToggleCategoryCheck(SecondaryCategoryCheck? row)
    {
        if (row is not { IsCheckable: true }) return;
        bool wanted = row.IsChecked;
        if (CategoryChecksReason is { Length: > 0 } reason) { row.Sync(SecondaryIds().Contains(row.Id)); SetStatus(reason, true); return; }
        SetPending(row.Id, wanted);
        if (!CanChangeSecondary())
        {
            SetStatus(wanted ? $"« {row.Name} » cochée : l'ajout part dès que la fiche a fini {BusyText()}."
                : $"« {row.Name} » décochée : le retrait part dès que la fiche a fini {BusyText()}.", false);
            return;
        }
        await SendPendingChecksAsync();
    }

    private string BusyText() => IsSecondaryBusy ? "le geste en cours" : "de se relire ou de s'enregistrer";

    /// <summary>Envoie, un par un, les gestes notes dont l'etat voulu differe de l'etat connu du serveur ; un seul envoi a la fois.</summary>
    private Task SendPendingChecksAsync()
    {
        // Un vidage en cours (meme encore synchrone, avant que _drain soit pose) traite aussi les gestes ajoutes : jamais deux vidages imbriques.
        if (_draining) return _drain ?? Task.CompletedTask;
        _drain = DrainAsync();
        return _drain;

        async Task DrainAsync()
        {
            _draining = true;
            try { await DrainLoopAsync(); }
            finally { _draining = false; }
        }

        async Task DrainLoopAsync()
        {
            // Compte rendu cumule du vidage : un succes n'efface jamais un refus ou un « peut-être » ecrit juste avant.
            var reports = new List<(string Text, bool Error)>();
            while (_pendingChecks.Count > 0 && CanChangeSecondary() && CategoryChecksReason.Length == 0)
            {
                var (id, wanted) = _pendingChecks[0];
                _pendingChecks.RemoveAt(0);
                bool there = SecondaryIds().Contains(id);
                if (there == wanted) { RefreshCategoryChecks(); continue; } // double clic revenu a l'etat du serveur : rien a envoyer
                string name = Categories.FirstOrDefault(c => c.Id == id)?.Name ?? $"catégorie n° {id}";
                SendingCheck = name;
                try { await ChangeSecondaryAsync(id, name, remove: there); }
                finally { SendingCheck = null; }
                reports.Add((Status, HasError));
                RefreshCategoryChecks(); // refus ou reponse perdue : la case reprend l'etat connu
            }
            if (_pendingChecks.Count > 0 && (!CanEditSecondary || CategoryChecksReason.Length > 0))
            {
                // La fiche ne permet plus le geste (droit, hors diffusion, principale ou nature en attente) : rien n'est envoye, et c'est dit.
                string names = DropPendingChecks();
                reports.Add(($"Cases non envoyées ({names}) : {(SecondaryReadOnlyReason is { Length: > 0 } r ? r : CategoryChecksReason)}", true));
            }
            // Plusieurs gestes : les refus et les doutes d'abord, puis le reste, dans l'ordre des clics.
            if (reports.Count > 1) SetStatus(string.Join(" ", reports.Where(x => x.Error).Concat(reports.Where(x => !x.Error)).Select(x => x.Text)), reports.Any(x => x.Error));
            else if (reports.Count == 1) SetStatus(reports[0].Text, reports[0].Error);
        }
    }

    partial void OnIsBusyChanged(bool value) { if (!value) ResumePendingChecks(); }

    /// <summary>Fin d'une relecture, d'un enregistrement ou d'un geste : les cases notees entre-temps partent.</summary>
    private void ResumePendingChecks()
    {
        if (_pendingChecks.Count > 0 && !IsBusy && !IsSecondaryBusy) _ = SendPendingChecksAsync();
    }
}
