//! Stereo-linked microphone dynamics and complementary three-band equalizer.
//! Coefficients are calculated outside the sample loop. All filter state is inline.
use super::audio::SAMPLE_RATE;

pub(super) struct MicFilters {
    low: [f32; 2],
    mid_low: [f32; 2],
    crossover: [f32; 2],
    gain: [f32; 3],
    target: [f32; 3],
    peak: f32,
    threshold: Option<f32>,
    expander: bool,
    open: bool,
    envelope: f32,
    peak_decay: f32,
    attack: f32,
    release: f32,
}

impl Default for MicFilters {
    fn default() -> Self {
        let pole = |hz: f32| 1.0 - (-std::f32::consts::TAU * hz / SAMPLE_RATE as f32).exp();
        let decay = |ms: f32| (-1000.0 / (ms * SAMPLE_RATE as f32)).exp();
        Self {
            low: [0.0; 2],
            mid_low: [0.0; 2],
            crossover: [pole(200.0), pole(4000.0)],
            gain: [1.0; 3],
            target: [1.0; 3],
            peak: 0.0,
            threshold: None,
            expander: false,
            open: true,
            envelope: 1.0,
            peak_decay: decay(45.0),
            attack: 1.0 - decay(3.0),
            release: 1.0 - decay(80.0),
        }
    }
}

impl MicFilters {
    pub fn configure(&mut self, eq: [i8; 3], threshold: Option<i8>, expander: bool) {
        let gain = |db: i8| 10f32.powf(f32::from(db) / 20.0);
        self.target = eq.map(|db| gain(db.clamp(-12, 12)));
        let threshold = threshold.map(|db| gain(db.clamp(-75, -15)));
        if self.threshold != threshold || self.expander != expander {
            self.threshold = threshold;
            self.expander = expander;
            self.reset();
        }
    }

    pub fn reset(&mut self) {
        self.low = [0.0; 2];
        self.mid_low = [0.0; 2];
        self.peak = 0.0;
        self.open = self.threshold.is_none();
        self.envelope = if self.open { 1.0 } else { 0.0 };
        self.gain = self.target;
    }

    pub fn process(&mut self, frames: &mut [[f32; 2]]) {
        if self.threshold.is_none() && self.target == [1.0; 3] && self.gain == self.target {
            return;
        }
        for frame in frames {
            if let Some(threshold) = self.threshold {
                let peak = frame[0].abs().max(frame[1].abs());
                self.peak = peak.max(self.peak * self.peak_decay);
                // Hysteresis closes the gate 6 dB below its opening threshold.
                self.open = self.peak
                    >= if self.open {
                        threshold * 0.5
                    } else {
                        threshold
                    };
                let desired = if self.expander {
                    (self.peak / threshold).min(1.0)
                } else if self.open {
                    1.0
                } else {
                    0.0
                };
                let k = if desired > self.envelope {
                    self.attack
                } else {
                    self.release
                };
                self.envelope += (desired - self.envelope) * k;
            }
            for (g, t) in self.gain.iter_mut().zip(self.target) {
                *g += self.attack * (t - *g);
                if (*g - t).abs() < 0.0001 {
                    *g = t;
                }
            }
            for (c, x) in frame.iter_mut().enumerate() {
                self.low[c] += self.crossover[0] * (*x - self.low[c]);
                self.mid_low[c] += self.crossover[1] * (*x - self.mid_low[c]);
                let bands = [
                    self.low[c],
                    self.mid_low[c] - self.low[c],
                    *x - self.mid_low[c],
                ];
                *x = self.envelope
                    * (bands[0] * self.gain[0] + bands[1] * self.gain[1] + bands[2] * self.gain[2]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn neutral_is_exact_and_gate_is_stereo_linked() {
        let mut fx = MicFilters::default();
        let mut frames = [[0.1, 0.001]; 4096];
        fx.process(&mut frames);
        assert_eq!(frames, [[0.1, 0.001]; 4096]);
        fx.configure([0; 3], Some(-40), false);
        fx.process(&mut frames);
        assert!(frames[4095][1] > 0.00099);
        fx.reset();
        frames.fill([0.001; 2]);
        fx.process(&mut frames);
        assert_eq!(frames[4095], [0.0; 2]);
        fx.configure([0; 3], Some(-40), true);
        frames.fill([0.001; 2]);
        fx.process(&mut frames);
        assert!((frames[4095][0] - 0.0001).abs() < 0.000002);
    }
    #[test]
    fn equalizer_boosts_selected_band_without_crossfeed() {
        for (i, hz) in [40.0, 1000.0, 14000.0].into_iter().enumerate() {
            let mut eq = [0; 3];
            eq[i] = 6;
            let mut fx = MicFilters::default();
            fx.configure(eq, None, false);
            let mut wave: Vec<_> = (0..4800)
                .map(|n| {
                    [
                        (std::f32::consts::TAU * n as f32 * hz / SAMPLE_RATE as f32).sin(),
                        0.0,
                    ]
                })
                .collect();
            fx.process(&mut wave);
            let out = &wave[2400..];
            let gain = (out.iter().map(|x| x[0] * x[0]).sum::<f32>() / 1200.0).sqrt();
            assert!(gain > 1.6 && gain < 2.1, "{hz} Hz gain {gain}");
            assert!(out.iter().all(|x| x[1] == 0.0));
        }
    }
}
