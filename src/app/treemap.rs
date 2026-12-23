//! Disk usage map: a squarified treemap of a folder's contents by size.
//! Folders are measured on a worker; click a folder to go into it.

use super::pane::{Location, Pane};
use super::{Action, theme, view};
use eframe::egui::{self, Color32, CornerRadius, Rect, Sense, Ui, pos2, vec2};

/// Squarified treemap (Bruls et al.): `values` sorted descending.
/// Returns one rect per value, same order.
pub fn squarify(values: &[f64], area: Rect) -> Vec<Rect> {
    let total: f64 = values.iter().sum();
    let mut out = vec![Rect::NOTHING; values.len()];
    if total <= 0.0 || area.width() < 1.0 || area.height() < 1.0 {
        return out;
    }
    let scale = (area.width() as f64 * area.height() as f64) / total;
    let mut rest = area;
    let mut i = 0;
    while i < values.len() {
        let short = rest.width().min(rest.height()) as f64;
        // Grow the row while the worst aspect ratio improves.
        let mut row = vec![i];
        let worst = |row: &[usize]| {
            let s: f64 = row.iter().map(|&k| values[k] * scale).sum();
            let (mx, mn) = row.iter().fold((0.0f64, f64::MAX), |(a, b), &k| {
                (a.max(values[k] * scale), b.min(values[k] * scale))
            });
            if s <= 0.0 || mn <= 0.0 {
                return f64::MAX;
            }
            let w2 = short * short;
            (w2 * mx / (s * s)).max(s * s / (w2 * mn))
        };
        let mut j = i + 1;
        while j < values.len() {
            let mut next = row.clone();
            next.push(j);
            if worst(&next) <= worst(&row) {
                row = next;
                j += 1;
            } else {
                break;
            }
        }
        let s: f64 = row.iter().map(|&k| values[k] * scale).sum();
        let thick = (s / short) as f32;
        let horizontal = rest.width() >= rest.height();
        let mut pos = 0.0f32;
        for &k in &row {
            let len = ((values[k] * scale) / (s / short)) as f32;
            out[k] = if horizontal {
                Rect::from_min_size(pos2(rest.left(), rest.top() + pos), vec2(thick, len))
            } else {
                Rect::from_min_size(pos2(rest.left() + pos, rest.top()), vec2(len, thick))
            };
            pos += len;
        }
        rest = if horizontal {
            Rect::from_min_max(pos2(rest.left() + thick, rest.top()), rest.max)
        } else {
            Rect::from_min_max(pos2(rest.left(), rest.top() + thick), rest.max)
        };
        i = j;
    }
    out
}

/// Draw the map for a DiskUsage pane.
pub fn show(ui: &mut Ui, pane: &mut Pane, actions: &mut Vec<Action>) {
    let pal = theme::pal(ui);
    let full = ui.available_rect_before_wrap();
    let mut items: Vec<(f64, u32)> = pane
        .list
        .entries
        .iter()
        .enumerate()
        .filter(|(_, e)| e.size > 0)
        .map(|(i, e)| (e.size as f64, i as u32))
        .collect();
    items.sort_by(|a, b| b.0.total_cmp(&a.0));
    let total: u64 = pane.list.entries.iter().map(|e| e.size).sum();
    let header = Rect::from_min_size(full.min + vec2(12.0, 6.0), vec2(full.width() - 24.0, 24.0));
    let msg = if pane.loading {
        "Measuring…".to_string()
    } else {
        format!(
            "{} in {}  ·  click a folder to go in, Back to come out",
            crate::util::fmt_size(total),
            crate::util::count_of(pane.list.entries.len(), "item")
        )
    };
    ui.painter().text(
        header.left_center(),
        egui::Align2::LEFT_CENTER,
        msg,
        theme::mono(12.0),
        pal.text2,
    );
    if pane.loading {
        ui.put(
            Rect::from_center_size(full.center(), vec2(28.0, 28.0)),
            egui::Spinner::new(),
        );
    }
    let area = Rect::from_min_max(full.min + vec2(10.0, 36.0), full.max - vec2(10.0, 10.0));
    let values: Vec<f64> = items.iter().map(|x| x.0).collect();
    let rects = squarify(&values, area);
    let Location::DiskUsage(base) = pane.loc.clone() else {
        return;
    };
    for (k, &(_, idx)) in items.iter().enumerate() {
        let r = rects[k].shrink(1.5);
        if r.width() < 2.0 || r.height() < 2.0 {
            continue;
        }
        let e = &pane.list.entries[idx as usize];
        let resp = ui.interact(r, ui.scope_id().with(("tm", idx)), Sense::click());
        let base_c = view::type_color(e);
        let fill = if resp.hovered() {
            theme::mix(base_c, Color32::WHITE, 0.15)
        } else {
            theme::mix(pal.content, base_c, 0.55)
        };
        ui.painter().rect_filled(r, CornerRadius::same(5), fill);
        if r.width() > 60.0 && r.height() > 30.0 {
            let clip = ui.painter().with_clip_rect(r.shrink(4.0));
            clip.text(
                r.left_top() + vec2(7.0, 6.0),
                egui::Align2::LEFT_TOP,
                &*e.name,
                theme::semibold(12.5),
                Color32::from_rgb(0x12, 0x12, 0x14),
            );
            clip.text(
                r.left_top() + vec2(7.0, 22.0),
                egui::Align2::LEFT_TOP,
                crate::util::fmt_size(e.size),
                theme::mono(11.0),
                Color32::from_rgb(0x2A, 0x2A, 0x2E),
            );
        }
        let pct = if total > 0 {
            e.size as f64 * 100.0 / total as f64
        } else {
            0.0
        };
        let resp = resp.on_hover_text(format!(
            "{}\n{}  ·  {:.1}%",
            e.name,
            crate::util::fmt_size(e.size),
            pct
        ));
        if resp.clicked() && e.is_dir() {
            actions.push(Action::Navigate(Location::DiskUsage(base.join(&*e.name))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn squarify_fills_area() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(600.0, 400.0));
        let v = [6.0, 6.0, 4.0, 3.0, 2.0, 2.0, 1.0];
        let r = squarify(&v, area);
        let sum: f32 = r.iter().map(|x| x.area()).sum();
        assert!((sum - area.area()).abs() < 1.0, "{sum}");
        // Proportional to value.
        assert!((r[0].area() / r[6].area() - 6.0).abs() < 0.05);
        assert!(r.iter().all(|x| area.expand(0.5).contains_rect(*x)));
    }
}
