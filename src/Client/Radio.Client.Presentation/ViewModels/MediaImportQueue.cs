using System.Collections.ObjectModel;
using System.IO;
using CommunityToolkit.Mvvm.ComponentModel;
using CommunityToolkit.Mvvm.Input;
using Radio.Client.Core;
using Radio.Contracts;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Etat d'une ligne de la bande IMPORTS, toujours ecrit en toutes lettres a cote de la barre.</summary>
public enum MediaImportState
{
    /// <summary>En file, pas encore partie (ou retenue : categorie a choisir, tags a saisir).</summary>
    Pending = 0,
    /// <summary>Le fichier part vers le serveur (« ENVOI 43 % »).</summary>
    Uploading = 1,
    /// <summary>Tout est envoye, le serveur range, analyse et cree la fiche.</summary>
    Analyzing = 2,
    Added = 3,
    /// <summary>Le contenu etait deja dans la base : la fiche existante est renvoyee, rien n'est cree.</summary>
    Duplicate = 4,
    Cancelled = 5,
    Error = 6,
}

/// <summary>Une ligne de la bande IMPORTS : un fichier du poste, sa categorie cible, sa progression et son etat ecrit.</summary>
public sealed partial class MediaImportItem : ObservableObject
{
    internal MediaImportItem(string localPath, long length, int? categoryId, string? categoryName)
    {
        LocalPath = localPath;
        FileName = Path.GetFileName(localPath);
        Length = length;
        SizeText = MediaImportQueue.SizeLabel(length);
        _categoryId = categoryId;
        _categoryName = categoryName ?? "";
    }

    public string LocalPath { get; }
    public string FileName { get; }
    public long Length { get; }
    public string SizeText { get; }
    /// <summary>Categorie cible ; null = a choisir dans la bande avant le depart.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(NeedsCategory))] private int? _categoryId;
    [ObservableProperty] private string _categoryName;
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateText), nameof(IsFinished), nameof(IsActive), nameof(CanCancel), nameof(IsSuccess))] private MediaImportState _state;
    /// <summary>Part envoyee (0..1).</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(StateText))] private double _progress;
    /// <summary>Avertissement du serveur, raison d'un doublon ou message d'erreur.</summary>
    [ObservableProperty] private string _message = "";
    /// <summary>Identifiant de la fiche creee (ou existante pour un doublon).</summary>
    [ObservableProperty] private long? _resultId;

    public bool NeedsCategory => CategoryId is null;
    public bool IsFinished => State is MediaImportState.Added or MediaImportState.Duplicate or MediaImportState.Cancelled or MediaImportState.Error;
    public bool IsActive => State is MediaImportState.Uploading or MediaImportState.Analyzing;
    public bool IsSuccess => State is MediaImportState.Added or MediaImportState.Duplicate;
    public bool CanCancel => !IsFinished;
    public string StateText => State switch
    {
        MediaImportState.Pending => "EN ATTENTE",
        MediaImportState.Uploading => $"ENVOI {(int)Math.Round(Math.Clamp(Progress, 0, 1) * 100)} %",
        MediaImportState.Analyzing => "ANALYSE",
        MediaImportState.Added => "AJOUTÉ",
        MediaImportState.Duplicate => "DOUBLON",
        MediaImportState.Cancelled => "ANNULÉ",
        _ => "ERREUR",
    };

    internal CancellationTokenSource? Cancellation { get; set; }
    /// <summary>Vrai apres DÉMARRER : la ligne retenue (tags a saisir) peut partir.</summary>
    internal bool Release { get; set; }
    /// <summary>Titre / artiste saisis dans la bande a la place des tags du fichier (un seul fichier).</summary>
    internal (string Title, string Artist)? ManualTags { get; set; }
}

/// <summary>
/// File d'envoi de la mediatheque (ADR-0035) : une ligne par fichier, deux transferts a la fois dans l'ordre d'arrivee, annulation par
/// ligne ou globale, categorie choisie dans la bande quand la cible n'en donne pas, tags du fichier gardes par defaut. Sans dependance
/// d'interface : la vue ne fait que lier. Le magasin fait le reste (copie, analyse, fiche) ; ici on ne garde que ce qu'il repond.
/// </summary>
public sealed partial class MediaImportQueue : ObservableObject
{
    public const int Parallelism = 2;
    /// <summary>Extensions acceptees a l'ajout (selecteur, dossier, depot depuis l'Explorateur).</summary>
    public static readonly IReadOnlyList<string> AudioExtensions = new[] { ".mp3", ".flac", ".wav", ".aac", ".m4a", ".ogg", ".opus", ".aif", ".aiff" };
    private static readonly HashSet<string> ExtensionSet = new(AudioExtensions, StringComparer.OrdinalIgnoreCase);

    private readonly IMediaStore _store;
    private readonly Func<string, long> _length;
    private bool _pumping;

    public MediaImportQueue(IMediaStore store, Func<string, long>? lengthOf = null)
    {
        _store = store;
        _length = lengthOf ?? (p => { try { return new FileInfo(p).Length; } catch (Exception) { return 0; } });
        Items.CollectionChanged += (_, _) => { OnPropertyChanged(nameof(IsVisible)); UpdateCounters(); };
    }

    public ObservableCollection<MediaImportItem> Items { get; } = new();
    /// <summary>Categories proposees dans la bande quand un fichier n'a pas de cible.</summary>
    public ObservableCollection<CategoryDto> Categories { get; } = new();

    /// <summary>La bande se montre des qu'il y a une ligne et disparait quand tout est efface.</summary>
    public bool IsVisible => Items.Count > 0;
    /// <summary>Garder titre / artiste / album des tags du fichier (par defaut). Decoche : les fichiers attendent DÉMARRER pour laisser saisir Titre / Artiste.</summary>
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowTagFields))] private bool _keepFileTags = true;
    /// <summary>Titre / artiste appliques quand un seul fichier est retenu et que les tags du fichier ne sont pas gardes.</summary>
    [ObservableProperty] private string _title = "";
    [ObservableProperty] private string _artist = "";
    /// <summary>Categorie choisie dans la bande pour les fichiers sans cible.</summary>
    [ObservableProperty] private CategoryDto? _pendingCategory;
    [ObservableProperty] private string _summaryText = "";
    [ObservableProperty][NotifyPropertyChangedFor(nameof(ShowTagFields))] private bool _hasHeld;
    [ObservableProperty] private bool _needsCategory;
    [ObservableProperty] private int _activeCount;
    [ObservableProperty] private bool _hasFinished;

    /// <summary>Les champs Titre / Artiste n'ont de sens que pour un seul fichier retenu sans les tags du fichier.</summary>
    public bool ShowTagFields => !KeepFileTags && Held().Count == 1;

    /// <summary>Un envoi s'est termine (ajout ou doublon) : le navigateur met la liste et l'arbre a jour.</summary>
    public event Action<MediaImportItem, MediaUploadResultDto>? Completed;
    /// <summary>Plus aucun transfert en cours ni en attente.</summary>
    public event Action? Idle;

    // ------------------------------------------------------------------ ajout

    public static bool IsAudioFile(string path) => ExtensionSet.Contains(Path.GetExtension(path));

    /// <summary>Fichiers audio d'une liste de chemins : les dossiers sont parcourus recursivement, le reste ignore. Ordre stable, sans doublon.</summary>
    public static List<string> ExpandAudioFiles(IEnumerable<string> paths)
    {
        var result = new List<string>();
        var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
        foreach (var p in paths)
        {
            if (string.IsNullOrWhiteSpace(p)) continue;
            if (Directory.Exists(p))
            {
                IEnumerable<string> files;
                try { files = Directory.EnumerateFiles(p, "*", SearchOption.AllDirectories).Where(IsAudioFile).OrderBy(f => f, StringComparer.OrdinalIgnoreCase).ToList(); }
                catch (Exception) { continue; }
                foreach (var f in files) if (seen.Add(f)) result.Add(f);
            }
            else if (IsAudioFile(p) && seen.Add(p)) result.Add(p);
        }
        return result;
    }

    /// <summary>
    /// Met des fichiers en file (dossiers developpes, extensions filtrees). Sans categorie, ou quand les tags du fichier ne sont pas gardes,
    /// les lignes restent EN ATTENTE jusqu'a DÉMARRER. Retourne le nombre de lignes ajoutees.
    /// </summary>
    public int Enqueue(IEnumerable<string> paths, int? categoryId, string? categoryName)
    {
        var files = ExpandAudioFiles(paths);
        var queued = new HashSet<string>(Items.Where(i => !i.IsFinished).Select(i => i.LocalPath), StringComparer.OrdinalIgnoreCase);
        int added = 0;
        foreach (var f in files)
        {
            if (!queued.Add(f)) continue; // deja en file : pas deux fois
            Items.Add(new MediaImportItem(f, _length(f), categoryId, categoryName));
            added++;
        }
        UpdateCounters();
        Pump();
        return added;
    }

    /// <summary>Lignes retenues : sans categorie, ou en attente d'un DÉMARRER parce que les tags du fichier ne sont pas gardes.</summary>
    private List<MediaImportItem> Held() => Items.Where(i => i.State == MediaImportState.Pending && (i.NeedsCategory || !KeepFileTags)).ToList();

    private bool CanStartHeld() => Held().Count > 0 && (PendingCategory is not null || Held().All(i => !i.NeedsCategory));

    /// <summary>DÉMARRER : donne la categorie choisie aux lignes qui n'en ont pas et lance tout ce qui est retenu.</summary>
    [RelayCommand(CanExecute = nameof(CanStartHeld))]
    private void StartHeld()
    {
        var held = Held();
        bool single = held.Count == 1;
        foreach (var i in held)
        {
            if (i.NeedsCategory && PendingCategory is { } c) { i.CategoryId = c.Id; i.CategoryName = c.Name; }
            i.Release = true;
            // Sans les tags du fichier, Titre / Artiste ne s'appliquent qu'a un fichier seul (les memes valeurs sur dix fichiers n'auraient pas de sens).
            if (!KeepFileTags && single && (Title.Trim().Length > 0 || Artist.Trim().Length > 0)) i.ManualTags = (Title.Trim(), Artist.Trim());
        }
        Title = ""; Artist = "";
        UpdateCounters();
        Pump();
    }

    partial void OnPendingCategoryChanged(CategoryDto? value) => StartHeldCommand.NotifyCanExecuteChanged();
    partial void OnKeepFileTagsChanged(bool value) { UpdateCounters(); Pump(); }

    // ------------------------------------------------------------------ pompe : deux transferts a la fois, dans l'ordre

    private bool IsReady(MediaImportItem i) => i.State == MediaImportState.Pending && !i.NeedsCategory && (KeepFileTags || i.Release);

    private void Pump()
    {
        if (_pumping) return;
        _pumping = true;
        try
        {
            while (Items.Count(i => i.IsActive) < Parallelism)
            {
                var next = Items.FirstOrDefault(IsReady);
                if (next is null) break;
                _ = RunAsync(next);
            }
        }
        finally { _pumping = false; }
        UpdateCounters();
    }

    private async Task RunAsync(MediaImportItem item)
    {
        var cts = new CancellationTokenSource();
        item.Cancellation = cts;
        item.State = MediaImportState.Uploading;
        item.Progress = 0;
        UpdateCounters();
        MediaUploadResultDto? result = null;
        try
        {
            var tags = item.ManualTags;
            var request = new MediaUploadRequest(item.CategoryId!.Value, item.FileName, item.Length,
                KeepFileTags: tags is null, Title: tags?.Title is { Length: > 0 } t ? t : null, Artist: tags?.Artist is { Length: > 0 } a ? a : null);
            result = await _store.UploadAsync(item.LocalPath, request, new ItemProgress(item), cts.Token);
            item.Progress = 1;
            item.ResultId = result.Item.Id;
            item.Message = result.Warning ?? "";
            if (result.Created) item.State = MediaImportState.Added;
            else
            {
                item.State = MediaImportState.Duplicate;
                item.Message = $"déjà dans la base : {Headline(result.Item)}" + (result.Warning is { } w ? " · " + w : "");
            }
        }
        catch (OperationCanceledException) { item.State = MediaImportState.Cancelled; item.Message = ""; }
        catch (Exception ex) { item.State = MediaImportState.Error; item.Message = ex.Message; }
        finally { item.Cancellation = null; cts.Dispose(); }
        if (result is not null) Completed?.Invoke(item, result);
        Pump();
        if (Items.All(i => i.IsFinished || (i.State == MediaImportState.Pending && !IsReady(i)))) Idle?.Invoke();
    }

    /// <summary>Progression rapportee par le magasin : appliquee sur le fil qui a lance l'envoi (thread UI sous WPF), tout de suite dans les tests.</summary>
    private sealed class ItemProgress : IProgress<double>
    {
        private readonly MediaImportItem _item;
        private readonly SynchronizationContext? _context = SynchronizationContext.Current;
        public ItemProgress(MediaImportItem item) => _item = item;
        public void Report(double value)
        {
            if (_context is null || SynchronizationContext.Current == _context) Apply(value);
            else _context.Post(_ => Apply(value), null);
        }
        private void Apply(double value)
        {
            if (_item.State is not (MediaImportState.Uploading or MediaImportState.Analyzing)) return;
            _item.Progress = Math.Clamp(value, 0, 1);
            if (value >= 1) _item.State = MediaImportState.Analyzing;
        }
    }

    private static string Headline(MediaDetailDto d) => TimeText.ItemLabel(d.Artist, d.Title);

    // ------------------------------------------------------------------ annulation et nettoyage

    /// <summary>Annuler une ligne : en attente = retiree de la course ; en cours = le transfert est interrompu.</summary>
    [RelayCommand]
    private void Cancel(MediaImportItem? item)
    {
        if (item is null || item.IsFinished) return;
        if (item.State == MediaImportState.Pending) { item.State = MediaImportState.Cancelled; UpdateCounters(); Pump(); return; }
        item.Cancellation?.Cancel();
    }

    private bool CanCancelAll() => Items.Any(i => !i.IsFinished);

    [RelayCommand(CanExecute = nameof(CanCancelAll))]
    private void CancelAll()
    {
        foreach (var i in Items.Where(i => i.State == MediaImportState.Pending).ToList()) i.State = MediaImportState.Cancelled;
        foreach (var i in Items.Where(i => i.IsActive).ToList()) i.Cancellation?.Cancel();
        UpdateCounters();
    }

    private bool CanClearFinished() => Items.Any(i => i.IsFinished);

    /// <summary>Efface les lignes terminees (ajoutees, doublons, annulees, en erreur) ; la bande disparait si plus rien ne reste.</summary>
    [RelayCommand(CanExecute = nameof(CanClearFinished))]
    private void ClearFinished()
    {
        foreach (var i in Items.Where(i => i.IsFinished).ToList()) Items.Remove(i);
        UpdateCounters();
    }

    private void UpdateCounters()
    {
        int pending = Items.Count(i => i.State == MediaImportState.Pending), active = Items.Count(i => i.IsActive);
        int added = Items.Count(i => i.State == MediaImportState.Added), dup = Items.Count(i => i.State == MediaImportState.Duplicate);
        int err = Items.Count(i => i.State == MediaImportState.Error), cancelled = Items.Count(i => i.State == MediaImportState.Cancelled);
        var held = Held();
        ActiveCount = active;
        HasHeld = held.Count > 0;
        NeedsCategory = held.Any(i => i.NeedsCategory);
        HasFinished = Items.Any(i => i.IsFinished);
        var parts = new List<string>();
        if (active > 0) parts.Add($"{active} en cours");
        if (pending > 0) parts.Add(held.Count == pending ? $"{pending} à démarrer" : $"{pending} en attente");
        if (added > 0) parts.Add($"{added} ajouté{(added > 1 ? "s" : "")}");
        if (dup > 0) parts.Add($"{dup} doublon{(dup > 1 ? "s" : "")}");
        if (err > 0) parts.Add($"{err} erreur{(err > 1 ? "s" : "")}");
        if (cancelled > 0) parts.Add($"{cancelled} annulé{(cancelled > 1 ? "s" : "")}");
        SummaryText = parts.Count == 0 ? "" : string.Join(" · ", parts);
        OnPropertyChanged(nameof(ShowTagFields));
        StartHeldCommand.NotifyCanExecuteChanged();
        CancelAllCommand.NotifyCanExecuteChanged();
        ClearFinishedCommand.NotifyCanExecuteChanged();
    }

    /// <summary>« 4,2 Mo », « 812 Ko », « 1,1 Go ».</summary>
    public static string SizeLabel(long bytes)
    {
        var fr = MediaBrowserFormat.Fr;
        if (bytes >= 1L << 30) return (bytes / (double)(1L << 30)).ToString("0.0", fr) + " Go";
        if (bytes >= 1L << 20) return (bytes / (double)(1L << 20)).ToString("0.0", fr) + " Mo";
        if (bytes >= 1L << 10) return (bytes / 1024.0).ToString("0", fr) + " Ko";
        return bytes + " o";
    }
}
