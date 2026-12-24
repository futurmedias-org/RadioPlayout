using Avalonia;
using Avalonia.Controls;
using Avalonia.Media;

namespace Radio.Client.Desktop.Controls;

/// <summary>
/// QR code dessine a partir de la matrice rendue par le serveur (contrat 1.20, TotpEnrollmentDto.QrRows : une chaine par ligne, « 1 » = module sombre) : noir sur blanc quel que soit le theme,
/// quatre modules de marge (zone de silence de la norme), modules en pixels entiers pour rester net. Aucune dependance au poste : le serveur calcule, le poste dessine.
/// </summary>
public sealed class QrCodeView : Control
{
    private const int QuietZone = 4;

    public static readonly StyledProperty<IReadOnlyList<string>?> RowsProperty = AvaloniaProperty.Register<QrCodeView, IReadOnlyList<string>?>(nameof(Rows));

    static QrCodeView() => AffectsRender<QrCodeView>(RowsProperty);

    public IReadOnlyList<string>? Rows
    {
        get => GetValue(RowsProperty);
        set => SetValue(RowsProperty, value);
    }

    public override void Render(DrawingContext context)
    {
        if (Rows is not { Count: > 0 } rows) return;
        int total = rows.Count + 2 * QuietZone;
        double side = Math.Min(Bounds.Width, Bounds.Height);
        int module = (int)Math.Floor(side / total);
        if (module < 1) return;
        double size = module * total;
        // Cale en haut a gauche : la plaque blanche s'aligne sur le texte de l'etape.
        context.FillRectangle(Brushes.White, new Rect(0, 0, size, size));
        for (int y = 0; y < rows.Count; y++)
        {
            string row = rows[y];
            for (int x = 0; x < row.Length; x++)
            {
                if (row[x] != '1') continue;
                int start = x;
                while (x + 1 < row.Length && row[x + 1] == '1') x++;
                context.FillRectangle(Brushes.Black, new Rect((start + QuietZone) * module, (y + QuietZone) * module, (x - start + 1) * module, module));
            }
        }
    }
}
