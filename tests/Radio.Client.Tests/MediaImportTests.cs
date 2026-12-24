using System.IO;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Mediatheque « vraie base » (ADR-0035) : file d'envoi (ordre, deux a la fois, progression ecrite, annulation, erreur, doublon), resolution de la
/// categorie cible, arrivee de la ligne dans la liste, suppression definitive (apercu du serveur, confirmation, refus), fiches hors diffusion (filtre, remise en diffusion), serveur ancien, etat grise sans droit,
/// magasin de demonstration et fiche.
/// </summary>
public class MediaImportTests
{
    // ------------------------------------------------------------------ magasin a envois pilotes

    /// <summary>Un envoi en cours dans le faux magasin : le test le fait progresser, aboutir, echouer ou l'observe annule.</summary>
    private sealed class PendingUpload
    {
        public required string Path { get; init; }
        public required MediaUploadRequest Request { get; init; }
        public required IProgress<double>? Progress { get; init; }
        public required CancellationToken Token { get; init; }
        public TaskCompletionSource<MediaUploadResultDto> Tcs { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
    }

    private sealed class FakeUploadStore : IMediaStore
    {
        public List<CategoryDto> Categories { get; } = new()
        {
            new(1, 1, "GOLD", "Gold", ItemKind.Music, "#D97706", null),
            new(2, 1, "NOUVEAUTE", "Nouveautés", ItemKind.Music, "#3B82F6", null),
            new(3, 1, "ID", "Identifiants", ItemKind.Id, "#10B981", null),
        };
        public Dictionary<long, MediaDetailDto> Items { get; } = new();
        public List<PendingUpload> Uploads { get; } = new();
        public List<long> Deleted { get; } = new();
        public List<long> Disabled { get; } = new();
        public List<long> Restored { get; } = new();
        public List<MediaQueryDto> Queries { get; } = new();
        public int TreeCalls { get; private set; }
        public bool CanUpload { get; set; } = true;
        private long _nextId = 100;

        public static MediaDetailDto Detail(long id, string artist, string title, int? cat, string? catName, bool enabled = true, ItemKind kind = ItemKind.Music) =>
            new(id, 1, kind, cat, catName, title, artist, null, null, 2020, null, null, null, null, null, null, null, null, null, null, null, enabled, false, null, null, 0, 0, null,
                $"/srv/audio/{id}.mp3", 1000, 180_000, 44100, 2, 320, "mp3", -14, null, null, null, null, new CuePointsDto(0, 180_000, null, null, 179_000, null, 200, 0),
                DateTime.UtcNow.AddDays(-30), DateTime.UtcNow, null, 0, new List<string>());

        public void Seed()
        {
            Items[1] = Detail(1, "Angèle", "Bruxelles je t'aime", 1, "Gold");
            Items[2] = Detail(2, "Stromae", "Alors on danse", 1, "Gold");
            Items[3] = Detail(3, "Zaho de Sagazan", "La symphonie des éclairs", 2, "Nouveautés");
            Items[4] = Detail(4, "Ma Radio", "Jingle top horaire", 3, "Identifiants", kind: ItemKind.Id);
            Items[5] = Detail(5, "Vianney", "D'or et d'étain", 1, "Gold", enabled: false);
        }

        public PendingUpload Active(int i) => Uploads.Where(u => !u.Tcs.Task.IsCompleted).ElementAt(i);
        public int ActiveCount => Uploads.Count(u => !u.Tcs.Task.IsCompleted);

        /// <summary>Fait aboutir un envoi : fiche creee (ou existante pour un doublon) dans la categorie demandee, artiste - titre tires du nom.</summary>
        public MediaDetailDto Complete(PendingUpload u, bool created = true, string? warning = null, long? existingId = null)
        {
            MediaDetailDto item;
            if (existingId is { } e) item = Items[e];
            else
            {
                var (artist, title) = DemoMediaStore.GuessTags(u.Request.FileName);
                if (!u.Request.KeepFileTags) { title = u.Request.Title ?? title; artist = u.Request.Artist ?? artist; }
                var cat = Categories.First(c => c.Id == u.Request.CategoryId);
                item = Detail(_nextId++, artist, title, cat.Id, cat.Name, kind: cat.Kind) with { AddedAt = DateTime.UtcNow };
                if (created) Items[item.Id] = item;
            }
            u.Tcs.SetResult(new MediaUploadResultDto(item, created, "/srv/audio/hits/" + u.Request.FileName, warning));
            return item;
        }

        public void Fail(PendingUpload u, string message) => u.Tcs.SetException(new InvalidOperationException(message));

        public async Task<MediaUploadResultDto> UploadAsync(string localPath, MediaUploadRequest request, IProgress<double>? progress = null, CancellationToken ct = default)
        {
            var u = new PendingUpload { Path = localPath, Request = request, Progress = progress, Token = ct };
            Uploads.Add(u);
            using var reg = ct.Register(() => u.Tcs.TrySetCanceled(ct));
            return await u.Tcs.Task;
        }

        /// <summary>Faux : un serveur de moins de 1.24, qui n'a que l'ancienne corbeille.</summary>
        public bool DeletesForGood { get; set; } = true;
        public Dictionary<long, string> Refusals { get; } = new();
        public List<MediaDeleteRequest> DeleteRequests { get; } = new();

        public Task<MediaDeleteResultDto> DeleteAsync(MediaDeleteRequest request, CancellationToken ct = default)
        {
            if (!DeletesForGood) throw new NotSupportedException("serveur trop ancien");
            DeleteRequests.Add(request);
            var known = request.Ids.Where(Items.ContainsKey).Select(id => Items[id]).ToList();
            var refused = known.Where(d => Refusals.ContainsKey(d.Id)).Select(d => new MediaDeleteRefusalDto(d.Id, MediaDeleteRules.Label(d.Artist, d.Title), Refusals[d.Id])).ToList();
            var ok = known.Where(d => !Refusals.ContainsKey(d.Id)).ToList();
            if (!request.Confirmed)
                return Task.FromResult(new MediaDeleteResultDto(false, ok.Count, request.Ids.Count - known.Count, refused, Array.Empty<MediaDeletedDto>(), FutureLines: 2,
                    ConfirmQuestion: ok.Count == 0 ? null : MediaDeleteRules.Question(ok.Count, ok.Count == 1 ? MediaDeleteRules.Label(ok[0].Artist, ok[0].Title) : null),
                    ConfirmDetail: ok.Count == 0 ? null : MediaDeleteRules.Detail(ok.Count, 2, refused, 0)));
            foreach (var d in ok) { Items.Remove(d.Id); Deleted.Add(d.Id); }
            return Task.FromResult(new MediaDeleteResultDto(true, ok.Count, 0, refused, ok.Select(d => new MediaDeletedDto(d.Id, MediaDeleteRules.Label(d.Artist, d.Title), d.FilePath, MediaFileOutcome.Deleted)).ToList(),
                2, LinesReplaced: 1, LinesRemoved: 1));
        }

        public Task<bool> DisableAsync(long id, CancellationToken ct = default)
        {
            if (!Items.TryGetValue(id, out var d) || !d.IsEnabled) return Task.FromResult(false);
            Items[id] = d with { IsEnabled = false }; Disabled.Add(id); return Task.FromResult(true);
        }

        public Task<bool> RestoreAsync(long id, CancellationToken ct = default)
        {
            if (!Items.TryGetValue(id, out var d) || d.IsEnabled) return Task.FromResult(false);
            Items[id] = d with { IsEnabled = true }; Restored.Add(id); return Task.FromResult(true);
        }

        public Task<MediaTreeDto> TreeAsync(CancellationToken ct = default)
        {
            TreeCalls++;
            var live = Items.Values.Where(m => m.IsEnabled && !m.IsMissing).ToList();
            var nodes = new List<MediaTreeNodeDto> { new("all", null, "Tout", live.Count, Filter: "live"), new("categories", null, "Catégories", live.Count) };
            foreach (var c in Categories) nodes.Add(new MediaTreeNodeDto("cat:" + c.Id, "categories", c.Name, live.Count(m => m.CategoryId == c.Id), CategoryId: c.Id, Kind: c.Kind, Color: c.Color));
            nodes.Add(new MediaTreeNodeDto("kinds", null, "Types", live.Count));
            nodes.Add(new MediaTreeNodeDto("kind:Music", "kinds", "Musique", live.Count(m => m.Kind == ItemKind.Music), Kind: ItemKind.Music));
            nodes.Add(new MediaTreeNodeDto("kind:Id", "kinds", "Identifiants", live.Count(m => m.Kind == ItemKind.Id), Kind: ItemKind.Id));
            nodes.Add(new MediaTreeNodeDto("special", null, "États", 0));
            nodes.Add(new MediaTreeNodeDto("trash", "special", "Hors diffusion (ancienne corbeille)", Items.Values.Count(m => !m.IsEnabled), Filter: "trash"));
            return Task.FromResult(new MediaTreeDto(1, live.Count, nodes));
        }

        public Task<MediaPageDto> PageAsync(MediaQueryDto q, CancellationToken ct = default)
        {
            Queries.Add(q);
            IEnumerable<MediaDetailDto> s = Items.Values;
            s = q.Filter switch { "trash" => s.Where(m => !m.IsEnabled), "all" => s, _ => s.Where(m => m.IsEnabled && !m.IsMissing) };
            if (q.Kind is { } k) s = s.Where(m => m.Kind == k);
            if (q.CategoryId is { } c) s = s.Where(m => m.CategoryId == c);
            if (!string.IsNullOrWhiteSpace(q.Text)) s = s.Where(m => (m.Artist + " " + m.Title).Contains(q.Text, StringComparison.OrdinalIgnoreCase));
            var ordered = (q.OrderBy == "title" ? s.OrderBy(m => m.Title) : s.OrderBy(m => m.Artist).ThenBy(m => m.Title)).Select(MediaRowViewModel.ToItem).ToList();
            return Task.FromResult(new MediaPageDto(ordered.Count, q.Skip, ordered.Skip(q.Skip).Take(q.Take).ToList()));
        }

        public Task<MediaDetailDto?> DetailAsync(long id, CancellationToken ct = default) => Task.FromResult(Items.GetValueOrDefault(id));
        public Task<MediaHistoryDto?> HistoryAsync(long id, int take = 50, CancellationToken ct = default) => Task.FromResult<MediaHistoryDto?>(null);
        public Task<MediaDetailDto> UpdateAsync(long id, MediaUpdateRequest r, CancellationToken ct = default) => throw new NotSupportedException();
        public Task<IReadOnlyList<CategoryDto>> CategoriesAsync(CancellationToken ct = default) => Task.FromResult<IReadOnlyList<CategoryDto>>(Categories);
    }

    private static Task Settle() => Task.Delay(40);

    private static string[] Paths(params string[] names) => names.Select(n => Path.Combine("C:\\musique", n)).ToArray();

    private static MediaImportQueue Queue(FakeUploadStore store) => new(store, _ => 4_200_000);

    private static async Task<(MediaBrowserViewModel vm, FakeUploadStore store, StubDialogService dialogs)> CreateAsync(bool canEdit = true, bool canUpload = true)
    {
        var store = new FakeUploadStore { CanUpload = canUpload };
        store.Seed();
        var dialogs = new StubDialogService();
        var vm = new MediaBrowserViewModel(store, new ManualUiClock(), null, null, canEdit, dialogs);
        await vm.InitializeAsync();
        await Settle();
        return (vm, store, dialogs);
    }

    // ------------------------------------------------------------------ file d'envoi

    [Fact]
    public void Enqueue_keeps_audio_files_only_and_walks_folders()
    {
        string root = Path.Combine(Path.GetTempPath(), "radio-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(Path.Combine(root, "sous"));
        File.WriteAllText(Path.Combine(root, "b.mp3"), "x");
        File.WriteAllText(Path.Combine(root, "a.txt"), "x");
        File.WriteAllText(Path.Combine(root, "c.WAV"), "x");
        File.WriteAllText(Path.Combine(root, "sous", "d.flac"), "x");
        File.WriteAllText(Path.Combine(root, "sous", "e.jpg"), "x");
        try
        {
            var files = MediaImportQueue.ExpandAudioFiles(new[] { root, Path.Combine(root, "b.mp3") });
            files.Select(Path.GetFileName).Should().Equal("b.mp3", "c.WAV", "d.flac");
            MediaImportQueue.IsAudioFile("x.OPUS").Should().BeTrue();
            MediaImportQueue.IsAudioFile("x.exe").Should().BeFalse();

            var store = new FakeUploadStore();
            var q = new MediaImportQueue(store);
            q.IsVisible.Should().BeFalse("bande cachee tant qu'il n'y a rien");
            q.Enqueue(new[] { root }, 1, "Gold").Should().Be(3);
            q.IsVisible.Should().BeTrue();
            q.Items.Should().HaveCount(3);
            q.Items[0].SizeText.Should().Be("1 o");
            q.Enqueue(new[] { Path.Combine(root, "b.mp3") }, 1, "Gold").Should().Be(0, "deja en file : pas deux fois");
            q.Enqueue(new[] { Path.Combine(root, "a.txt") }, 1, "Gold").Should().Be(0, "pas un fichier audio");
        }
        finally { Directory.Delete(root, recursive: true); }
    }

    [Theory]
    [InlineData(812L, "812 o")]
    [InlineData(48_128L, "47 Ko")]
    [InlineData(4_404_019L, "4,2 Mo")]
    [InlineData(1_181_116_006L, "1,1 Go")]
    public void Sizes_are_written_in_french(long bytes, string expected) => MediaImportQueue.SizeLabel(bytes).Should().Be(expected);

    [Fact]
    public async Task Two_transfers_run_at_a_time_in_arrival_order()
    {
        var store = new FakeUploadStore();
        var q = Queue(store);
        var done = new List<string>();
        q.Completed += (item, _) => done.Add(item.FileName);
        q.Enqueue(Paths("1.mp3", "2.mp3", "3.mp3", "4.mp3", "5.mp3"), 1, "Gold").Should().Be(5);
        store.ActiveCount.Should().Be(MediaImportQueue.Parallelism);
        store.Uploads.Select(u => u.Request.FileName).Should().Equal("1.mp3", "2.mp3");
        q.Items[0].State.Should().Be(MediaImportState.Uploading);
        q.Items[0].StateText.Should().Be("ENVOI 0 %");
        q.Items[2].StateText.Should().Be("EN ATTENTE");
        q.SummaryText.Should().Be("2 en cours · 3 en attente");
        store.Uploads[0].Request.Length.Should().Be(4_200_000);
        store.Uploads[0].Request.KeepFileTags.Should().BeTrue("par defaut les tags du fichier font foi");

        store.Complete(store.Uploads[1]); // le second finit avant le premier
        await Settle();
        q.Items[1].State.Should().Be(MediaImportState.Added);
        q.Items[1].StateText.Should().Be("AJOUTÉ");
        store.Uploads.Select(u => u.Request.FileName).Should().Equal(new[] { "1.mp3", "2.mp3", "3.mp3" }, "le troisieme part des qu'une place se libere");
        store.ActiveCount.Should().Be(2);
        store.Complete(store.Uploads[0]);
        await Settle();
        store.Complete(store.Uploads[2]);
        await Settle();
        store.Uploads.Should().HaveCount(5);
        store.Complete(store.Uploads[3]);
        await Settle();
        store.Complete(store.Uploads[4]);
        await Settle();
        q.Items.Should().OnlyContain(i => i.State == MediaImportState.Added);
        done.Should().Equal("2.mp3", "1.mp3", "3.mp3", "4.mp3", "5.mp3");
        q.SummaryText.Should().Be("5 ajoutés");
        q.ActiveCount.Should().Be(0);
    }

    [Fact]
    public async Task Progress_is_written_as_a_percentage_then_analysis()
    {
        var store = new FakeUploadStore();
        var q = Queue(store);
        q.Enqueue(Paths("a.mp3"), 1, "Gold");
        var u = store.Uploads[0];
        u.Progress!.Report(0.434);
        q.Items[0].Progress.Should().BeApproximately(0.434, 0.001);
        q.Items[0].StateText.Should().Be("ENVOI 43 %");
        u.Progress.Report(1);
        q.Items[0].State.Should().Be(MediaImportState.Analyzing);
        q.Items[0].StateText.Should().Be("ANALYSE");
        store.Complete(u, warning: "niveau très bas (-31 LUFS)");
        await Settle();
        q.Items[0].StateText.Should().Be("AJOUTÉ");
        q.Items[0].Message.Should().Contain("-31 LUFS");
        q.Items[0].ResultId.Should().Be(100);
        q.Items[0].IsSuccess.Should().BeTrue();
    }

    [Fact]
    public async Task Cancel_one_row_cancel_all_and_clear_finished()
    {
        var store = new FakeUploadStore();
        var q = Queue(store);
        q.Enqueue(Paths("1.mp3", "2.mp3", "3.mp3", "4.mp3"), 1, "Gold");
        q.CancelCommand.Execute(q.Items[2]);
        q.Items[2].State.Should().Be(MediaImportState.Cancelled);
        q.Items[2].StateText.Should().Be("ANNULÉ");
        q.Items[2].CanCancel.Should().BeFalse();
        store.Uploads.Should().HaveCount(2, "une ligne en attente annulee ne part jamais");

        q.CancelCommand.Execute(q.Items[0]);
        store.Uploads[0].Token.IsCancellationRequested.Should().BeTrue("un envoi en cours est interrompu par son jeton");
        await Settle();
        q.Items[0].State.Should().Be(MediaImportState.Cancelled);
        store.Uploads.Select(u => u.Request.FileName).Should().Equal(new[] { "1.mp3", "2.mp3", "4.mp3" }, "la place liberee va au suivant non annule");
        q.SummaryText.Should().Be("2 en cours · 2 annulés");

        q.ClearFinishedCommand.CanExecute(null).Should().BeTrue();
        q.ClearFinishedCommand.Execute(null);
        q.Items.Select(i => i.FileName).Should().Equal(new[] { "2.mp3", "4.mp3" }, "seules les lignes terminees s'effacent");

        q.CancelAllCommand.Execute(null);
        await Settle();
        q.Items.Should().OnlyContain(i => i.State == MediaImportState.Cancelled);
        q.CancelAllCommand.CanExecute(null).Should().BeFalse();
        q.ClearFinishedCommand.Execute(null);
        q.Items.Should().BeEmpty();
        q.IsVisible.Should().BeFalse("la bande disparait quand elle est vide");
    }

    [Fact]
    public async Task Error_and_duplicate_are_written_and_the_queue_goes_on()
    {
        var store = new FakeUploadStore();
        store.Seed();
        var q = Queue(store);
        var results = new List<(string, bool)>();
        q.Completed += (item, r) => results.Add((item.FileName, r.Created));
        q.Enqueue(Paths("1.mp3", "2.mp3", "3.mp3"), 1, "Gold");
        store.Fail(store.Uploads[0], "413 : fichier trop volumineux");
        store.Complete(store.Uploads[1], created: false, existingId: 2);
        await Settle();
        q.Items[0].State.Should().Be(MediaImportState.Error);
        q.Items[0].StateText.Should().Be("ERREUR");
        q.Items[0].Message.Should().Contain("trop volumineux");
        q.Items[1].State.Should().Be(MediaImportState.Duplicate);
        q.Items[1].StateText.Should().Be("DOUBLON");
        q.Items[1].Message.Should().Contain("déjà dans la base").And.Contain("Stromae — Alors on danse");
        q.Items[1].ResultId.Should().Be(2);
        store.Uploads.Should().HaveCount(3, "l'erreur n'arrete pas la file");
        results.Should().Equal(new[] { ("2.mp3", false) }, "une erreur ne declenche pas de rafraichissement, un doublon si");
        q.SummaryText.Should().Be("1 en cours · 1 doublon · 1 erreur");
    }

    [Fact]
    public async Task Without_file_tags_title_and_artist_apply_to_a_single_held_file_only()
    {
        var store = new FakeUploadStore();
        var q = Queue(store);
        q.KeepFileTags = false;
        q.Enqueue(Paths("inconnu.mp3"), 1, "Gold");
        store.Uploads.Should().BeEmpty("sans les tags du fichier, la ligne attend « Démarrer les envois »");
        q.HasHeld.Should().BeTrue();
        q.NeedsCategory.Should().BeFalse();
        q.ShowTagFields.Should().BeTrue();
        q.SummaryText.Should().Be("1 à démarrer");
        q.Title = "Villain";
        q.Artist = "Cecilia Pascal";
        q.StartHeldCommand.CanExecute(null).Should().BeTrue();
        q.StartHeldCommand.Execute(null);
        store.Uploads.Should().ContainSingle();
        var r = store.Uploads[0].Request;
        r.KeepFileTags.Should().BeFalse();
        r.Title.Should().Be("Villain");
        r.Artist.Should().Be("Cecilia Pascal");
        q.Title.Should().BeEmpty("les champs se vident pour le suivant");
        store.Complete(store.Uploads[0]);
        await Settle();

        q.Enqueue(Paths("x.mp3", "y.mp3"), 1, "Gold");
        q.ShowTagFields.Should().BeFalse("deux fichiers : les memes titre / artiste n'auraient pas de sens");
        q.StartHeldCommand.Execute(null);
        store.Uploads.Skip(1).Should().OnlyContain(u => u.Request.KeepFileTags && u.Request.Title == null, "sans champ a appliquer, les tags du fichier restent la source");
    }

    // ------------------------------------------------------------------ navigateur : categorie cible, arrivee de la ligne

    [Fact]
    public async Task Category_comes_from_the_selected_node_or_is_chosen_in_the_strip()
    {
        var (vm, store, _) = await CreateAsync();
        vm.CanUpload.Should().BeTrue();
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "cat:1");
        await Settle();
        vm.TargetCategoryId.Should().Be(1);
        vm.TargetCategoryName.Should().Be("Gold");
        vm.EnqueueFiles(Paths("a.mp3")).Should().Be(1);
        store.Uploads.Should().ContainSingle().Which.Request.CategoryId.Should().Be(1);
        vm.Status.Should().Contain("1 fichier à ajouter dans Gold");
        vm.Imports.Items[0].CategoryName.Should().Be("Gold");

        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "kind:Music");
        await Settle();
        vm.TargetCategoryId.Should().BeNull("un noeud de type n'est pas une categorie");
        vm.EnqueueFiles(Paths("b.mp3")).Should().Be(1);
        store.Uploads.Should().HaveCount(1, "sans categorie la ligne attend le choix");
        vm.Imports.NeedsCategory.Should().BeTrue();
        vm.Imports.HasHeld.Should().BeTrue();
        vm.Imports.Items[1].NeedsCategory.Should().BeTrue();
        vm.Status.Should().Contain("choisissez la catégorie");
        vm.Imports.Categories.Should().HaveCount(3);
        vm.Imports.StartHeldCommand.CanExecute(null).Should().BeFalse("pas encore de categorie choisie");
        vm.Imports.PendingCategory = vm.Imports.Categories.Single(c => c.Code == "NOUVEAUTE");
        vm.Imports.StartHeldCommand.CanExecute(null).Should().BeTrue();
        vm.Imports.StartHeldCommand.Execute(null);
        store.Uploads.Should().HaveCount(2);
        store.Uploads[1].Request.CategoryId.Should().Be(2);
        vm.Imports.Items[1].CategoryName.Should().Be("Nouveautés");
        vm.Imports.NeedsCategory.Should().BeFalse();

        // Depot sur un noeud de l'arbre : la categorie de ce noeud, quelle que soit la selection courante
        vm.EnqueueFiles(Paths("c.flac"), vm.Nodes.Single(n => n.Key == "cat:3")).Should().Be(1);
        vm.Imports.Items[2].CategoryId.Should().Be(3);
        vm.Imports.Items[2].CategoryName.Should().Be("Identifiants");
        // Depot sur un noeud de type : a choisir
        vm.EnqueueFiles(Paths("d.flac"), vm.Nodes.Single(n => n.Key == "kind:Id")).Should().Be(1);
        vm.Imports.Items[3].NeedsCategory.Should().BeTrue();
        // Filtre rapide Nouveautés actif : sa categorie
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "all");
        vm.ToggleQuickFilterCommand.Execute(vm.QuickFilters.Single(f => f.Key == "new"));
        vm.TargetCategoryId.Should().Be(2);
        vm.EnqueueFiles(Paths("e.txt")).Should().Be(0);
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("Aucun fichier audio");
    }

    [Fact]
    public async Task A_finished_upload_enters_the_list_in_sort_order_is_selected_and_the_tree_counts_follow()
    {
        var (vm, store, _) = await CreateAsync();
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "cat:1");
        await Settle();
        vm.Items.Select(r => r.Artist).Should().Equal("Angèle", "Stromae");
        MediaRowViewModel? revealed = null;
        vm.RevealRequested += r => revealed = r;
        int trees = store.TreeCalls;
        int total = vm.Total;

        vm.EnqueueFiles(Paths("Clara Luciani - Respire encore.mp3", "Aaron - Blue.mp3"));
        store.Complete(store.Uploads[0]);
        await Settle();
        vm.Items.Select(r => r.Artist).Should().Equal(new[] { "Angèle", "Clara Luciani", "Stromae" }, "la ligne prend sa place dans le tri, sans relire la page");
        vm.Total.Should().Be(total + 1);
        vm.SelectedItem!.Artist.Should().Be("Clara Luciani");
        revealed.Should().BeSameAs(vm.SelectedItem);
        vm.SelectedItem.CategoryColor.Should().Be("#D97706");
        vm.Status.Should().Contain("« Clara Luciani — Respire encore » ajouté dans Gold");
        store.TreeCalls.Should().Be(trees, "tant qu'un envoi est en cours l'arbre n'est pas relu");

        store.Complete(store.Uploads[1], warning: "fichier très court");
        await Settle();
        vm.Items.Select(r => r.Artist).Should().Equal("Aaron", "Angèle", "Clara Luciani", "Stromae");
        vm.SelectedItem!.Artist.Should().Be("Aaron");
        vm.Status.Should().Contain("attention : fichier très court");
        store.TreeCalls.Should().Be(trees + 1, "file vide : l'arbre est relu une fois");
        vm.Nodes.Single(n => n.Key == "cat:1").Count.Should().Be(4, "compteur mis a jour sur place");
        vm.Nodes.Single(n => n.Key == "all").Count.Should().Be(6);
        vm.SelectedNode!.Key.Should().Be("cat:1", "la selection de l'arbre n'a pas bouge");

        // Hors du filtre affiche : pas de ligne, le statut le dit
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "kind:Id");
        await Settle();
        int rows = vm.Items.Count;
        vm.EnqueueFiles(Paths("Nouveau - Titre.mp3"), vm.Nodes.Single(n => n.Key == "cat:2"));
        store.Complete(store.Uploads[2]);
        await Settle();
        vm.Items.Should().HaveCount(rows);
        vm.Status.Should().Contain("ajouté dans Nouveautés").And.Contain("hors du filtre affiché");

        // Doublon : la ligne existante devient courante
        vm.SelectedNode = vm.Nodes.Single(n => n.Key == "all");
        await Settle();
        vm.EnqueueFiles(Paths("Stromae - Alors on danse.mp3"), vm.Nodes.Single(n => n.Key == "cat:1"));
        store.Complete(store.Uploads[3], created: false, existingId: 2);
        await Settle();
        vm.SelectedItem!.Id.Should().Be(2);
        vm.Status.Should().Contain("était déjà dans Gold");
        vm.Matches(FakeUploadStore.Detail(9, "X", "Y", 1, "Gold", enabled: false)).Should().BeFalse("une fiche hors diffusion n'entre pas dans la vue courante");
    }

    // ------------------------------------------------------------------ suppression definitive (contrat 1.24) et fiches hors diffusion

    [Fact]
    public async Task Delete_asks_the_server_first_confirms_in_red_with_its_words_and_removes_the_rows_for_good()
    {
        var (vm, store, dialogs) = await CreateAsync();
        vm.Items.Should().HaveCount(4, "l'element 5 est hors diffusion : absent de « Tout »");
        vm.DeleteCommand.CanExecute(null).Should().BeFalse("rien de selectionne");
        vm.DeleteLabel.Should().Be("Supprimer…");
        var rows = vm.Items.Where(r => r.Id is 1 or 3).ToList();
        vm.SelectedItem = rows[0];
        vm.SetSelectedRows(rows);
        vm.DeleteCommand.CanExecute(null).Should().BeTrue();

        dialogs.Answer = false;
        await vm.DeleteCommand.ExecuteAsync(null);
        store.DeleteRequests.Should().ContainSingle().Which.Confirmed.Should().BeFalse("d'abord l'apercu du serveur, rien n'est ecrit");
        dialogs.Asked.Should().ContainSingle().Which.Should().Be("Supprimer ces 2 éléments ?");
        var asked = dialogs.Confirmations.Single();
        asked.Verb.Should().Be("Supprimer définitivement");
        asked.Severity.Should().Be(ConfirmSeverity.Destructive, "rien ne pourra etre annule : verbe en rouge");
        asked.Detail.Should().Contain("rien ne pourra être annulé").And.Contain("2 lignes des heures à venir");
        store.Deleted.Should().BeEmpty("refuse : rien ne bouge");
        vm.Items.Should().HaveCount(4);

        dialogs.Answer = true;
        int trees = store.TreeCalls;
        await vm.DeleteCommand.ExecuteAsync(null);
        store.DeleteRequests.Last().Should().Match<MediaDeleteRequest>(r => r.Confirmed && r.Ids.SequenceEqual(new long[] { 1, 3 }));
        store.Deleted.Should().Equal(1L, 3L);
        vm.Items.Select(r => r.Id).Should().Equal(4L, 2L);
        vm.Total.Should().Be(2);
        vm.SelectedItem!.Id.Should().Be(4, "la ligne voisine (meme rang) devient courante pour enchainer au clavier");
        vm.Status.Should().Be("2 éléments supprimés · heures à venir : 1 remplacée, 1 retirée");
        vm.HasError.Should().BeFalse();
        store.TreeCalls.Should().Be(trees + 1);
        vm.Nodes.Single(n => n.Key == "all").Count.Should().Be(2);
        vm.UndoLastCommand.CanExecute(null).Should().BeFalse("une suppression ne se defait pas : plus de corbeille");
        vm.UndoLabel.Should().Be("Annuler");
    }

    [Fact]
    public async Task Delete_refused_by_the_server_says_why_and_only_the_deletable_rows_go()
    {
        var (vm, store, dialogs) = await CreateAsync();
        store.Refusals[2] = "est à l'antenne : attendez la fin de sa diffusion";
        var stromae = vm.Items.Single(r => r.Id == 2);
        vm.SelectedItem = stromae;
        await vm.DeleteCommand.ExecuteAsync(null);
        dialogs.Asked.Should().BeEmpty("rien de supprimable : pas de question, la raison");
        vm.HasError.Should().BeTrue();
        vm.Status.Should().Contain("« Stromae — Alors on danse » est à l'antenne");
        store.DeleteRequests.Should().OnlyContain(r => !r.Confirmed);

        var rows = vm.Items.Where(r => r.Id is 2 or 3).ToList();
        vm.SetSelectedRows(rows);
        await vm.DeleteCommand.ExecuteAsync(null);
        dialogs.Asked.Should().ContainSingle().Which.Should().Be("Supprimer « Zaho de Sagazan — La symphonie des éclairs » ?");
        dialogs.Confirmations.Single().Detail.Should().Contain("Non supprimé : « Stromae — Alors on danse » est à l'antenne");
        store.DeleteRequests.Last().Ids.Should().Equal(3L);
        store.Deleted.Should().Equal(3L);
        vm.Items.Select(r => r.Id).Should().Contain(2L).And.NotContain(3L);
        vm.Status.Should().Contain("supprimé").And.Contain("est à l'antenne");
    }

    [Fact]
    public async Task Hors_diffusion_filter_shows_only_while_old_trashed_items_remain_and_offers_restore_and_delete()
    {
        var (vm, store, dialogs) = await CreateAsync();
        vm.QuickFilters.Should().NotContain(f => f.Label == "Corbeille", "plus de corbeille");
        var filter = vm.QuickFilters.Single(f => f.Key == "trash");
        filter.Label.Should().Be("Hors diffusion");
        filter.Count.Should().Be(1, "une fiche mise a la corbeille avant le contrat 1.24");
        filter.IsAvailable.Should().BeTrue();
        vm.IsDisabledView.Should().BeFalse();
        vm.ToggleQuickFilterCommand.Execute(filter);
        await Settle();
        vm.IsDisabledView.Should().BeTrue();
        store.Queries.Last().Filter.Should().Be("trash");
        var row = vm.Items.Should().ContainSingle().Which;
        row.Id.Should().Be(5);
        row.IsDisabled.Should().BeTrue();
        row.StatusHint.Should().StartWith("Hors diffusion");
        vm.SelectedItem = row;
        vm.RestoreCommand.CanExecute(null).Should().BeTrue();
        vm.DeleteCommand.CanExecute(null).Should().BeTrue("une ancienne fiche a la corbeille se supprime pour de bon");
        vm.MoveToCommand.CanExecute(null).Should().BeFalse("une fiche hors diffusion ne se range pas");
        var target = new RecordingTarget();
        var withTarget = new MediaBrowserViewModel(store, new ManualUiClock(), target, null, true);
        await withTarget.InitializeAsync();
        withTarget.ToggleQuickFilterCommand.Execute(withTarget.QuickFilters.Single(f => f.Key == "trash"));
        await Settle();
        withTarget.SelectedItem = withTarget.Items[0];
        withTarget.InsertNextCommand.CanExecute(null).Should().BeFalse("une fiche hors diffusion ne se programme pas");

        await vm.DeleteCommand.ExecuteAsync(null);
        dialogs.Asked.Should().ContainSingle().Which.Should().Be("Supprimer « Vianney — D'or et d'étain » ?");
        store.Deleted.Should().Equal(5L);
        vm.Items.Should().BeEmpty();
        filter.Count.Should().Be(0);
        filter.IsAvailable.Should().BeTrue("choisie, la pastille reste pour qu'on puisse la quitter");
        vm.ToggleQuickFilterCommand.Execute(filter);
        await Settle();
        filter.IsAvailable.Should().BeFalse("plus rien hors diffusion : la pastille disparait");
        vm.IsDisabledView.Should().BeFalse();
        vm.Items.Should().OnlyContain(r => !r.IsDisabled);
    }

    [Fact]
    public async Task Restoring_an_old_trashed_item_puts_it_back_in_rotation()
    {
        var (vm, store, _) = await CreateAsync();
        vm.ToggleQuickFilterCommand.Execute(vm.QuickFilters.Single(f => f.Key == "trash"));
        await Settle();
        vm.SelectedItem = vm.Items.Single();
        await vm.RestoreCommand.ExecuteAsync(null);
        store.Restored.Should().Equal(5L);
        vm.Items.Should().BeEmpty();
        vm.Status.Should().Be("« Vianney — D'or et d'étain » remis en diffusion");
        vm.QuickFilters.Single(f => f.Key == "trash").Count.Should().Be(0);
        vm.ToggleQuickFilterCommand.Execute(vm.QuickFilters.Single(f => f.Key == "trash"));
        await Settle();
        vm.Items.Should().HaveCount(5, "de retour dans « Tout »");

        // Remise en diffusion depuis la fiche : rien a retirer de « Tout », la ligne est relue.
        await vm.OnItemEnabledElsewhereAsync(2, enabled: true);
        vm.Items.Select(r => r.Id).Should().Contain(2L);
        // Suppression depuis la fiche : la ligne sort.
        store.Items.Remove(2);
        await vm.OnItemDeletedElsewhereAsync(2);
        vm.Items.Select(r => r.Id).Should().NotContain(2L);
    }

    [Fact]
    public async Task Against_a_server_older_than_1_24_delete_only_puts_items_out_of_rotation_and_says_so()
    {
        var (vm, store, dialogs) = await CreateAsync();
        store.DeletesForGood = false;
        vm.DeleteLabel.Should().Be("Mettre hors diffusion…");
        vm.DeleteTooltip.Should().Contain("ne supprime pas encore");
        vm.SelectedItem = vm.Items.Single(r => r.Id == 1);
        vm.DeleteCommand.NotifyCanExecuteChanged();
        await vm.DeleteCommand.ExecuteAsync(null);
        dialogs.Asked.Should().ContainSingle().Which.Should().Be("Mettre « Angèle — Bruxelles je t'aime » hors diffusion ?");
        dialogs.Confirmations.Single().Should().Match<ConfirmRequest>(c => c.Severity == ConfirmSeverity.Normal && c.Detail.Contains("son fichier est gardé"), "reversible : rien n'est perdu");
        store.DeleteRequests.Should().BeEmpty("jamais la route 1.24 face a un serveur qui ne la connait pas");
        store.Disabled.Should().Equal(1L);
        vm.Status.Should().Contain("mis hors diffusion (fichier gardé)");
        vm.QuickFilters.Single(f => f.Key == "trash").Count.Should().Be(2);

        vm.ToggleQuickFilterCommand.Execute(vm.QuickFilters.Single(f => f.Key == "trash"));
        await Settle();
        vm.SelectedItem = vm.Items.First();
        vm.DeleteCommand.CanExecute(null).Should().BeFalse("deja hors diffusion, et ce serveur ne supprime pas");
        vm.RestoreCommand.CanExecute(null).Should().BeTrue();
    }

    private sealed class RecordingTarget : IMediaInsertTarget
    {
        public string Label => "playlist";
        public bool CanInsert => true;
        public Task<string?> InsertAsync(long mediaItemId, bool atEnd, CancellationToken ct = default) => Task.FromResult<string?>(null);
    }

    [Fact]
    public async Task Everything_is_greyed_with_a_reason_when_the_store_cannot_receive_files()
    {
        var (observer, store, _) = await CreateAsync(canEdit: false, canUpload: false);
        observer.CanUpload.Should().BeFalse();
        observer.FilePicker = () => Paths("a.mp3");
        observer.AddFilesCommand.NotifyCanExecuteChanged();
        observer.AddFilesCommand.CanExecute(null).Should().BeFalse();
        observer.AddFolderCommand.CanExecute(null).Should().BeFalse();
        observer.SelectedItem = observer.Items.First();
        observer.DeleteCommand.CanExecute(null).Should().BeFalse();
        observer.UploadDisabledReason.Should().Contain("ajouter des sons").And.NotContain("programmateur");
        observer.AddFilesTooltip.Should().Be(observer.UploadDisabledReason);
        observer.DeleteTooltip.Should().Contain("droit de supprimer").And.NotContain("programmateur");
        observer.EnqueueFiles(Paths("a.mp3")).Should().Be(0, "un depot est refuse aussi");
        observer.HasError.Should().BeTrue();
        store.Uploads.Should().BeEmpty();

        var (demo, _, _) = await CreateAsync(canEdit: true, canUpload: false);
        demo.UploadDisabledReason.Should().Contain("démonstration");

        var (programmer, ok, _) = await CreateAsync();
        programmer.AddFilesCommand.CanExecute(null).Should().BeFalse("pas de selecteur fourni par la vue");
        programmer.FilePicker = () => Paths("a.mp3", "b.mp3");
        programmer.FolderPicker = () => null;
        programmer.AddFilesCommand.NotifyCanExecuteChanged();
        programmer.AddFolderCommand.NotifyCanExecuteChanged();
        programmer.AddFilesCommand.CanExecute(null).Should().BeTrue();
        programmer.AddFilesTooltip.Should().Contain("Ctrl+Maj+A");
        programmer.SelectedNode = programmer.Nodes.Single(n => n.Key == "cat:1");
        await Settle();
        programmer.AddFilesCommand.Execute(null);
        ok.Uploads.Should().HaveCount(2);
        programmer.AddFolderCommand.Execute(null);
        ok.Uploads.Should().HaveCount(2, "selecteur annule : rien");
    }

    // ------------------------------------------------------------------ demonstration et fiche

    /// <summary>Un WAV minimal lisible : 8 kHz mono 16 bits, silence, duree demandee.</summary>
    private static string WriteWav(string dir, string name, double seconds)
    {
        int rate = 8000, bytes = (int)(rate * 2 * seconds);
        string path = Path.Combine(dir, name);
        using var w = new BinaryWriter(File.Create(path));
        w.Write("RIFF"u8); w.Write(36 + bytes); w.Write("WAVE"u8);
        w.Write("fmt "u8); w.Write(16); w.Write((short)1); w.Write((short)1); w.Write(rate); w.Write(rate * 2); w.Write((short)2); w.Write((short)16);
        w.Write("data"u8); w.Write(bytes); w.Write(new byte[bytes]);
        return path;
    }

    [Fact]
    public async Task Demo_store_simulates_an_upload_detects_duplicates_and_deletes_for_good()
    {
        string dir = Path.Combine(Path.GetTempPath(), "radio-tests", Guid.NewGuid().ToString("N"));
        Directory.CreateDirectory(dir);
        try
        {
            var store = new DemoMediaStore { UploadStepDelay = TimeSpan.Zero };
            store.CanUpload.Should().BeTrue();
            string path = WriteWav(dir, "Cecilia Pascal - Villain.wav", 2.5);
            var steps = new List<double>();
            var progress = new SyncProgress(steps.Add);
            var r = await store.UploadAsync(path, new MediaUploadRequest(3, Path.GetFileName(path), new FileInfo(path).Length), progress);
            steps.Should().HaveCount(10).And.EndWith(1.0);
            r.Created.Should().BeTrue();
            r.Item.Artist.Should().Be("Cecilia Pascal");
            r.Item.Title.Should().Be("Villain");
            r.Item.CategoryId.Should().Be(3);
            r.Item.CategoryName.Should().Be("Gold");
            r.Item.DurationMs.Should().BeCloseTo(2500, 50, "duree lue dans le fichier");
            r.Item.Kind.Should().Be(ItemKind.Music);
            r.StoredPath.Should().EndWith("Cecilia Pascal - Villain.wav");
            r.Warning.Should().Contain("très court");
            (await store.DetailAsync(r.Item.Id)).Should().NotBeNull();
            (await store.PageAsync(new MediaQueryDto(CategoryId: 3))).Items.Should().Contain(i => i.Id == r.Item.Id);

            var dup = await store.UploadAsync(path, new MediaUploadRequest(1, Path.GetFileName(path), 10), null);
            dup.Created.Should().BeFalse("meme nom de fichier : doublon");
            dup.Item.Id.Should().Be(r.Item.Id);

            string other = WriteWav(dir, "sans-tiret.wav", 1);
            var manual = await store.UploadAsync(other, new MediaUploadRequest(1, "sans-tiret.wav", 100, KeepFileTags: false, Title: "Mon titre", Artist: "Moi"), null);
            manual.Item.Title.Should().Be("Mon titre");
            manual.Item.Artist.Should().Be("Moi");
            DemoMediaStore.GuessTags("sans-tiret.mp3").Should().Be(("", "sans-tiret"));
            DemoMediaStore.EstimateDurationMs(4_800_000).Should().Be(300_000);

            var cts = new CancellationTokenSource();
            cts.Cancel();
            await FluentActions.Awaiting(() => store.UploadAsync(other, new MediaUploadRequest(1, "x.wav", 1), null, cts.Token)).Should().ThrowAsync<OperationCanceledException>();
            await FluentActions.Awaiting(() => store.UploadAsync(Path.Combine(dir, "absent.mp3"), new MediaUploadRequest(1, "absent.mp3", 1), null)).Should().ThrowAsync<FileNotFoundException>();
            await FluentActions.Awaiting(() => store.UploadAsync(other, new MediaUploadRequest(999, "x.wav", 1), null)).Should().ThrowAsync<ArgumentException>();

            // Fiche hors diffusion (ancienne corbeille d'un serveur de moins de 1.24) : visible sous « trash », remise en diffusion.
            long id = r.Item.Id;
            (await store.DisableAsync(id)).Should().BeTrue();
            (await store.DisableAsync(id)).Should().BeFalse("deja hors diffusion");
            (await store.DetailAsync(id))!.IsEnabled.Should().BeFalse();
            (await store.PageAsync(new MediaQueryDto(Filter: "trash"))).Items.Should().Contain(i => i.Id == id);
            (await store.PageAsync(new MediaQueryDto())).Items.Should().NotContain(i => i.Id == id, "exclu de la vue par defaut");
            (await store.TreeAsync()).Nodes.Should().Contain(n => n.Filter == "trash" && n.Count == 1);
            (await store.RestoreAsync(id)).Should().BeTrue();
            (await store.RestoreAsync(id)).Should().BeFalse();
            (await store.RestoreAsync(123_456)).Should().BeFalse("introuvable");

            // Suppression definitive : apercu sans ecriture, puis la demande confirmee.
            store.DeletesForGood.Should().BeTrue();
            var preview = await store.DeleteAsync(new MediaDeleteRequest(new[] { id }));
            preview.Applied.Should().BeFalse();
            preview.ConfirmQuestion.Should().Be("Supprimer « Cecilia Pascal — Villain » ?");
            (await store.DetailAsync(id)).Should().NotBeNull();
            var done = await store.DeleteAsync(new MediaDeleteRequest(new[] { id, 999_999 }, Confirmed: true));
            done.Deleted.Should().ContainSingle().Which.Id.Should().Be(id);
            done.Ignored.Should().Be(1);
            (await store.DetailAsync(id)).Should().BeNull();
        }
        finally { Directory.Delete(dir, recursive: true); }
    }

    private sealed class SyncProgress : IProgress<double>
    {
        private readonly Action<double> _on;
        public SyncProgress(Action<double> on) => _on = on;
        public void Report(double value) => _on(value);
    }

    [Fact]
    public async Task Detail_sheet_deletes_for_good_after_a_red_confirmation_and_restores_a_disabled_item()
    {
        var store = new DemoMediaStore();
        var dialogs = new StubDialogService { Answer = false };
        var vm = new MediaDetailViewModel(store, 2, canEdit: true) { Dialogs = dialogs };
        var deleted = new List<long>();
        vm.Deleted += deleted.Add;
        vm.CanDelete.Should().BeTrue();
        vm.DeleteItemCommand.CanExecute(null).Should().BeFalse("pas encore chargee");
        await vm.LoadAsync();
        vm.DeleteItemCommand.CanExecute(null).Should().BeTrue();
        vm.DeleteLabel.Should().Be("Supprimer…", "casse de phrase");
        vm.ShowRestore.Should().BeFalse("diffusable : rien a remettre");
        await vm.DeleteItemCommand.ExecuteAsync(null);
        dialogs.Confirmations.Single().Should().Match<ConfirmRequest>(c => c.Question == "Supprimer « The Weeknd — Blinding Lights » ?" && c.Verb == "Supprimer définitivement" && c.Severity == ConfirmSeverity.Destructive);
        (await store.DetailAsync(2)).Should().NotBeNull("refuse : rien n'est supprime");
        dialogs.Answer = true;
        await vm.DeleteItemCommand.ExecuteAsync(null);
        (await store.DetailAsync(2)).Should().BeNull();
        vm.IsDeleted.Should().BeTrue();
        vm.SaveCommand.CanExecute(null).Should().BeFalse("la fiche n'existe plus");
        deleted.Should().Equal(2L);
        vm.Status.Should().Contain("supprimé");

        // Une fiche hors diffusion (ancienne corbeille) : remise en diffusion d'un clic, sans passer par ENREGISTRER.
        (await store.DisableAsync(3)).Should().BeTrue();
        var old = new MediaDetailViewModel(store, 3, canEdit: true);
        var enabled = new List<(long, bool)>();
        old.EnabledChanged += (id, e) => enabled.Add((id, e));
        await old.LoadAsync();
        old.IsDisabled.Should().BeTrue();
        old.ShowRestore.Should().BeTrue();
        await old.RestoreItemCommand.ExecuteAsync(null);
        old.IsEnabled.Should().BeTrue();
        (await store.DetailAsync(3))!.IsEnabled.Should().BeTrue();
        enabled.Should().Equal((3L, true));

        // Face a un serveur de moins de 1.24 : « Mettre hors diffusion… », reversible.
        store.DeletesForGood = false;
        var legacy = new MediaDetailViewModel(store, 4, canEdit: true) { Dialogs = new StubDialogService() };
        await legacy.LoadAsync();
        legacy.DeleteLabel.Should().Be("Mettre hors diffusion…");
        await legacy.DeleteItemCommand.ExecuteAsync(null);
        (await store.DetailAsync(4))!.IsEnabled.Should().BeFalse("fiche gardee, hors diffusion");
        legacy.ShowDelete.Should().BeFalse("deja hors diffusion : ce serveur ne sait rien faire de plus");

        var readOnly = new MediaDetailViewModel(store, 1, canEdit: false);
        readOnly.CanDelete.Should().BeFalse();
    }
}
