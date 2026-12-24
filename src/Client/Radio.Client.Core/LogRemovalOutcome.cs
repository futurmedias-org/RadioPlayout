namespace Radio.Client.Core;

/// <summary>
/// Le retrait groupe de lignes du log n'a pas eu de reponse du serveur (contrat 1.32) : delai du poste depasse, liaison coupee,
/// mandataire, erreur interne. Jamais un refus : les lignes sont peut-etre retirees. L'ecran relit les heures avant de conclure.
/// </summary>
public sealed class LogRemovalUnknownException : Exception
{
    public const string NoAnswer = "Le serveur n'a pas répondu à temps.";

    public LogRemovalUnknownException(Exception? inner = null) : base(NoAnswer, inner) { }
}
