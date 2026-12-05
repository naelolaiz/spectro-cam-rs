use egui::{ComboBox, Context, Slider};
use log::debug;
use nokhwa::utils::{
    CameraControl, ControlValueDescription, ControlValueSetter, KnownCameraControl,
};

fn default_setter(desc: &ControlValueDescription) -> Option<ControlValueSetter> {
    match desc {
        ControlValueDescription::IntegerRange { default, .. } => {
            Some(ControlValueSetter::Integer(*default))
        }
        ControlValueDescription::FloatRange { default, .. } => {
            Some(ControlValueSetter::Float(*default))
        }
        ControlValueDescription::Boolean { default, .. } => {
            Some(ControlValueSetter::Boolean(*default))
        }
        ControlValueDescription::Enum { default, .. } => {
            Some(ControlValueSetter::EnumValue(*default))
        }
        _ => None,
    }
}

pub struct CameraControlWindow {}

impl CameraControlWindow {
    pub fn new() -> Self {
        Self {}
    }

    /// Renders the camera control window and returns a vector of changed controls.
    pub fn update(
        &mut self,
        ctx: &Context,
        show_window: &mut bool,
        camera_controls: &[CameraControl],
    ) -> Vec<(KnownCameraControl, ControlValueSetter)> {
        let mut changed_controls = vec![];
        egui::Window::new("Camera Controls")
            .open(show_window)
            .show(ctx, |ui| {
                if !camera_controls.is_empty() && ui.button("Reset All").clicked() {
                    for ctrl in camera_controls {
                        if let Some(setter) = default_setter(ctrl.description()) {
                            changed_controls.push((ctrl.control(), setter));
                        }
                    }
                }
                for ctrl in camera_controls {
                    let mut value_setter = None;
                    match ctrl.value() {
                        ControlValueSetter::Integer(mut value) => {
                            if let ControlValueDescription::IntegerRange {
                                min,
                                max,
                                value: _,
                                step,
                                default,
                            } = ctrl.description()
                            {
                                ui.horizontal(|ui| {
                                    if ui.button("Reset").clicked() {
                                        value_setter = Some(ControlValueSetter::Integer(*default));
                                    }
                                    if *min <= *max
                                        && ui
                                            .add(
                                                Slider::new(&mut value, *min..=*max)
                                                    .step_by(*step as f64)
                                                    .text(ctrl.name()),
                                            )
                                            .changed()
                                    {
                                        value_setter = Some(ControlValueSetter::Integer(value));
                                    }
                                });
                            }
                        }
                        ControlValueSetter::Float(mut value) => {
                            if let ControlValueDescription::FloatRange {
                                min,
                                max,
                                value: _,
                                step,
                                default,
                            } = ctrl.description()
                            {
                                ui.horizontal(|ui| {
                                    if ui.button("Reset").clicked() {
                                        value_setter = Some(ControlValueSetter::Float(*default));
                                    }
                                    if *min <= *max {
                                        let mut slider =
                                            Slider::new(&mut value, *min..=*max).text(ctrl.name());
                                        if *step > 0.0 {
                                            slider = slider.step_by(*step);
                                        }
                                        if ui.add(slider).changed() {
                                            value_setter = Some(ControlValueSetter::Float(value));
                                        }
                                    }
                                });
                            }
                        }
                        ControlValueSetter::Boolean(mut value) => {
                            if let ControlValueDescription::Boolean { default, .. } =
                                ctrl.description()
                            {
                                ui.horizontal(|ui| {
                                    if ui.button("Reset").clicked() {
                                        value_setter = Some(ControlValueSetter::Boolean(*default));
                                    }
                                    if ui.checkbox(&mut value, ctrl.name()).changed() {
                                        value_setter = Some(ControlValueSetter::Boolean(value))
                                    }
                                });
                            }
                        }
                        ControlValueSetter::EnumValue(mut value) => {
                            if let ControlValueDescription::Enum {
                                possible, default, ..
                            } = ctrl.description()
                            {
                                ui.horizontal(|ui| {
                                    if ui.button("Reset").clicked() {
                                        value_setter =
                                            Some(ControlValueSetter::EnumValue(*default));
                                    }
                                    ComboBox::from_label(ctrl.name())
                                        .selected_text(format!("{value}"))
                                        .show_ui(ui, |ui| {
                                            for &opt in possible {
                                                if ui
                                                    .selectable_value(
                                                        &mut value,
                                                        opt,
                                                        format!("{opt}"),
                                                    )
                                                    .changed()
                                                {
                                                    value_setter =
                                                        Some(ControlValueSetter::EnumValue(value));
                                                }
                                            }
                                        });
                                });
                            }
                        }
                        control => {
                            debug!("Control that cannot be represented: {control:?}");
                        }
                    };
                    if let Some(value_setter) = value_setter {
                        changed_controls.push((ctrl.control(), value_setter));
                    };
                }
            });
        changed_controls
    }
}
