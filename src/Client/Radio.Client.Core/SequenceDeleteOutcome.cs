namespace Radio.Client.Core;

/// <summary>
/// La suppression d'une sequence musicale n'a pas eu de reponse du serveur (contrat 1.28) : delai du poste depasse, liaison
/// coupee, mandataire, erreur interne. Jamais un refus : la sequence est peut-etre supprimee. L'ecran relit la liste avant de conclure.
/// </summary>
public sealed class SequenceDeleteUnknownException : Exception
{
    public const string NoAnswer = "Le serveur n'a pas répondu à temps.";

    public SequenceDeleteUnknownException(Exception? inner = null) : base(NoAnswer, inner) { }
}
