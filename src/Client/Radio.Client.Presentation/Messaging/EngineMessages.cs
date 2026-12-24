using CommunityToolkit.Mvvm.Messaging.Messages;
using Radio.Audio.Events;

namespace Radio.Client.Presentation.Messaging;

/// <summary>Evenement du moteur audio republie sur le thread UI (le pump du moteur ne touche jamais l'UI).</summary>
public sealed class EngineEventMessage : ValueChangedMessage<AudioEvent>
{
    public EngineEventMessage(AudioEvent value) : base(value) { }
}

public enum AlertKind { Silence, EncoderDown, DatabaseLost, MissingFile, ControlLost }

/// <summary>Alerte d'antenne : toujours un libelle, la couleur ne porte jamais seule l'information.</summary>
public sealed record AlertMessage(AlertKind Kind, string Label, bool Active);

/// <summary>Demande de changement de mode (clavier, GPIO, API) : le ViewModel principal arbitre.</summary>
public sealed record ModeChangeRequest(ViewModels.PlayoutMode Mode);
