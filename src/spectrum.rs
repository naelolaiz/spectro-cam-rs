use crate::config::{
    Linearize, ReferenceConfig, SpectrometerConfig, SpectrumCalibration, SpectrumPoint,
};
use biquad::{
    Biquad, Coefficients, DirectForm2Transposed, Hertz, Q_BUTTERWORTH_F32, ToHertz, Type,
};
use flume::{Receiver, Sender, TrySendError};
use image::{ImageBuffer, Pixel, Rgb};
use log::trace;
use nalgebra::{Dyn, OMatrix, U3, U4};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

pub type SpectrumRgb = OMatrix<f32, U3, Dyn>;
pub type Spectrum = OMatrix<f32, U4, Dyn>;

#[derive(Serialize, Deserialize, Debug, PartialEq, Clone, Copy, Default)]
pub struct SpectrumExportPoint {
    pub wavelength: f32,
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub sum: f32,
}

pub struct SpectrumCalculator {
    window_rx: Receiver<ImageBuffer<Rgb<u8>, Vec<u8>>>,
    spectrum_tx: Sender<SpectrumRgb>,
}

impl SpectrumCalculator {
    pub fn new(
        window_rx: Receiver<ImageBuffer<Rgb<u8>, Vec<u8>>>,
        spectrum_tx: Sender<SpectrumRgb>,
    ) -> Self {
        SpectrumCalculator {
            window_rx,
            spectrum_tx,
        }
    }

    pub fn run(&mut self) {
        while let Ok(window) = self.window_rx.recv() {
            trace!("Got window {}x{}", window.width(), window.height());
            let spectrum = Self::process_window(&window);

            if let Err(TrySendError::Disconnected(_)) = self.spectrum_tx.try_send(spectrum) {
                break;
            }
        }
        log::debug!("SpectrumCalculator thread exiting");
    }

    pub fn process_window(window: &ImageBuffer<Rgb<u8>, Vec<u8>>) -> SpectrumRgb {
        let columns = window.width() as usize;
        let rows = window.height();
        if columns == 0 || rows == 0 {
            return SpectrumRgb::zeros(columns);
        }
        let max_value = (rows * u8::MAX as u32 * 3) as f32;

        let mut acc = SpectrumRgb::zeros(columns);
        for row in window.rows() {
            for (x, pixel) in row.enumerate() {
                let channels = pixel.channels();
                acc[(0, x)] += channels[0] as f32;
                acc[(1, x)] += channels[1] as f32;
                acc[(2, x)] += channels[2] as f32;
            }
        }
        acc / max_value
    }
}

pub struct SpectrumContainer {
    spectrum: Spectrum,
    spectrum_buffer: VecDeque<SpectrumRgb>,
    zero_reference: Option<Spectrum>,
    spectrum_rx: Receiver<SpectrumRgb>,
}

impl SpectrumContainer {
    pub fn new(spectrum_rx: Receiver<SpectrumRgb>) -> Self {
        SpectrumContainer {
            spectrum: Spectrum::zeros(0),
            spectrum_buffer: VecDeque::with_capacity(100),
            zero_reference: None,
            spectrum_rx,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.spectrum.ncols() == 0
    }

    pub fn len(&self) -> usize {
        self.spectrum.ncols()
    }

    pub fn clear_buffer(&mut self) {
        self.spectrum_buffer.clear();
    }

    pub fn update(&mut self, config: &SpectrometerConfig) {
        while let Ok(spectrum) = self.spectrum_rx.try_recv() {
            trace!(
                "Got spectrum with {} columns and {} rows",
                spectrum.ncols(),
                spectrum.nrows()
            );
            self.update_spectrum(spectrum, config);
        }
    }

    pub fn update_spectrum(&mut self, spectrum: SpectrumRgb, config: &SpectrometerConfig) {
        let ncols = spectrum.ncols();

        // Clear buffer and zero reference on dimension change
        if let Some(s) = self.spectrum_buffer.front()
            && s.ncols() != ncols
        {
            self.spectrum_buffer.clear();
        }
        if let Some(zero_ref) = &self.zero_reference
            && zero_ref.ncols() != ncols
        {
            self.zero_reference = None;
        }

        self.spectrum_buffer.push_front(spectrum);
        self.recompute(config);
    }

    /// Recomputes the processed spectrum from the buffered raw frames using the current config.
    pub fn recompute(&mut self, config: &SpectrometerConfig) {
        self.spectrum_buffer
            .truncate(config.postprocessing_config.spectrum_buffer_size.max(1));

        let Some(first) = self.spectrum_buffer.front() else {
            return;
        };
        let ncols = first.ncols();

        let mut combined_buffer = SpectrumRgb::zeros(ncols);
        if config.spectrum_calibration.linearize != Linearize::Off {
            for frame in &self.spectrum_buffer {
                for (dst, &src) in combined_buffer.iter_mut().zip(frame.iter()) {
                    *dst += config.spectrum_calibration.linearize.linearize(src);
                }
            }
        } else {
            for frame in &self.spectrum_buffer {
                combined_buffer += frame;
            }
        }
        combined_buffer /= self.spectrum_buffer.len() as f32;

        combined_buffer.set_row(
            0,
            &(combined_buffer.row(0) * config.spectrum_calibration.gain_r),
        );
        combined_buffer.set_row(
            1,
            &(combined_buffer.row(1) * config.spectrum_calibration.gain_g),
        );
        combined_buffer.set_row(
            2,
            &(combined_buffer.row(2) * config.spectrum_calibration.gain_b),
        );

        let mut current_spectrum = Spectrum::from_rows(&[
            combined_buffer.row(0).clone_owned(),
            combined_buffer.row(1).clone_owned(),
            combined_buffer.row(2).clone_owned(),
            // If calibration against a reference is active, scale accordingly.
            // See "Calibration with imported reference" in the README.
            if config.spectrum_calibration.scaling.is_some() {
                let mut sum = combined_buffer.row_sum();
                sum.iter_mut().enumerate().for_each(|(i, v)| {
                    *v *= config.spectrum_calibration.get_scaling_factor_from_index(i);
                });
                sum / 3.
            } else {
                combined_buffer.row_sum() / 3.
            },
        ]);

        if config.postprocessing_config.spectrum_filter_active {
            let cutoff = config
                .postprocessing_config
                .spectrum_filter_cutoff
                .clamp(0.001, 0.999);
            let fs: Hertz<f32> = 2.0.hz();
            let f0: Hertz<f32> = cutoff.hz();

            match Coefficients::<f32>::from_params(Type::LowPass, fs, f0, Q_BUTTERWORTH_F32) {
                Ok(coeffs) => {
                    for mut channel in current_spectrum.row_iter_mut() {
                        let mut biquad = DirectForm2Transposed::<f32>::new(coeffs);
                        // Filter can make value negative so clamp to zero.
                        for sample in channel.iter_mut() {
                            *sample = biquad.run(*sample).max(0.0);
                        }
                        // Apply filter in reverse to compensate phase error
                        for sample in channel.iter_mut().rev() {
                            *sample = biquad.run(*sample).max(0.0);
                        }
                    }
                }
                Err(e) => {
                    log::warn!("Could not compute low-pass filter coefficients: {e:?}");
                }
            }
        }

        if let Some(zero_reference) = self.zero_reference.as_ref()
            && zero_reference.ncols() == ncols
        {
            current_spectrum -= zero_reference;
        }

        self.spectrum = current_spectrum;
    }

    pub fn spectrum_to_peaks_and_dips(
        &self,
        peaks: bool,
        config: &SpectrometerConfig,
    ) -> Vec<SpectrumPoint> {
        let mut peaks_dips = Vec::new();

        let spectrum: Vec<_> = self.spectrum.row(3).iter().cloned().collect();

        let find_window = config.view_config.peaks_dips_find_window.max(1);
        let windows_size = find_window * 2 + 1;
        let mid_index = (windows_size - 1) / 2;

        for (i, win) in spectrum.as_slice().windows(windows_size).enumerate() {
            let (lower, upper) = win.split_at(mid_index);
            let mid = win[mid_index];

            let is_extremum = if peaks {
                lower.iter().all(|&v| v <= mid) && upper[1..].iter().all(|&v| v < mid)
            } else {
                lower.iter().all(|&v| v >= mid) && upper[1..].iter().all(|&v| v > mid)
            };

            if is_extremum {
                peaks_dips.push(SpectrumPoint {
                    wavelength: config
                        .spectrum_calibration
                        .get_wavelength_from_index(i + mid_index),
                    value: mid,
                })
            }
        }

        let mut filtered_peaks_dips = Vec::new();

        let window = config.view_config.peaks_dips_unique_window;

        for peak_dip in &peaks_dips {
            let best = peaks_dips
                .iter()
                .filter(|sp| {
                    sp.wavelength > peak_dip.wavelength - window / 2.
                        && sp.wavelength < peak_dip.wavelength + window / 2.
                })
                .map(|sp| sp.value)
                .reduce(if peaks { f32::max } else { f32::min });

            if let Some(best) = best
                && peak_dip.value == best
                && !filtered_peaks_dips.iter().any(|existing: &SpectrumPoint| {
                    (existing.wavelength - peak_dip.wavelength).abs() < window / 2.
                })
            {
                filtered_peaks_dips.push(*peak_dip);
            }
        }
        filtered_peaks_dips
    }

    pub fn get_spectrum_channel(
        &self,
        channel_index: usize,
        config: &SpectrometerConfig,
    ) -> Vec<SpectrumPoint> {
        let calibration = &config.spectrum_calibration;
        self.spectrum
            .row(channel_index)
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let wavelength = calibration.get_wavelength_from_index(i);
                let value = *p;
                SpectrumPoint { wavelength, value }
            })
            .collect()
    }

    /// Update the scaling factors in `calibration` to make the current spectrum match the
    /// reference values in `reference_config`.
    pub fn set_calibration(
        &self,
        calibration: &mut SpectrumCalibration,
        reference_config: &ReferenceConfig,
    ) {
        calibration.scaling = Some(
            self.spectrum
                .row(3)
                .iter()
                .enumerate()
                .map(|(i, &v)| {
                    let wavelength = calibration.get_wavelength_from_index(i);
                    let ref_value = reference_config
                        .get_value_at_wavelength(wavelength)
                        .unwrap_or(0.0);
                    if v > f32::EPSILON && ref_value.is_finite() {
                        let factor = ref_value / v;
                        if factor.is_finite() { factor } else { 0.0 }
                    } else {
                        0.0
                    }
                })
                .collect(),
        );
    }

    pub fn has_zero_reference(&self) -> bool {
        self.zero_reference.is_some()
    }

    pub fn set_zero_reference(&mut self) {
        self.zero_reference = Some(self.spectrum.clone());
    }

    pub fn clear_zero_reference(&mut self) {
        self.zero_reference = None;
    }

    pub fn write_to_csv(
        &self,
        path: &str,
        calibration: &SpectrumCalibration,
    ) -> Result<(), String> {
        let mut writer = csv::Writer::from_path(path).map_err(|e| e.to_string())?;
        for p in self.spectrum_to_point_vec(calibration) {
            writer.serialize(p).map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn spectrum_to_point_vec(&self, calibration: &SpectrumCalibration) -> Vec<SpectrumExportPoint> {
        self.spectrum
            .column_iter()
            .enumerate()
            .map(|(i, p)| {
                let x = calibration.get_wavelength_from_index(i);
                SpectrumExportPoint {
                    wavelength: x,
                    r: p[0],
                    g: p[1],
                    b: p[2],
                    sum: p[3],
                }
            })
            .collect()
    }

    pub fn get_spectrum_max_value(&self) -> Option<f32> {
        self.spectrum.iter().cloned().reduce(f32::max)
    }

    pub fn get_channel_max_value(&self, channel_index: usize) -> Option<f32> {
        self.spectrum
            .row(channel_index)
            .iter()
            .copied()
            .reduce(f32::max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rstest::*;

    #[fixture]
    fn spectrum_container() -> SpectrumContainer {
        let (_tx, rx) = flume::unbounded();
        SpectrumContainer::new(rx)
    }

    #[fixture]
    fn config() -> SpectrometerConfig {
        SpectrometerConfig::default()
    }

    #[rstest]
    fn buffer_size(mut spectrum_container: SpectrumContainer, config: SpectrometerConfig) {
        spectrum_container.update_spectrum(SpectrumRgb::from_element(1000, 0.5), &config);
        spectrum_container.update_spectrum(SpectrumRgb::from_element(1000, 0.75), &config);

        assert_eq!(spectrum_container.spectrum_buffer.len(), 2);

        for _ in 0..100 {
            spectrum_container.update_spectrum(SpectrumRgb::from_element(1000, 0.5), &config);
            assert!(
                spectrum_container.spectrum_buffer.len()
                    <= config.postprocessing_config.spectrum_buffer_size
            );
        }

        assert_eq!(
            spectrum_container.spectrum_buffer.len(),
            config.postprocessing_config.spectrum_buffer_size
        );
    }

    #[rstest]
    fn get_spectrum_max_value(
        mut spectrum_container: SpectrumContainer,
        config: SpectrometerConfig,
    ) {
        spectrum_container.update_spectrum(SpectrumRgb::from_element(1000, 0.5), &config);

        assert_eq!(spectrum_container.get_spectrum_max_value(), Some(0.5));
    }

    #[test]
    fn process_window_averages_rgb_and_handles_empty() {
        let empty = ImageBuffer::<Rgb<u8>, Vec<u8>>::new(0, 0);
        let empty_spec = SpectrumCalculator::process_window(&empty);
        assert_eq!(empty_spec.ncols(), 0);

        let mut img = ImageBuffer::new(2, 2);
        img.put_pixel(0, 0, Rgb([255, 0, 0]));
        img.put_pixel(0, 1, Rgb([0, 255, 0]));
        img.put_pixel(1, 0, Rgb([0, 0, 255]));
        img.put_pixel(1, 1, Rgb([255, 255, 255]));

        let spec = SpectrumCalculator::process_window(&img);
        let denom = (2 * u8::MAX as u32 * 3) as f32;
        assert_eq!(spec.ncols(), 2);
        assert!((spec[(0, 0)] - 255.0 / denom).abs() < f32::EPSILON);
        assert!((spec[(1, 0)] - 255.0 / denom).abs() < f32::EPSILON);
        assert!((spec[(2, 0)] - 0.0).abs() < f32::EPSILON);
        assert!((spec[(0, 1)] - 255.0 / denom).abs() < f32::EPSILON);
        assert!((spec[(1, 1)] - 255.0 / denom).abs() < f32::EPSILON);
        assert!((spec[(2, 1)] - 510.0 / denom).abs() < f32::EPSILON);
    }

    #[rstest]
    fn low_pass_filter_max_cutoff_does_not_panic(
        mut spectrum_container: SpectrumContainer,
        mut config: SpectrometerConfig,
    ) {
        config.postprocessing_config.spectrum_filter_active = true;
        for cutoff in [1.0, 2.0] {
            config.postprocessing_config.spectrum_filter_cutoff = cutoff;
            spectrum_container.update_spectrum(SpectrumRgb::from_element(100, 0.5), &config);
            assert!(
                spectrum_container
                    .spectrum
                    .iter()
                    .all(|v| v.is_finite() && *v >= 0.0)
            );
        }
    }

    #[rstest]
    fn zero_reference_cleared_on_dimension_change_after_clear_buffer(
        mut spectrum_container: SpectrumContainer,
        config: SpectrometerConfig,
    ) {
        spectrum_container.update_spectrum(SpectrumRgb::from_element(100, 0.5), &config);
        spectrum_container.set_zero_reference();
        assert!(spectrum_container.has_zero_reference());

        spectrum_container.clear_buffer();
        spectrum_container.update_spectrum(SpectrumRgb::from_element(200, 0.5), &config);

        assert!(!spectrum_container.has_zero_reference());
        assert_eq!(spectrum_container.spectrum.ncols(), 200);
    }

    #[rstest]
    fn set_calibration_handles_zero_intensity(
        mut spectrum_container: SpectrumContainer,
        mut config: SpectrometerConfig,
    ) {
        config.reference_config.reference = Some(vec![
            SpectrumPoint {
                wavelength: 400.0,
                value: 1.0,
            },
            SpectrumPoint {
                wavelength: 700.0,
                value: 1.0,
            },
        ]);
        let mut input = SpectrumRgb::from_element(10, 0.5);
        input.set_column(0, &nalgebra::Vector3::new(0.0, 0.0, 0.0));
        spectrum_container.update_spectrum(input, &config);

        spectrum_container
            .set_calibration(&mut config.spectrum_calibration, &config.reference_config);
        let scaling = config.spectrum_calibration.scaling.as_ref().unwrap();
        assert_eq!(scaling[0], 0.0);
        assert!(scaling.iter().all(|v| v.is_finite()));
    }

    #[rstest]
    fn recompute_updates_live_without_new_frames(
        mut spectrum_container: SpectrumContainer,
        mut config: SpectrometerConfig,
    ) {
        spectrum_container.update_spectrum(SpectrumRgb::from_element(10, 0.5), &config);
        let initial_r = spectrum_container.spectrum[(0, 0)];
        assert!((initial_r - 0.5).abs() < f32::EPSILON);

        config.spectrum_calibration.gain_r = 2.0;
        spectrum_container.recompute(&config);
        assert!((spectrum_container.spectrum[(0, 0)] - 1.0).abs() < f32::EPSILON);

        config.spectrum_calibration.gain_r = 1.0;
        config.spectrum_calibration.linearize = Linearize::SRgb;
        spectrum_container.recompute(&config);
        assert!(spectrum_container.spectrum[(0, 0)] < initial_r);

        config.spectrum_calibration.linearize = Linearize::Off;
        config.postprocessing_config.spectrum_filter_active = true;
        config.postprocessing_config.spectrum_filter_cutoff = 0.25;
        spectrum_container.recompute(&config);
        assert!(spectrum_container.spectrum[(0, 0)].is_finite());

        config.postprocessing_config.spectrum_filter_active = false;
        spectrum_container.recompute(&config);
        spectrum_container.set_zero_reference();
        spectrum_container.recompute(&config);
        assert!(spectrum_container.spectrum[(3, 0)].abs() < 1e-6);
    }

    #[rstest]
    fn peaks_and_dips_detects_flat_top_and_ignores_flat_baseline(
        mut spectrum_container: SpectrumContainer,
        mut config: SpectrometerConfig,
    ) {
        config.view_config.peaks_dips_find_window = 1;
        spectrum_container.update_spectrum(SpectrumRgb::from_element(10, 0.0), &config);
        assert!(
            spectrum_container
                .spectrum_to_peaks_and_dips(true, &config)
                .is_empty()
        );
        assert!(
            spectrum_container
                .spectrum_to_peaks_and_dips(false, &config)
                .is_empty()
        );

        let vals = [0.1_f32, 0.3, 0.8, 1.0, 1.0, 0.8, 0.3, 0.1];
        spectrum_container.clear_buffer();
        spectrum_container.update_spectrum(SpectrumRgb::from_fn(8, |_, j| vals[j]), &config);

        let peaks = spectrum_container.spectrum_to_peaks_and_dips(true, &config);
        assert_eq!(peaks.len(), 1);
        assert!((peaks[0].value - 1.0).abs() < 1e-6);

        config.view_config.peaks_dips_unique_window = 0.0;
        let _ = spectrum_container.spectrum_to_peaks_and_dips(true, &config);
    }
}
