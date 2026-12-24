namespace Radio.Server.Encoders.Processing;

/// <summary>
/// Transformee de Fourier rapide complexe (radix 2, en place, iterative) pour la calibration de latence : quelques transformees de 2^19
/// points au demarrage de Stereo Tool, jamais sur le thread audio ni sur celui du routeur.
/// </summary>
internal static class Fft
{
    /// <summary>Plus petite puissance de deux superieure ou egale a <paramref name="n"/>.</summary>
    public static int NextPow2(int n)
    {
        int p = 1;
        while (p < n) p <<= 1;
        return p;
    }

    /// <summary>Transformee directe (signe −) ou inverse (signe +, sans division par n) de (re, im), longueur en puissance de deux.</summary>
    public static void Transform(double[] re, double[] im, bool inverse)
    {
        int n = re.Length;
        if (n != im.Length || (n & (n - 1)) != 0) throw new ArgumentException("longueur en puissance de deux attendue");
        // Permutation par inversion des bits.
        for (int i = 1, j = 0; i < n; i++)
        {
            int bit = n >> 1;
            for (; (j & bit) != 0; bit >>= 1) j ^= bit;
            j ^= bit;
            if (i < j)
            {
                (re[i], re[j]) = (re[j], re[i]);
                (im[i], im[j]) = (im[j], im[i]);
            }
        }
        // Table des facteurs de rotation (n / 2 valeurs), calculee une fois par transformee.
        int half = n / 2;
        var cos = new double[half];
        var sin = new double[half];
        double sign = inverse ? 1 : -1;
        for (int k = 0; k < half; k++)
        {
            double a = 2 * Math.PI * k / n;
            cos[k] = Math.Cos(a);
            sin[k] = sign * Math.Sin(a);
        }
        for (int len = 2; len <= n; len <<= 1)
        {
            int halfLen = len >> 1;
            int stride = n / len;
            for (int start = 0; start < n; start += len)
            {
                for (int k = 0; k < halfLen; k++)
                {
                    double wr = cos[k * stride], wi = sin[k * stride];
                    int a = start + k, b = a + halfLen;
                    double tr = re[b] * wr - im[b] * wi;
                    double ti = re[b] * wi + im[b] * wr;
                    re[b] = re[a] - tr;
                    im[b] = im[a] - ti;
                    re[a] += tr;
                    im[a] += ti;
                }
            }
        }
    }
}
