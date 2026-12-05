use crate::config::{GainPresets, Linearize};
use crate::spectrum;
use egui::{Button, ComboBox, Context, Slider};

pub struct CalibrationWindow {}

impl CalibrationWindow {
    pub fn new() -> Self {
        Self {}
    }

    pub fn update(
        &mut self,
        ctx: &Context,
        config: &mut crate::config::SpectrometerConfig,
        spectrum_container: &mut spectrum::SpectrumContainer,
    ) {
        let mut recompute = false;
        egui::Window::new("Calibration")
            .open(&mut config.view_config.show_calibration_window)
            .show(ctx, |ui| {
                let max_low_wavelength = config
                    .spectrum_calibration
                    .high
                    .wavelength
                    .saturating_sub(1)
                    .max(200);
                ui.add(
                    Slider::new(
                        &mut config.spectrum_calibration.low.wavelength,
                        200..=max_low_wavelength,
                    )
                    .text("Low Wavelength"),
                );
                ui.add(
                    Slider::new(
                        &mut config.spectrum_calibration.low.index,
                        0..=config.spectrum_calibration.high.index.saturating_sub(1),
                    )
                    .text("Low Index"),
                );

                ui.add(
                    Slider::new(
                        &mut config.spectrum_calibration.high.wavelength,
                        (config.spectrum_calibration.low.wavelength + 1)..=2000,
                    )
                    .text("High Wavelength"),
                );
                let max_high_index = (config.image_config.window.size.x as usize)
                    .max(config.spectrum_calibration.low.index + 1);
                ui.add(
                    Slider::new(
                        &mut config.spectrum_calibration.high.index,
                        (config.spectrum_calibration.low.index + 1)..=max_high_index,
                    )
                    .text("High Index"),
                );
                let delta = config.spectrum_calibration.get_wavelength_delta();
                ui.label(format!("Dispersion: {delta:.3} nm/px"));
                if !spectrum_container.is_empty() {
                    let min_wl = config.spectrum_calibration.get_wavelength_from_index(0);
                    let max_wl = config
                        .spectrum_calibration
                        .get_wavelength_from_index(spectrum_container.len() - 1);
                    ui.label(format!("Range: {min_wl:.1} – {max_wl:.1} nm"));
                }
                ui.separator();

                let mut recompute_local = false;
                ComboBox::from_label("Linearize")
                    .selected_text(config.spectrum_calibration.linearize.to_string())
                    .show_ui(ui, |ui| {
                        let mut changed = false;
                        changed |= ui
                            .selectable_value(
                                &mut config.spectrum_calibration.linearize,
                                Linearize::Off,
                                Linearize::Off.to_string(),
                            )
                            .changed();
                        changed |= ui
                            .selectable_value(
                                &mut config.spectrum_calibration.linearize,
                                Linearize::Rec601,
                                Linearize::Rec601.to_string(),
                            )
                            .changed();
                        changed |= ui
                            .selectable_value(
                                &mut config.spectrum_calibration.linearize,
                                Linearize::Rec709,
                                Linearize::Rec709.to_string(),
                            )
                            .changed();
                        changed |= ui
                            .selectable_value(
                                &mut config.spectrum_calibration.linearize,
                                Linearize::SRgb,
                                Linearize::SRgb.to_string(),
                            )
                            .changed();

                        if changed {
                            recompute_local = true;
                        }
                    });
                recompute |= recompute_local;
                recompute |= ui
                    .add(
                        Slider::new(&mut config.spectrum_calibration.gain_r, 0.0..=10.)
                            .text("Gain R"),
                    )
                    .changed();
                recompute |= ui
                    .add(
                        Slider::new(&mut config.spectrum_calibration.gain_g, 0.0..=10.)
                            .text("Gain G"),
                    )
                    .changed();
                recompute |= ui
                    .add(
                        Slider::new(&mut config.spectrum_calibration.gain_b, 0.0..=10.)
                            .text("Gain B"),
                    )
                    .changed();

                ui.horizontal(|ui| {
                    let unity_button = ui.button(GainPresets::Unity.to_string());
                    if unity_button.clicked() {
                        config
                            .spectrum_calibration
                            .set_gain_preset(GainPresets::Unity);
                        recompute = true;
                    }
                    let srgb_button = ui.button(GainPresets::SRgb.to_string());
                    if srgb_button.clicked() {
                        config
                            .spectrum_calibration
                            .set_gain_preset(GainPresets::SRgb);
                        recompute = true;
                    }
                    let rec601_button = ui.button(GainPresets::Rec601.to_string());
                    if rec601_button.clicked() {
                        config
                            .spectrum_calibration
                            .set_gain_preset(GainPresets::Rec601);
                        recompute = true;
                    }
                    let rec709_button = ui.button(GainPresets::Rec709.to_string());
                    if rec709_button.clicked() {
                        config
                            .spectrum_calibration
                            .set_gain_preset(GainPresets::Rec709);
                        recompute = true;
                    }
                });

                ui.separator();
                // Reference calibration settings. See readme for more information.
                let set_calibration_button = ui.add_enabled(
                    config.reference_config.reference.is_some()
                        && config.spectrum_calibration.scaling.is_none(),
                    Button::new("Set Reference as Calibration"),
                );
                if set_calibration_button.clicked() {
                    spectrum_container.set_calibration(
                        &mut config.spectrum_calibration,
                        &config.reference_config,
                    );
                    recompute = true;
                };
                let delete_calibration_button = ui.add_enabled(
                    config.spectrum_calibration.scaling.is_some(),
                    Button::new("Delete Calibration"),
                );
                if delete_calibration_button.clicked() {
                    config.spectrum_calibration.scaling = None;
                    recompute = true;
                };

                ui.separator();
                let set_zero_button = ui.add_enabled(
                    !spectrum_container.has_zero_reference(),
                    Button::new("Set Current As Zero Reference"),
                );
                if set_zero_button.clicked() {
                    spectrum_container.set_zero_reference();
                    recompute = true;
                }
                let clear_zero_button = ui.add_enabled(
                    spectrum_container.has_zero_reference(),
                    Button::new("Clear Zero Reference"),
                );
                if clear_zero_button.clicked() {
                    spectrum_container.clear_zero_reference();
                    recompute = true;
                }
            });
        if recompute {
            spectrum_container.recompute(config);
        }
    }
}
