use std::cell::RefCell;
use std::rc::Rc;

use adw::prelude::*;
use gtk::cairo::Context;
use gtk4 as gtk;

#[derive(Debug, Clone)]
pub struct MetricCard {
    root: gtk::Box,
    icon: gtk::Image,
    value_label: gtk::Label,
    unit_label: gtk::Label,
    subtitle_label: gtk::Label,
    chip_label: gtk::Label,
}

impl MetricCard {
    pub fn new(title: &str) -> Self {
        let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
        root.add_css_class("metric-card");
        root.set_hexpand(true);

        let heading = gtk::Box::new(gtk::Orientation::Horizontal, 8);

        let icon = gtk::Image::new();
        icon.set_pixel_size(16);
        icon.add_css_class("metric-card-icon");
        icon.set_visible(false);

        let title_label = gtk::Label::new(Some(title));
        title_label.set_xalign(0.0);
        title_label.set_hexpand(true);
        title_label.add_css_class("metric-card-title");
        heading.append(&icon);
        heading.append(&title_label);

        let value_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        value_row.set_halign(gtk::Align::Start);
        value_row.set_valign(gtk::Align::End);

        let value_label = gtk::Label::new(Some("—"));
        value_label.set_xalign(0.0);
        value_label.add_css_class("metric-value");

        let unit_label = gtk::Label::new(None);
        unit_label.set_xalign(0.0);
        unit_label.add_css_class("metric-unit");
        unit_label.set_visible(false);

        value_row.append(&value_label);
        value_row.append(&unit_label);

        let subtitle_label = gtk::Label::new(None);
        subtitle_label.set_xalign(0.0);
        subtitle_label.set_wrap(true);
        subtitle_label.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        subtitle_label.set_max_width_chars(32);
        subtitle_label.add_css_class("metric-subtitle");
        subtitle_label.set_visible(false);

        let chip_label = gtk::Label::new(None);
        chip_label.set_xalign(0.0);
        chip_label.set_halign(gtk::Align::Start);
        chip_label.add_css_class("status-chip");
        chip_label.set_visible(false);

        root.append(&heading);
        root.append(&value_row);
        root.append(&subtitle_label);
        root.append(&chip_label);

        Self {
            root,
            icon,
            value_label,
            unit_label,
            subtitle_label,
            chip_label,
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.root
    }

    #[cfg(test)]
    pub fn displayed_value(&self) -> String {
        self.value_label.text().to_string()
    }

    #[cfg(test)]
    pub fn displayed_unit(&self) -> Option<String> {
        self.unit_label
            .is_visible()
            .then(|| self.unit_label.text().to_string())
    }

    #[cfg(test)]
    pub fn displayed_status(&self) -> Option<String> {
        self.chip_label
            .is_visible()
            .then(|| self.chip_label.text().to_string())
    }

    pub fn add_css_class(&self, class: &str) {
        self.root.add_css_class(class);
    }

    pub fn set_icon_name(&self, icon_name: &str) {
        self.icon.set_icon_name(Some(icon_name));
        self.icon.set_visible(true);
    }

    pub fn set_value(&self, value: impl AsRef<str>) {
        self.value_label.set_text(value.as_ref());
    }

    pub fn set_unit(&self, unit: Option<&str>) {
        if let Some(unit) = unit {
            self.unit_label.set_text(unit);
            self.unit_label.set_visible(true);
        } else {
            self.unit_label.set_visible(false);
            self.unit_label.set_text("");
        }
    }

    pub fn set_subtitle(&self, subtitle: Option<&str>) {
        if let Some(subtitle) = subtitle {
            self.subtitle_label.set_text(subtitle);
            self.subtitle_label.set_visible(true);
        } else {
            self.subtitle_label.set_text("");
            self.subtitle_label.set_visible(false);
        }
    }

    pub fn set_subtitle_width_chars(&self, width_chars: i32) {
        self.subtitle_label.set_max_width_chars(width_chars);
    }

    pub fn set_status_chip(&self, chip_text: Option<&str>) {
        for class in [
            "status-chip-success",
            "status-chip-info",
            "status-chip-warning",
            "status-chip-error",
        ] {
            self.chip_label.remove_css_class(class);
        }
        if let Some(chip_text) = chip_text {
            self.chip_label.set_text(chip_text);
            let normalized = chip_text.to_ascii_lowercase();
            let class = if normalized.contains("unavailable")
                || normalized.contains("error")
                || normalized.contains("disconnected")
            {
                "status-chip-error"
            } else if normalized.contains("warning") || normalized.contains("attention") {
                "status-chip-warning"
            } else if normalized.contains("available")
                || normalized.contains("connected")
                || normalized.contains("full")
            {
                "status-chip-success"
            } else {
                "status-chip-info"
            };
            self.chip_label.add_css_class(class);
            self.chip_label.set_visible(true);
        } else {
            self.chip_label.set_text("");
            self.chip_label.set_visible(false);
        }
    }
}

pub fn page_header(title: &str, subtitle: &str) -> gtk::Box {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
    root.add_css_class("page-header");

    let title_label = gtk::Label::new(Some(title));
    title_label.set_xalign(0.0);
    title_label.add_css_class("page-title");

    let subtitle_label = gtk::Label::new(Some(subtitle));
    subtitle_label.set_xalign(0.0);
    subtitle_label.set_wrap(true);
    subtitle_label.add_css_class("page-subtitle");

    root.append(&title_label);
    root.append(&subtitle_label);
    root
}

pub fn page_header_group(title: &str, subtitle: &str) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::new();
    group.add(&page_header(title, subtitle));
    group
}

pub fn page_container() -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 20);
    page.set_margin_top(20);
    page.set_margin_bottom(28);
    page.set_margin_start(24);
    page.set_margin_end(24);
    page.set_hexpand(true);
    page
}

#[derive(Debug)]
struct HistoryGraphState {
    title: String,
    samples: Vec<f32>,
    timestamps_ms: Vec<u64>,
    break_before: Vec<bool>,
    minimum: f32,
    maximum: f32,
    unit: String,
    color: (f64, f64, f64),
}

#[derive(Clone)]
pub struct HistoryGraph {
    area: gtk::DrawingArea,
    state: Rc<RefCell<HistoryGraphState>>,
}

#[derive(Clone)]
pub struct Sparkline {
    area: gtk::DrawingArea,
    samples: Rc<RefCell<Vec<f32>>>,
}

impl Sparkline {
    pub fn new(color: (f64, f64, f64)) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_content_height(58);
        area.set_hexpand(true);
        area.add_css_class("metric-sparkline");
        let samples = Rc::new(RefCell::new(Vec::<f32>::new()));
        let draw_samples = samples.clone();
        area.set_draw_func(move |_, ctx, width, height| {
            let samples = draw_samples.borrow();
            let width = width as f64;
            let height = height as f64;
            let bottom = height - 3.0;
            let segments = sparkline_segments(&samples, width, height);
            let (red, green, blue) = color;
            for points in segments.into_iter().filter(|points| points.len() > 1) {
                ctx.move_to(points[0].0, bottom);
                for (x, y) in &points {
                    ctx.line_to(*x, *y);
                }
                ctx.line_to(points[points.len() - 1].0, bottom);
                ctx.close_path();
                ctx.set_source_rgba(red, green, blue, 0.13);
                ctx.fill().ok();
                ctx.move_to(points[0].0, points[0].1);
                for (x, y) in points.iter().skip(1) {
                    ctx.line_to(*x, *y);
                }
                ctx.set_source_rgba(red, green, blue, 0.82);
                ctx.set_line_width(2.0);
                ctx.stroke().ok();
            }
        });
        Self { area, samples }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn set_samples(&self, samples: &[f32]) {
        let changed = {
            let current = self.samples.borrow();
            !history_samples_equal(&current, samples)
        };
        if changed {
            *self.samples.borrow_mut() = samples.to_vec();
            if self.area.is_mapped() {
                self.area.queue_draw();
            }
        }
    }
}

fn sparkline_segments(samples: &[f32], width: f64, height: f64) -> Vec<Vec<(f64, f64)>> {
    let mut segments = Vec::new();
    let mut segment = Vec::new();
    let bottom = height - 3.0;
    let sample_count = samples.len();
    for (index, sample) in samples.iter().enumerate() {
        if !sample.is_finite() {
            if !segment.is_empty() {
                segments.push(std::mem::take(&mut segment));
            }
            continue;
        }
        let x = width * index as f64 / (sample_count.saturating_sub(1).max(1)) as f64;
        let y = bottom - (bottom - 3.0) * (*sample as f64 / 100.0).clamp(0.0, 1.0);
        segment.push((x, y));
    }
    if !segment.is_empty() {
        segments.push(segment);
    }
    segments
}

impl HistoryGraph {
    pub fn new(
        title: &str,
        minimum: f32,
        maximum: f32,
        unit: &str,
        color: (f64, f64, f64),
    ) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_content_height(190);
        area.set_hexpand(true);
        area.add_css_class("history-graph");

        let state = Rc::new(RefCell::new(HistoryGraphState {
            title: title.to_string(),
            samples: Vec::new(),
            timestamps_ms: Vec::new(),
            break_before: Vec::new(),
            minimum,
            maximum,
            unit: unit.to_string(),
            color,
        }));
        let draw_state = state.clone();
        area.set_draw_func(move |area, ctx, width, height| {
            draw_history_graph(
                ctx,
                width as f64,
                height as f64,
                &draw_state.borrow(),
                area.style_context().color(),
            );
        });

        Self { area, state }
    }

    pub fn widget(&self) -> &gtk::DrawingArea {
        &self.area
    }

    pub fn set_title(&self, title: &str) {
        let changed = self.state.borrow().title != title;
        if changed {
            self.state.borrow_mut().title = title.to_string();
            if self.area.is_mapped() {
                self.area.queue_draw();
            }
        }
    }

    pub fn set_content_height(&self, height: i32) {
        self.area.set_content_height(height);
    }

    pub fn set_samples(&self, samples: &[f32]) {
        let changed = {
            let current = self.state.borrow();
            !history_samples_equal(&current.samples, samples)
                || !current.timestamps_ms.is_empty()
                || !current.break_before.is_empty()
        };
        if changed {
            let mut state = self.state.borrow_mut();
            state.samples = samples.to_vec();
            state.timestamps_ms.clear();
            state.break_before.clear();
            if self.area.is_mapped() {
                self.area.queue_draw();
            }
        }
    }

    pub fn set_history_points(&self, points: &[rog_core::HistoryPoint]) {
        let samples = points
            .iter()
            .map(|point| point.value.unwrap_or(f32::NAN))
            .collect::<Vec<_>>();
        let timestamps_ms = points
            .iter()
            .map(|point| point.timestamp_ms)
            .collect::<Vec<_>>();
        let break_before = points
            .iter()
            .map(|point| point.break_before)
            .collect::<Vec<_>>();
        let changed = {
            let state = self.state.borrow();
            !history_samples_equal(&state.samples, &samples)
                || state.timestamps_ms != timestamps_ms
                || state.break_before != break_before
        };
        if changed {
            let mut state = self.state.borrow_mut();
            state.samples = samples;
            state.timestamps_ms = timestamps_ms;
            state.break_before = break_before;
            if self.area.is_mapped() {
                self.area.queue_draw();
            }
        }
    }
}

fn history_samples_equal(left: &[f32], right: &[f32]) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|(a, b)| a == b || (a.is_nan() && b.is_nan()))
}

fn draw_history_graph(
    ctx: &Context,
    width: f64,
    height: f64,
    state: &HistoryGraphState,
    foreground: gtk::gdk::RGBA,
) {
    let left = 62.0;
    let right = 18.0;
    let top = 48.0;
    let bottom = 28.0;
    let plot_width = (width - left - right).max(1.0);
    let plot_height = (height - top - bottom).max(1.0);

    ctx.select_font_face(
        "Sans",
        gtk::cairo::FontSlant::Normal,
        gtk::cairo::FontWeight::Bold,
    );
    ctx.set_font_size(12.5);
    ctx.set_source_rgba(
        foreground.red() as f64,
        foreground.green() as f64,
        foreground.blue() as f64,
        0.95,
    );
    ctx.move_to(left, 21.0);
    ctx.show_text(&state.title).ok();

    let current = state
        .samples
        .last()
        .copied()
        .filter(|value| value.is_finite());
    let minimum_sample = state
        .samples
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .reduce(f32::min);
    let maximum_sample = state
        .samples
        .iter()
        .copied()
        .filter(|value| value.is_finite())
        .reduce(f32::max);
    let summary = match (current, minimum_sample, maximum_sample) {
        (Some(current), Some(minimum), Some(maximum)) => format!(
            "Now {current:.0} {}   Min {minimum:.0}   Max {maximum:.0}",
            state.unit
        ),
        _ => "Waiting for telemetry".to_string(),
    };
    ctx.select_font_face(
        "Sans",
        gtk::cairo::FontSlant::Normal,
        gtk::cairo::FontWeight::Normal,
    );
    ctx.set_font_size(10.5);
    ctx.set_source_rgba(
        foreground.red() as f64,
        foreground.green() as f64,
        foreground.blue() as f64,
        0.82,
    );
    ctx.move_to(left, 38.0);
    ctx.show_text(&summary).ok();

    ctx.set_line_width(1.0);
    ctx.set_source_rgba(
        foreground.red() as f64,
        foreground.green() as f64,
        foreground.blue() as f64,
        0.16,
    );
    for line in 0..=4 {
        let y = top + plot_height * line as f64 / 4.0;
        ctx.move_to(left, y);
        ctx.line_to(left + plot_width, y);
    }
    ctx.stroke().ok();

    ctx.set_source_rgba(
        foreground.red() as f64,
        foreground.green() as f64,
        foreground.blue() as f64,
        0.76,
    );
    for line in 0..=4 {
        let y = top + plot_height * line as f64 / 4.0;
        let observed_max = maximum_sample.unwrap_or(state.maximum);
        let maximum = state.maximum.max(observed_max * 1.1);
        let range = (maximum - state.minimum).max(1.0);
        let value = maximum - range * line as f32 / 4.0;
        let label = format!("{value:.0} {}", state.unit);
        let extents = ctx.text_extents(&label).ok();
        let x = extents
            .as_ref()
            .map(|extents| left - 7.0 - extents.width())
            .unwrap_or(2.0);
        ctx.move_to(x.max(1.0), y + 4.0);
        ctx.show_text(&label).ok();
    }

    if state.samples.len() > 1 {
        let observed_max = maximum_sample.unwrap_or(state.maximum);
        let maximum = state.maximum.max(observed_max * 1.1);
        let range = (maximum - state.minimum).max(1.0) as f64;
        let (red, green, blue) = state.color;
        let mut in_segment = false;
        let x_positions =
            history_x_positions(state.samples.len(), &state.timestamps_ms, plot_width);
        for (index, sample) in state.samples.iter().enumerate() {
            if !sample.is_finite() {
                in_segment = false;
                continue;
            }
            if state.break_before.get(index).copied().unwrap_or(false) {
                in_segment = false;
            }
            let x = left + x_positions[index];
            let normalized = ((*sample - state.minimum) as f64 / range).clamp(0.0, 1.0);
            let y = top + plot_height * (1.0 - normalized);
            if in_segment {
                ctx.line_to(x, y);
            } else {
                ctx.move_to(x, y);
                in_segment = true;
            }
        }
        ctx.set_source_rgba(red, green, blue, 0.92);
        ctx.set_line_width(2.5);
        ctx.stroke().ok();
    }

    ctx.select_font_face(
        "Sans",
        gtk::cairo::FontSlant::Normal,
        gtk::cairo::FontWeight::Normal,
    );
    ctx.set_font_size(11.0);
    ctx.set_source_rgba(1.0, 1.0, 1.0, 0.62);
    ctx.move_to(left, height - 9.0);
    let elapsed_seconds = state
        .timestamps_ms
        .last()
        .zip(state.timestamps_ms.first())
        .map(|(last, first)| last.saturating_sub(*first) / 1_000);
    let start_label = elapsed_seconds
        .map(|seconds| format!("{seconds}s ago"))
        .unwrap_or_else(|| "60s ago".into());
    ctx.show_text(&start_label).ok();
    let end_label = if state.timestamps_ms.len() == state.samples.len() {
        "Latest sample"
    } else {
        "Now"
    };
    if let Ok(extents) = ctx.text_extents(end_label) {
        ctx.move_to(left + plot_width - extents.width(), height - 9.0);
        ctx.show_text(end_label).ok();
    }
}

fn history_x_positions(sample_count: usize, timestamps_ms: &[u64], width: f64) -> Vec<f64> {
    if timestamps_ms.len() == sample_count
        && timestamps_ms.len() > 1
        && timestamps_ms.windows(2).all(|pair| pair[0] <= pair[1])
    {
        let start = timestamps_ms[0];
        let duration = timestamps_ms[timestamps_ms.len() - 1].saturating_sub(start);
        if duration > 0 {
            return timestamps_ms
                .iter()
                .map(|timestamp| width * timestamp.saturating_sub(start) as f64 / duration as f64)
                .collect();
        }
    }
    (0..sample_count)
        .map(|index| width * index as f64 / sample_count.saturating_sub(1).max(1) as f64)
        .collect()
}

#[cfg(test)]
mod history_graph_tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn rolling_history_detects_interior_changes_and_equal_gaps() {
        assert!(!history_samples_equal(&[1.0, 2.0, 3.0], &[2.0, 1.0, 3.0]));
        assert!(history_samples_equal(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]));
        assert!(history_samples_equal(&[1.0, f32::NAN], &[1.0, f32::NAN]));
        assert!(!history_samples_equal(&[1.0], &[1.0, 2.0]));
    }

    #[test]
    fn sparkline_segments_skip_non_finite_samples_without_bridging_gaps() {
        let segments =
            sparkline_segments(&[0.0, f32::NAN, 50.0, f32::INFINITY, 100.0], 100.0, 60.0);
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[0], vec![(0.0, 57.0)]);
        assert_eq!(segments[1], vec![(50.0, 30.0)]);
        assert_eq!(segments[2], vec![(100.0, 3.0)]);
    }

    #[test]
    fn sparkline_segments_are_empty_for_all_missing_samples() {
        assert!(sparkline_segments(&[f32::NAN, f32::INFINITY], 100.0, 60.0).is_empty());
    }

    #[test]
    fn thermal_graph_x_positions_use_elapsed_time_and_fall_back_on_bad_timestamps() {
        assert_eq!(
            history_x_positions(3, &[0, 10_000, 60_000], 100.0),
            vec![0.0, 100.0 / 6.0, 100.0]
        );
        assert_eq!(
            history_x_positions(3, &[2, 1, 3], 100.0),
            vec![0.0, 50.0, 100.0]
        );
    }

    #[test]
    #[ignore = "requires a GTK display; run explicitly under Xvfb or an active desktop session"]
    fn thermal_history_graph_accepts_empty_partial_missing_and_maximum_fixtures() {
        gtk4::init().expect("GTK display available");
        let graph = HistoryGraph::new("CPU temperature", 30.0, 100.0, "°C", (0.2, 0.7, 0.6));
        graph.set_history_points(&[]);
        assert!(graph.state.borrow().samples.is_empty());

        graph.set_history_points(&[
            rog_core::HistoryPoint {
                timestamp_ms: 10,
                value: Some(40.0),
                break_before: false,
            },
            rog_core::HistoryPoint {
                timestamp_ms: 20,
                value: None,
                break_before: false,
            },
            rog_core::HistoryPoint {
                timestamp_ms: 30,
                value: Some(55.0),
                break_before: true,
            },
        ]);
        assert_eq!(graph.state.borrow().samples.len(), 3);
        assert!(graph.state.borrow().samples[1].is_nan());
        assert!(graph.state.borrow().break_before[2]);

        let maximum = (0..60)
            .map(|index| rog_core::HistoryPoint {
                timestamp_ms: index * 1_000,
                value: (index != 20).then_some(if index == 19 { 98.0 } else { 45.0 }),
                break_before: index == 40,
            })
            .collect::<Vec<_>>();
        graph.set_history_points(&maximum);
        assert_eq!(graph.state.borrow().samples.len(), 60);
        assert!(graph.state.borrow().break_before[40]);
        assert!(graph.area.hexpands());

        let fan_graph = HistoryGraph::new("CPU fan RPM", 0.0, 6000.0, "RPM", (0.3, 0.7, 0.9));
        fan_graph.set_history_points(&[
            rog_core::HistoryPoint {
                timestamp_ms: 1,
                value: Some(0.0),
                break_before: false,
            },
            rog_core::HistoryPoint {
                timestamp_ms: 2,
                value: None,
                break_before: false,
            },
            rog_core::HistoryPoint {
                timestamp_ms: 3,
                value: Some(1800.0),
                break_before: true,
            },
        ]);
        assert_eq!(fan_graph.state.borrow().unit, "RPM");
        assert_eq!(fan_graph.state.borrow().samples[0], 0.0);
        assert!(fan_graph.state.borrow().samples[1].is_nan());
        assert!(fan_graph.state.borrow().break_before[2]);
    }

    #[test]
    fn thermal_graph_fixture_draw_cost() {
        let state = HistoryGraphState {
            title: "CPU temperature".into(),
            samples: (0..60)
                .map(|index| {
                    if index == 20 {
                        f32::NAN
                    } else {
                        40.0 + index as f32
                    }
                })
                .collect(),
            timestamps_ms: (0..60).map(|index| index * 1_000).collect(),
            break_before: (0..60).map(|index| index == 40).collect(),
            minimum: 0.0,
            maximum: 120.0,
            unit: "°C".into(),
            color: (0.24, 0.76, 0.67),
        };
        let surface = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 900, 190)
            .expect("fixture surface");
        let context = Context::new(&surface).expect("fixture cairo context");
        let mut timings = Vec::new();
        for _ in 0..5 {
            let start = Instant::now();
            for _ in 0..1_000 {
                context.save().unwrap();
                context.set_operator(gtk::cairo::Operator::Clear);
                context.paint().unwrap();
                context.restore().unwrap();
                draw_history_graph(
                    &context,
                    900.0,
                    190.0,
                    &state,
                    gtk::gdk::RGBA::new(1.0, 1.0, 1.0, 1.0),
                );
            }
            surface.flush();
            timings.push(start.elapsed() / 1_000);
        }
        eprintln!("thermal graph Cairo fixture draw, 5 × 1000: {timings:?}");
    }
}
