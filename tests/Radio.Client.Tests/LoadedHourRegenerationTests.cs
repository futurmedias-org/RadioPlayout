using FluentAssertions;
using Radio.Client.Presentation.Services;
using Radio.Client.Presentation.ViewModels;
using Radio.Contracts;
using Xunit;

namespace Radio.Client.Tests;

/// <summary>
/// « Régénérer la suite » d'une heure chargee dans l'editeur de log (contrat 1.26) : le geste de l'heure change de nom sur une heure
/// chargee pas encore finie, demande l'apercu au serveur, confirme en rouge avec ses phrases et renvoie le jeton de l'apercu, puis relit la journee ;
/// grise sans le droit « Générer » ou sans celui de charger les heures (la suite entre dans la playlist d'antenne),
/// face a un serveur de moins de 1.26 (avec la raison) ou sur une heure passee ; un refus du serveur s'ecrit tel quel.
/// Bouchon : heure 10:00 planifiee, heure 11:00 chargee ; il est 10:30.
/// </summary>
public sealed class LoadedHourRegenerationTests
{
    private static readonly DateTime Now = FakeLogStore.Day.AddHours(10).AddMinutes(30);
    private static readonly DateTime H10 = FakeLogStore.Day.AddHours(10), H11 = FakeLogStore.Day.AddHours(11);

    private static async Task<(LogEditorViewModel Vm, FakeLogStore Store, StubDialogService Dialogs)> BuildAsync(Action<FakeLogStore>? setup = null)
    {
        var store = new FakeLogStore();
        setup?.Invoke(store);
        var dialogs = new StubDialogService();
        var vm = new LogEditorViewModel(store, dialogs, 1, "RADIO", TimeZoneInfo.Utc, () => Now);
        await vm.LoadAsync();
        return (vm, store, dialogs);
    }

    private static void Select(LogEditorViewModel vm, DateTime hour) => vm.SelectedHour = vm.Hours.Single(h => h.HourStartUtc == hour);

    [Fact]
    public async Task On_a_loaded_hour_the_gesture_becomes_regenerate_the_rest_and_is_active_with_the_right()
    {
        var (vm, _, _) = await BuildAsync();
        Select(vm, H10);
        vm.RegenerateHourLabel.Should().Be("Régénérer l'heure", "heure planifiée : elle se tire en entier");
        vm.IsLoadedHourSelected.Should().BeFalse();

        Select(vm, H11);
        vm.IsLoadedHourSelected.Should().BeTrue();
        vm.RegenerateHourLabel.Should().Be("Régénérer la suite");
        vm.RegenerateHourCommand.CanExecute(null).Should().BeTrue();
        vm.RegenerateHourHint.Should().Contain("ce qui reste à venir").And.Contain("aperçu puis confirmation");
        vm.SelectedHourHint.Should().Contain("« Régénérer la suite »").And.NotContain("lecture seule");

        var changes = new List<string?>();
        vm.PropertyChanged += (_, e) => changes.Add(e.PropertyName);
        vm.CanGenerate = false;
        changes.Should().Contain(new[] { nameof(LogEditorViewModel.RegenerateHourHint), nameof(LogEditorViewModel.RegenerateHourLabel) });
        vm.RegenerateHourCommand.CanExecute(null).Should().BeFalse("sans le droit « Générer »");
        vm.RegenerateHourHint.Should().Contain("n'a pas le droit").And.Contain("Générer");
        Select(vm, H10);
        vm.RegenerateHourCommand.CanExecute(null).Should().BeFalse("le même droit que la génération, pour l'heure planifiée aussi");
    }

    [Fact]
    public async Task Without_the_right_to_load_hours_the_rest_is_greyed_and_names_the_missing_right_but_a_planned_hour_still_regenerates()
    {
        var (vm, store, _) = await BuildAsync();
        Select(vm, H11);
        var changes = new List<string?>();
        vm.PropertyChanged += (_, e) => changes.Add(e.PropertyName);
        vm.CanLoadHours = false;
        changes.Should().Contain(nameof(LogEditorViewModel.RegenerateHourHint));
        vm.RegenerateHourCommand.CanExecute(null).Should().BeFalse("la suite entre dans la playlist d'antenne : il faut aussi charger les heures");
        vm.RegenerateHourHint.Should().Be("Votre compte n'a pas le droit « Charger ou retirer une heure » sur cette station : la suite régénérée entre dans la playlist d'antenne.");
        await vm.RegenerateHourCommand.ExecuteAsync(null); // execute malgre tout (raccourci) : rien n'est demande au serveur
        store.Calls.Should().NotContain(c => c.StartsWith("regen-loaded", StringComparison.Ordinal));
        vm.Status.Should().Contain("Charger ou retirer une heure");

        Select(vm, H10);
        vm.RegenerateHourCommand.CanExecute(null).Should().BeTrue("une heure planifiée ne touche pas la playlist : « Générer » suffit");
    }

    [Fact]
    public async Task A_server_older_than_1_26_greys_the_gesture_and_says_why_and_is_never_called()
    {
        var (vm, store, _) = await BuildAsync(s => s.RegeneratesLoaded = false);
        Select(vm, H11);
        vm.RegenerateHourLabel.Should().Be("Régénérer la suite");
        vm.RegenerateHourCommand.CanExecute(null).Should().BeFalse();
        vm.RegenerateHourHint.Should().Be("Ce serveur est trop ancien pour régénérer une heure chargée (contrat 1.26 requis) : mettez-le à jour.");
        vm.SelectedHourHint.Should().Contain("lecture seule", "l'ancienne phrase, tant que le serveur ne sait pas faire");
        await vm.RegenerateHourCommand.ExecuteAsync(null); // execute malgre tout (raccourci) : la route n'est jamais appelee
        store.Calls.Should().NotContain(c => c.StartsWith("regen-loaded", StringComparison.Ordinal));
        vm.Status.Should().Contain("trop ancien");
    }

    [Fact]
    public async Task Regenerating_the_rest_asks_the_server_preview_confirms_in_red_then_reloads_the_day()
    {
        var (vm, store, dialogs) = await BuildAsync();
        Select(vm, H11);
        store.Calls.Clear();
        await vm.RegenerateHourCommand.ExecuteAsync(null);

        store.Calls.Should().Equal(new[] { "regen-loaded:11:preview", "regen-loaded:11:confirm:jeton-11", "get:09-21 00-09-22 00" }, "la confirmation renvoie le jeton de l'aperçu");
        var ask = dialogs.Confirmations.Should().ContainSingle().Subject;
        ask.Question.Should().Be("Régénérer la suite de l'heure 11:00 ?", "la question écrite par le serveur");
        ask.Detail.Should().StartWith("À partir de 11:04:00").And.Contain("Les heures suivantes ne bougent pas");
        ask.Verb.Should().Be("Régénérer la suite");
        ask.Severity.Should().Be(ConfirmSeverity.Destructive, "le geste touche l'antenne");
        ask.SafeChoice.Should().Be("Garder la playlist");
        vm.SelectedHour!.HourStartUtc.Should().Be(H11, "l'heure reste choisie");
        vm.Entries.Should().Contain(e => e.Title == "Suite tirée", "la journée est relue");
        vm.Status.Should().Be("Suite de l'heure 11h régénérée à partir de 11:04:00 : 1 élément(s) tiré(s), 1 remplacé(s) · 1 à vérifier");
        vm.HasError.Should().BeFalse();
    }

    [Fact]
    public async Task Answering_keep_changes_nothing()
    {
        var (vm, store, dialogs) = await BuildAsync();
        Select(vm, H11);
        dialogs.Answer = false;
        store.Calls.Clear();
        await vm.RegenerateHourCommand.ExecuteAsync(null);
        store.Calls.Should().Equal("regen-loaded:11:preview");
        vm.Entries.Should().NotContain(e => e.Title == "Suite tirée");
    }

    [Fact]
    public async Task A_server_refusal_is_written_as_is_without_asking()
    {
        const string Refusal = "l'antenne est tenue par le studio « Studio 1 » : sa playlist d'antenne est sur son poste, le serveur ne peut pas la régénérer. Rendez l'antenne au serveur, puis régénérez.";
        var (vm, store, dialogs) = await BuildAsync(s => s.LoadedRefusal = Refusal);
        Select(vm, H11);
        await vm.RegenerateHourCommand.ExecuteAsync(null);
        store.Calls.Should().ContainSingle(c => c.StartsWith("regen-loaded", StringComparison.Ordinal), "rien n'est confirmé quand le serveur refuse");
        dialogs.Confirmations.Should().BeEmpty();
        dialogs.Asked.Should().Contain("Régénérer la suite de l'heure 11:00", "le refus s'affiche dans un message");
        vm.Status.Should().Be("Suite de l'heure 11:00 non régénérée : " + Refusal);
        vm.HasError.Should().BeTrue();
    }

    [Fact]
    public async Task A_loaded_hour_already_over_has_nothing_left_to_regenerate()
    {
        var h9 = FakeLogStore.Day.AddHours(9);
        var (vm, store, _) = await BuildAsync(s => s.Hours[h9] = FakeLogStore.Hour(h9, 1, FakeLogStore.Entry(91, h9, 0, "Zaz", "Je veux")));
        Select(vm, h9);
        vm.IsLoadedHourSelected.Should().BeFalse();
        vm.RegenerateHourLabel.Should().Be("Régénérer l'heure");
        vm.RegenerateHourCommand.CanExecute(null).Should().BeFalse();
        vm.RegenerateHourHint.Should().Be("Heure passée : plus rien à régénérer.");
        vm.SelectedHourHint.Should().Contain("lecture seule");
    }
}
