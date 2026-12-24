using CommunityToolkit.Mvvm.ComponentModel;
using Radio.Automation.VoiceTracking;

namespace Radio.Client.Presentation.ViewModels;

/// <summary>Ou se pose la voix : entre deux elements, apres le precedent seul (pas de suivant lance), avant le suivant seul (pas de precedent ecoute).</summary>
public enum VoiceTrackPlacement { Between, AfterPrevious, BeforeNext }

/// <summary>Les etapes du bandeau, dans l'ordre du deroule ; les deux dernieres viennent apres le STOP.</summary>
public enum VoiceTrackStepKind { Start, Talk, Launch, Stop, Listen, Commit }

public enum VoiceTrackStepState { Todo, Current, Done }

/// <summary>Ce que fait la barre d'espace dans l'etat courant.</summary>
public enum VoiceTrackSpaceAction { None, StartPreview, StartRecording, StartNext, Stop, ToggleReplay }

/// <summary>Ton du gros compteur : normal, ambre (moins de 3 s), rouge (l'intro est finie : on parle sur le chant).</summary>
public enum VoiceTrackCounterTone { Normal, Warning, Critical }

/// <summary>Ton du bouton principal : vert (ca part), rouge ON AIR (le micro s'ouvre), rouge desature (stop).</summary>
public enum VoiceTrackPrimaryTone { Go, Record, Stop }

/// <summary>Une etape du bandeau : numero ecrit (vide pour ÉCOUTER / VALIDER), libelle, etat (a faire, en cours, faite).</summary>
public sealed partial class VoiceTrackStepViewModel : ObservableObject
{
    public VoiceTrackStepViewModel(VoiceTrackStepKind kind, string number, string label)
    {
        Kind = kind;
        Number = number;
        Label = label;
    }

    public VoiceTrackStepKind Kind { get; }
    public string Number { get; }
    public string Label { get; }
    [ObservableProperty][NotifyPropertyChangedFor(nameof(IsCurrent), nameof(IsDone), nameof(Mark))] private VoiceTrackStepState _state;
    public bool IsCurrent => State == VoiceTrackStepState.Current;
    public bool IsDone => State == VoiceTrackStepState.Done;
    /// <summary>Coche ecrite quand l'etape est faite, numero sinon (la couleur ne porte jamais seule l'information).</summary>
    public string Mark => IsDone ? "✓" : Number;
}

/// <summary>
/// Regles pures du deroule guide (testables sans interface) : etapes du bandeau selon le placement, etape courante selon l'etat de la
/// session, action de la barre d'espace, phrase d'aide « ce que fera la prochaine touche », libelle du bouton principal.
/// </summary>
public static class VoiceTrackFlow
{
    public static VoiceTrackPlacement PlacementOf(bool hasPrevious, bool hasNext) => (hasPrevious, hasNext) switch
    {
        (true, true) => VoiceTrackPlacement.Between,
        (true, false) => VoiceTrackPlacement.AfterPrevious,
        _ => VoiceTrackPlacement.BeforeNext,
    };

    /// <summary>Etapes numerotees du placement, puis ÉCOUTER (seulement si le poste sait reecouter) et VALIDER, sans numero.</summary>
    public static IReadOnlyList<VoiceTrackStepViewModel> Steps(VoiceTrackPlacement placement, bool includeListen = true)
    {
        var kinds = new List<VoiceTrackStepKind>();
        if (placement != VoiceTrackPlacement.BeforeNext) kinds.Add(VoiceTrackStepKind.Start);
        kinds.Add(VoiceTrackStepKind.Talk);
        if (placement != VoiceTrackPlacement.AfterPrevious) kinds.Add(VoiceTrackStepKind.Launch);
        kinds.Add(VoiceTrackStepKind.Stop);
        var steps = new List<VoiceTrackStepViewModel>();
        for (int i = 0; i < kinds.Count; i++) steps.Add(new VoiceTrackStepViewModel(kinds[i], (i + 1).ToString(System.Globalization.CultureInfo.InvariantCulture), Label(kinds[i])));
        if (includeListen) steps.Add(new VoiceTrackStepViewModel(VoiceTrackStepKind.Listen, "", Label(VoiceTrackStepKind.Listen)));
        steps.Add(new VoiceTrackStepViewModel(VoiceTrackStepKind.Commit, "", Label(VoiceTrackStepKind.Commit)));
        return steps;
    }

    public static string Label(VoiceTrackStepKind kind) => kind switch
    {
        VoiceTrackStepKind.Start => "DÉPART",
        VoiceTrackStepKind.Talk => "PARLER",
        VoiceTrackStepKind.Launch => "LANCER",
        VoiceTrackStepKind.Stop => "STOP",
        VoiceTrackStepKind.Listen => "ÉCOUTER",
        _ => "VALIDER",
    };

    /// <summary>Etape en cours ; null quand la session est annulee ou indisponible. <paramref name="listenDone"/> : reecoute faite (ou impossible sur ce poste).</summary>
    public static VoiceTrackStepKind? CurrentStep(VoiceTrackState state, VoiceTrackPlacement placement, bool listenDone) => state switch
    {
        VoiceTrackState.Idle => placement == VoiceTrackPlacement.BeforeNext ? VoiceTrackStepKind.Talk : VoiceTrackStepKind.Start,
        VoiceTrackState.Previewing => VoiceTrackStepKind.Talk,
        VoiceTrackState.Recording => placement == VoiceTrackPlacement.AfterPrevious ? VoiceTrackStepKind.Stop : VoiceTrackStepKind.Launch,
        VoiceTrackState.RecordingWithNext => VoiceTrackStepKind.Stop,
        VoiceTrackState.Done => listenDone ? VoiceTrackStepKind.Commit : VoiceTrackStepKind.Listen,
        _ => null,
    };

    /// <summary>Pose l'etat de chaque etape : faites avant la courante, courante, a faire apres (toutes a faire sans etape courante).</summary>
    public static void Apply(IReadOnlyList<VoiceTrackStepViewModel> steps, VoiceTrackStepKind? current)
    {
        bool passed = current is not null;
        foreach (var s in steps)
        {
            if (current is { } c && s.Kind == c) { s.State = VoiceTrackStepState.Current; passed = false; continue; }
            s.State = passed ? VoiceTrackStepState.Done : VoiceTrackStepState.Todo;
        }
    }

    /// <summary>Ce que fait la barre d'espace : le deroule avance d'une etape, puis reecoute une fois la prise finie.</summary>
    public static VoiceTrackSpaceAction SpaceAction(VoiceTrackState state, VoiceTrackPlacement placement, bool canReplay) => state switch
    {
        VoiceTrackState.Idle => placement == VoiceTrackPlacement.BeforeNext ? VoiceTrackSpaceAction.StartRecording : VoiceTrackSpaceAction.StartPreview,
        VoiceTrackState.Previewing => VoiceTrackSpaceAction.StartRecording,
        VoiceTrackState.Recording => placement == VoiceTrackPlacement.AfterPrevious ? VoiceTrackSpaceAction.Stop : VoiceTrackSpaceAction.StartNext,
        VoiceTrackState.RecordingWithNext => VoiceTrackSpaceAction.Stop,
        VoiceTrackState.Done => canReplay ? VoiceTrackSpaceAction.ToggleReplay : VoiceTrackSpaceAction.None,
        _ => VoiceTrackSpaceAction.None,
    };

    /// <summary>Une ligne : exactement ce qui se passera a la prochaine touche.</summary>
    public static string Hint(VoiceTrackState state, VoiceTrackPlacement placement, string previousTitle, string nextTitle, int prerollMs, bool canReplay, bool replaying) => state switch
    {
        VoiceTrackState.Idle when placement == VoiceTrackPlacement.BeforeNext => "Espace : le micro s'ouvre, la prise démarre",
        VoiceTrackState.Idle => $"Espace : écoute la fin de « {previousTitle} » depuis {Seconds(prerollMs)} avant l'enchaînement",
        VoiceTrackState.Previewing => "Espace : le micro s'ouvre, la musique baisse",
        VoiceTrackState.Recording when placement == VoiceTrackPlacement.AfterPrevious => "Espace : fin de la prise",
        VoiceTrackState.Recording => $"Espace : lance « {nextTitle} » sous votre voix",
        VoiceTrackState.RecordingWithNext => "Espace : fin de la prise",
        VoiceTrackState.Done when replaying => "Espace : arrête la réécoute",
        VoiceTrackState.Done when canReplay => $"Espace : réécoute depuis 3 s avant la voix · {Shortcuts.ShortcutCatalog.Display("Ctrl+S")} : valide et insère dans la playlist",
        VoiceTrackState.Done => $"{Shortcuts.ShortcutCatalog.Display("Ctrl+S")} : valide et insère dans la playlist · {Shortcuts.ShortcutCatalog.Display("Back")} : nouvelle prise",
        _ => "",
    };

    /// <summary>Libelle et ton du bouton principal pendant le deroule ; null une fois la prise finie (les quatre boutons du resultat prennent le relais).</summary>
    public static (string Label, VoiceTrackPrimaryTone Tone)? Primary(VoiceTrackState state, VoiceTrackPlacement placement) => state switch
    {
        VoiceTrackState.Idle when placement == VoiceTrackPlacement.BeforeNext => ("● PARLER", VoiceTrackPrimaryTone.Record),
        VoiceTrackState.Idle => ("▶ DÉPART", VoiceTrackPrimaryTone.Go),
        VoiceTrackState.Previewing => ("● PARLER", VoiceTrackPrimaryTone.Record),
        VoiceTrackState.Recording when placement == VoiceTrackPlacement.AfterPrevious => ("■ STOP", VoiceTrackPrimaryTone.Stop),
        VoiceTrackState.Recording => ("▶▶ LANCER B", VoiceTrackPrimaryTone.Go),
        VoiceTrackState.RecordingWithNext => ("■ STOP", VoiceTrackPrimaryTone.Stop),
        _ => null,
    };

    /// <summary>« 8 s », « 4,1 s », « 4,05 s » : autant de decimales que la valeur en a, jusqu'au centieme (TimeText.Seconds, regle T2).</summary>
    public static string Seconds(int ms) => TimeText.Seconds(ms, 2);
}
