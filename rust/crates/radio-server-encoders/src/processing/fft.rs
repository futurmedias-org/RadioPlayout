use std::f64::consts::PI;

/// Plus petite puissance de deux superieure ou egale a `n`.
pub fn next_pow2(n: usize) -> usize {
    n.max(1).next_power_of_two()
}

/// Transformee de Fourier rapide complexe (radix 2, en place, iterative) pour la calibration de latence : quelques transformees de 2^19 points au
/// demarrage de Stereo Tool, jamais sur le thread audio ni sur celui du routeur.
///
/// Directe (signe −) ou inverse (signe +, sans division par n) de (re, im), longueur en puissance de deux.
pub fn transform(re: &mut [f64], im: &mut [f64], inverse: bool) {
    let n = re.len();
    assert!(n == im.len() && n.is_power_of_two(), "longueur en puissance de deux attendue");
    // Permutation par inversion des bits.
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    // Table des facteurs de rotation (n / 2 valeurs), calculee une fois par transformee.
    let sign = if inverse { 1.0 } else { -1.0 };
    let (cos, sin): (Vec<f64>, Vec<f64>) = (0..n / 2)
        .map(|k| {
            let a = 2.0 * PI * k as f64 / n as f64;
            (a.cos(), sign * a.sin())
        })
        .unzip();
    let mut len = 2;
    while len <= n {
        let half = len >> 1;
        let stride = n / len;
        for (re, im) in re.chunks_exact_mut(len).zip(im.chunks_exact_mut(len)) {
            let (re_a, re_b) = re.split_at_mut(half);
            let (im_a, im_b) = im.split_at_mut(half);
            for k in 0..half {
                let (wr, wi) = (cos[k * stride], sin[k * stride]);
                let tr = re_b[k] * wr - im_b[k] * wi;
                let ti = re_b[k] * wi + im_b[k] * wr;
                re_b[k] = re_a[k] - tr;
                im_b[k] = im_a[k] - ti;
                re_a[k] += tr;
                im_a[k] += ti;
            }
        }
        len <<= 1;
    }
}
