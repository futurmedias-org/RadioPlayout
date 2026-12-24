using System.IO;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// Fenetre Piges (ViewModel) : journees et 24 cases construites depuis les DTO, etat EN COURS / ARRÊTÉ, selection multiple,
/// file de telechargement (fichier ou dossier, deux a la fois, progression ecrite, annulation, erreur, deja la), dossier memorise,
/// retention et qualite (validation, droit, estimation d'encombrement, enregistrement commun, refus), rafraichissement periodique et a
/// l'activation, magasin de demonstration.
/// </summary>
public class AircheckViewModelTests : IDisposable
{
    private static readonly DateOnly Today = new(2026, 9, 24);
    private static readonly DateTime NowUtc = new(2026, 9, 24, 12, 0, 0, DateTimeKind.Utc);
    private readonly string _dir = Path.Combine(Path.GetTempPath(), "radio-airchecks-vm-" + Guid.NewGuid().ToString("N"));

    public AircheckViewModelTests() => Directory.CreateDirectory(_dir);
    public void Dispose() { try { Directory.Delete(_dir, true); } catch (Exception) { } }

    // ------------------------------------------------------------------ magasin pilote

    private sealed class PendingDownload
    {
        public required DateOnly Date { get; init; }
        public required int Hour { get; init; }
        public required string Target { get; init; }
        public required IProgress<double>? Progress { get; init; }
        public TaskCompletionSource Tcs { get; } = new(TaskCreationOptions.RunContinuationsAsynchronously);
        public void Complete(int bytes = 1234) { Directory.CreateDirectory(Path.GetDirectoryName(Target)!); File.WriteAllBytes(Target, new byte[bytes]); Tcs.TrySetResult(); }
        public void Fail(string message) => Tcs.TrySetException(new InvalidOperationException(message));
    }

    private sealed class FakeStore : IAircheckStore
    {
        public List<AircheckDayDto> Days { get; } = new();
        public AircheckSettingsDto Settings { get; set; } = new(30, "/var/lib/radio-server/logger/RADIO1", 3_000_000_000, 400L << 30, 100);
        public List<PendingDownload> Downloads { get; } = new();
        public List<int> Saved { get; } = new();
        /// <summary>Qualite envoyee avec chaque enregistrement (null = non fournie).</summary>
        public List<int?> SavedBitrates { get; } = new();
        public int ListCalls { get; private set; }
        public int SettingsCalls { get; private set; }
        public Exception? ListError { get; set; }
        public Exception? SaveError { get; set; }

        public Task<IReadOnlyList<AircheckDayDto>> ListAsync(DateOnly from, DateOnly to, CancellationToken ct = default)
        {
            ListCalls++;
            if (ListError is not null) throw ListError;
            return Task.FromResult<IReadOnlyList<AircheckDayDto>>(Days.Where(d => d.LocalDate >= from && d.LocalDate <= to).ToList());
        }

        public Task DownloadAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default)
        {
            var p = new PendingDownload { Date = date, Hour = hour, Target = targetPath, Progress = progress };
            Downloads.Add(p);
            ct.Register(() => p.Tcs.TrySetCanceled(ct));
            return p.Tcs.Task;
        }

        public Task<AircheckSettingsDto> GetSettingsAsync(CancellationToken ct = default) { SettingsCalls++; return Task.FromResult(Settings); }

        public Task<AircheckSettingsDto> SaveSettingsAsync(int retentionDays, int? bitrateKbps = null, CancellationToken ct = default)
        {
            if (SaveError is not null) throw SaveError;
            Saved.Add(retentionDays);
            SavedBitrates.Add(bitrateKbps);
            Settings = Settings with { RetentionDays = retentionDays, BitrateKbps = bitrateKbps ?? Settings.BitrateKbps };
            return Task.FromResult(Settings);
        }
    }

    private static AircheckHourDto Hour(DateOnly day, int hour, long size = 28_800_000, bool recording = false, bool? complete = null)
        => new(hour, size, day.ToDateTime(new TimeOnly(hour, 0)).ToUniversalTime(), complete ?? (!recording && size >= 1024 * 1024), recording, AircheckConventions.FileName("RADIO1", day, hour));

    private static AircheckDayDto Day(DateOnly day, params AircheckHourDto[] hours) => new(day, hours);

    private static FakeStore SeededStore()
    {
        var store = new FakeStore();
        store.Days.Add(Day(Today.AddDays(-1), Enumerable.Range(0, 24).Select(h => Hour(Today.AddDays(-1), h)).ToArray()));
        store.Days.Add(Day(Today, Hour(Today, 7, 400_000), Hour(Today, 8), Hour(Today, 9, 2_000_000), Hour(Today, 10, 12_400_000, recording: true)));
        store.Days.Add(Day(Today.AddDays(-3), Hour(Today.AddDays(-3), 5), Hour(Today.AddDays(-3), 6)));
        return store;
    }

    private (AircheckViewModel Vm, FakeStore Store, StubDialogService Dialogs, ManualUiClock Clock, List<string> Opened) Create(bool canEdit = true, FakeStore? store = null, string? lastFolder = null)
    {
        store ??= SeededStore();
        var dialogs = new StubDialogService();
        var clock = new ManualUiClock();
        var opened = new List<string>();
        var prefs = new AircheckSettings { LastFolder = lastFolder, StoragePath = Path.Combine(_dir, "airchecks.json") };
        var vm = new AircheckViewModel(store, clock, dialogs, "RADIO1", canEdit, prefs, opened.Add, () => NowUtc);
        return (vm, store, dialogs, clock, opened);
    }

    private static async Task WaitAsync(Func<bool> condition, string because)
    {
        var sw = System.Diagnostics.Stopwatch.StartNew();
        while (!condition() && sw.Elapsed < TimeSpan.FromSeconds(5)) await Task.Delay(10);
        condition().Should().BeTrue(because);
    }

    // ------------------------------------------------------------------ journees et heures

    [Fact]
    public async Task Load_builds_days_newest_first_with_24_cells_flags_status_and_retention_line()
    {
        var (vm, _, _, _, _) = Create();
        await vm.LoadAsync();

        vm.ErrorText.Should().BeEmpty();
        vm.IsEmpty.Should().BeFalse();
        vm.Days.Select(d => d.Date).Should().Equal(Today, Today.AddDays(-1), Today.AddDays(-3));
        vm.SelectedDay!.Date.Should().Be(Today, "la journee la plus recente est affichee d'office");
        vm.SelectedDayTitle.Should().Be("Jeudi 24 septembre 2026");
        vm.Hours.Should().HaveCount(24);
        vm.Days[0].Label.Should().Be("jeu. 24/09/2026");
        vm.Days[0].CountText.Should().Be("aujourd'hui · 4 heures · 41,6 Mo");
        vm.Days[1].CountText.Should().StartWith("hier · 24 heures · ");
        vm.Days[2].CountText.Should().Be("2 heures · 54,9 Mo");

        var hours = vm.Hours!;
        hours[6].IsMissing.Should().BeTrue();
        hours[6].SizeText.Should().Be("—");
        hours[6].StateText.Should().Be("absente");
        hours[6].CanDownload.Should().BeFalse();
        hours[7].IsIncomplete.Should().BeTrue();
        hours[7].StateText.Should().Be("INCOMPLÈTE");
        hours[7].CanDownload.Should().BeTrue("une heure incomplete reste de l'antenne");
        hours[7].Hint.Should().Contain("incomplète");
        hours[8].StateText.Should().BeEmpty();
        hours[8].SizeText.Should().Be("27,5 Mo");
        hours[8].FileName.Should().Be("RADIO1_2026-09-24_08h.mp3");
        hours[8].Label.Should().Be("08h");
        hours[10].IsRecording.Should().BeTrue();
        hours[10].StateText.Should().Be("EN COURS");
        hours[10].CanDownload.Should().BeFalse("le fichier grossit encore");
        hours[10].Hint.Should().Contain("prochaine heure ronde");
        hours[10].AutomationName.Should().Contain("en cours");
        // Regle T10 : les heures futures de la journee sont « à venir », jamais « absente » (l'heure en cours d'enregistrement fait foi).
        hours.Skip(11).Should().OnlyContain(h => h.IsUpcoming && !h.IsMissing && h.StateText == "à venir" && !h.CanDownload && h.SizeText == "");
        hours[11].Hint.Should().Contain("à venir : pas encore enregistrée");
        hours[11].AutomationName.Should().EndWith("à venir");
        hours.Take(7).Should().OnlyContain(h => !h.IsUpcoming && h.IsMissing && h.StateText == "absente", "06h et avant, sans fichier : vraiment absentes");
        vm.Days[0].Summary.Should().Be("4 heures enregistrées · 41,6 Mo · 7 absentes · 13 à venir");
        vm.Days[1].Hours.Should().OnlyContain(h => !h.IsUpcoming, "une journee passee n'a rien a venir");

        vm.IsRecording.Should().BeTrue();
        vm.StatusText.Should().Be("EN COURS : 24/09 10h, 11,8 Mo");
        vm.Days[0].HasRecording.Should().BeTrue();
        vm.Days[1].HasRecording.Should().BeFalse();
        vm.RetentionLine.Should().Be("Rétention : 30 jours · 128 kb/s · 100 fichiers · 2,8 Go");
        vm.UsageLine.Should().Be("100 fichiers · 2,8 Go utilisés · 400,0 Go libres · /var/lib/radio-server/logger/RADIO1");
        vm.RetentionInput.Should().Be("30");
    }

    [Fact]
    public async Task Stopped_logger_empty_server_and_unreachable_server_are_written_not_thrown()
    {
        var store = new FakeStore();
        store.Days.Add(Day(Today.AddDays(-1), Hour(Today.AddDays(-1), 3)));
        var (vm, _, _, _, _) = Create(store: store);
        await vm.LoadAsync();
        vm.IsRecording.Should().BeFalse();
        vm.StatusText.Should().Be("ARRÊTÉ");

        store.Days.Clear();
        await vm.RefreshAsync();
        vm.Days.Should().BeEmpty();
        vm.IsEmpty.Should().BeTrue();
        vm.SelectedDay.Should().BeNull();
        vm.SelectedDayTitle.Should().Be("Aucune journée");
        vm.Hours.Should().BeNull();
        vm.DownloadDayCommand.CanExecute(null).Should().BeFalse();

        store.ListError = new System.Net.Http.HttpRequestException("connexion refusée");
        await vm.RefreshAsync();
        vm.ErrorText.Should().Be("Piges indisponibles : connexion refusée");
        store.ListError = null;
        await vm.RefreshAsync();
        vm.ErrorText.Should().BeEmpty("l'erreur disparait des que le serveur repond");
    }

    [Fact]
    public async Task Refresh_merges_in_place_keeps_selection_and_selected_day_and_drops_vanished_days()
    {
        var (vm, store, _, _, _) = Create();
        await vm.LoadAsync();
        var yesterday = vm.Days[1];
        vm.SelectedDay = yesterday;
        yesterday.Hours[5].IsSelected = true;
        vm.Days[0].Hours[8].IsSelected = true;
        vm.SelectedCount.Should().Be(2);

        // L'heure ronde passe : 10h se termine, 11h commence ; la journee d'il y a trois jours est purgee.
        store.Days.RemoveAll(d => d.LocalDate == Today || d.LocalDate == Today.AddDays(-3));
        store.Days.Add(Day(Today, Hour(Today, 7, 400_000), Hour(Today, 8), Hour(Today, 9), Hour(Today, 10, 28_700_000), Hour(Today, 11, 900_000, recording: true)));
        await vm.RefreshAsync();

        vm.Days.Select(d => d.Date).Should().Equal(Today, Today.AddDays(-1));
        vm.SelectedDay.Should().BeSameAs(yesterday, "la journee affichee ne saute pas au rafraichissement");
        yesterday.Hours[5].IsSelected.Should().BeTrue("la coche survit au rafraichissement");
        vm.Days[0].Hours[8].IsSelected.Should().BeTrue();
        vm.Days[0].Hours[10].IsRecording.Should().BeFalse();
        vm.Days[0].Hours[10].CanDownload.Should().BeTrue();
        vm.Days[0].Hours[11].IsRecording.Should().BeTrue();
        vm.StatusText.Should().Be("EN COURS : 24/09 11h, 879 Ko");
        vm.SelectedCount.Should().Be(2);

        // Une heure cochee qui disparait (purgee) sort de la selection.
        store.Days.RemoveAll(d => d.LocalDate == Today.AddDays(-1));
        await vm.RefreshAsync();
        vm.SelectedCount.Should().Be(1);
        vm.SelectedDay!.Date.Should().Be(Today, "la journee affichee a disparu : retour a la plus recente");
    }

    [Fact]
    public async Task Periodic_refresh_every_60_seconds_and_on_activation_with_a_throttle()
    {
        var (vm, store, _, clock, _) = Create();
        await vm.LoadAsync();
        store.ListCalls.Should().Be(1);
        clock.Advance(TimeSpan.FromSeconds(30));
        store.ListCalls.Should().Be(1);
        clock.Advance(TimeSpan.FromSeconds(30));
        await WaitAsync(() => store.ListCalls == 2, "60 s d'horloge UI declenchent une relecture");
        clock.Advance(TimeSpan.FromSeconds(59));
        store.ListCalls.Should().Be(2);

        vm.OnActivated();
        store.ListCalls.Should().Be(2, "la derniere lecture date de moins de 5 s (horloge figee) : pas de rafale a chaque retour sur la fenetre");
        var later = new AircheckViewModel(store, clock, new StubDialogService(), "RADIO1", true, new AircheckSettings { StoragePath = Path.Combine(_dir, "b.json") }, _ => { }, () => NowUtc.AddMinutes(10));
        await later.LoadAsync();
        int before = store.ListCalls;
        later.OnActivated();
        store.ListCalls.Should().Be(before, "vient de charger");
        later.Dispose();
        vm.Dispose();
        clock.Advance(TimeSpan.FromSeconds(120));
        await Task.Delay(50);
        store.ListCalls.Should().Be(before, "plus d'abonnement a l'horloge apres la fermeture");
    }

    // ------------------------------------------------------------------ selection

    [Fact]
    public async Task Selection_counts_only_downloadable_hours_across_days_and_labels_the_button()
    {
        var (vm, _, _, _, _) = Create();
        await vm.LoadAsync();
        vm.SelectedCount.Should().Be(0);
        vm.DownloadLabel.Should().Be("Télécharger");
        vm.DownloadSelectedCommand.CanExecute(null).Should().BeFalse();
        vm.ClearSelectionCommand.CanExecute(null).Should().BeFalse();
        vm.SelectAllCommand.CanExecute(null).Should().BeTrue();

        vm.SelectAllCommand.Execute(null);
        vm.SelectedCount.Should().Be(3, "07 (incomplete), 08 et 09 ; ni les heures absentes ni l'heure en cours");
        vm.Hours![10].IsSelected.Should().BeFalse();
        vm.DownloadLabel.Should().Be("Télécharger (3)");
        vm.SelectionText.Should().StartWith("3 heures cochées · ");
        vm.DownloadSelectedCommand.CanExecute(null).Should().BeTrue();

        vm.SelectedDay = vm.Days[1];
        vm.Hours![0].IsSelected = true;
        vm.SelectedCount.Should().Be(4, "la selection court sur plusieurs journees");
        vm.SelectedHours().Select(h => (h.Day.Date, h.Hour)).Should().Equal((Today.AddDays(-1), 0), (Today, 7), (Today, 8), (Today, 9));

        vm.ClearSelectionCommand.Execute(null);
        vm.SelectedCount.Should().Be(0);
        vm.Days.SelectMany(d => d.Hours).Should().OnlyContain(h => !h.IsSelected);
    }

    // ------------------------------------------------------------------ telechargements

    [Fact]
    public async Task Single_hour_asks_for_a_file_with_the_conventional_name_downloads_with_progress_and_remembers_the_folder()
    {
        var (vm, store, dialogs, _, _) = Create();
        await vm.LoadAsync();
        string target = Path.Combine(_dir, "sorties", "RADIO1_2026-09-24_08h.mp3");
        dialogs.FileToSave = target;
        vm.Hours![8].IsSelected = true;

        vm.DownloadSelectedCommand.Execute(null);
        dialogs.Asked.Should().ContainSingle().Which.Should().Be("save:RADIO1_2026-09-24_08h.mp3");
        vm.LastFolder.Should().Be(Path.Combine(_dir, "sorties"));
        AircheckSettings.Load(Path.Combine(_dir, "airchecks.json")).LastFolder.Should().Be(Path.Combine(_dir, "sorties"), "memorise sur le poste");
        vm.OpenFolderCommand.CanExecute(null).Should().BeTrue();
        vm.HasDownloads.Should().BeTrue();
        var item = vm.Downloads.Should().ContainSingle().Subject;
        item.State.Should().Be(AircheckDownloadState.Downloading);
        item.StateText.Should().Be("0 %");
        item.FileName.Should().Be("RADIO1_2026-09-24_08h.mp3");
        item.Label.Should().Be("24/09 08h");
        item.SizeText.Should().Be("27,5 Mo");
        item.CanCancel.Should().BeTrue();
        vm.DownloadsSummary.Should().Be("1 en cours");
        vm.HasActiveDownloads.Should().BeTrue();

        var pending = store.Downloads.Should().ContainSingle().Subject;
        pending.Date.Should().Be(Today);
        pending.Hour.Should().Be(8);
        pending.Target.Should().Be(target);
        pending.Progress!.Report(0.43);
        item.Progress.Should().Be(0.43);
        item.StateText.Should().Be("43 %");
        pending.Complete();
        await WaitAsync(() => item.IsFinished, "le telechargement aboutit");
        item.State.Should().Be(AircheckDownloadState.Done);
        item.StateText.Should().Be("TERMINÉ");
        item.Progress.Should().Be(1);
        vm.Hours[8].IsSelected.Should().BeFalse("une heure telechargee se decoche");
        vm.LastInfo.Should().Be($"RADIO1_2026-09-24_08h.mp3 enregistré dans {Path.Combine(_dir, "sorties")}");
        vm.DownloadsSummary.Should().Be("1 terminé");
        vm.HasActiveDownloads.Should().BeFalse();
        vm.ConfirmClose().Should().BeTrue("rien en cours : pas de question");
        dialogs.Asked.Should().HaveCount(1);
    }

    [Fact]
    public async Task Cancelled_file_dialog_does_nothing_and_says_so()
    {
        var (vm, store, dialogs, _, _) = Create();
        await vm.LoadAsync();
        dialogs.FileToSave = null;
        vm.Hours![8].IsSelected = true;
        vm.DownloadSelectedCommand.Execute(null);
        vm.Downloads.Should().BeEmpty();
        store.Downloads.Should().BeEmpty();
        vm.LastInfo.Should().Be("Téléchargement annulé");
        vm.Hours[8].IsSelected.Should().BeTrue("la coche reste : l'operateur peut recommencer");
    }

    [Fact]
    public async Task Several_hours_go_to_a_folder_two_at_a_time_in_order_with_cancel_error_and_already_there()
    {
        var (vm, store, dialogs, _, _) = Create(lastFolder: Path.Combine(_dir, "ancien"));
        await vm.LoadAsync();
        string folder = Path.Combine(_dir, "piges");
        Directory.CreateDirectory(folder);
        // 09h existe deja sur le poste avec la bonne taille : rien a refaire.
        File.WriteAllBytes(Path.Combine(folder, "RADIO1_2026-09-24_09h.mp3"), new byte[2_000_000]);
        var nine = vm.Hours![9];
        dialogs.FolderToPick = folder;
        vm.SelectAllCommand.Execute(null);
        vm.SelectedDay = vm.Days[1];
        vm.Hours![2].IsSelected = true;

        vm.DownloadSelectedCommand.Execute(null);
        dialogs.Asked.Should().ContainSingle().Which.Should().Be("folder:" + Path.Combine(_dir, "ancien"), "le selecteur s'ouvre sur le dernier dossier");
        vm.LastFolder.Should().Be(folder);
        vm.LastInfo.Should().Be($"4 piges en file vers {folder}");
        vm.Downloads.Should().HaveCount(4);
        vm.Downloads.Select(d => d.FileName).Should().Equal("RADIO1_2026-09-23_02h.mp3", "RADIO1_2026-09-24_07h.mp3", "RADIO1_2026-09-24_08h.mp3", "RADIO1_2026-09-24_09h.mp3");
        vm.Downloads.Should().OnlyContain(d => d.TargetPath.StartsWith(folder));
        await WaitAsync(() => store.Downloads.Count == 2, "les deux premiers transferts demarrent (file asynchrone)");
        vm.Downloads.Count(d => d.IsActive).Should().Be(2, "deux transferts a la fois");
        vm.Downloads[2].State.Should().Be(AircheckDownloadState.Pending);
        vm.Downloads[2].StateText.Should().Be("EN ATTENTE");
        store.Downloads.Should().HaveCount(2);
        vm.DownloadsSummary.Should().Be("2 en cours · 2 en attente");
        vm.CancelAllDownloadsCommand.CanExecute(null).Should().BeTrue();
        vm.ClearFinishedDownloadsCommand.CanExecute(null).Should().BeFalse();

        // Annuler une ligne en attente : elle sort de la course sans toucher au magasin.
        vm.CancelDownloadCommand.Execute(vm.Downloads[2]);
        vm.Downloads[2].State.Should().Be(AircheckDownloadState.Cancelled);
        vm.Downloads[2].StateText.Should().Be("ANNULÉ");
        store.Downloads.Should().HaveCount(2, "l'annulation d'une ligne en attente ne demarre rien d'autre tant que deux lignes sont actives");

        // Le premier echoue : la ligne l'ecrit, la suivante part (09h : deja la, sans passer par le magasin).
        store.Downloads[0].Fail("serveur injoignable");
        await WaitAsync(() => vm.Downloads[0].IsFinished, "l'erreur est rapportee");
        vm.Downloads[0].State.Should().Be(AircheckDownloadState.Error);
        vm.Downloads[0].StateText.Should().Be("ERREUR");
        vm.Downloads[0].Message.Should().Be("serveur injoignable");
        await WaitAsync(() => vm.Downloads[3].IsFinished, "09h se traite des qu'une place se libere");
        vm.Downloads[3].State.Should().Be(AircheckDownloadState.AlreadyThere);
        vm.Downloads[3].StateText.Should().Be("DÉJÀ LÀ");
        vm.Downloads[3].Message.Should().Contain("même taille");
        store.Downloads.Should().HaveCount(2, "un fichier deja complet sur le poste n'est pas retelecharge");
        nine.IsSelected.Should().BeFalse();

        // Annulation d'un transfert en cours : le jeton est annule, le fichier partiel reste pour une reprise.
        vm.CancelDownloadCommand.Execute(vm.Downloads[1]);
        await WaitAsync(() => vm.Downloads[1].IsFinished, "l'annulation aboutit");
        vm.Downloads[1].State.Should().Be(AircheckDownloadState.Cancelled);
        vm.Downloads[1].Message.Should().Contain("reprend");
        await WaitAsync(() => vm.Downloads.All(d => !d.IsActive), "l'annulation d'un transfert en cours se termine de facon asynchrone");
        vm.DownloadsSummary.Should().Be("1 déjà là · 1 erreur · 2 annulés");
        vm.HasActiveDownloads.Should().BeFalse();

        vm.ClearFinishedDownloadsCommand.CanExecute(null).Should().BeTrue();
        vm.ClearFinishedDownloadsCommand.Execute(null);
        vm.Downloads.Should().BeEmpty();
        vm.HasDownloads.Should().BeFalse();
    }

    [Fact]
    public async Task Download_day_takes_every_available_hour_of_the_shown_day_and_closing_asks_while_transfers_run()
    {
        var (vm, store, dialogs, _, opened) = Create();
        await vm.LoadAsync();
        vm.DownloadDayCommand.CanExecute(null).Should().BeTrue();
        string folder = Path.Combine(_dir, "journee");
        dialogs.FolderToPick = folder;
        vm.DownloadDayCommand.Execute(null);
        vm.Downloads.Select(d => d.Hour).Should().Equal(7, 8, 9);
        vm.Downloads.Should().OnlyContain(d => d.Date == Today);
        vm.LastInfo.Should().Be($"3 piges en file vers {folder}");

        // Relancer la journee ne double pas les lignes encore en course.
        vm.DownloadDayCommand.Execute(null);
        vm.Downloads.Should().HaveCount(3);

        dialogs.Answer = false;
        vm.ConfirmClose().Should().BeFalse("l'operateur refuse de fermer pendant les transferts");
        dialogs.Confirmations.Should().ContainSingle().Which.Should().Match<ConfirmRequest>(c => c.Question == "Fermer les piges et annuler les téléchargements ?"
            && c.Verb == "Fermer et annuler" && c.Severity == ConfirmSeverity.Normal && c.SafeChoice == "Continuer les téléchargements", "regle T7 : rien n'est perdu, le choix sur est de continuer");
        vm.Downloads.Should().OnlyContain(d => !d.IsFinished);
        dialogs.Answer = true;
        vm.ConfirmClose().Should().BeTrue();
        await WaitAsync(() => vm.Downloads.All(d => d.IsFinished), "tout est annule a la fermeture");
        vm.Downloads.Should().OnlyContain(d => d.State == AircheckDownloadState.Cancelled);
        store.Downloads.Should().HaveCount(2);

        vm.OpenFolderCommand.Execute(null);
        opened.Should().ContainSingle().Which.Should().Be(folder);
    }

    // ------------------------------------------------------------------ retention

    [Fact]
    public async Task Retention_is_validated_saved_by_programmers_and_refusals_are_written_next_to_the_field()
    {
        var (vm, store, _, _, _) = Create();
        await vm.LoadAsync();
        vm.CanEditRetention.Should().BeTrue();
        vm.RetentionHint.Should().Contain("De 1 à 365 jours");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse("valeur inchangee");

        vm.RetentionInput = "0";
        vm.RetentionError.Should().Be("Entre 1 et 365 jours");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse();
        vm.RetentionInput = "366";
        vm.RetentionError.Should().NotBeEmpty();
        vm.RetentionInput = "abc";
        vm.RetentionError.Should().NotBeEmpty();
        vm.RetentionInput = "";
        vm.RetentionError.Should().BeEmpty("champ vide : rien a reprocher, juste rien a enregistrer");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse();

        vm.RetentionInput = " 45 ";
        vm.RetentionError.Should().BeEmpty();
        vm.RetentionValue.Should().Be(45);
        vm.SaveRetentionCommand.CanExecute(null).Should().BeTrue();
        await vm.SaveRetentionCommand.ExecuteAsync(null);
        store.Saved.Should().Equal(45);
        store.SavedBitrates.Should().Equal(new int?[] { 128 }, "un seul envoi porte les deux reglages, la qualite telle qu'affichee");
        vm.Settings!.RetentionDays.Should().Be(45);
        vm.RetentionInput.Should().Be("45");
        vm.RetentionLine.Should().StartWith("Rétention : 45 jours");
        vm.LastInfo.Should().Be("Rétention enregistrée : 45 jours — appliquée sur le serveur à la prochaine heure ronde");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse("de nouveau egale a la valeur du serveur");

        store.SaveError = new InvalidOperationException("accès refusé : rôle Programmer requis");
        vm.RetentionInput = "60";
        await vm.SaveRetentionCommand.ExecuteAsync(null);
        vm.RetentionError.Should().Be("accès refusé : rôle Programmer requis");
        vm.Settings.RetentionDays.Should().Be(45, "le refus ne change rien");
        vm.IsSavingRetention.Should().BeFalse();
    }

    [Fact]
    public async Task Hosts_see_the_retention_and_the_quality_read_only_with_the_reason()
    {
        var (vm, store, _, _, _) = Create(canEdit: false);
        await vm.LoadAsync();
        vm.CanEditRetention.Should().BeFalse();
        vm.RetentionHint.Should().Be("Lecture seule : changer la rétention et la qualité demande le droit « Régler les piges ».");
        vm.QualityHint.Should().Be(vm.RetentionHint);
        vm.SaveHint.Should().Be(vm.RetentionHint);
        vm.RetentionInput = "12";
        vm.RetentionError.Should().BeEmpty();
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse("pas le droit, quelle que soit la valeur");
        vm.SelectedBitrate = vm.BitrateChoices.Single(c => c.Kbps == 320);
        vm.BitrateEstimate.Should().Be("320 kb/s ≈ 144 Mo par heure · 41 Go pour 12 jours", "l'estimation reste lisible pour tout le monde");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse();
        store.Saved.Should().BeEmpty();
    }

    // ------------------------------------------------------------------ qualite

    [Fact]
    public async Task Quality_choices_carry_labels_and_the_estimate_follows_the_choice_and_the_retention()
    {
        var (vm, _, _, _, _) = Create();
        vm.BitrateChoices.Select(c => c.Kbps).Should().Equal(64, 96, 128, 160, 192, 256, 320);
        vm.BitrateChoices.Select(c => c.Label).Should().Equal("64 kb/s (voix)", "96 kb/s", "128 kb/s (recommandé)", "160 kb/s", "192 kb/s (haute qualité)", "256 kb/s", "320 kb/s (maximum)");
        vm.BitrateChoices.Select(c => c.HourText).Should().Equal("≈ 29 Mo par heure", "≈ 43 Mo par heure", "≈ 58 Mo par heure", "≈ 72 Mo par heure", "≈ 86 Mo par heure", "≈ 115 Mo par heure", "≈ 144 Mo par heure");
        vm.SelectedBitrate.Should().BeNull("rien tant que le serveur n'a pas repondu");
        vm.BitrateEstimate.Should().BeEmpty();

        await vm.LoadAsync();
        vm.SelectedBitrate!.Kbps.Should().Be(128, "la qualite du serveur");
        vm.BitrateValue.Should().Be(128);
        vm.BitrateEstimate.Should().Be("128 kb/s ≈ 58 Mo par heure · 41 Go pour 30 jours");
        vm.QualityHint.Should().Be("Qualité appliquée à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité.");

        vm.SelectedBitrate = vm.BitrateChoices[4];
        vm.BitrateEstimate.Should().Be("192 kb/s ≈ 86 Mo par heure · 62 Go pour 30 jours");
        vm.RetentionInput = "45";
        vm.BitrateEstimate.Should().Be("192 kb/s ≈ 86 Mo par heure · 93 Go pour 45 jours", "l'estimation suit la retention saisie");
        vm.RetentionInput = "abc";
        vm.BitrateEstimate.Should().Be("192 kb/s ≈ 86 Mo par heure · 62 Go pour 30 jours", "saisie invalide : retour a la retention du serveur");
        vm.RetentionInput = "1";
        vm.SelectedBitrate = vm.BitrateChoices[0];
        vm.BitrateEstimate.Should().Be("64 kb/s ≈ 29 Mo par heure · 1 Go pour 1 jour");
        vm.SelectedBitrate = vm.BitrateChoices[6];
        vm.RetentionInput = "30";
        vm.BitrateEstimate.Should().Be("320 kb/s ≈ 144 Mo par heure · 104 Go pour 30 jours");
        AircheckViewModel.EstimateText(96, 30).Should().Be("96 kb/s ≈ 43 Mo par heure · 31 Go pour 30 jours");
        AircheckViewModel.EstimateText(256, 30).Should().Be("256 kb/s ≈ 115 Mo par heure · 83 Go pour 30 jours");
        AircheckViewModel.EstimateText(160, 30).Should().Be("160 kb/s ≈ 72 Mo par heure · 52 Go pour 30 jours");
    }

    [Fact]
    public async Task Quality_alone_makes_the_settings_dirty_and_is_saved_with_the_retention_in_one_call()
    {
        var (vm, store, _, _, _) = Create();
        await vm.LoadAsync();
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse("rien ne differe du serveur");

        vm.SelectedBitrate = vm.BitrateChoices.Single(c => c.Kbps == 192);
        vm.SaveRetentionCommand.CanExecute(null).Should().BeTrue("la qualite seule suffit");
        vm.SelectedBitrate = vm.BitrateChoices.Single(c => c.Kbps == 128);
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse("revenue a la valeur du serveur");
        vm.SelectedBitrate = vm.BitrateChoices.Single(c => c.Kbps == 192);

        await vm.SaveRetentionCommand.ExecuteAsync(null);
        store.Saved.Should().Equal(new[] { 30 }, "la retention inchangee part avec, dans le meme envoi");
        store.SavedBitrates.Should().Equal(new int?[] { 192 });
        vm.Settings!.BitrateKbps.Should().Be(192);
        vm.SelectedBitrate!.Kbps.Should().Be(192);
        vm.RetentionLine.Should().Be("Rétention : 30 jours · 192 kb/s · 100 fichiers · 2,8 Go");
        vm.LastInfo.Should().Be("Qualité enregistrée : 192 kb/s — appliquée sur le serveur à partir de la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse("de nouveau egale aux valeurs du serveur");

        // Les deux a la fois.
        vm.RetentionInput = "45";
        vm.SelectedBitrate = vm.BitrateChoices.Single(c => c.Kbps == 320);
        await vm.SaveRetentionCommand.ExecuteAsync(null);
        store.Saved.Should().Equal(30, 45);
        store.SavedBitrates.Should().Equal(new int?[] { 192, 320 });
        vm.LastInfo.Should().Be("Rétention 45 jours et qualité 320 kb/s enregistrées — appliquées sur le serveur à la prochaine heure ronde ; les piges déjà enregistrées gardent leur qualité");
        vm.BitrateEstimate.Should().Be("320 kb/s ≈ 144 Mo par heure · 156 Go pour 45 jours");

        // Retention invalide : la qualite ne part pas seule (l'envoi porte toujours les deux).
        vm.RetentionInput = "0";
        vm.SelectedBitrate = vm.BitrateChoices.Single(c => c.Kbps == 64);
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse();
        vm.RetentionInput = "45";
        vm.SaveRetentionCommand.CanExecute(null).Should().BeTrue();

        // Refus du serveur (debit hors liste, role) : ecrit a cote du champ, rien ne change, le choix reste pour corriger ou reessayer.
        store.SaveError = new InvalidOperationException("qualité invalide : 64, 96, 128, 160, 192, 256, 320 kb/s");
        await vm.SaveRetentionCommand.ExecuteAsync(null);
        vm.RetentionError.Should().Be("qualité invalide : 64, 96, 128, 160, 192, 256, 320 kb/s");
        vm.Settings.BitrateKbps.Should().Be(320);
        vm.SelectedBitrate!.Kbps.Should().Be(64);
        vm.IsSavingRetention.Should().BeFalse();
        store.SaveError = null;
        // Le rafraichissement periodique ne touche pas au choix en cours tant que le serveur n'a pas change (comme la saisie de la retention).
        await vm.RefreshAsync();
        vm.SelectedBitrate!.Kbps.Should().Be(64);
        vm.RetentionInput.Should().Be("45");
        // Un changement fait ailleurs (autre poste) remet la liste et le champ sur les valeurs du serveur.
        store.Settings = store.Settings with { RetentionDays = 60, BitrateKbps = 96 };
        await vm.RefreshAsync();
        vm.SelectedBitrate!.Kbps.Should().Be(96);
        vm.RetentionInput.Should().Be("60");
        vm.RetentionError.Should().BeEmpty();
        vm.RetentionLine.Should().Be("Rétention : 60 jours · 96 kb/s · 100 fichiers · 2,8 Go");
        vm.SaveRetentionCommand.CanExecute(null).Should().BeFalse();
    }

    // ------------------------------------------------------------------ magasin de demonstration

    [Fact]
    public async Task Demo_store_offers_plausible_days_refuses_the_current_hour_and_writes_a_small_silent_mp3()
    {
        var now = new DateTime(2026, 9, 24, 10, 30, 0);
        var store = new DemoAircheckStore(() => now) { StepDelay = TimeSpan.Zero };
        var today = DateOnly.FromDateTime(now);
        var days = await store.ListAsync(today.AddDays(-30), today);
        days.Should().HaveCount(6);
        days[0].LocalDate.Should().Be(today);
        days[0].Hours.Select(h => h.Hour).Should().Equal(Enumerable.Range(0, 11));
        days[0].Hours.Last().IsRecording.Should().BeTrue();
        days[0].Hours.Last().SizeBytes.Should().BeLessThan(DemoAircheckStore.HourBytes);
        days[1].Hours.Should().HaveCount(24).And.OnlyContain(h => h.IsComplete && h.SizeBytes > 57_000_000, "une heure a 128 kb/s pese 57,6 Mo");
        days[2].Hours.Single(h => h.Hour == 14).IsComplete.Should().BeFalse("une heure incomplete pour montrer l'etat");
        days[3].Hours.Select(h => h.Hour).Should().NotContain(new[] { 3, 4 }, "un trou : serveur relance");
        days[0].Hours[0].FileName.Should().Be("DEMO_2026-09-24_00h.mp3", "produit generique : la demonstration n'a pas de station reelle");

        string target = Path.Combine(_dir, "demo.mp3");
        var progress = new List<double>();
        await store.DownloadAsync(today.AddDays(-1), 12, target, new Progress<double>(progress.Add));
        await Task.Delay(50);
        var bytes = await File.ReadAllBytesAsync(target);
        bytes.Length.Should().BeGreaterThan(8000).And.BeLessThan(200_000, "un petit fichier");
        bytes[0].Should().Be(0xFF);
        bytes[1].Should().Be(0xFB, "trame MPEG-1 Layer III");
        progress.Should().Contain(1d);
        File.Exists(target + ".part").Should().BeFalse();

        var actCurrent = () => store.DownloadAsync(today, 10, Path.Combine(_dir, "x.mp3"));
        (await actCurrent.Should().ThrowAsync<InvalidOperationException>()).WithMessage("*en cours*");
        var actMissing = () => store.DownloadAsync(today.AddDays(-3), 3, Path.Combine(_dir, "y.mp3"));
        await actMissing.Should().ThrowAsync<FileNotFoundException>();

        var settings = await store.GetSettingsAsync();
        settings.RetentionDays.Should().Be(30);
        settings.BitrateKbps.Should().Be(128);
        settings.FilesKept.Should().Be(days.Sum(d => d.Hours.Count));
        settings.UsedBytes.Should().Be(days.Sum(d => d.TotalBytes));
        (await store.SaveSettingsAsync(3)).RetentionDays.Should().Be(3);
        (await store.ListAsync(today.AddDays(-30), today)).Should().HaveCount(3, "la demonstration purge comme le serveur");
        var actBad = () => store.SaveSettingsAsync(400);
        await actBad.Should().ThrowAsync<ArgumentOutOfRangeException>();
        var saved = await store.SaveSettingsAsync(3, 192);
        saved.BitrateKbps.Should().Be(192);
        saved.RetentionDays.Should().Be(3);
        store.BitrateKbps.Should().Be(192);
        (await store.SaveSettingsAsync(3)).BitrateKbps.Should().Be(192, "qualite non fournie = inchangee");
        var actBadBitrate = () => store.SaveSettingsAsync(3, 100);
        await actBadBitrate.Should().ThrowAsync<ArgumentOutOfRangeException>();
        store.BitrateKbps.Should().Be(192, "un refus ne change rien");
    }

    [Fact]
    public void Settings_file_round_trips_the_last_folder_and_survives_corruption()
    {
        string path = Path.Combine(_dir, "prefs.json");
        var s = new AircheckSettings { LastFolder = @"D:\Piges", StoragePath = path };
        s.Save();
        AircheckSettings.Load(path).LastFolder.Should().Be(@"D:\Piges");
        File.WriteAllText(path, "{ pas du json");
        AircheckSettings.Load(path).LastFolder.Should().BeNull();
        AircheckSettings.Load(Path.Combine(_dir, "absent.json")).LastFolder.Should().BeNull();
    }
}
