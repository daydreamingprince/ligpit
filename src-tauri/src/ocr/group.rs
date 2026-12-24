//! Shared page layout grouping for OS text readers.
//!
//! Observations from Apple Vision or Windows.Media.Ocr are boxes around words
//! or text fragments. They are first rotated into the page's own frame using
//! a robust median of the long edge directions (weighted by edge length), then
//! grouped into reading lines by vertical overlap against a single anchor
//! line height that never grows with the group. Pieces whose spans along the
//! reading direction overlap are never put on one line; a piece that could
//! join several lines takes the nearest one it does not overlap. Fragments on
//! the same line are joined left to right, so item names and their prices stay
//! paired even on slightly tilted phone photos with tight line spacing.

use crate::ocr::{OcrBBox, OcrLine};
use std::cmp::Ordering;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OcrPoint {
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TextObservation {
    pub text: String,
    pub confidence: Option<f32>,
    /// Top-left, top-right, bottom-right, bottom-left in normalized image
    /// coordinates with the origin at the top-left and y increasing downward.
    pub corners: [OcrPoint; 4],
}

fn normalize_angle(mut angle: f32) -> f32 {
    use std::f32::consts::FRAC_PI_2;
    let pi = std::f32::consts::PI;
    while angle > FRAC_PI_2 {
        angle -= pi;
    }
    while angle < -FRAC_PI_2 {
        angle += pi;
    }
    angle
}

/// Estimates the page rotation in radians from long observation edges.
/// Positive angles rotate clockwise in image coordinates.
pub fn estimate_page_angle(observations: &[TextObservation]) -> f32 {
    let mut samples: Vec<(f32, f32)> = Vec::new();
    for observation in observations {
        let corners = observation.corners;
        for (from, to) in [(0usize, 1usize), (3, 2)] {
            let dx = corners[to].x - corners[from].x;
            let dy = corners[to].y - corners[from].y;
            let length = (dx * dx + dy * dy).sqrt();
            if length < 1e-4 {
                continue;
            }
            let angle = normalize_angle(dy.atan2(dx));
            // Longer lines are more reliable; square the length so small
            // fragments cannot sway the page angle.
            samples.push((angle, length * length));
        }
    }
    if samples.is_empty() {
        return 0.0;
    }
    samples.sort_by(|left, right| left.0.partial_cmp(&right.0).unwrap_or(Ordering::Equal));
    let total: f32 = samples.iter().map(|(_, weight)| *weight).sum();
    let half = total / 2.0;
    let mut cumulative = 0.0;
    for (angle, weight) in samples {
        cumulative += weight;
        if cumulative >= half {
            return angle;
        }
    }
    0.0
}

#[derive(Clone, Copy)]
struct AlignedBox {
    min_x: f32,
    max_x: f32,
    min_y: f32,
    max_y: f32,
}

impl AlignedBox {
    fn height(&self) -> f32 {
        (self.max_y - self.min_y).max(1e-5)
    }

    fn center_y(&self) -> f32 {
        (self.min_y + self.max_y) / 2.0
    }
}

struct Placed {
    text: String,
    confidence: Option<f32>,
    aligned: AlignedBox,
    original: AlignedBox,
    ambiguous: bool,
}

/// Horizontal overlap (in normalized page coordinates) still allowed between
/// two pieces on the same line, for example adjacent words whose boxes overlap
/// slightly after rotation.
const READING_OVERLAP_TOLERANCE: f32 = 0.01;
/// Minimum vertical overlap, as a fraction of the smaller piece height, for
/// two pieces to share a line. Pieces on one line overlap almost fully, while
/// tight neighbouring rows only graze each other.
const MIN_VERTICAL_OVERLAP_RATIO: f32 = 0.5;

struct Group {
    members: Vec<Placed>,
    anchor_top: f32,
    anchor_bottom: f32,
    anchor_height: f32,
    min_top: f32,
    min_x: f32,
    isolated: bool,
}

impl Group {
    fn new(placed: Placed) -> Self {
        let isolated = placed.ambiguous;
        let min_top = placed.aligned.min_y;
        let min_x = placed.aligned.min_x;
        Self {
            anchor_top: placed.aligned.min_y,
            anchor_bottom: placed.aligned.max_y,
            anchor_height: placed.aligned.height(),
            members: vec![placed],
            min_top,
            min_x,
            isolated,
        }
    }

    fn accepts(&self, placed: &Placed) -> bool {
        if self.isolated {
            return false;
        }
        let candidate = &placed.aligned;
        let min_height = self.anchor_height.min(candidate.height()).max(1e-5);
        let overlap = (self.anchor_bottom.min(candidate.max_y)
            - self.anchor_top.max(candidate.min_y))
        .max(0.0);
        if overlap >= min_height * MIN_VERTICAL_OVERLAP_RATIO {
            return true;
        }
        let center_diff =
            (candidate.center_y() - (self.anchor_top + self.anchor_bottom) / 2.0).abs();
        center_diff <= min_height * 0.35
    }

    fn horizontal_overlap(&self, candidate: &AlignedBox) -> bool {
        self.members.iter().any(|member| {
            let overlap = member.aligned.max_x.min(candidate.max_x)
                - member.aligned.min_x.max(candidate.min_x);
            overlap > READING_OVERLAP_TOLERANCE
        })
    }

    fn vertical_distance(&self, placed: &Placed) -> f32 {
        let anchor_center = (self.anchor_top + self.anchor_bottom) / 2.0;
        (placed.aligned.center_y() - anchor_center).abs()
    }

    fn add(&mut self, placed: Placed) {
        if placed.aligned.height() > self.anchor_height {
            self.anchor_top = placed.aligned.min_y;
            self.anchor_bottom = placed.aligned.max_y;
            self.anchor_height = placed.aligned.height();
        }
        self.min_top = self.min_top.min(placed.aligned.min_y);
        self.min_x = self.min_x.min(placed.aligned.min_x);
        self.members.push(placed);
    }
}

fn box_of(corners: [OcrPoint; 4]) -> AlignedBox {
    let mut min_x = f32::INFINITY;
    let mut max_x = f32::NEG_INFINITY;
    let mut min_y = f32::INFINITY;
    let mut max_y = f32::NEG_INFINITY;
    for point in corners {
        min_x = min_x.min(point.x);
        max_x = max_x.max(point.x);
        min_y = min_y.min(point.y);
        max_y = max_y.max(point.y);
    }
    AlignedBox {
        min_x,
        max_x,
        min_y,
        max_y,
    }
}

fn vertically_contains_center(outer: &AlignedBox, inner: &AlignedBox) -> bool {
    let center = inner.center_y();
    center >= outer.min_y && center <= outer.max_y
}

fn same_row_vertically(left: &AlignedBox, right: &AlignedBox) -> bool {
    let min_height = left.height().min(right.height()).max(1e-5);
    let overlap = (left.max_y.min(right.max_y) - left.min_y.max(right.min_y)).max(0.0);
    if overlap >= min_height * MIN_VERTICAL_OVERLAP_RATIO {
        return true;
    }
    (left.center_y() - right.center_y()).abs() <= min_height * 0.35
}

/// Marks a piece whose vertical span covers the centers of pieces from two
/// or more different rows. Its own row is unknown, so it must stay alone and
/// never pull pieces from either row into a wrong pairing.
fn mark_ambiguous_rows(placed: &mut [Placed]) {
    let boxes: Vec<AlignedBox> = placed.iter().map(|item| item.aligned).collect();
    let mut ambiguous = vec![false; boxes.len()];
    for (outer_index, outer) in boxes.iter().enumerate() {
        let covered: Vec<usize> = boxes
            .iter()
            .enumerate()
            .filter(|(inner_index, inner)| {
                *inner_index != outer_index && vertically_contains_center(outer, inner)
            })
            .map(|(inner_index, _)| inner_index)
            .collect();
        if covered.len() < 2 {
            continue;
        }
        let mut visited = vec![false; covered.len()];
        let mut components = 0usize;
        for start in 0..covered.len() {
            if visited[start] {
                continue;
            }
            components += 1;
            let mut stack = vec![start];
            visited[start] = true;
            while let Some(current) = stack.pop() {
                for other in 0..covered.len() {
                    if !visited[other]
                        && same_row_vertically(&boxes[covered[current]], &boxes[covered[other]])
                    {
                        visited[other] = true;
                        stack.push(other);
                    }
                }
            }
        }
        if components >= 2 {
            ambiguous[outer_index] = true;
        }
    }
    for (item, flag) in placed.iter_mut().zip(ambiguous) {
        item.ambiguous = flag;
    }
}

/// Rotates all observations into the estimated page frame and groups them
/// into natural reading-order lines.
pub fn group_observations(observations: Vec<TextObservation>) -> Vec<OcrLine> {
    if observations.is_empty() {
        return Vec::new();
    }
    let angle = estimate_page_angle(&observations);
    let cos = angle.cos();
    let sin = angle.sin();

    let mut placed = Vec::with_capacity(observations.len());
    for observation in observations {
        let text = clean_amount_junk(observation.text.trim());
        if text.trim().is_empty() {
            continue;
        }
        let mut rotated = [OcrPoint { x: 0.0, y: 0.0 }; 4];
        for (index, point) in observation.corners.iter().enumerate() {
            rotated[index] = OcrPoint {
                x: point.x * cos + point.y * sin,
                y: -point.x * sin + point.y * cos,
            };
        }
        placed.push(Placed {
            text,
            confidence: observation.confidence,
            aligned: box_of(rotated),
            original: box_of(observation.corners),
            ambiguous: false,
        });
    }
    if placed.is_empty() {
        return Vec::new();
    }
    mark_ambiguous_rows(&mut placed);
    placed.sort_by(|left, right| {
        left.aligned
            .min_y
            .partial_cmp(&right.aligned.min_y)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                left.aligned
                    .min_x
                    .partial_cmp(&right.aligned.min_x)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                left.aligned
                    .max_y
                    .partial_cmp(&right.aligned.max_y)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                left.aligned
                    .max_x
                    .partial_cmp(&right.aligned.max_x)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| left.text.cmp(&right.text))
    });

    let mut groups: Vec<Group> = Vec::new();
    for item in placed {
        if item.ambiguous {
            groups.push(Group::new(item));
            continue;
        }
        let mut best: Option<(usize, f32)> = None;
        for (index, group) in groups.iter().enumerate() {
            if !group.accepts(&item) || group.horizontal_overlap(&item.aligned) {
                continue;
            }
            let distance = group.vertical_distance(&item);
            if best.is_none_or(|(_, best_distance)| distance < best_distance) {
                best = Some((index, distance));
            }
        }
        if let Some((index, _)) = best {
            groups[index].add(item);
        } else {
            groups.push(Group::new(item));
        }
    }

    groups.sort_by(|left, right| {
        left.min_top
            .partial_cmp(&right.min_top)
            .unwrap_or(Ordering::Equal)
            .then_with(|| {
                left.min_x
                    .partial_cmp(&right.min_x)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                left.anchor_bottom
                    .partial_cmp(&right.anchor_bottom)
                    .unwrap_or(Ordering::Equal)
            })
            .then_with(|| {
                left.members
                    .first()
                    .map(|member| member.text.as_str())
                    .cmp(&right.members.first().map(|member| member.text.as_str()))
            })
    });

    let mut out = Vec::with_capacity(groups.len());
    for mut group in groups {
        group.members.sort_by(|left, right| {
            left.aligned
                .min_x
                .partial_cmp(&right.aligned.min_x)
                .unwrap_or(Ordering::Equal)
                .then_with(|| {
                    left.aligned
                        .min_y
                        .partial_cmp(&right.aligned.min_y)
                        .unwrap_or(Ordering::Equal)
                })
                .then_with(|| left.text.cmp(&right.text))
        });
        let text = group
            .members
            .iter()
            .map(|member| member.text.trim())
            .filter(|piece| !piece.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if text.is_empty() {
            continue;
        }
        let confidences: Vec<f32> = group
            .members
            .iter()
            .filter_map(|member| member.confidence)
            .collect();
        let confidence = if confidences.is_empty() {
            None
        } else {
            Some(confidences.iter().sum::<f32>() / confidences.len() as f32)
        };
        let min_x = group
            .members
            .iter()
            .map(|member| member.original.min_x)
            .fold(f32::INFINITY, f32::min);
        let min_y = group
            .members
            .iter()
            .map(|member| member.original.min_y)
            .fold(f32::INFINITY, f32::min);
        let max_x = group
            .members
            .iter()
            .map(|member| member.original.max_x)
            .fold(f32::NEG_INFINITY, f32::max);
        let max_y = group
            .members
            .iter()
            .map(|member| member.original.max_y)
            .fold(f32::NEG_INFINITY, f32::max);
        out.push(OcrLine {
            text,
            bbox: Some(OcrBBox {
                x: min_x.clamp(0.0, 1.0),
                y: min_y.clamp(0.0, 1.0),
                width: (max_x - min_x).max(0.0).clamp(0.0, 1.0),
                height: (max_y - min_y).max(0.0).clamp(0.0, 1.0),
            }),
            confidence,
        });
    }
    out
}

fn clean_token(token: &str) -> String {
    let Some(start) = token
        .char_indices()
        .find(|(_, ch)| ch.is_ascii_digit())
        .map(|(index, _)| index)
    else {
        return token.to_string();
    };
    let prefix = &token[..start];
    let rest = &token[start..];
    let chars: Vec<char> = rest.chars().collect();
    let mut index = 0usize;
    let mut saw_digit = false;
    let mut saw_separator = false;
    while index < chars.len() && chars[index].is_ascii_digit() {
        saw_digit = true;
        index += 1;
    }
    if !saw_digit {
        return token.to_string();
    }
    loop {
        let next = index;
        if next >= chars.len() || (chars[next] != '.' && chars[next] != ',') {
            break;
        }
        if next + 1 >= chars.len() || !chars[next + 1].is_ascii_digit() {
            break;
        }
        saw_separator = true;
        index = next + 2;
        while index < chars.len() && chars[index].is_ascii_digit() {
            index += 1;
        }
    }
    if !saw_separator || index >= chars.len() {
        return token.to_string();
    }
    let suffix: String = chars[index..].iter().collect();
    // Only strip trailing letter-like or non-ASCII junk. Punctuation and
    // ASCII symbols stay untouched, and any ASCII digit means this is not a
    // trailing-junk case at all.
    let is_junk = !suffix.is_empty()
        && suffix
            .chars()
            .all(|ch| !ch.is_ascii_digit() && (ch.is_alphabetic() || !ch.is_ascii()));
    if !is_junk {
        return token.to_string();
    }
    // One capital after exactly two decimals is a till's tax mark, not a unit.
    let tax_mark = matches!(
        suffix.as_str(),
        "A" | "B" | "E" | "N" | "T" | "V" | "X" | "Z"
    ) && index >= 3
        && matches!(chars[index - 3], '.' | ',');
    if !tax_mark
        && (TRAILING_CURRENCY_SIGNS.contains(&suffix.as_str())
            || KEPT_TAILS.contains(&suffix.as_str()))
    {
        return token.to_string();
    }
    let core: String = chars[..index].iter().collect();
    format!("{prefix}{core}")
}

/// Currency signs that stay attached after an amount. Shared with the filing
/// rules so both amount cleaning and receipt matching accept the same signs.
pub const TRAILING_CURRENCY_SIGNS: &[&str] = &[
    "zł", "Kč", "₹", "₩", "₫", "฿", "€", "£", "¥", "₱", "¢", "₺", "₽", "₪",
];

const KEPT_TAILS: &[&str] = &[
    "l", "L", "ml", "mL", "ML", "g", "kg", "KG", "mg", "lb", "oz", "km", "m", "cm", "mm", "in",
    "ft", "V", "W", "kW", "kWh", "Wh", "Ah", "mAh", "A", "Hz", "kHz", "MHz", "GHz", "MB", "GB",
    "TB", "pc", "pcs", "x", "yr", "yrs", "mo", "AM", "PM", "am", "pm", "°C",
];

/// Removes stray non-digit junk attached to the end of a complete decimal
/// amount without changing any digit. Incomplete amounts are left untouched.
pub fn clean_amount_junk(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut token = String::new();
    for ch in text.chars() {
        if ch.is_whitespace() {
            if !token.is_empty() {
                out.push_str(&clean_token(&token));
                token.clear();
            }
            out.push(ch);
        } else {
            token.push(ch);
        }
    }
    if !token.is_empty() {
        out.push_str(&clean_token(&token));
    }
    out
}

/// Chooses the top text candidate unless a lower candidate is already clean
/// and has exactly the same cleaned text (so no digit can ever change).
pub fn choose_candidate(candidates: &[String]) -> String {
    let Some(top) = candidates.first() else {
        return String::new();
    };
    let cleaned = clean_amount_junk(top);
    if cleaned != *top {
        for candidate in candidates.iter().skip(1) {
            if *candidate == cleaned && clean_amount_junk(candidate) == *candidate {
                return candidate.clone();
            }
        }
    }
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect_obs(text: &str, x: f32, y: f32, width: f32, height: f32) -> TextObservation {
        TextObservation {
            text: text.to_string(),
            confidence: Some(0.9),
            corners: [
                OcrPoint { x, y },
                OcrPoint { x: x + width, y },
                OcrPoint {
                    x: x + width,
                    y: y + height,
                },
                OcrPoint { x, y: y + height },
            ],
        }
    }

    fn rotate_observation(observation: TextObservation, degrees: f32) -> TextObservation {
        let radians = degrees.to_radians();
        let cos = radians.cos();
        let sin = radians.sin();
        let center_x = 0.5f32;
        let center_y = 0.5f32;
        let mut rotated = observation;
        for point in &mut rotated.corners {
            let dx = point.x - center_x;
            let dy = point.y - center_y;
            point.x = center_x + dx * cos - dy * sin;
            point.y = center_y + dx * sin + dy * cos;
        }
        rotated
    }

    fn receipt_observations(degrees: f32, tight: bool) -> Vec<TextObservation> {
        let mut out = vec![
            rect_obs("SUNRISE SUPERMARKET", 0.22, 0.08, 0.56, 0.05),
            rect_obs("VAT REG TIN 000-123-456-000", 0.20, 0.15, 0.60, 0.035),
            rect_obs("12-19-26 18:02", 0.16, 0.20, 0.28, 0.032),
        ];
        let (height, step) = if tight {
            (0.032, 0.036)
        } else {
            (0.034, 0.055)
        };
        let mut y = 0.30;
        for (item, price) in [
            ("Rice 5kg", "289.00Ś"),
            ("Eggs 12s", "118.50"),
            ("Cooking oil", "95.00"),
            ("Brown sugar 1kg", "88.00"),
            ("TOTAL DUE", "590.50"),
            ("GCASH", "590.50"),
        ] {
            out.push(rect_obs(item, 0.16, y, 0.30, height));
            out.push(rect_obs(price, 0.68, y, 0.16, height));
            y += step;
        }
        out.into_iter()
            .map(|observation| rotate_observation(observation, degrees))
            .collect()
    }

    #[test]
    fn pairs_items_and_prices_at_every_angle_and_spacing() {
        for degrees in [0.0f32, 3.0, -3.0, 6.0, 10.0] {
            for tight in [false, true] {
                let lines = group_observations(receipt_observations(degrees, tight));
                let texts: Vec<String> = lines.iter().map(|line| line.text.clone()).collect();
                for (item, price) in [
                    ("Rice 5kg", "289.00"),
                    ("Eggs 12s", "118.50"),
                    ("Cooking oil", "95.00"),
                    ("Brown sugar 1kg", "88.00"),
                    ("TOTAL DUE", "590.50"),
                    ("GCASH", "590.50"),
                ] {
                    assert!(
                        texts
                            .iter()
                            .any(|line| line.contains(item) && line.contains(price)),
                        "degrees={degrees} tight={tight}: {item} + {price} not on one line: {texts:?}"
                    );
                }
                let title = texts
                    .iter()
                    .position(|line| line.contains("SUNRISE SUPERMARKET"))
                    .expect("title");
                let rice = texts
                    .iter()
                    .position(|line| line.contains("Rice 5kg"))
                    .expect("rice");
                let total = texts
                    .iter()
                    .position(|line| line.contains("TOTAL DUE"))
                    .expect("total");
                assert!(title < rice && rice < total, "{texts:?}");
            }
        }
    }

    #[test]
    fn large_title_beside_small_text_stays_on_one_line() {
        for degrees in [0.0f32, 3.0, -3.0, 10.0] {
            let observations = vec![
                rotate_observation(rect_obs("BIG TITLE", 0.10, 0.20, 0.30, 0.08), degrees),
                rotate_observation(rect_obs("small note", 0.45, 0.24, 0.20, 0.025), degrees),
            ];
            let lines = group_observations(observations);
            assert_eq!(lines.len(), 1, "degrees={degrees}: {lines:?}");
            assert!(lines[0].text.contains("BIG TITLE"));
            assert!(lines[0].text.contains("small note"));
        }
    }

    #[test]
    fn letter_paragraphs_stay_in_order() {
        let observations = vec![
            rect_obs("Dear neighbour,", 0.12, 0.10, 0.32, 0.03),
            rect_obs(
                "This is the first paragraph line one",
                0.12,
                0.16,
                0.68,
                0.028,
            ),
            rect_obs(
                "and the second line of the paragraph",
                0.12,
                0.20,
                0.66,
                0.028,
            ),
            rect_obs("Sincerely,", 0.12, 0.30, 0.22, 0.03),
        ];
        let lines = group_observations(observations);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "Dear neighbour,",
                "This is the first paragraph line one",
                "and the second line of the paragraph",
                "Sincerely,"
            ]
        );
    }

    fn receipt_observations_with_spacing(
        degrees: f32,
        height: f32,
        step: f32,
        skip: Option<&str>,
    ) -> Vec<TextObservation> {
        let mut out = vec![
            rect_obs("SUNRISE SUPERMARKET", 0.22, 0.06, 0.56, 0.05),
            rect_obs("12-19-26 18:02", 0.16, 0.15, 0.28, 0.032),
        ];
        let mut y = 0.26;
        for (item, price) in [
            ("Rice 5kg", "289.00"),
            ("Eggs 12s", "118.50"),
            ("Cooking oil 1L", "95.00"),
        ] {
            if skip != Some(item) {
                out.push(rect_obs(item, 0.16, y, 0.30, height));
            }
            out.push(rect_obs(price, 0.68, y, 0.16, height));
            y += step;
        }
        out.into_iter()
            .map(|observation| rotate_observation(observation, degrees))
            .collect()
    }

    #[test]
    fn missing_item_piece_does_not_join_two_prices_on_one_line() {
        let observations = receipt_observations_with_spacing(0.0, 0.036, 0.020, Some("Eggs 12s"));
        let lines = group_observations(observations);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        let joined = texts.join("\n");
        assert!(
            !texts
                .iter()
                .any(|line| line.contains("118.50") && line.contains("95.00")),
            "two prices from different rows shared a line: {joined}"
        );
        assert!(
            texts
                .iter()
                .any(|line| line.contains("Cooking oil 1L") && line.contains("95.00")),
            "remaining item and price should still pair: {joined}"
        );
        assert!(
            texts
                .iter()
                .any(|line| line.contains("Rice 5kg") && line.contains("289.00")),
            "first row should still pair: {joined}"
        );
    }

    #[test]
    fn tight_overlapping_rows_keep_every_item_with_its_own_price() {
        for degrees in [0.0f32, 3.0, -3.0] {
            let observations = receipt_observations_with_spacing(degrees, 0.036, 0.020, None);
            let lines = group_observations(observations);
            let texts: Vec<String> = lines.iter().map(|line| line.text.clone()).collect();
            let mut matched_lines = Vec::new();
            for (item, price) in [
                ("Rice 5kg", "289.00"),
                ("Eggs 12s", "118.50"),
                ("Cooking oil 1L", "95.00"),
            ] {
                let positions: Vec<usize> = texts
                    .iter()
                    .enumerate()
                    .filter(|(_, line)| line.contains(item) && line.contains(price))
                    .map(|(index, _)| index)
                    .collect();
                assert_eq!(
                    positions.len(),
                    1,
                    "degrees={degrees}: {item} with {price} not paired once: {texts:?}"
                );
                matched_lines.push(positions[0]);
                for (other_item, other_price) in [
                    ("Rice 5kg", "289.00"),
                    ("Eggs 12s", "118.50"),
                    ("Cooking oil 1L", "95.00"),
                ] {
                    if other_item == item {
                        continue;
                    }
                    assert!(
                        !(texts[positions[0]].contains(other_item)
                            || texts[positions[0]].contains(other_price)),
                        "degrees={degrees}: line mixes rows: {texts:?}"
                    );
                }
            }
            let mut unique = matched_lines.clone();
            unique.sort_unstable();
            unique.dedup();
            assert_eq!(unique.len(), matched_lines.len(), "{texts:?}");
        }
    }

    #[test]
    fn horizontally_overlapping_pieces_never_share_a_line() {
        let observations = vec![
            rect_obs("first piece", 0.20, 0.20, 0.30, 0.04),
            rect_obs("second piece", 0.24, 0.205, 0.30, 0.035),
        ];
        let lines = group_observations(observations);
        let texts: Vec<&str> = lines.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts.len(), 2, "{texts:?}");
        assert!(texts.contains(&"first piece"));
        assert!(texts.contains(&"second piece"));
    }

    #[test]
    fn same_line_words_columns_and_slightly_different_heights_join() {
        let observations = vec![
            rect_obs("left", 0.10, 0.20, 0.14, 0.030),
            rect_obs("right", 0.24, 0.205, 0.18, 0.028),
            rect_obs("650.00", 0.60, 0.195, 0.16, 0.036),
            rect_obs("sub", 0.45, 0.202, 0.08, 0.032),
        ];
        let lines = group_observations(observations);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].text, "left right sub 650.00");
    }

    #[test]
    fn adjacent_words_with_tiny_box_overlap_still_join() {
        let observations = vec![
            rect_obs("Cooking oil", 0.18, 0.30, 0.193, 0.038),
            rect_obs("1L", 0.371, 0.30, 0.054, 0.026),
        ];
        let lines = group_observations(observations);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert_eq!(lines[0].text, "Cooking oil 1L");
    }

    #[test]
    fn tall_piece_covering_two_rows_stays_alone_in_any_order() {
        let observations = vec![
            rect_obs("Rice 5kg", 0.16, 0.30, 0.25, 0.03),
            rect_obs("289.00", 0.68, 0.30, 0.15, 0.03),
            rect_obs("118.50", 0.68, 0.335, 0.15, 0.03),
            rect_obs("Cook ng Oil 1L", 0.16, 0.295, 0.30, 0.08),
            rect_obs("95.00", 0.68, 0.37, 0.15, 0.03),
        ];
        let expected = group_observations(observations.clone())
            .into_iter()
            .map(|line| line.text)
            .collect::<Vec<_>>();
        assert!(
            expected.iter().any(|line| line == "Cook ng Oil 1L"),
            "ambiguous piece must stay alone: {expected:?}"
        );
        assert!(
            !expected
                .iter()
                .any(|line| line.contains("Cook ng Oil 1L") && line.contains("118.50")),
            "ambiguous piece must not join a price: {expected:?}"
        );
        assert!(
            !expected
                .iter()
                .any(|line| line.contains("Cook ng Oil 1L") && line.contains("95.00")),
            "ambiguous piece must not join a price: {expected:?}"
        );
        assert!(
            !expected
                .iter()
                .any(|line| line.contains("118.50") && line.contains("95.00")),
            "two prices from different rows must stay apart: {expected:?}"
        );
        let mut reversed = observations.clone();
        reversed.reverse();
        let reversed_texts: Vec<String> = group_observations(reversed)
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(expected, reversed_texts);
        let mut rotated = observations.clone();
        rotated.rotate_left(2);
        let rotated_texts: Vec<String> = group_observations(rotated)
            .into_iter()
            .map(|line| line.text)
            .collect();
        assert_eq!(expected, rotated_texts);
    }

    #[test]
    fn large_title_beside_two_small_pieces_in_one_row_still_joins() {
        let observations = vec![
            rect_obs("BIG TITLE", 0.10, 0.20, 0.30, 0.08),
            rect_obs("small one", 0.45, 0.24, 0.15, 0.025),
            rect_obs("small two", 0.62, 0.24, 0.15, 0.025),
        ];
        let lines = group_observations(observations);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(lines[0].text.contains("BIG TITLE"));
        assert!(lines[0].text.contains("small one"));
        assert!(lines[0].text.contains("small two"));
    }

    #[test]
    fn units_and_currency_signs_stay_on_their_numbers() {
        for line in [
            "Total ₱1,250.00",
            "Rice 5kg 289.00",
            "Laptop 16in 32,990.00",
            "Charger 220V 450.00",
            "Warranty 3yr",
            "VAT 25% 62.50",
            "Water 1.5L 2 60.00",
            "Cable S$12.90",
            "Milk €49,-",
            "Paid 12:45PM",
            "12,99€",
            "45,00zł",
            "5.5kg",
            "2.4GHz",
            "12,000mAh",
            "1,250.00₱",
        ] {
            assert_eq!(clean_amount_junk(line), line);
        }
        // Junk and lone tax letters are still removed.
        assert_eq!(clean_amount_junk("289.00Ś"), "289.00");
        assert_eq!(clean_amount_junk("590.5îŘŚł₴"), "590.5");
        assert_eq!(clean_amount_junk("289.00V"), "289.00");
        for sign in TRAILING_CURRENCY_SIGNS {
            let line = format!("12,99{sign}");
            assert_eq!(clean_amount_junk(&line), line, "sign {sign}");
        }
    }

    #[test]
    fn only_trailing_junk_on_a_complete_amount_is_removed() {
        assert_eq!(clean_amount_junk("289.00Ś"), "289.00");
        assert_eq!(clean_amount_junk("Rice 5kg 289.00Ś"), "Rice 5kg 289.00");
        assert_eq!(clean_amount_junk("118.5îŘŚę"), "118.5");
        assert_eq!(clean_amount_junk("590.5îŘŚł₴"), "590.5");
        assert_eq!(clean_amount_junk("2,345.67₱"), "2,345.67₱");
        assert_eq!(clean_amount_junk("289.00"), "289.00");
        assert_eq!(clean_amount_junk("Rice 5kg"), "Rice 5kg");
        assert_eq!(clean_amount_junk("Amount 289."), "Amount 289.");
        assert_eq!(clean_amount_junk("118.îŘ"), "118.îŘ");
        assert_eq!(clean_amount_junk("12-19-26 18:02"), "12-19-26 18:02");
        assert_eq!(clean_amount_junk("Total (289.00)"), "Total (289.00)");
        assert_eq!(clean_amount_junk("5.00%"), "5.00%");
    }

    #[test]
    fn candidate_selection_prefers_a_clean_candidate_with_the_same_digits() {
        assert_eq!(
            choose_candidate(&["289.00Ś".to_string(), "289.00".to_string()]),
            "289.00"
        );
        assert_eq!(
            choose_candidate(&["118.5îŘŚ".to_string(), "118.50".to_string()]),
            "118.5"
        );
        assert_eq!(
            choose_candidate(&["abc 12.34Ś".to_string(), "abc 12.35".to_string()]),
            "abc 12.34"
        );
        assert_eq!(choose_candidate(&["clean text".to_string()]), "clean text");
    }
}
