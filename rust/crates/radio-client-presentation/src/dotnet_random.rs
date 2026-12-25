//! `System.Random` avec une graine : le generateur soustractif de Knuth que .NET garde pour les graines (`Net5CompatSeedImpl`). Memes suites, au bit pres.

const BIG: i32 = i32::MAX;
const SEED: i32 = 161_803_398;

#[derive(Debug, Clone)]
pub struct DotnetRandom {
    seeds: [i32; 56],
    next: usize,
    next_p: usize,
}

impl DotnetRandom {
    pub fn new(seed: i32) -> Self {
        let mut seeds = [0i32; 56];
        let mut mj = SEED.wrapping_sub(seed.checked_abs().unwrap_or(BIG));
        let mut mk = 1i32;
        seeds[55] = mj;
        let mut ii = 0;
        for _ in 1..55 {
            ii += 21;
            if ii >= 55 {
                ii -= 55;
            }
            seeds[ii] = mk;
            mk = mj.wrapping_sub(mk);
            if mk < 0 {
                mk = mk.wrapping_add(BIG);
            }
            mj = seeds[ii];
        }
        for _ in 1..5 {
            for i in 1..56 {
                let n = if i + 30 >= 55 { i + 30 - 55 } else { i + 30 };
                seeds[i] = seeds[i].wrapping_sub(seeds[1 + n]);
                if seeds[i] < 0 {
                    seeds[i] = seeds[i].wrapping_add(BIG);
                }
            }
        }
        DotnetRandom {
            seeds,
            next: 0,
            next_p: 21,
        }
    }

    /// `Next()` : de 0 a `i32::MAX` exclu.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> i32 {
        let after = |i: usize| if i >= 55 { 1 } else { i + 1 };
        self.next = after(self.next);
        self.next_p = after(self.next_p);
        let mut value = self.seeds[self.next].wrapping_sub(self.seeds[self.next_p]);
        if value == BIG {
            value -= 1;
        }
        if value < 0 {
            value = value.wrapping_add(BIG);
        }
        self.seeds[self.next] = value;
        value
    }

    /// `Next(maxValue)` ; un maximum negatif, que .NET refuse, vaut zero.
    pub fn next_max(&mut self, max: i32) -> i32 {
        (self.next_double() * f64::from(max.max(0))) as i32
    }

    /// `Next(minValue, maxValue)` ; des bornes inversees, que .NET refuse, donnent le minimum.
    pub fn next_range(&mut self, min: i32, max: i32) -> i32 {
        let range = (i64::from(max) - i64::from(min)).max(0);
        let sample = if range <= i64::from(BIG) {
            self.next_double()
        } else {
            self.large_range_sample()
        };
        ((sample * range as f64) as i64 + i64::from(min)) as i32
    }

    /// `NextDouble()` : de 0 a 1 exclu.
    pub fn next_double(&mut self) -> f64 {
        f64::from(self.next()) * (1.0 / f64::from(BIG))
    }

    /// Un indice de `0..len`, comme `Next(len)`.
    pub fn index(&mut self, len: usize) -> usize {
        self.next_max(i32::try_from(len).unwrap_or(BIG)) as usize
    }

    fn large_range_sample(&mut self) -> f64 {
        let value = self.next();
        let value = if self.next() % 2 == 0 { -value } else { value };
        (f64::from(value) + f64::from(BIG - 1)) / (2.0 * f64::from(BIG) - 1.0)
    }
}
