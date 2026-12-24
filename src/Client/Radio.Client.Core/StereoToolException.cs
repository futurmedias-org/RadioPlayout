namespace Radio.Client.Core;

/// <summary>
/// Erreur des clients types du traitement integre et des sorties (<see cref="Api.ApiStereoToolStore"/>, <see cref="Api.ApiBroadcastOutputStore"/>) :
/// message francais complet, code HTTP quand il vient du serveur. Depuis le poste 0.3.4, le poste ne regle plus ni Stereo Tool ni les sorties
/// (administration web du serveur) ; ces clients servent aux tests d'integration de l'API.
/// </summary>
public sealed class StereoToolException : Exception
{
    public StereoToolException(string message, Exception? inner = null, int? status = null) : base(message, inner) => Status = status;
    public int? Status { get; }
}
