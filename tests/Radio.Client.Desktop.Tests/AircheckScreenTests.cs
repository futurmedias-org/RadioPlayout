using System.Net;
using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Core;
using Radio.Client.Core.Api;
using Radio.Client.Desktop.Controls;
using Radio.Client.Desktop.Views.Airchecks;
using Radio.Client.Presentation.Airchecks;
using Radio.Client.Presentation.Shortcuts;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Ecran Piges (lot 4) : journees et heures aux etats ecrits, ecoute au casque (position, avance, recul au clavier), extrait exporte par le
/// selecteur du systeme, telechargements, etats vide / erreur / hors serveur, captures 1600 × 900 et 1280 × 720.
/// </summary>
public sealed class AircheckScreenTests
{
    internal static AircheckScreenViewModel Open(DemoPost post)
    {
        post.Shell.Navigate("piges");
        var piges = post.Shell.Airchecks;
        post.Wait(piges.EnsureLoadedAsync());
        ProgrammingTests.Settle(post, 3);
        return piges;
    }

    private static void Press(DemoPost post, Avalonia.Input.Key key, RawInputModifiers mods = RawInputModifiers.None)
    {
        post.Window.KeyPress(key, mods, PhysicalKey.None, null);
        post.Tick(2);
    }

    /// <summary>Une heure complete d'hier (ecoutable, telechargeable).</summary>
    private static Radio.Client.Presentation.ViewModels.AircheckHourViewModel Yesterday(AircheckScreenViewModel piges, int hour)
        => piges.Airchecks.Days[1].Hours[hour];

    [AvaloniaFact]
    public async Task Days_and_hours_are_listed_with_their_states_written_at_both_sizes()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var piges = Open(post);
            post.Shell.CurrentScreen.Should().BeSameAs(piges);
            post.Window.GetVisualDescendants().OfType<AircheckScreenView>().Should().ContainSingle();
            piges.ShowContent.Should().BeTrue();
            piges.ShowEmpty.Should().BeFalse();
            piges.ShowOffline.Should().BeFalse();
            piges.Airchecks.Days.Should().HaveCount(6);
            piges.Airchecks.Hours.Should().HaveCount(24);
            piges.Airchecks.Hours!.Should().Contain(x => x.StateText == "EN COURS", "l'heure en cours s'ecrit, jamais la couleur seule");
            piges.Airchecks.Days[0].Hours[0].FileName.Should().StartWith("DEMO_", "produit generique : aucune station reelle");
            piges.StationLine.Should().StartWith("Radio Démo");
            piges.Airchecks.RetentionLine.Should().StartWith("Rétention : 30 jours");
            piges.CanOpenServerAdmin.Should().BeFalse("la retention est un reglage du serveur : en demonstration, rien a ouvrir");
            piges.ServerAdminHint.Should().Contain("administration du serveur");
            var cells = post.Window.GetVisualDescendants().OfType<Button>().Where(b => b.Classes.Contains("hourcell")).ToList();
            cells.Should().HaveCount(24);
            foreach (var cell in cells)
            {
                var texts = cell.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible && t.Text is { Length: > 0 }).ToList();
                texts.Should().OnlyContain(t => !t.TextLayout.TextLines.Any(l => l.HasCollapsed), $"une case d'heure se lit en entier ({w}×{h})");
                // « EN COURS » et « à venir » sortaient par le bas de la case (deux lignes sous l'heure, ou une taille vide qui gardait sa hauteur).
                double inner = cell.Bounds.Height - cell.Padding.Bottom - cell.BorderThickness.Bottom;
                foreach (var t in texts)
                {
                    var top = Avalonia.VisualExtensions.TranslatePoint(t, new Avalonia.Point(0, 0), cell)!.Value.Y;
                    (top + t.Bounds.Height).Should().BeLessThanOrEqualTo(inner + 0.5, $"« {t.Text} » tient dans la case {cell.Tag} h, sans être coupé en bas ({w}×{h})");
                }
            }
            post.Find<Button>("DownloadButton")!.IsEffectivelyVisible.Should().BeTrue();
            new FileInfo(post.Shot4($"piges-{w}x{h}")).Length.Should().BeGreaterThan(30_000);
        }
    }

    [AvaloniaFact]
    public async Task Listening_moves_with_the_arrow_keys_and_an_excerpt_is_exported_through_the_system_picker()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var piges = Open(post);
            var hour = Yesterday(piges, 10);
            piges.Airchecks.SelectedDay = hour.Day;
            post.Wait(piges.ListenAsync(hour), 600);
            piges.ListenHour.Should().BeSameAs(hour);
            hour.IsListening.Should().BeTrue("la case ecoutee l'ecrit");
            piges.ListenFile.Should().NotBeNull();
            piges.ListenFile!.IsSimulated.Should().BeTrue("demonstration : heure synthetisee sur ce poste");
            piges.ListenFile.Path.Should().StartWith(post.DataDir, "rien n'est ecrit hors du dossier du poste (isole dans les tests)");
            piges.DurationMs.Should().Be(3_600_000);
            piges.IsPlaying.Should().BeTrue("un clic sur une heure l'ecoute depuis son debut");
            piges.ListenTitle.Should().Contain("10h → 11h");

            // Espace : pause ; les fleches suivent le catalogue (← → 30 s, Maj ×10, Ctrl ÷10), Origine = debut de l'heure.
            Press(post, Avalonia.Input.Key.Space);
            piges.IsPlaying.Should().BeFalse();
            piges.SeekTo(10 * 60_000);
            Press(post, Avalonia.Input.Key.Right);
            piges.PositionMs.Should().Be(10 * 60_000 + 30_000);
            Press(post, Avalonia.Input.Key.Right, RawInputModifiers.Shift);
            piges.PositionMs.Should().Be(15 * 60_000 + 30_000);
            Press(post, Avalonia.Input.Key.Left, RawInputModifiers.Control);
            piges.PositionMs.Should().Be(15 * 60_000 + 27_000);
            Press(post, Avalonia.Input.Key.Left);
            piges.PositionMs.Should().Be(14 * 60_000 + 57_000);
            piges.ClockText.Should().Be("10:14:57", "l'heure d'antenne a la position d'ecoute");
            Press(post, Avalonia.Input.Key.Home);
            piges.PositionMs.Should().Be(0);

            // Extrait : I et O a la position d'ecoute, puis export (nom propose, format de la pige).
            piges.SeekTo(12 * 60_000 + 30_000);
            Press(post, Avalonia.Input.Key.I);
            piges.SeekTo(15 * 60_000);
            Press(post, Avalonia.Input.Key.O);
            piges.ExcerptText.Should().Be("Extrait : 12:30 → 15:00 · 2:30 (10:12:30 → 10:15:00)");
            post.Find<PigeTimeline>("Timeline")!.RangeEndMs.Should().Be(15 * 60_000, "la frise montre l'extrait");
            string target = Path.Combine(post.DataDir, "exports", $"extrait-{w}.wav");
            post.Files.FileToSave = target;
            Press(post, Avalonia.Input.Key.E, RawInputModifiers.Control | RawInputModifiers.Shift);
            for (int i = 0; i < 100 && !File.Exists(target); i++) post.Wait(Task.Delay(20));
            ProgrammingTests.Settle(post, 2);
            post.Files.SuggestedName.Should().Be($"DEMO_{hour.Day.Date:yyyy-MM-dd}_10h_12m30-15m00.wav");
            File.Exists(target).Should().BeTrue();
            AircheckMedia.DurationMs(target).Should().BeInRange(149_900, 150_100, "l'extrait dure 2:30");
            piges.PlayerStatus.Should().StartWith("Extrait enregistré : extrait-");
            piges.Airchecks.LastFolder.Should().Be(Path.GetDirectoryName(target));
            Press(post, Avalonia.Input.Key.Space);
            piges.IsPlaying.Should().BeTrue("Espace reprend l'ecoute");
            post.Shot4($"piges-ecoute-extrait-{w}x{h}");

            // Quitter l'ecran arrete l'ecoute (la position reste).
            post.Shell.Navigate("antenne");
            piges.IsPlaying.Should().BeFalse("l'ecoute ne continue pas derriere un autre ecran");
        }
    }

    [AvaloniaFact]
    public async Task Hour_and_day_keys_step_through_the_recordings()
    {
        await using var post = new DemoPost(1600, 900);
        var piges = Open(post);
        var first = Yesterday(piges, 5);
        piges.Airchecks.SelectedDay = first.Day;
        post.Wait(piges.ListenAsync(first), 600);
        Press(post, Avalonia.Input.Key.Down, RawInputModifiers.Alt);
        post.Wait(Task.Delay(20));
        ProgrammingTests.Settle(post, 2);
        piges.ListenHour.Should().BeSameAs(Yesterday(piges, 6), "Alt+↓ : heure suivante");
        first.IsListening.Should().BeFalse();
        var today = piges.Airchecks.Days[0];
        Press(post, Avalonia.Input.Key.Right, RawInputModifiers.Alt);
        piges.Airchecks.SelectedDay.Should().BeSameAs(today, "Alt+→ : jour suivant (plus recent)");
        Press(post, Avalonia.Input.Key.Left, RawInputModifiers.Alt);
        piges.Airchecks.SelectedDay.Should().BeSameAs(piges.Airchecks.Days[1]);
        // L'heure en cours ne s'ecoute pas encore : la raison s'ecrit.
        var recording = today.Hours.Single(x => x.IsRecording);
        post.Wait(piges.ListenAsync(recording));
        piges.PlayerStatus.Should().Contain("encore à l'antenne");
        // F1 : volet des touches, tire du catalogue.
        Press(post, Avalonia.Input.Key.F1);
        piges.ShowKeys.Should().BeTrue();
        piges.Keys.Should().BeEquivalentTo(ShortcutCatalog.UsesIn(ShortcutScope.AircheckScreen));
        post.Shot4("piges-touches-1600x900");
        Press(post, Avalonia.Input.Key.Escape);
        piges.ShowKeys.Should().BeFalse();
        Press(post, Avalonia.Input.Key.Escape);
        post.Shell.CurrentScreen!.Key.Should().Be("antenne", "Échap revient a l'antenne");
    }

    [AvaloniaFact]
    public async Task Checked_hours_download_through_the_folder_picker_and_the_folder_opens()
    {
        await using var post = new DemoPost(1600, 900);
        var piges = Open(post);
        var day = piges.Airchecks.Days[1];
        piges.Airchecks.SelectedDay = day;
        day.Hours[8].IsSelected = true;
        day.Hours[9].IsSelected = true;
        piges.Airchecks.SelectionText.Should().StartWith("2 heures cochées");
        string folder = Path.Combine(post.DataDir, "telechargements");
        Directory.CreateDirectory(folder);
        post.Files.FolderToPick = folder;
        Press(post, Avalonia.Input.Key.S, RawInputModifiers.Control | RawInputModifiers.Shift);
        for (int i = 0; i < 300 && piges.Airchecks.Downloads.Any(d => !d.IsFinished); i++) post.Wait(Task.Delay(20));
        ProgrammingTests.Settle(post, 2);
        piges.Airchecks.Downloads.Should().HaveCount(2).And.OnlyContain(d => d.StateText == "TERMINÉ");
        File.Exists(Path.Combine(folder, day.Hours[8].FileName)).Should().BeTrue();
        File.Exists(Path.Combine(folder, day.Hours[9].FileName)).Should().BeTrue();
        piges.Airchecks.DownloadsSummary.Should().Be("2 terminés");
        post.Shot4("piges-telechargements-1600x900");
        Press(post, Avalonia.Input.Key.O, RawInputModifiers.Control);
        post.Folders.Opened.Should().Contain(folder, "Ctrl+O ouvre le dossier des telechargements (lanceur du systeme, rien de propre a Windows)");
    }

    // ================================================================== etats

    private sealed class StubStore : IAircheckStore
    {
        public Func<Task<IReadOnlyList<AircheckDayDto>>> List { get; init; } = () => Task.FromResult<IReadOnlyList<AircheckDayDto>>(Array.Empty<AircheckDayDto>());
        public Task<IReadOnlyList<AircheckDayDto>> ListAsync(DateOnly from, DateOnly to, CancellationToken ct = default) => List();
        public Task DownloadAsync(DateOnly date, int hour, string targetPath, IProgress<double>? progress = null, CancellationToken ct = default) => throw new InvalidOperationException("non");
        public Task<AircheckSettingsDto> GetSettingsAsync(CancellationToken ct = default) => Task.FromResult(new AircheckSettingsDto(30, "/var/lib/radio-server/logger/DEMO", 0, 1L << 40, 0, 128));
        public Task<AircheckSettingsDto> SaveSettingsAsync(int retentionDays, int? bitrateKbps = null, CancellationToken ct = default) => GetSettingsAsync(ct);
    }

    private static AircheckScreenViewModel Show(DemoPost post, IAircheckStore store)
    {
        var vm = new AircheckScreenViewModel(post.Session, post.Clock, post.DialogService, new DemoAircheckListenSource(Path.Combine(post.DataDir, "demo-media")), null,
            post.Folders, Path.Combine(post.DataDir, "airchecks-etat.json"), store: store);
        post.Shell.CurrentScreen = vm;
        post.Tick(3);
        ProgrammingTests.Settle(post, 3);
        return vm;
    }

    [AvaloniaFact]
    public async Task Empty_error_offline_and_loading_states_are_written()
    {
        foreach (var (w, h) in new[] { (1600, 900), (1280, 720) })
        {
            await using var post = new DemoPost(w, h);
            var empty = Show(post, new StubStore());
            empty.ShowEmpty.Should().BeTrue();
            post.Find<Border>("EmptyState")!.IsEffectivelyVisible.Should().BeTrue();
            post.Shot4($"piges-vide-{w}x{h}");

            var error = Show(post, new StubStore { List = () => throw new ApiException(HttpStatusCode.NotFound, new ApiErrorDto("piges indisponibles", "aucun dossier de logger d'antenne n'est configuré sur ce serveur"), null) });
            error.ShowError.Should().BeTrue();
            error.ShowOffline.Should().BeFalse("le serveur a repondu : c'est un refus, pas une coupure");
            error.ErrorText.Should().Contain("aucun dossier de logger");
            post.Shot4($"piges-erreur-{w}x{h}");

            var offline = Show(post, new StubStore { List = () => throw new HttpRequestException("Connexion refusée (192.0.2.10:8443)") });
            offline.ShowOffline.Should().BeTrue("aucune reponse du serveur : hors serveur");
            offline.ShowError.Should().BeFalse();
            offline.OfflineText.Should().StartWith("Serveur injoignable");
            post.Find<Border>("OfflineState")!.IsEffectivelyVisible.Should().BeTrue();
            post.Shot4($"piges-hors-serveur-{w}x{h}");

            var pending = new TaskCompletionSource<IReadOnlyList<AircheckDayDto>>();
            var loading = Show(post, new StubStore { List = () => pending.Task });
            loading.ShowLoading.Should().BeTrue();
            if (w == 1280) post.Shot4($"piges-chargement-{w}x{h}");
            pending.SetResult(Array.Empty<AircheckDayDto>());
        }
    }

    [AvaloniaFact]
    public async Task Offline_after_a_first_list_keeps_the_days_under_a_banner()
    {
        await using var post = new DemoPost(1280, 720);
        bool fail = false;
        var demo = new DemoAircheckStore { StepDelay = TimeSpan.Zero };
        var store = new StubStore { List = () => fail ? throw new HttpRequestException("Délai dépassé") : demo.ListAsync(DateOnly.MinValue, DateOnly.MaxValue) };
        var vm = Show(post, store);
        vm.ShowContent.Should().BeTrue();
        fail = true;
        post.Wait(vm.Airchecks.RefreshAsync());
        post.Tick(2);
        vm.ShowOfflineBanner.Should().BeTrue("la liste deja lue reste, un bandeau dit que le serveur ne repond plus");
        vm.ShowContent.Should().BeTrue();
        vm.OfflineText.Should().StartWith("Serveur injoignable : liste lue à ");
        post.Find<Border>("OfflineBanner")!.IsEffectivelyVisible.Should().BeTrue();
        post.Shot4("piges-hors-serveur-bandeau-1280x720");
    }

    // ================================================================== decoupe des fichiers (sans FFmpeg)

    [AvaloniaFact]
    public async Task Mp3_excerpt_copies_whole_frames_and_skips_the_id3_tag()
    {
        await using var post = new DemoPost(1280, 720);
        string dir = Path.Combine(post.DataDir, "mp3");
        Directory.CreateDirectory(dir);
        string src = Path.Combine(dir, "heure.mp3");
        var frame = DemoAircheckStore.SilentFrame();
        using (var fs = File.Create(src))
        {
            fs.Write("ID3"u8); fs.Write(new byte[] { 4, 0, 0, 0, 0, 0, 10 }); fs.Write(new byte[10]);
            for (int i = 0; i < 2500; i++) fs.Write(frame); // 2500 trames de 24 ms = 60 s
        }
        AircheckMedia.DurationMs(src).Should().Be(60_000);
        string cut = Path.Combine(dir, "extrait.mp3");
        int written = AircheckMedia.WriteExcerpt(src, 12_000, 30_000, cut);
        written.Should().BeInRange(17_950, 18_050);
        new FileInfo(cut).Length.Should().Be(750 * frame.Length, "18 s = 750 trames entieres, sans la balise");
        AircheckMedia.ExtensionOf(cut).Should().Be(".mp3");
    }
}
