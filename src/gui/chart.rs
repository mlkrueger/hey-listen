//! Words per day: one bar per day, drawn with cairo. Hover a bar for its numbers.

use std::cell::RefCell;
use std::rc::Rc;

use gtk::prelude::*;

use crate::history::DayCount;

const HEIGHT: i32 = 160;
/// GNOME blue (accent), as in the web dashboard.
const BAR: (f64, f64, f64) = (
    0x35 as f64 / 255.0,
    0x84 as f64 / 255.0,
    0xe4 as f64 / 255.0,
);
const GAP: f64 = 2.0;

pub(crate) struct Chart {
    pub root: gtk::Box,
    area: gtk::DrawingArea,
    top: gtk::Label,
    first: gtk::Label,
    days: Rc<RefCell<Vec<DayCount>>>,
}

/// A round axis maximum at or above `v` (1, 2, 2.5, 5 × 10ⁿ).
fn nice_max(v: usize) -> usize {
    if v == 0 {
        return 10;
    }
    let p = 10usize.pow((v as f64).log10().floor() as u32);
    for m in [1.0, 2.0, 2.5, 5.0, 10.0] {
        let candidate = (m * p as f64) as usize;
        if candidate >= v {
            return candidate;
        }
    }
    10 * p
}

fn day_label(date: &str, fmt: &str) -> String {
    date.parse::<jiff::civil::Date>()
        .map(|d| d.strftime(fmt).to_string())
        .unwrap_or_else(|_| date.to_owned())
}

impl Chart {
    pub fn new() -> Self {
        let days: Rc<RefCell<Vec<DayCount>>> = Rc::default();
        let area = gtk::DrawingArea::builder()
            .content_height(HEIGHT)
            .hexpand(true)
            .has_tooltip(true)
            .build();
        {
            let days = days.clone();
            area.set_draw_func(move |area, cr, w, h| draw(area, cr, w, h, &days.borrow()));
        }
        {
            let days = days.clone();
            area.connect_query_tooltip(move |area, x, _y, _kbd, tooltip| {
                let days = days.borrow();
                if days.is_empty() {
                    return false;
                }
                let slot = area.width() as f64 / days.len() as f64;
                let i = ((x as f64 / slot) as usize).min(days.len() - 1);
                let d = &days[i];
                tooltip.set_text(Some(&format!(
                    "{}: {} words, {} dictation{}",
                    day_label(&d.date, "%a, %b %-d"),
                    d.words,
                    d.dictations,
                    if d.dictations == 1 { "" } else { "s" }
                )));
                true
            });
        }

        let top = gtk::Label::builder()
            .xalign(0.0)
            .css_classes(["caption", "dim-label", "numeric"])
            .build();
        let first = gtk::Label::builder()
            .xalign(0.0)
            .hexpand(true)
            .css_classes(["caption", "dim-label"])
            .build();
        let last = gtk::Label::builder()
            .label("Today")
            .xalign(1.0)
            .css_classes(["caption", "dim-label"])
            .build();
        let axis = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        axis.append(&first);
        axis.append(&last);

        let root = gtk::Box::new(gtk::Orientation::Vertical, 4);
        root.set_margin_top(8);
        root.append(&top);
        root.append(&area);
        root.append(&axis);
        Self {
            root,
            area,
            top,
            first,
            days,
        }
    }

    pub fn set_data(&self, days: Vec<DayCount>) {
        let max = days.iter().map(|d| d.words).max().unwrap_or(0);
        self.top.set_label(&format!("{} words", nice_max(max)));
        self.first.set_label(
            &days
                .first()
                .map(|d| day_label(&d.date, "%b %-d"))
                .unwrap_or_default(),
        );
        *self.days.borrow_mut() = days;
        self.area.queue_draw();
    }
}

fn draw(area: &gtk::DrawingArea, cr: &gtk::cairo::Context, w: i32, h: i32, days: &[DayCount]) {
    let (w, h) = (w as f64, h as f64);
    let fg = area.color();
    let (r, g, b) = (fg.red() as f64, fg.green() as f64, fg.blue() as f64);

    // Gridlines at the top, middle and baseline, faint.
    cr.set_line_width(1.0);
    for frac in [0.0, 0.5, 1.0] {
        let y = (h - 1.0) * frac + 0.5;
        cr.set_source_rgba(r, g, b, if frac == 1.0 { 0.25 } else { 0.1 });
        cr.move_to(0.0, y);
        cr.line_to(w, y);
        let _ = cr.stroke();
    }
    if days.is_empty() {
        return;
    }
    let max = nice_max(days.iter().map(|d| d.words).max().unwrap_or(0)) as f64;
    let slot = w / days.len() as f64;
    let bar_w = (slot - GAP).max(1.0);
    cr.set_source_rgb(BAR.0, BAR.1, BAR.2);
    for (i, d) in days.iter().enumerate() {
        if d.words == 0 {
            continue;
        }
        let bh = (d.words as f64 / max * (h - 1.0)).max(2.0);
        let x = i as f64 * slot + GAP / 2.0;
        let y = h - 1.0 - bh;
        // Rounded top, square at the baseline.
        let rad = 4.0f64.min(bar_w / 2.0).min(bh);
        cr.new_sub_path();
        cr.move_to(x, h - 1.0);
        cr.line_to(x, y + rad);
        cr.arc(
            x + rad,
            y + rad,
            rad,
            std::f64::consts::PI,
            1.5 * std::f64::consts::PI,
        );
        cr.arc(
            x + bar_w - rad,
            y + rad,
            rad,
            1.5 * std::f64::consts::PI,
            0.0,
        );
        cr.line_to(x + bar_w, h - 1.0);
        cr.close_path();
        let _ = cr.fill();
    }
}

#[cfg(test)]
mod tests {
    use super::nice_max;

    #[test]
    fn axis_maximum() {
        assert_eq!(nice_max(0), 10);
        assert_eq!(nice_max(7), 10);
        assert_eq!(nice_max(11), 20);
        assert_eq!(nice_max(240), 250);
        assert_eq!(nice_max(412), 500);
        assert_eq!(nice_max(1000), 1000);
    }
}
