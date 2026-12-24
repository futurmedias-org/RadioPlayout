using Avalonia;
using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Mise a jour du poste a l'ecran (ADR-0037), rendu headless sur un mecanisme bouchonne : la carte de l'ecran de connexion (telechargement, puis
/// « Redémarrer pour mettre à jour » et « Plus tard »), rien quand le poste est a jour ou hors installateur, et la puce de l'antenne.
/// </summary>
public sealed class UpdateScreenTests
{
    private sealed class FakeChannel : IUpdateChannel
    {
        public UpdateCandidate? Next { get; set; } = new("0.4.210", "# Trois nouveautés\n- Carte de mise à jour");
        public bool IsInstalled { get; set; } = true;
        public string CurrentVersion => "0.4.200";
        public TaskCompletionSource? Hold { get; set; }
        public List<bool> Applied { get; } = new();
        public Task<UpdateCandidate?> CheckAsync(string feedUrl, CancellationToken ct) => Task.FromResult(Next);
        public async Task DownloadAsync(UpdateCandidate candidate, Action<int> progress, CancellationToken ct)
        {
            progress(43);
            if (Hold is { } hold) await hold.Task;
            progress(100);
        }
        public void ApplyAfterExit(UpdateCandidate candidate, bool restart) => Applied.Add(restart);
    }

    private static List<string> Texts(Visual root)
        => root.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible && t.Bounds.Width > 0).Select(t => t.Text ?? "").ToList();

    private static AppUpdateService Service(FakeChannel channel) => new(channel, () => "https://serveur.exemple:8443/updates/");

    [AvaloniaFact]
    public async Task Connect_screen_shows_the_download_then_offers_the_restart_and_can_be_put_off()
    {
        await using var post = new DemoPost();
        var channel = new FakeChannel { Hold = new TaskCompletionSource() };
        using var updates = Service(channel);
        var connect = new ConnectViewModel(post.Config) { Updates = updates };
        post.Root.Page = connect;
        post.Tick(5);
        post.Find<Border>("UpdateCard")!.IsEffectivelyVisible.Should().BeFalse("rien a dire tant qu'aucune version n'est proposee");

        var check = updates.CheckNowAsync();
        post.Tick(5);
        post.Find<Border>("UpdateCard")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<ProgressBar>("UpdateProgress")!.IsEffectivelyVisible.Should().BeTrue();
        Texts(post.Window).Should().Contain(t => t.Contains("0.4.200 → 0.4.210") && t.Contains("43 %"));
        post.Find<Button>("UpdateRestart")!.IsEffectivelyVisible.Should().BeFalse("rien a appliquer pendant le telechargement");

        channel.Hold!.SetResult();
        post.Wait(check);
        post.Tick(5);
        post.Find<ProgressBar>("UpdateProgress")!.IsEffectivelyVisible.Should().BeFalse();
        post.Find<Button>("UpdateRestart")!.IsEffectivelyVisible.Should().BeTrue();
        post.Find<Button>("UpdateLater")!.IsEffectivelyVisible.Should().BeTrue();
        Texts(post.Window).Should().Contain(t => t.Contains("Trois nouveautés"));
        new FileInfo(post.Shot2("connexion-mise-a-jour")).Length.Should().BeGreaterThan(20_000);

        post.Find<Button>("UpdateLater")!.Command!.Execute(null);
        post.Tick(5);
        post.Find<Button>("UpdateRestart")!.IsEffectivelyVisible.Should().BeFalse("« Plus tard » : elle attend la sortie du poste");
        Texts(post.Window).Should().Contain(t => t.Contains("appliquée au prochain lancement"));
    }

    [AvaloniaFact]
    public async Task Connect_screen_stays_silent_when_up_to_date_or_outside_the_installer()
    {
        await using var post = new DemoPost();
        using var upToDate = Service(new FakeChannel { Next = null });
        post.Root.Page = new ConnectViewModel(post.Config) { Updates = upToDate };
        post.Wait(upToDate.CheckNowAsync());
        post.Tick(5);
        post.Find<Border>("UpdateCard")!.IsEffectivelyVisible.Should().BeFalse();

        using var portable = Service(new FakeChannel { IsInstalled = false });
        post.Root.Page = new ConnectViewModel(post.Config) { Updates = portable };
        post.Wait(portable.CheckNowAsync());
        post.Tick(5);
        post.Find<Border>("UpdateCard")!.IsEffectivelyVisible.Should().BeFalse();
        portable.SettingsLine.Should().Contain("hors installateur");
    }
}
