use rubato::{FftFixedIn, Resampler};
use std::time::Duration;

// Make this a constant you can tweak
const RESAMPLER_CHUNK_SIZE: usize = 1024;

pub struct FrameResampler {
    resampler: Option<FftFixedIn<f32>>,
    chunk_in: usize,
    in_buf: Vec<f32>,
    frame_samples: usize,
    pending: Vec<f32>,
    /// Kōrero 1.58: output samples still to drop (the resampler's delay).
    skip: usize,
    /// Kōrero 1.58: the delay was dropped at the start, so lush_exact
    /// returns it at the end.
    aligned: bool,
    /// Kōrero 1.58: input samples taken and resampler output produced so
    /// far, so lush_exact knows exactly how much output is still owed.
    fed: u64,
    produced: u64,
    ratio: f64,
}

impl FrameResampler {
    pub fn new(in_hz: usize, out_hz: usize, frame_dur: Duration) -> Self {
        let frame_samples = ((out_hz as f64 * frame_dur.as_secs_f64()).round()) as usize;
        assert!(frame_samples > 0, "frame duration too short");

        // Use fixed chunk size instead of GCD-based
        let chunk_in = RESAMPLER_CHUNK_SIZE;

        let resampler = (in_hz != out_hz).then(|| {
            FftFixedIn::<f32>::new(in_hz, out_hz, chunk_in, 1, 1)
                .expect("Failed to create resampler")
        });

        Self {
            resampler,
            chunk_in,
            in_buf: Vec::with_capacity(chunk_in),
            frame_samples,
            pending: Vec::with_capacity(frame_samples),
            skip: 0,
            aligned: false,
            fed: 0,
            produced: 0,
            ratio: out_hz as f64 / in_hz as f64,
        }
    }

    /// Kōrero 1.58: drop the resampler's start-up delay, so output sample n
    /// matches input time n. A meeting changing device mid-recording needs
    /// this, or every change would add the delay's worth of silence.
    pub fn aligned(mut self) -> Self {
        if let Some(r) = &self.resampler {
            self.skip = r.output_delay();
            self.aligned = true;
        }
        self
    }

    pub fn push(&mut self, mut src: &[f32], mut emit: impl FnMut(&[f32])) {
        if self.resampler.is_none() {
            self.emit_frames(src, &mut emit);
            return;
        }

        while !src.is_empty() {
            let space = self.chunk_in - self.in_buf.len();
            let take = space.min(src.len());
            self.in_buf.extend_from_slice(&src[..take]);
            self.fed += take as u64;
            src = &src[take..];

            if self.in_buf.len() == self.chunk_in {
                // let start = std::time::Instant::now();
                if let Ok(out) = self
                    .resampler
                    .as_mut()
                    .unwrap()
                    .process(&[&self.in_buf[..]], None)
                {
                    // let duration = start.elapsed();
                    // log::debug!("Resampler took: {:?}", duration);
                    self.produced += out[0].len() as u64;
                    self.emit_frames(&out[0], &mut emit);
                }
                self.in_buf.clear();
            }
        }
    }

    pub fn finish(&mut self, mut emit: impl FnMut(&[f32])) {
        // Process any remaining input samples
        if let Some(ref mut resampler) = self.resampler {
            if !self.in_buf.is_empty() {
                // Pad with zeros to reach chunk size
                self.in_buf.resize(self.chunk_in, 0.0);
                if let Ok(out) = resampler.process(&[&self.in_buf[..]], None) {
                    self.emit_frames(&out[0], &mut emit);
                }
            }
        }

        // Emit any remaining pending frame (padded with zeros)
        if !self.pending.is_empty() {
            self.pending.resize(self.frame_samples, 0.0);
            emit(&self.pending);
            self.pending.clear();
        }
    }

    /// Kōrero 1.58: like `finish`, but adds no padding. Only the output that
    /// matches real input is emitted, and the last frame may be short. A
    /// meeting uses this when it changes device, so the recording does not
    /// gain zeros that the clock did not pass (`finish` pads to a whole chunk
    /// and a whole frame).
    pub fn flush_exact(&mut self, mut emit: impl FnMut(&[f32])) {
        if let Some(ref mut resampler) = self.resampler {
            // All the output the real input is owed: its length at the new
            // rate, plus the delay when it was dropped at the start. The FFT
            // resampler holds back a block or two, so zero input pushes the
            // rest out; anything past the owed length is padding and dropped.
            let mut owed = (self.fed as f64 * self.ratio).round() as u64;
            if self.aligned {
                owed += resampler.output_delay() as u64;
            }
            let mut tail = Vec::new();
            for _ in 0..8 {
                if self.produced >= owed {
                    break;
                }
                self.in_buf.resize(self.chunk_in, 0.0);
                let Ok(out) = resampler.process(&[&self.in_buf[..]], None) else {
                    break;
                };
                self.in_buf.clear();
                let take = ((owed - self.produced) as usize).min(out[0].len());
                tail.extend_from_slice(&out[0][..take]);
                self.produced += out[0].len() as u64;
            }
            self.in_buf.clear();
            self.emit_frames(&tail, &mut emit);
        }
        if !self.pending.is_empty() {
            emit(&self.pending);
            self.pending.clear();
        }
    }
    fn emit_frames(&mut self, mut data: &[f32], emit: &mut impl FnMut(&[f32])) {
        if self.skip > 0 {
            let n = self.skip.min(data.len());
            data = &data[n..];
            self.skip -= n;
        }
        while !data.is_empty() {
            let space = self.frame_samples - self.pending.len();
            let take = space.min(data.len());
            self.pending.extend_from_slice(&data[..take]);
            data = &data[take..];

            if self.pending.len() == self.frame_samples {
                emit(&self.pending);
                self.pending.clear();
            }
        }
    }
}
