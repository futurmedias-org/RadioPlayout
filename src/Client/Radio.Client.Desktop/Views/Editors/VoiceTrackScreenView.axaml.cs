using Avalonia.Controls;
using Avalonia.Data.Converters;
using Radio.Automation.VoiceTracking;
using Radio.Client.Presentation.ViewModels;

namespace Radio.Client.Desktop.Views.Editors;

/// <summary>Ecran Voice track (deux modes). Code-behind visuel : aucun ; tout est dans les ViewModels.</summary>
public partial class VoiceTrackScreenView : UserControl
{
    public VoiceTrackScreenView() => InitializeComponent();
}

/// <summary>Etats du voice track → tons du systeme de design (toujours accompagnes du libelle ecrit).</summary>
public static class VoiceConverters
{
    /// <summary>Etat de la session → ton de la puce d'etat (prise en rouge ON AIR, ecoute en bleu casque, terminee en vert).</summary>
    public static readonly IValueConverter StateTone = new FuncValueConverter<VoiceTrackState, string>(s => s switch
    {
        VoiceTrackState.Previewing => "cue",
        VoiceTrackState.Recording or VoiceTrackState.RecordingWithNext => "onair",
        VoiceTrackState.Done => "ready",
        VoiceTrackState.Cancelled => "neutral",
        _ => "info",
    });

    public static readonly IValueConverter CounterTone = new FuncValueConverter<VoiceTrackCounterTone, string>(t => t switch
    {
        VoiceTrackCounterTone.Warning => "Warning",
        VoiceTrackCounterTone.Critical => "Critical",
        _ => "Normal",
    });

    public static readonly IValueConverter IsRecordTone = new FuncValueConverter<VoiceTrackPrimaryTone, bool>(t => t == VoiceTrackPrimaryTone.Record);
    public static readonly IValueConverter IsStopTone = new FuncValueConverter<VoiceTrackPrimaryTone, bool>(t => t == VoiceTrackPrimaryTone.Stop);

    /// <summary>Zone ecrite du micro (« bon », « trop bas », « trop fort ») → ton.</summary>
    public static readonly IValueConverter ZoneTone = new FuncValueConverter<string?, string>(z => z switch { "bon" => "ready", "trop fort" => "error", "trop bas" => "warning", _ => "neutral" });

    /// <summary>Gate ouvert (voix detectee) → vert, ferme (silence) → neutre.</summary>
    public static readonly IValueConverter GateTone = new FuncValueConverter<bool, string>(open => open ? "ready" : "neutral");
}
