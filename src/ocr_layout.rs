//! Geometric layout reconstruction for Vision OCR text observations.
//!
//! Apple's `VNRecognizeTextRequest` does not guarantee natural reading order on
//! tables, key-value panels, or multi-column layouts—observations frequently
//! arrive in column-major order or fragmented across the same visual line.
//!
//! This pure-Rust module converts Vision's normalized bottom-left bounding
//! boxes into top-left image coordinates, detects true two-column prose vs
//! tables/key-value pairs, clusters boxes into visual lines, joins same-line
//! segments using CJK/Latin spacing rules or `\t` for tabular gaps, and
//! preserves paragraph blank lines.

/// Similar-height fragments must share a row center. Allow small punctuation
/// to sit near the top or bottom of a taller neighbor.
const LINE_CENTER_DIFF_RATIO: f64 = 0.38;

/// Horizontal gap (relative to reference line height) beyond which two boxes on
/// the same visual line are separated with a tab (`\t`) instead of a space.
const TAB_GAP_RATIO: f64 = 1.6;

/// Small horizontal gap below which adjacent CJK and Latin/digit boxes are
/// treated as visually touching (no space inserted).
const TOUCHING_GAP_RATIO: f64 = 0.12;

/// A skipped row roughly doubles the distance between successive line centers.
const PARAGRAPH_PITCH_RATIO: f64 = 1.6;

/// Minimum vertical gap (relative to median line height) required to emit a
/// blank paragraph separator line when there are exactly 2 lines.
const TWO_LINE_PARAGRAPH_HEIGHT_RATIO: f64 = 1.5;

/// Minimum vertical gutter width (relative to median line height) to consider
/// splitting two-column prose.
const GUTTER_MIN_HEIGHT_RATIO: f64 = 1.2;

/// A single recognized text observation from Apple Vision.
///
/// Bounding box coordinates follow Vision's convention: normalized to
/// `[0.0, 1.0]` with the origin `(0, 0)` at the **bottom-left** of the image.
#[derive(Debug, Clone, PartialEq)]
pub struct TextObservation {
    pub text: String,
    pub confidence: f32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl TextObservation {
    pub fn new(
        text: impl Into<String>,
        confidence: f32,
        x: f64,
        y: f64,
        width: f64,
        height: f64,
    ) -> Self {
        Self {
            text: text.into(),
            confidence,
            x,
            y,
            width,
            height,
        }
    }
}

#[derive(Debug, Clone)]
struct TextBox {
    text: String,
    confidence: f32,
    x_left: f64,
    x_right: f64,
    y_top: f64,
    y_bottom: f64,
    width: f64,
    height: f64,
    y_center: f64,
}

impl TextBox {
    fn from_vision(obs: &TextObservation, image_width: f64, image_height: f64) -> Option<Self> {
        // Zero-width separators/BOM sometimes survive OCR and break pasted
        // identifiers. Keep joiners and variation selectors used in real glyphs.
        let text = obs.text.replace(['\u{200b}', '\u{feff}'], "");
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return None;
        }
        let scale_w = if image_width > 0.0 { image_width } else { 1.0 };
        let scale_h = if image_height > 0.0 {
            image_height
        } else {
            1.0
        };
        let width = obs.width.max(0.0) * scale_w;
        let height = obs.height.max(0.0) * scale_h;
        if width <= 0.0 || height <= 0.0 {
            return None;
        }
        let x_left = obs.x * scale_w;
        let x_right = x_left + width;
        // Vision origin is bottom-left; convert to top-left origin.
        let y_top = (1.0 - (obs.y + obs.height)) * scale_h;
        let y_bottom = (1.0 - obs.y) * scale_h;
        let y_center = (y_top + y_bottom) * 0.5;
        Some(Self {
            text: trimmed.to_string(),
            confidence: obs.confidence,
            x_left,
            x_right,
            y_top,
            y_bottom,
            width,
            height,
            y_center,
        })
    }

    fn is_duplicate_of(&self, other: &Self) -> bool {
        let dy = self.y_bottom.min(other.y_bottom) - self.y_top.max(other.y_top);
        let dx = self.x_right.min(other.x_right) - self.x_left.max(other.x_left);
        // Require near-coincidence on BOTH axes. Equal strings alone are
        // common in lists, adjacent table cells and consecutive code lines.
        if dy < 0.8 * self.height.max(other.height) || dx < 0.8 * self.width {
            return false;
        }
        if dx >= 0.8 * other.width {
            return self.text == other.text || other.confidence - self.confidence >= 0.25;
        }
        // A word can also be detected separately inside its full line.
        dx >= 0.95 * self.width && other.text.contains(&self.text)
    }
}

/// Resolve duplicate detections before they can turn into separate rows.
/// Only suppress a conflicting reading when the same area has a clear winner.
fn clean_boxes(mut boxes: Vec<TextBox>) -> Vec<TextBox> {
    boxes.sort_by(|a, b| {
        b.confidence
            .total_cmp(&a.confidence)
            .then_with(|| b.width.total_cmp(&a.width))
            .then_with(|| a.y_top.total_cmp(&b.y_top))
    });
    let mut kept: Vec<TextBox> = Vec::with_capacity(boxes.len());
    for b in boxes {
        if !kept.iter().any(|other| b.is_duplicate_of(other)) {
            kept.push(b);
        }
    }

    // Small dots, borders and cursors can become standalone OCR lines. Only
    // discard tiny, uncertain marks well away from any plausible text run.
    let heights: Vec<_> = kept
        .iter()
        .filter(|b| b.confidence >= 0.5)
        .map(|b| b.height)
        .collect();
    let typical = lower_median(&heights);
    let mut i = 0;
    while i < kept.len() {
        let b = &kept[i];
        if b.confidence <= 0.3
            && b.height < 0.55 * typical
            && b.width < 0.55 * typical
            && b.text.chars().count() == 1
            && !b.text.chars().any(char::is_alphanumeric)
            && !kept.iter().any(|other| {
                other.height >= 0.55 * typical
                    && (b.y_center - other.y_center).abs() <= 0.65 * other.height
                    && b.x_left <= other.x_right + other.height
                    && b.x_right >= other.x_left - other.height
            })
        {
            kept.swap_remove(i);
        } else {
            i += 1;
        }
    }
    kept
}

#[derive(Debug, Clone)]
struct VisualLine {
    boxes: Vec<TextBox>,
    y_top: f64,
    y_bottom: f64,
    y_center: f64,
    avg_height: f64,
}

impl VisualLine {
    fn new(first: TextBox) -> Self {
        let y_top = first.y_top;
        let y_bottom = first.y_bottom;
        let y_center = first.y_center;
        let avg_height = first.height;
        Self {
            boxes: vec![first],
            y_top,
            y_bottom,
            y_center,
            avg_height,
        }
    }

    fn push(&mut self, b: TextBox) {
        // A detached period or superscript must not shift the next row or
        // change the measured line spacing. Larger fragments are placed first.
        if b.height >= 0.6 * self.boxes[0].height {
            let n = (self.boxes.len() + 1) as f64;
            self.y_top += (b.y_top - self.y_top) / n;
            self.y_bottom += (b.y_bottom - self.y_bottom) / n;
            self.y_center += (b.y_center - self.y_center) / n;
            self.avg_height += (b.height - self.avg_height) / n;
        }
        self.boxes.push(b);
    }

    fn x_left(&self) -> f64 {
        self.boxes
            .iter()
            .map(|b| b.x_left)
            .fold(f64::INFINITY, f64::min)
    }

    fn x_right(&self) -> f64 {
        self.boxes
            .iter()
            .map(|b| b.x_right)
            .fold(f64::NEG_INFINITY, f64::max)
    }

    fn span_width(&self) -> f64 {
        (self.x_right() - self.x_left()).max(0.0)
    }

    fn can_accept(&self, candidate: &TextBox) -> Option<f64> {
        let center_diff = (self.y_center - candidate.y_center).abs();
        let min_h = self.avg_height.min(candidate.height);
        let max_h = self.avg_height.max(candidate.height);
        // Accommodate different font sizes on the same baseline. For similar
        // sizes, vertical overlap alone would merge staggered, tightly set rows.
        if center_diff > LINE_CENTER_DIFF_RATIO * min_h + 0.5 * (max_h - min_h) {
            return None;
        }
        for existing in &self.boxes {
            let overlap =
                existing.x_right.min(candidate.x_right) - existing.x_left.max(candidate.x_left);
            if overlap >= 0.5 * existing.width.min(candidate.width) {
                return None;
            }
        }
        Some(center_diff)
    }
}

/// Reconstruct ordered text lines from Vision observations.
///
/// Passing the true image pixel dimensions (`image_width`, `image_height`)
/// preserves aspect ratio when comparing horizontal gaps against line height
/// (for example on wide `900×220` tables or tall mobile screenshots).
pub fn reconstruct_lines(
    observations: &[TextObservation],
    image_width: f64,
    image_height: f64,
) -> Vec<String> {
    let boxes: Vec<TextBox> = observations
        .iter()
        .filter_map(|obs| TextBox::from_vision(obs, image_width, image_height))
        .collect();

    let boxes = clean_boxes(boxes);
    if boxes.is_empty() {
        return Vec::new();
    }

    if let Some(split) = try_split_two_columns(&boxes) {
        let mut out = Vec::new();
        if !split.header.is_empty() {
            out.extend(emit_region(&split.header));
        }
        out.extend(emit_region(&split.left));
        out.extend(emit_region(&split.right));
        if !split.footer.is_empty() {
            out.extend(emit_region(&split.footer));
        }
        return out;
    }

    emit_region(&boxes)
}

struct TwoColumnSplit {
    header: Vec<TextBox>,
    left: Vec<TextBox>,
    right: Vec<TextBox>,
    footer: Vec<TextBox>,
}

/// Detect genuine two-column prose layouts (such as papers or side-by-side
/// articles) while rejecting 2-column key-value lists and 3+ column tables.
fn try_split_two_columns(boxes: &[TextBox]) -> Option<TwoColumnSplit> {
    if boxes.len() < 6 {
        return None;
    }

    let x_min = boxes.iter().map(|b| b.x_left).fold(f64::INFINITY, f64::min);
    let x_max = boxes
        .iter()
        .map(|b| b.x_right)
        .fold(f64::NEG_INFINITY, f64::max);
    let total_w = x_max - x_min;
    if total_w <= 0.0 {
        return None;
    }

    let median_h = lower_median(&boxes.iter().map(|b| b.height).collect::<Vec<_>>());
    if median_h <= 0.0 {
        return None;
    }

    // Separate full-width boxes (e.g. a document title above columns or footer
    // below) from narrower candidate column boxes.
    let mut full_width = Vec::new();
    let mut body = Vec::new();
    for b in boxes {
        if b.width > 0.55 * total_w {
            full_width.push(b.clone());
        } else {
            body.push(b.clone());
        }
    }

    if body.len() < 6 {
        return None;
    }

    let body_y_min = body.iter().map(|b| b.y_top).fold(f64::INFINITY, f64::min);
    let body_y_max = body
        .iter()
        .map(|b| b.y_bottom)
        .fold(f64::NEG_INFINITY, f64::max);

    let mut header = Vec::new();
    let mut footer = Vec::new();
    for fw in full_width {
        if fw.y_bottom <= body_y_min + 0.5 * median_h {
            header.push(fw);
        } else if fw.y_top >= body_y_max - 0.5 * median_h {
            footer.push(fw);
        } else {
            // A full-width line sits right in the middle of the body, so this
            // is not a clean two-column block.
            return None;
        }
    }

    // Find horizontal intervals not covered by any box in `body` (vertical gutters).
    let mut intervals: Vec<(f64, f64)> = body.iter().map(|b| (b.x_left, b.x_right)).collect();
    intervals.sort_by(|a, b| a.0.total_cmp(&b.0));

    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (start, end) in intervals {
        if let Some(last) = merged.last_mut()
            && start <= last.1
        {
            last.1 = last.1.max(end);
        } else {
            merged.push((start, end));
        }
    }

    let min_gutter = GUTTER_MIN_HEIGHT_RATIO * median_h;
    let gutters: Vec<(f64, f64)> = merged
        .windows(2)
        .filter_map(|w| {
            let g_left = w[0].1;
            let g_right = w[1].0;
            if g_right - g_left >= min_gutter {
                Some((g_left, g_right))
            } else {
                None
            }
        })
        .collect();

    // 0 gutters → single column; 2+ gutters → 3+ column table (keep row-major).
    if gutters.len() != 1 {
        return None;
    }

    let (g_left, g_right) = gutters[0];
    let split_x = (g_left + g_right) * 0.5;
    let mut left = Vec::new();
    let mut right = Vec::new();
    for b in body {
        if b.x_right <= split_x {
            left.push(b);
        } else {
            right.push(b);
        }
    }

    let left_lines = cluster_visual_lines(&left);
    let right_lines = cluster_visual_lines(&right);
    if left_lines.len() < 3 || right_lines.len() < 3 {
        return None;
    }

    // Reject if either side itself contains internal tabular gaps.
    if left_lines.iter().any(line_has_tab_gap) || right_lines.iter().any(line_has_tab_gap) {
        return None;
    }

    let left_x_min = left.iter().map(|b| b.x_left).fold(f64::INFINITY, f64::min);
    let right_x_max = right
        .iter()
        .map(|b| b.x_right)
        .fold(f64::NEG_INFINITY, f64::max);
    let left_col_w = (g_left - left_x_min).max(1e-6);
    let right_col_w = (right_x_max - g_right).max(1e-6);

    let width_balance = left_col_w.min(right_col_w) / left_col_w.max(right_col_w);
    if width_balance < 0.45 {
        return None;
    }

    let left_ems: Vec<f64> = left_lines
        .iter()
        .map(|l| l.span_width() / l.avg_height.max(1e-6))
        .collect();
    let right_ems: Vec<f64> = right_lines
        .iter()
        .map(|l| l.span_width() / l.avg_height.max(1e-6))
        .collect();
    let left_em_median = lower_median(&left_ems);
    let right_em_median = lower_median(&right_ems);

    let left_fill_median = lower_median(
        &left_lines
            .iter()
            .map(|l| l.span_width() / left_col_w)
            .collect::<Vec<_>>(),
    );
    let right_fill_median = lower_median(
        &right_lines
            .iter()
            .map(|l| l.span_width() / right_col_w)
            .collect::<Vec<_>>(),
    );

    // Measure whether left and right lines pair up 1-to-1 horizontally (typical
    // of key-value panels and 2-column tables).
    let paired_count = left_lines
        .iter()
        .filter(|ll| {
            right_lines.iter().any(|rl| {
                let v_overlap = (ll.y_bottom.min(rl.y_bottom) - ll.y_top.max(rl.y_top)).max(0.0);
                let min_h = ll.avg_height.min(rl.avg_height).max(1e-6);
                v_overlap / min_h >= 0.5 || (ll.y_center - rl.y_center).abs() < 0.5 * min_h
            })
        })
        .count();
    let paired_ratio = paired_count as f64 / left_lines.len().min(right_lines.len()) as f64;
    let paired_1to1 = left_lines.len() == right_lines.len() && paired_ratio >= 0.8;

    let is_prose_columns = if !paired_1to1 {
        left_em_median >= 6.0 && right_em_median >= 6.0
    } else {
        left_em_median >= 10.0
            && right_em_median >= 10.0
            && left_fill_median >= 0.6
            && right_fill_median >= 0.6
    };

    if is_prose_columns {
        Some(TwoColumnSplit {
            header,
            left,
            right,
            footer,
        })
    } else {
        None
    }
}

fn emit_region(boxes: &[TextBox]) -> Vec<String> {
    let lines = cluster_visual_lines(boxes);
    if lines.is_empty() {
        return Vec::new();
    }

    let heights: Vec<f64> = lines.iter().map(|l| l.avg_height).collect();
    let median_h = lower_median(&heights).max(1e-6);

    // Bounding boxes can overlap even across distinct rows. Measure the
    // center-to-center pitch instead of inferring spacing from glyph edges.
    let pitches: Vec<_> = lines
        .windows(2)
        .map(|pair| pair[1].y_center - pair[0].y_center)
        .collect();
    let baseline_pitch = lower_median(&pitches);

    let mut out = Vec::with_capacity(lines.len());
    for (idx, line) in lines.iter().enumerate() {
        if idx > 0 {
            let v_gap = line.y_top - lines[idx - 1].y_bottom;
            let is_paragraph_break = if lines.len() == 2 {
                v_gap > TWO_LINE_PARAGRAPH_HEIGHT_RATIO * median_h
            } else {
                pitches[idx - 1] > PARAGRAPH_PITCH_RATIO * baseline_pitch && v_gap > 0.45 * median_h
            };
            if is_paragraph_break {
                out.push(String::new());
            }
        }
        let joined = join_line_boxes(line);
        if !joined.is_empty() {
            out.push(joined);
        }
    }
    out
}

fn cluster_visual_lines(boxes: &[TextBox]) -> Vec<VisualLine> {
    let mut sorted: Vec<TextBox> = boxes.to_vec();
    sorted.sort_by(|a, b| {
        b.height
            .total_cmp(&a.height)
            .then_with(|| a.y_center.total_cmp(&b.y_center))
            .then_with(|| a.x_left.total_cmp(&b.x_left))
    });

    let mut lines: Vec<VisualLine> = Vec::new();
    for b in sorted {
        let best_idx = lines
            .iter()
            .enumerate()
            .filter_map(|(i, line)| line.can_accept(&b).map(|diff| (i, diff)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i);

        if let Some(i) = best_idx {
            lines[i].push(b);
        } else {
            lines.push(VisualLine::new(b));
        }
    }

    lines.sort_by(|a, b| a.y_center.total_cmp(&b.y_center));
    for line in &mut lines {
        line.boxes.sort_by(|a, b| a.x_left.total_cmp(&b.x_left));
    }
    lines
}

fn line_has_tab_gap(line: &VisualLine) -> bool {
    if line.boxes.len() < 2 {
        return false;
    }
    let line_median_h = lower_median(&line.boxes.iter().map(|b| b.height).collect::<Vec<_>>());
    line.boxes.windows(2).any(|pair| {
        let ref_h = pair[0]
            .height
            .max(pair[1].height)
            .max(line_median_h * 0.8)
            .max(1e-6);
        let gap = pair[1].x_left - pair[0].x_right;
        gap > TAB_GAP_RATIO * ref_h
    })
}

fn join_line_boxes(line: &VisualLine) -> String {
    if line.boxes.is_empty() {
        return String::new();
    }
    let line_median_h = lower_median(&line.boxes.iter().map(|b| b.height).collect::<Vec<_>>());

    let mut out = String::new();
    for (i, b) in line.boxes.iter().enumerate() {
        if i > 0 {
            let prev = &line.boxes[i - 1];
            let ref_h = prev
                .height
                .max(b.height)
                .max(line_median_h * 0.8)
                .max(1e-6);
            let gap = b.x_left - prev.x_right;

            if gap > TAB_GAP_RATIO * ref_h {
                out.push('\t');
            } else if let (Some(prev_ch), Some(next_ch)) =
                (out.chars().next_back(), b.text.chars().next())
                && !prev_ch.is_whitespace()
                && !next_ch.is_whitespace()
            {
                let cjk_latin_touching = gap < TOUCHING_GAP_RATIO * ref_h
                    && (is_cjk_or_kana(prev_ch) != is_cjk_or_kana(next_ch));
                let attached_punctuation = gap < 0.35 * ref_h
                    && (matches!(next_ch, ',' | '.' | '!' | '?' | ':' | ';' | ')' | ']' | '}')
                        || matches!(prev_ch, '(' | '[' | '{'));
                if !attached_punctuation
                    && !cjk_latin_touching
                    && needs_space_between(prev_ch, next_ch)
                {
                    out.push(' ');
                }
            }
        }
        out.push_str(&b.text);
    }
    out
}

/// Return the lower median of a non-empty slice (index `(len - 1) / 2` after
/// sorting). Using the lower median avoids diluting a single large paragraph
/// break when there are only 2 gaps.
fn lower_median(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    sorted[(sorted.len() - 1) / 2]
}

/// True for Han ideographs, Hiragana, and Katakana (scripts that do not place
/// spaces between adjacent words/characters). Hangul is intentionally excluded
/// because Korean uses spaces between words.
pub fn is_cjk_or_kana(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x2FDF     // CJK Radicals Supplement & Kangxi Radicals
        | 0x3040..=0x309F   // Hiragana
        | 0x30A0..=0x30FF   // Katakana
        | 0x31F0..=0x31FF   // Katakana Phonetic Extensions
        | 0x3400..=0x4DBF   // CJK Unified Ideographs Extension A
        | 0x4E00..=0x9FFF   // CJK Unified Ideographs
        | 0xF900..=0xFAFF   // CJK Compatibility Ideographs
        | 0xFF65..=0xFF9F   // Halfwidth Katakana
        | 0x20000..=0x2FA1F // CJK Extensions B–F & Compatibility Supplement
    )
}

/// True for CJK symbols and fullwidth punctuation (`。`, `，`, `：`, `（`, `「`, …)
/// whose glyphs already carry built-in horizontal whitespace.
pub fn is_cjk_fullwidth_punct(c: char) -> bool {
    matches!(
        c as u32,
        0x3000..=0x303F     // CJK Symbols and Punctuation
        | 0xFE10..=0xFE1F   // Vertical Forms
        | 0xFE30..=0xFE6F   // CJK Compatibility Forms & Small Form Variants
        | 0xFF01..=0xFF0F   // Fullwidth ! " # $ % & ' ( ) * + , - . /
        | 0xFF1A..=0xFF20   // Fullwidth : ; < = > ? @
        | 0xFF3B..=0xFF40   // Fullwidth [ \ ] ^ _ `
        | 0xFF5B..=0xFF64   // Fullwidth { | } ~ and halfwidth ideographic punct
        | 0xFFE0..=0xFFE6   // Fullwidth currency/symbol punctuation
    )
}

/// Decide whether joining `prev` followed by `next` requires an ASCII space.
///
/// - Adjacent CJK/Kana characters join directly without a space.
/// - Adjacent fullwidth/CJK punctuation on either side joins without a space.
/// - Latin, digits, Korean, and CJK–Latin boundaries insert a single space.
pub fn needs_space_between(prev: char, next: char) -> bool {
    if is_cjk_fullwidth_punct(prev) || is_cjk_fullwidth_punct(next) {
        return false;
    }
    if is_cjk_or_kana(prev) && is_cjk_or_kana(next) {
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: build a `TextObservation` from top-left pixel coordinates on an
    /// image of size `(img_w, img_h)` so test fixtures are intuitive to read.
    fn obs_px(
        text: &str,
        x_left: f64,
        y_top: f64,
        w: f64,
        h: f64,
        img_w: f64,
        img_h: f64,
    ) -> TextObservation {
        let nx = x_left / img_w;
        let nw = w / img_w;
        let nh = h / img_h;
        // Convert top-left y_top to Vision bottom-left origin y.
        let ny = 1.0 - (y_top + h) / img_h;
        TextObservation::new(text, 0.99, nx, ny, nw, nh)
    }

    #[test]
    fn converts_vision_bottom_left_coords_to_top_to_bottom_order() {
        let obs = vec![
            TextObservation::new("Bottom line", 0.99, 0.1, 0.10, 0.4, 0.08),
            TextObservation::new("Top line", 0.99, 0.1, 0.80, 0.4, 0.08),
            TextObservation::new("Middle line", 0.99, 0.1, 0.45, 0.4, 0.08),
        ];
        // Note: large gaps between lines here are uniform (0.27 each), so no
        // spurious blank lines should be emitted.
        let lines = reconstruct_lines(&obs, 800.0, 400.0);
        assert_eq!(lines, vec!["Top line", "Middle line", "Bottom line"]);
    }

    #[test]
    fn reconstructs_3x3_table_from_column_major_order_with_tabs() {
        let (w, h) = (900.0, 220.0);
        // Simulate Vision returning a 3x3 table strictly column-by-column.
        let obs = vec![
            // Column 1
            obs_px("指标名称", 30.0, 30.0, 100.0, 24.0, w, h),
            obs_px("冷启动耗时", 30.0, 95.0, 125.0, 24.0, w, h),
            obs_px("热识别耗时", 30.0, 160.0, 125.0, 24.0, w, h),
            // Column 2
            obs_px("当前值", 340.0, 30.0, 75.0, 24.0, w, h),
            obs_px("850 ms", 340.0, 95.0, 85.0, 24.0, w, h),
            obs_px("260 ms", 340.0, 160.0, 85.0, 24.0, w, h),
            // Column 3
            obs_px("目标值", 650.0, 30.0, 75.0, 24.0, w, h),
            obs_px("200 ms", 650.0, 95.0, 85.0, 24.0, w, h),
            obs_px("100 ms", 650.0, 160.0, 85.0, 24.0, w, h),
        ];

        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(
            lines,
            vec![
                "指标名称\t当前值\t目标值",
                "冷启动耗时\t850 ms\t200 ms",
                "热识别耗时\t260 ms\t100 ms",
            ]
        );
    }

    #[test]
    fn reconstructs_key_value_pairs_as_tab_separated_rows() {
        let (w, h) = (640.0, 220.0);
        let obs = vec![
            obs_px("Model", 24.0, 24.0, 68.0, 22.0, w, h),
            obs_px("Memory", 24.0, 72.0, 84.0, 22.0, w, h),
            obs_px("OS", 24.0, 120.0, 36.0, 22.0, w, h),
            obs_px("Storage", 24.0, 168.0, 80.0, 22.0, w, h),
            obs_px("Apple M4 Pro", 320.0, 24.0, 140.0, 22.0, w, h),
            obs_px("48 GB", 320.0, 72.0, 65.0, 22.0, w, h),
            obs_px("macOS 26.7", 320.0, 120.0, 125.0, 22.0, w, h),
            obs_px("1 TB SSD", 320.0, 168.0, 96.0, 22.0, w, h),
        ];

        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(
            lines,
            vec![
                "Model\tApple M4 Pro",
                "Memory\t48 GB",
                "OS\tmacOS 26.7",
                "Storage\t1 TB SSD",
            ]
        );
    }

    #[test]
    fn merges_same_line_cjk_and_latin_fragments_with_natural_spacing() {
        let (w, h) = (800.0, 180.0);
        let obs = vec![
            // Line 1: two CJK fragments with a small gap → no space
            obs_px("中文段落", 20.0, 20.0, 96.0, 24.0, w, h),
            obs_px("直接拼接", 122.0, 21.0, 96.0, 24.0, w, h),
            // Line 2: two Latin fragments with a normal word gap → single space
            obs_px("Hello", 20.0, 72.0, 60.0, 24.0, w, h),
            obs_px("world", 92.0, 72.0, 60.0, 24.0, w, h),
            // Line 3: CJK + Latin with a visible space, then large tab gap to status
            obs_px("引擎", 20.0, 124.0, 48.0, 24.0, w, h),
            obs_px("Vision", 78.0, 124.0, 72.0, 24.0, w, h),
            obs_px("就绪", 260.0, 124.0, 48.0, 24.0, w, h),
        ];

        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(lines, vec!["中文段落直接拼接", "Hello world", "引擎 Vision\t就绪"]);
    }

    #[test]
    fn preserves_blank_line_between_paragraphs() {
        let (w, h) = (800.0, 320.0);
        let obs = vec![
            // Paragraph 1 (tight 8px vertical gap)
            obs_px("First paragraph line one.", 20.0, 20.0, 300.0, 22.0, w, h),
            obs_px("First paragraph line two.", 20.0, 50.0, 300.0, 22.0, w, h),
            obs_px("First paragraph line three.", 20.0, 80.0, 300.0, 22.0, w, h),
            // Paragraph break: 46px gap (> 1.6 * 8px and > 0.8 * 22px)
            obs_px("Second paragraph line one.", 20.0, 148.0, 300.0, 22.0, w, h),
            obs_px("Second paragraph line two.", 20.0, 178.0, 300.0, 22.0, w, h),
        ];

        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(
            lines,
            vec![
                "First paragraph line one.",
                "First paragraph line two.",
                "First paragraph line three.",
                "",
                "Second paragraph line one.",
                "Second paragraph line two.",
            ]
        );
    }

    #[test]
    fn reads_two_column_prose_left_column_then_right_column() {
        let (w, h) = (1000.0, 360.0);
        let obs = vec![
            // Full-width title above both columns
            obs_px(
                "On-Device OCR Layout Reconstruction in Practice",
                120.0,
                20.0,
                760.0,
                26.0,
                w,
                h,
            ),
            // Left column (x: 40..450, 410px wide ≈ 20.5 ems)
            obs_px("Left column first sentence line one", 40.0, 80.0, 405.0, 20.0, w, h),
            obs_px("continues cleanly onto the next row", 40.0, 110.0, 410.0, 20.0, w, h),
            obs_px("without mixing into the right side", 40.0, 140.0, 395.0, 20.0, w, h),
            obs_px("of the two-column page layout.", 40.0, 170.0, 360.0, 20.0, w, h),
            // Right column (x: 540..950, 410px wide ≈ 20.5 ems, interleaved in input)
            obs_px("Right column begins after the gutter", 540.0, 80.0, 405.0, 20.0, w, h),
            obs_px("and preserves every paragraph break", 540.0, 110.0, 400.0, 20.0, w, h),
            obs_px("independently from the left column", 540.0, 140.0, 395.0, 20.0, w, h),
            obs_px("until the end of the article.", 540.0, 170.0, 355.0, 20.0, w, h),
        ];

        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(
            lines,
            vec![
                "On-Device OCR Layout Reconstruction in Practice",
                "Left column first sentence line one",
                "continues cleanly onto the next row",
                "without mixing into the right side",
                "of the two-column page layout.",
                "Right column begins after the gutter",
                "and preserves every paragraph break",
                "independently from the left column",
                "until the end of the article.",
            ]
        );
    }

    #[test]
    fn tall_narrow_image_does_not_misclassify_normal_word_gap_as_tab() {
        // Tall mobile screenshot (300×1200): a 10px word gap is 0.033 in
        // normalized X while a 24px line is 0.020 in normalized Y. Without
        // pixel scaling this would look like 1.67 * h (false tab).
        let (w, h) = (300.0, 1200.0);
        let obs = vec![
            obs_px("Apple", 20.0, 100.0, 70.0, 24.0, w, h),
            obs_px("Vision", 100.0, 100.0, 75.0, 24.0, w, h),
        ];
        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(lines, vec!["Apple Vision"]);
    }

    #[test]
    fn tight_stacked_lines_with_horizontal_overlap_do_not_merge() {
        let (w, h) = (600.0, 200.0);
        // Boxes slightly overlap vertically (11px apart on 24px tall glyph boxes)
        // while sharing the same horizontal span.
        let obs = vec![
            obs_px("let a = 1;", 20.0, 20.0, 140.0, 24.0, w, h),
            obs_px("let b = 2;", 20.0, 31.0, 140.0, 24.0, w, h),
        ];
        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(lines, vec!["let a = 1;", "let b = 2;"]);
    }

    #[test]
    fn separates_tight_staggered_rows_but_keeps_inline_fragments() {
        let (w, h) = (500.0, 160.0);
        let obs = [
            obs_px("缩进的第二行", 145.0, 31.0, 150.0, 24.0, w, h),
            obs_px("第一行", 20.0, 20.0, 80.0, 24.0, w, h),
            obs_px("结束", 300.0, 34.0, 50.0, 20.0, w, h),
        ];
        assert_eq!(
            reconstruct_lines(&obs, w, h),
            ["第一行", "缩进的第二行结束"]
        );
    }

    #[test]
    fn detects_a_missing_row_even_when_vision_boxes_overlap() {
        let (w, h) = (400.0, 160.0);
        let obs = [
            obs_px("一", 20.0, 10.0, 120.0, 26.0, w, h),
            obs_px("二", 20.0, 31.0, 120.0, 26.0, w, h),
            obs_px("三", 20.0, 73.0, 120.0, 26.0, w, h),
            obs_px("四", 20.0, 94.0, 120.0, 26.0, w, h),
        ];
        assert_eq!(reconstruct_lines(&obs, w, h), ["一", "二", "", "三", "四"]);
    }

    #[test]
    fn uneven_glyph_heights_do_not_create_blank_rows() {
        let (w, h) = (400.0, 200.0);
        let obs = [
            obs_px("大标题", 20.0, 10.0, 150.0, 36.0, w, h),
            obs_px("正文", 20.0, 55.0, 100.0, 18.0, w, h),
            obs_px("下一行", 20.0, 91.0, 100.0, 18.0, w, h),
        ];
        assert_eq!(reconstruct_lines(&obs, w, h), ["大标题", "正文", "下一行"]);
    }

    #[test]
    fn suppresses_overlapping_duplicates_but_preserves_real_repetitions() {
        let (w, h) = (400.0, 180.0);
        let mut shadow = obs_px("重影|", 21.0, 21.0, 53.0, 23.0, w, h);
        shadow.confidence = 0.2;
        let mut obs = [
            shadow,
            obs_px("影", 45.0, 20.0, 24.0, 23.0, w, h),
            obs_px("重影", 20.0, 20.0, 50.0, 24.0, w, h),
            obs_px("重影", 21.0, 19.0, 49.0, 24.0, w, h),
            obs_px("重影", 75.0, 20.0, 50.0, 24.0, w, h),
            obs_px("重影", 20.0, 44.0, 50.0, 24.0, w, h),
        ];
        for _ in 0..2 {
            assert_eq!(reconstruct_lines(&obs, w, h), ["重影重影", "重影"]);
            obs.reverse();
        }
    }

    #[test]
    fn drops_isolated_specks_without_losing_real_punctuation_or_code() {
        let (w, h) = (400.0, 160.0);
        let mut speck = obs_px("|", 380.0, 5.0, 3.0, 8.0, w, h);
        speck.confidence = 0.3;
        let mut dot = obs_px(".", 135.0, 45.0, 4.0, 5.0, w, h);
        dot.confidence = 0.15;
        let obs = [
            speck,
            obs_px("Hello\u{200b}", 20.0, 30.0, 55.0, 22.0, w, h),
            obs_px(", world", 77.0, 30.0, 57.0, 22.0, w, h),
            dot,
            obs_px("}", 20.0, 60.0, 10.0, 22.0, w, h),
        ];
        assert_eq!(reconstruct_lines(&obs, w, h), ["Hello, world.", "}"]);
        assert_eq!(reconstruct_lines(&obs[..1], w, h), ["|"]);
    }

    #[test]
    fn empty_and_whitespace_only_observations_return_empty() {
        let obs = vec![
            TextObservation::new("   ", 0.5, 0.1, 0.5, 0.2, 0.1),
            TextObservation::new("", 0.0, 0.1, 0.3, 0.2, 0.1),
        ];
        assert!(reconstruct_lines(&obs, 800.0, 600.0).is_empty());
        assert!(reconstruct_lines(&[], 800.0, 600.0).is_empty());
    }

    #[test]
    fn reads_unbalanced_two_column_prose_in_column_order() {
        let (w, h) = (1000.0, 320.0);
        let obs = vec![
            // Left column: 4 lines
            obs_px("Left paragraph line one", 30.0, 20.0, 380.0, 22.0, w, h),
            obs_px("Left paragraph line two", 30.0, 56.0, 380.0, 22.0, w, h),
            obs_px("Left paragraph line three", 30.0, 92.0, 380.0, 22.0, w, h),
            obs_px("Left paragraph line four", 30.0, 128.0, 300.0, 22.0, w, h),
            // Right column: 3 lines at different Y offsets
            obs_px("Right column starts here", 540.0, 32.0, 390.0, 22.0, w, h),
            obs_px("continues on line two", 540.0, 74.0, 360.0, 22.0, w, h),
            obs_px("and finishes on line three", 540.0, 116.0, 380.0, 22.0, w, h),
        ];
        let lines = reconstruct_lines(&obs, w, h);
        assert_eq!(
            lines,
            vec![
                "Left paragraph line one",
                "Left paragraph line two",
                "Left paragraph line three",
                "Left paragraph line four",
                "Right column starts here",
                "continues on line two",
                "and finishes on line three",
            ]
        );
    }
}
