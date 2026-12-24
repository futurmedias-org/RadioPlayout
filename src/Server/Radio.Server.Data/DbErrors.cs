using Microsoft.Data.Sqlite;
using Microsoft.EntityFrameworkCore;
using MySqlConnector;

namespace Radio.Server.Data;

/// <summary>Lecture des erreurs de la base, MariaDB comme SQLite.</summary>
public static class DbErrors
{
    /// <summary>SQLITE_CONSTRAINT.</summary>
    private const int SqliteConstraint = 19;

    /// <summary>
    /// Vrai si la base a repondu et refuse cette ecriture (doublon, cle etrangere, colonne obligatoire, valeur hors bornes, ligne disparue) : la refaire donnera le meme refus. Faux pour
    /// tout le reste (coupure, delai, verrou, disque plein, base en lecture seule) : l'ecriture passera au retour de la base, elle ne doit pas etre perdue.
    /// </summary>
    public static bool IsRefusedWrite(Exception exception)
    {
        if (exception is DbUpdateConcurrencyException) return true;
        for (Exception? e = exception; e is not null; e = e.InnerException)
        {
            switch (e)
            {
                case SqliteException { SqliteErrorCode: SqliteConstraint }:
                    return true;
                case MySqlException
                {
                    ErrorCode: MySqlErrorCode.DuplicateKeyEntry or MySqlErrorCode.DuplicateEntryWithKeyName or MySqlErrorCode.RowIsReferenced2 or MySqlErrorCode.NoReferencedRow2 or MySqlErrorCode.ColumnCannotBeNull
                    or MySqlErrorCode.DataTooLong or MySqlErrorCode.TruncatedWrongValueForField or MySqlErrorCode.WarningDataOutOfRange
                }:
                    return true;
            }
        }
        return false;
    }
}
