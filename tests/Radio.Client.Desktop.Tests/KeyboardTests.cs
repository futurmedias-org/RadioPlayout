using Avalonia.Controls;
using Avalonia.Headless;
using Avalonia.Headless.XUnit;
using Avalonia.Input;
using FluentAssertions;
using Radio.Client.Desktop.Views.Shell;
using Radio.Client.Presentation.Shell;
using Radio.Client.Presentation.Shortcuts;
using Radio.Client.Presentation.ViewModels;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Clavier global : memes gestes et memes commandes que l'ancien client Windows (catalogue partage), verrou AUTO (complement ADR-0008 du 2026-10),
/// palette Ctrl+K, touches de cartwall, et touches laissees aux champs de saisie.
/// </summary>
public sealed class KeyboardTests
{
    private static ShortcutBinding Binding(DemoPost post, string gesture)
        => ShortcutMap.Find(post.Shell.Shortcuts, ShortcutCatalog.ParseKeys(gesture)!.Value) ?? throw new Xunit.Sdk.XunitException($"aucun raccourci pour {gesture}");

    [AvaloniaFact]
    public async Task Catalog_gestures_map_to_the_same_commands_as_the_wpf_client()
    {
        await using var post = new DemoPost();
        var m = post.Main;
        Binding(post, "Space").Command.Should().BeSameAs(m.PlayNextKeyCommand);
        Binding(post, "F10").Command.Should().BeSameAs(m.FadeKeyCommand);
        Binding(post, "F12").Command.Should().BeSameAs(m.StopKeyCommand);
        Binding(post, "Ctrl+Return").Command.Should().BeSameAs(m.PlaySelectedNowKeyCommand);
        Binding(post, "Ctrl+D2").Should().Match<ShortcutBinding>(b => ReferenceEquals(b.Command, m.SetModeCommand) && Equals(b.Parameter, PlayoutMode.Assist));
        Binding(post, "Ctrl+P").Command.Should().BeSameAs(m.PflSelectedCommand);
        Binding(post, "Delete").Command.Should().BeSameAs(m.RemoveSelectedCommand);
        // Carts : memes gestes ; deux cartwalls a l'ecran, F joue celui de gauche, Maj+F celui de droite (touche n, 1–24).
        Binding(post, "F1").Should().Match<ShortcutBinding>(b => ReferenceEquals(b.Command, m.TriggerCartKeyCommand) && Equals(b.Parameter, "1") && b.Label == "Cart 1 à gauche");
        Binding(post, "F11").Parameter.Should().Be("11");
        Binding(post, "Shift+F1").Should().Match<ShortcutBinding>(b => Equals(b.Parameter, "13") && b.Label == "Cart 1 à droite");
        Binding(post, "Shift+F12").Parameter.Should().Be("24");
        post.Shell.Shortcuts.Should().NotContain(b => b.Gesture == "Ctrl+K", "Ctrl+K ouvre la palette dans le nouveau poste (un seul theme)");
        post.Shell.Shortcuts.Select(b => ShortcutCatalog.Canonical(b.Gesture)).Should().OnlyHaveUniqueItems();
    }

    [AvaloniaFact]
    public async Task Space_in_auto_starts_nothing_and_says_why()
    {
        await using var post = new DemoPost();
        post.Main.Mode.Should().Be(PlayoutMode.Auto);
        var onAir = post.Main.Current;
        var states = post.Main.Decks.Select(d => d.State).ToList();

        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Window.KeyPress(Key.F12, RawInputModifiers.None, PhysicalKey.F12, null);
        post.Tick();

        post.Main.Current.Should().BeSameAs(onAir, "en AUTO, Espace et F12 ne coupent pas l'antenne");
        post.Main.Decks.Select(d => d.State).Should().Equal(states);
        post.Toasts.Items.Should().ContainSingle(t => t.Message == TransportLock.Hint && t.Severity == Severity.Warning, "la touche dit pourquoi elle ne fait rien");
    }

    [AvaloniaFact]
    public async Task Ctrl_2_then_space_plays_next_and_f12_stops()
    {
        await using var post = new DemoPost();
        var next = post.Main.Next;
        next.Should().NotBeNull();

        post.Window.KeyPress(Key.D2, RawInputModifiers.Control, PhysicalKey.Digit2, "2");
        post.Tick();
        post.Main.Mode.Should().Be(PlayoutMode.Assist);

        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Tick();
        post.Main.Current.Should().BeSameAs(next, $"PLAY NEXT : le suivant part (a l'antenne : {post.Main.Current?.ItemLabel}, attendu {next!.ItemLabel}, decks {string.Join(" / ", post.Main.Decks.Select(d => d.Name + ":" + d.State + ":" + d.Item?.ItemLabel))})");

        post.Window.KeyPress(Key.F12, RawInputModifiers.None, PhysicalKey.F12, null);
        post.Tick();
        post.Main.Current.Should().BeNull("STOP : plus rien a l'antenne");
    }

    [AvaloniaFact]
    public async Task Ctrl_k_opens_the_palette_which_lists_actions_with_their_shortcut()
    {
        await using var post = new DemoPost();
        post.Window.KeyPress(Key.K, RawInputModifiers.Control, PhysicalKey.K, "k");
        post.Tick();
        post.Shell.Palette.IsOpen.Should().BeTrue();
        post.Shell.Palette.All.Should().Contain(c => c.Title == "PLAY NEXT" && c.Gesture == "Espace");
        post.Shell.Palette.All.Should().Contain(c => c.Title == "FADE" && c.Gesture == "F10");
        post.Shell.Palette.All.Should().Contain(c => c.Title == "Mode ASSIST" && c.Gesture == "Ctrl+2");
        post.Shell.Palette.All.Should().Contain(c => c.Title == "Aller à : Médiathèque" && c.Gesture == "Ctrl+M");
        post.Shell.Palette.All.Single(c => c.Title == "PLAY NEXT").LockedReason.Should().Be(TransportLock.Hint, "en AUTO la palette ecrit le verrou");

        // Espace tape dans la recherche, sans lancer PLAY NEXT
        var current = post.Main.Current;
        post.Shell.Palette.Query = "media";
        post.Window.KeyPress(Key.Space, RawInputModifiers.None, PhysicalKey.Space, " ");
        post.Tick();
        post.Main.Current.Should().BeSameAs(current);
        post.Shell.Palette.Results.Should().Contain(c => c.Title == "Aller à : Médiathèque");

        post.Window.KeyPress(Key.Enter, RawInputModifiers.None, PhysicalKey.Enter, null);
        post.Tick();
        post.Shell.Palette.IsOpen.Should().BeFalse();
        post.Shell.CurrentScreen!.Key.Should().Be("mediatheque", "Entrée lance l'action choisie");

        post.Window.KeyPress(Key.K, RawInputModifiers.Control, PhysicalKey.K, "k");
        post.Window.KeyPress(Key.Escape, RawInputModifiers.None, PhysicalKey.Escape, null);
        post.Tick();
        post.Shell.Palette.IsOpen.Should().BeFalse("Échap ferme la palette");
    }

    [AvaloniaFact]
    public void Text_input_keeps_plain_keys_but_not_function_keys()
    {
        // Routage pur : dans un champ de saisie, Espace et Suppr restent au champ ; F10 / F12 / carts passent.
        var post = new DemoPost();
        try
        {
            post.Window.Show();
            post.Main.SetModeCommand.Execute(PlayoutMode.Live);
            KeyRouter.Route(post.Shell, Key.Space, Avalonia.Input.KeyModifiers.None, inTextInput: true).Should().BeFalse();
            KeyRouter.Route(post.Shell, Key.Delete, Avalonia.Input.KeyModifiers.None, inTextInput: true).Should().BeFalse();
            KeyRouter.Route(post.Shell, Key.F10, Avalonia.Input.KeyModifiers.None, inTextInput: true).Should().BeTrue();
        }
        finally { post.DisposeAsync().AsTask().GetAwaiter().GetResult(); }
    }

    [AvaloniaFact]
    public async Task Auto_lock_disables_the_transport_buttons_and_assist_enables_them()
    {
        await using var post = new DemoPost();
        var play = post.Find<Button>("PlayNextButton");
        play.Should().NotBeNull();
        play!.IsEffectivelyEnabled.Should().BeFalse("AUTO verrouille PLAY NEXT");
        post.Main.ShowTransportLockHint.Should().BeTrue();
        foreach (var d in post.Main.Decks) d.FadeCommand.CanExecute(null).Should().BeFalse();

        post.Main.SetModeCommand.Execute(PlayoutMode.Assist);
        post.Tick();
        play.IsEffectivelyEnabled.Should().BeTrue("ASSIST rend le transport");
        post.Main.ShowTransportLockHint.Should().BeFalse();
    }
}
