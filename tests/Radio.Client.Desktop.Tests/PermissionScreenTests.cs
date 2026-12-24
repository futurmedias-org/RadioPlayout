using Avalonia.Controls;
using Avalonia.Headless.XUnit;
using Avalonia.VisualTree;
using FluentAssertions;
using Radio.Client.Presentation.Programming;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Desktop.Tests;

/// <summary>
/// Le poste suit les droits du compte (ADR-0059 du serveur) : un bouton sans droit se cache ou se desactive avec sa raison, aucun mot de role a l'ecran. Poste de demonstration, sans fenetre reelle ; captures dans RADIO_SHOTS_DIR_DROITS.
/// </summary>
public sealed class PermissionScreenTests
{
    public static readonly string ShotsDir = Environment.GetEnvironmentVariable("RADIO_SHOTS_DIR_DROITS") ?? Path.Combine(Path.GetTempPath(), "radio-shots-droits");
    private const string Station = "DEMO";

    private static AccountAccess Rights(params string[] codes) => new(true, false, codes.Select(c => new PermissionRuleDto(c)).ToList());

    private static string AllText(Control root) => string.Join(" ", root.GetVisualDescendants().OfType<TextBlock>().Where(t => t.IsEffectivelyVisible).Select(t => t.Text));

    private static void NoRoleWord(string text)
    {
        foreach (string word in new[] { "animateur", "observateur", "programmateur", "Animateur", "Observateur", "Programmateur", "rôle", "Rôle", "ANIMATEUR", "PROGRAMMATEUR", "OBSERVATEUR", "ADMINISTRATEUR" })
            text.Should().NotContain(word);
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_pilot_transport_is_greyed_with_its_reason_and_the_playlist_stays_editable()
    {
        await Task.CompletedTask;
        await using var post = new DemoPost(access: Rights(Perm.AntenneVoir, Perm.AntennePlaylist));
        post.Tick(5);
        var air = post.Main;
        air.MayPilot.Should().BeFalse();
        air.PlayNextCommand.CanExecute(null).Should().BeFalse();
        air.StopAllCommand.CanExecute(null).Should().BeFalse();
        air.SetModeCommand.CanExecute(PlayoutMode.Assist).Should().BeFalse();
        air.PlayNextToolTip.Should().Contain("Piloter");
        air.MayEditPlaylist.Should().BeTrue();
        air.MayManageHours.Should().BeFalse();
        // La raison ecrite sous la barre de transport est le droit, pas « passez en ASSIST » : ce compte ne le pourrait pas.
        air.ShowTransportLockHint.Should().BeTrue();
        air.TransportLockHint.Should().Contain("Piloter").And.NotContain("ASSIST");
        post.Shell.Antenne.TransportLockHint.Should().Contain("Piloter");
        air.Decks.Should().OnlyContain(d => d.TransportToolTip!.Contains("Piloter"));
        air.Mode = PlayoutMode.Assist;
        post.Tick(2);
        air.Decks.Should().OnlyContain(d => !d.PlayCommand.CanExecute(null) && !d.StopCommand.CanExecute(null) && !d.FadeCommand.CanExecute(null), "le verrou AUTO n'est pas la seule raison");
        air.ShowTransportLockHint.Should().BeTrue("hors AUTO aussi");
        air.Mode = PlayoutMode.Auto;
        post.Tick(2);
        post.Shot("droits-antenne-sans-pilotage", ShotsDir);
        NoRoleWord(AllText(post.Window));
    }

    [AvaloniaFact]
    public async Task Without_the_right_to_edit_the_playlist_lines_do_not_move_and_hours_say_why()
    {
        await Task.CompletedTask;
        await using var post = new DemoPost(access: Rights(Perm.AntenneVoir, Perm.AntennePiloter));
        post.Tick(5);
        var air = post.Main;
        air.Mode = PlayoutMode.Assist; // en AUTO, le transport est verrouille pour tout le monde
        air.PlayNextCommand.CanExecute(null).Should().BeTrue("il peut piloter");
        air.SelectedItem = air.Playlist.First(p => p.Status == ItemStatus.Queued);
        air.RemoveSelectedCommand.CanExecute(null).Should().BeFalse();
        air.MoveSelectedUpCommand.CanExecute(null).Should().BeFalse();
        air.CanMoveItem(air.SelectedItem).Should().BeFalse();
        air.ClearPendingCommand.Execute(null);
        air.LastInfo.Should().Contain("Charger ou retirer une heure");
    }

    [AvaloniaFact]
    public async Task The_programming_screen_follows_the_rights_tab_by_tab()
    {
        await Task.CompletedTask;
        // Rien a y modifier : les voix seules, comme l'ancien animateur.
        await using (var reader = new DemoPost(access: Rights(Perm.ProgrammationVoir, Perm.VoixVoir)))
        {
            reader.Tick(5);
            reader.Shell.Programming.CanProgram.Should().BeFalse();
            reader.Shell.Programming.Tabs.Should().ContainSingle().Which.Tab.Should().Be(ProgrammingTab.VoiceTracks);
            reader.Shell.Programming.VoicePage.CanRecordRole.Should().BeFalse();
            reader.Shell.Programming.VoicePage.RoleHint.Should().Contain("Enregistrer une voix");
            NoRoleWord(reader.Shell.Programming.VoicePage.RoleHint);
        }
        // Le droit de modifier la grille seulement : les onglets s'ouvrent, l'horloge reste en lecture avec sa raison.
        await using var grid = new DemoPost(width: 1280, height: 800, access: Rights(Perm.ProgrammationVoir, Perm.ProgrammationGrille, Perm.VoixVoir));
        grid.Tick(5);
        var screen = grid.Shell.Programming;
        grid.Shell.Navigate("programmation");
        grid.Tick(5);
        screen.CanProgram.Should().BeTrue();
        screen.SelectedTab = ProgrammingTab.Grid;
        grid.Tick(5);
        screen.CanEditSelectedTab.Should().BeTrue();
        screen.ShowReadOnlyHint.Should().BeFalse();
        screen.SelectedTab = ProgrammingTab.Clocks;
        grid.Tick(5);
        screen.CanEditSelectedTab.Should().BeFalse();
        screen.ReadOnlyHint.Should().Contain("Modifier les horloges");
        grid.Shot("droits-programmation-lecture-seule", ShotsDir);
        NoRoleWord(AllText(grid.Window));
    }

    [AvaloniaFact]
    public async Task Listening_to_and_downloading_a_recording_are_two_rights()
    {
        await Task.CompletedTask;
        await using var post = new DemoPost(access: Rights(Perm.AntenneVoir, Perm.PigesVoir, Perm.PigesEcouter));
        post.Tick(5);
        post.Shell.Navigate("piges");
        post.Tick(5);
        var screen = post.Shell.Airchecks;
        screen.MayListen.Should().BeTrue();
        screen.Airchecks.MayDownload.Should().BeFalse();
        screen.Airchecks.DownloadRefusal.Should().Contain("Télécharger une pige");
        var hour = screen.Airchecks.Days.SelectMany(d => d.Hours).FirstOrDefault(h => h.CanDownload);
        if (hour is not null) hour.IsSelected = true;
        screen.Airchecks.DownloadSelectedCommand.CanExecute(null).Should().BeFalse();
        post.Shot("droits-piges-ecoute-seule", ShotsDir);
        NoRoleWord(AllText(post.Window));
    }

    [AvaloniaFact]
    public async Task Rights_changed_during_the_session_reach_the_screens_without_cutting_anything()
    {
        await Task.CompletedTask;
        await using var post = new DemoPost(access: Rights(Perm.AntenneVoir, Perm.AntenneStudio, Perm.CartwallModifier, Perm.PigesVoir, Perm.PigesTelecharger));
        post.Tick(5);
        var session = post.Session;
        session.Can(Perm.AntenneStudio).Should().BeTrue();
        post.Shell.Airchecks.Airchecks.MayDownload.Should().BeTrue();
        post.Main.Cartwall.CanPrepare.Should().BeTrue();
        var onAir = post.Main.Current;
        int told = 0;
        session.AccessChanged += () => told++;
        session.UpdateAccess(Rights(Perm.AntenneVoir));
        told.Should().Be(1);
        session.Can(Perm.AntenneStudio).Should().BeFalse();
        post.Shell.Airchecks.Airchecks.MayDownload.Should().BeFalse();
        post.Main.Cartwall.CanPrepare.Should().BeFalse();
        post.Shell.Toasts.Items.Should().ContainSingle(t => t.Message.Contains("droits de votre compte"));
        post.Tick(5);
        post.Main.Current.Should().BeSameAs(onAir, "l'antenne continue");
        session.UpdateAccess(Rights(Perm.AntenneVoir));
        told.Should().Be(1, "rien de changé, personne n'est dérangé");
        session.Can(Perm.Application("wiki")).Should().BeFalse();
    }

    [AvaloniaFact]
    public async Task The_entry_to_the_administration_follows_the_rights_and_no_label_names_a_role()
    {
        await Task.CompletedTask;
        await using var limited = new DemoPost(access: Rights(Perm.AntenneVoir, Perm.ProgrammationGrille));
        limited.Tick(5);
        limited.Session.CanOpenAdmin.Should().BeFalse();
        limited.Session.UserLabel.Should().NotContain("·");
        await using var withAccounts = new DemoPost(access: Rights(Perm.AntenneVoir, Perm.ComptesVoir));
        withAccounts.Tick(5);
        withAccounts.Session.CanOpenAdmin.Should().BeTrue();
    }

    [AvaloniaFact]
    public async Task An_old_role_keeps_exactly_its_screens_on_a_server_older_than_the_contract()
    {
        await Task.CompletedTask;
        // Un poste 1.21 face a un serveur 1.20 : UserDto sans regles, le poste se replie sur le role (UserDto.Access).
        await using var host = new DemoPost(role: UserRole.Host);
        host.Tick(5);
        host.Session.Can(Perm.AntennePiloter).Should().BeTrue();
        host.Session.Can(Perm.AntenneHeures).Should().BeFalse();
        host.Shell.Programming.CanProgram.Should().BeFalse();
        await using var programmer = new DemoPost(role: UserRole.Programmer);
        programmer.Tick(5);
        programmer.Shell.Programming.CanProgram.Should().BeTrue();
        programmer.Session.CanOpenAdmin.Should().BeFalse();
        await using var admin = new DemoPost(role: UserRole.Admin);
        admin.Tick(5);
        admin.Session.Access.IsSuperAdmin.Should().BeTrue();
    }
}
