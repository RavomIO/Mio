//! On-demand, zero-heap event timeline widget for device history and state transitions.

use crate::IRect;
use crate::font::{TextFont, draw_text_line};
use crate::pixel::Color;
use crate::surface::Canvas;
use crate::ui::Tone;

const SECS_PER_DAY: u64 = 86_400;

/// A single device event item supplied on demand by the application.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineEvent<'a> {
    /// Stable identifier used to anchor the scroll viewport across insertions.
    pub id: u64,
    /// Timestamp in seconds (monotonic or epoch). Used for day-boundary detection.
    pub timestamp_secs: u64,
    /// Formatted time column text (e.g. `"14:32"`).
    pub time_label: &'a str,
    /// Optional day header label (e.g. `"2026-12-31"`). Shown at the start of a new day group.
    pub day_label: Option<&'a str>,
    /// Semantic status tone for the timeline node indicator.
    pub tone: Tone,
    /// Event description text.
    pub text: &'a str,
}

/// On-demand, read-only event source provided by the application.
pub trait TimelineSource {
    /// Total number of events currently available.
    fn len(&self) -> usize;

    /// Returns `true` when there are no events.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the event at `index`, if in bounds.
    fn get(&self, index: usize) -> Option<TimelineEvent<'_>>;
}

impl<T: AsRef<[TimelineEvent<'static>]>> TimelineSource for T {
    fn len(&self) -> usize {
        self.as_ref().len()
    }

    fn get(&self, index: usize) -> Option<TimelineEvent<'_>> {
        self.as_ref().get(index).copied()
    }
}

/// Layout and visual configuration for a [`Timeline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineConfig<'a> {
    /// Width of the left time column in pixels.
    pub time_width: i32,
    /// Width of the center status/connector column in pixels.
    pub status_width: i32,
    /// Height of a single event row in pixels.
    pub row_height: i32,
    /// Height of a day-boundary header row in pixels.
    pub day_header_height: i32,
    /// Radius of each event node dot in pixels.
    pub node_radius: i32,
    /// Thickness of the vertical connector line in pixels.
    pub line_width: i32,
    /// Placeholder text rendered when the source is empty.
    pub empty_text: &'a str,
}

impl<'a> TimelineConfig<'a> {
    /// Compact default suitable for small embedded displays.
    pub const DEFAULT: Self = Self {
        time_width: 44,
        status_width: 16,
        row_height: 18,
        day_header_height: 14,
        node_radius: 2,
        line_width: 1,
        empty_text: "No events",
    };
}

impl Default for TimelineConfig<'_> {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// Persistent scroll and anchor state for a timeline viewport.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelineState {
    /// Scroll offset in physical pixels from the top of the virtual content.
    pub scroll_y: i32,
    /// Stable ID of the currently anchored event, if any.
    pub anchor_id: Option<u64>,
    /// Offset of the anchor event's top edge relative to the viewport top (`event_y - scroll_y`).
    pub anchor_offset: i32,
}

impl TimelineState {
    /// Returns a new state positioned at the top with no anchor.
    pub const fn new() -> Self {
        Self {
            scroll_y: 0,
            anchor_id: None,
            anchor_offset: 0,
        }
    }

    /// Computes total virtual content height for `source`.
    pub fn content_height<S: TimelineSource>(&self, source: &S, config: &TimelineConfig<'_>) -> i32 {
        let len = source.len();
        if len == 0 {
            return 0;
        }
        let mut y = 0i32;
        let mut prev_day: Option<u64> = None;
        for i in 0..len {
            let Some(ev) = source.get(i) else {
                break;
            };
            let day = ev.timestamp_secs / SECS_PER_DAY;
            if ev.day_label.is_some() && prev_day != Some(day) {
                y = y.saturating_add(config.day_header_height);
            }
            prev_day = Some(day);
            y = y.saturating_add(config.row_height);
        }
        y
    }

    /// Adjusts `scroll_y` so that the previously anchored event remains at the same
    /// pixel offset inside the viewport after new events are prepended or inserted.
    pub fn sync_anchor<S: TimelineSource>(&mut self, source: &S, config: &TimelineConfig<'_>) {
        let len = source.len();
        if len == 0 {
            self.scroll_y = 0;
            self.anchor_id = None;
            self.anchor_offset = 0;
            return;
        }
        let Some(anchor_id) = self.anchor_id else {
            self.update_anchor(source, config);
            return;
        };
        let mut y = 0i32;
        let mut prev_day: Option<u64> = None;
        for i in 0..len {
            let Some(ev) = source.get(i) else {
                break;
            };
            let day = ev.timestamp_secs / SECS_PER_DAY;
            if ev.day_label.is_some() && prev_day != Some(day) {
                y = y.saturating_add(config.day_header_height);
            }
            prev_day = Some(day);
            if ev.id == anchor_id {
                self.scroll_y = y.saturating_sub(self.anchor_offset).max(0);
                return;
            }
            y = y.saturating_add(config.row_height);
        }
        // Anchor event is no longer present; re-anchor on whatever is now visible.
        self.update_anchor(source, config);
    }

    /// Records the first visible event at the current `scroll_y` as the anchor.
    pub fn update_anchor<S: TimelineSource>(&mut self, source: &S, config: &TimelineConfig<'_>) {
        let len = source.len();
        if len == 0 {
            self.scroll_y = 0;
            self.anchor_id = None;
            self.anchor_offset = 0;
            return;
        }
        let mut y = 0i32;
        let mut prev_day: Option<u64> = None;
        for i in 0..len {
            let Some(ev) = source.get(i) else {
                break;
            };
            let day = ev.timestamp_secs / SECS_PER_DAY;
            if ev.day_label.is_some() && prev_day != Some(day) {
                y = y.saturating_add(config.day_header_height);
            }
            prev_day = Some(day);
            let bottom = y.saturating_add(config.row_height);
            if bottom > self.scroll_y {
                self.anchor_id = Some(ev.id);
                self.anchor_offset = y.saturating_sub(self.scroll_y);
                return;
            }
            y = bottom;
        }
        // Scrolled past the end; anchor on the last event.
        if let Some(last) = source.get(len - 1) {
            self.anchor_id = Some(last.id);
            self.anchor_offset = 0;
        }
    }

    /// Scrolls by `delta_y` pixels (clamped to valid range) and updates the anchor.
    pub fn scroll_by<S: TimelineSource>(
        &mut self,
        delta_y: i32,
        viewport_height: i32,
        source: &S,
        config: &TimelineConfig<'_>,
    ) {
        let content_h = self.content_height(source, config);
        let max_scroll = content_h.saturating_sub(viewport_height.max(0)).max(0);
        self.scroll_y = self.scroll_y.saturating_add(delta_y).clamp(0, max_scroll);
        self.update_anchor(source, config);
    }
}

/// Summary of what [`draw_timeline`] rendered for a frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct TimelineRenderStats {
    /// Number of event rows drawn (including partially clipped rows).
    pub visible_events: usize,
    /// Number of day headers drawn.
    pub visible_day_headers: usize,
    /// Whether the empty placeholder was rendered.
    pub rendered_empty: bool,
    /// Number of vertical connector line segments drawn.
    pub connector_segments: usize,
}

/// Palette colors used to render a timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineColors {
    pub background: Color,
    pub time_text: Color,
    pub day_text: Color,
    pub body_text: Color,
    pub connector: Color,
    pub info_node: Color,
    pub success_node: Color,
    pub warn_node: Color,
    pub danger_node: Color,
}

impl TimelineColors {
    fn tone_color(&self, tone: Tone) -> Color {
        match tone {
            Tone::Info | Tone::Neutral => self.info_node,
            Tone::Success => self.success_node,
            Tone::Warning => self.warn_node,
            Tone::Danger => self.danger_node,
        }
    }
}

/// Renders an on-demand event timeline inside `viewport`.
///
/// Connector lines are clipped to `viewport` so that partially scrolled-out rows
/// keep a continuous vertical line through the status column without breaking.
pub fn draw_timeline<C: Canvas + ?Sized, F: TextFont, S: TimelineSource>(
    canvas: &mut C,
    viewport: IRect,
    source: &S,
    state: &mut TimelineState,
    config: &TimelineConfig<'_>,
    colors: &TimelineColors,
    font: &F,
) -> TimelineRenderStats {
    let mut stats = TimelineRenderStats::default();
    if viewport.is_empty() {
        return stats;
    }

    canvas.fill_rect(viewport, colors.background);

    let len = source.len();
    if len == 0 {
        state.scroll_y = 0;
        state.anchor_id = None;
        state.anchor_offset = 0;
        let text_y = viewport.y0 + (viewport.height() - font.line_height()).max(0) / 2;
        draw_text_line(
            font,
            canvas,
            viewport.x0 + 4,
            text_y,
            config.empty_text,
            colors.time_text,
            None,
        );
        stats.rendered_empty = true;
        return stats;
    }

    // Keep the viewport anchored if new events were inserted since the last frame.
    state.sync_anchor(source, config);

    let status_x0 = viewport.x0.saturating_add(config.time_width);
    let connector_cx = status_x0.saturating_add(config.status_width / 2);
    let line_x0 = connector_cx.saturating_sub(config.line_width / 2);
    let text_x = status_x0.saturating_add(config.status_width).saturating_add(2);

    let mut y = 0i32;
    let mut prev_day: Option<u64> = None;

    for i in 0..len {
        let Some(ev) = source.get(i) else {
            break;
        };
        let day = ev.timestamp_secs / SECS_PER_DAY;
        if let Some(day_label) = ev.day_label
            && prev_day != Some(day)
        {
            let hdr_y0 = viewport.y0.saturating_add(y).saturating_sub(state.scroll_y);
            let hdr_y1 = hdr_y0.saturating_add(config.day_header_height);
            if hdr_y1 > viewport.y0 && hdr_y0 < viewport.y1 {
                let clip_y0 = hdr_y0.max(viewport.y0);
                let clip_y1 = hdr_y1.min(viewport.y1);
                // Draw continuous connector line behind the day header if between events.
                if i > 0 && clip_y1 > clip_y0 {
                    canvas.fill_rect(
                        IRect::new(line_x0, clip_y0, config.line_width.max(1), clip_y1 - clip_y0),
                        colors.connector,
                    );
                    stats.connector_segments += 1;
                }
                let ty = hdr_y0 + (config.day_header_height - font.line_height()).max(0) / 2;
                draw_text_line(
                    font,
                    canvas,
                    viewport.x0 + 2,
                    ty,
                    day_label,
                    colors.day_text,
                    None,
                );
                stats.visible_day_headers += 1;
            }
            y = y.saturating_add(config.day_header_height);
        }
        prev_day = Some(day);

        let row_y0 = viewport.y0.saturating_add(y).saturating_sub(state.scroll_y);
        let row_y1 = row_y0.saturating_add(config.row_height);
        y = y.saturating_add(config.row_height);

        if row_y1 <= viewport.y0 || row_y0 >= viewport.y1 {
            continue;
        }

        let node_cy = row_y0 + config.row_height / 2;
        let line_top = if i == 0 { node_cy } else { row_y0 };
        let line_bottom = if i + 1 == len { node_cy } else { row_y1 };
        let clip_top = line_top.max(viewport.y0);
        let clip_bottom = line_bottom.min(viewport.y1);

        if clip_bottom > clip_top {
            canvas.fill_rect(
                IRect::new(line_x0, clip_top, config.line_width.max(1), clip_bottom - clip_top),
                colors.connector,
            );
            stats.connector_segments += 1;
        }

        let r = config.node_radius.max(1);
        let dot = IRect::new(connector_cx - r, node_cy - r, r * 2 + 1, r * 2 + 1).intersect(viewport);
        if !dot.is_empty() {
            canvas.fill_rect(dot, colors.tone_color(ev.tone));
        }

        let ty = row_y0 + (config.row_height - font.line_height()).max(0) / 2;
        draw_text_line(
            font,
            canvas,
            viewport.x0 + 2,
            ty,
            ev.time_label,
            colors.time_text,
            None,
        );
        draw_text_line(font, canvas, text_x, ty, ev.text, colors.body_text, None);
        stats.visible_events += 1;
    }

    stats
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::font::FONT_5X7;
    use crate::pixel::Rgb565;
    use crate::surface::StripBuffer;

    const COLORS: TimelineColors = TimelineColors {
        background: Color::rgb(0, 0, 0),
        time_text: Color::rgb(132, 132, 132),
        day_text: Color::rgb(0, 255, 255),
        body_text: Color::rgb(255, 255, 255),
        connector: Color::rgb(64, 64, 64),
        info_node: Color::rgb(0, 180, 255),
        success_node: Color::rgb(0, 255, 0),
        warn_node: Color::rgb(255, 165, 0),
        danger_node: Color::rgb(255, 0, 0),
    };

    struct SliceSource<'a>(&'a [TimelineEvent<'a>]);

    impl<'a> TimelineSource for SliceSource<'a> {
        fn len(&self) -> usize {
            self.0.len()
        }
        fn get(&self, index: usize) -> Option<TimelineEvent<'_>> {
            self.0.get(index).copied()
        }
    }

    #[test]
    fn empty_source_renders_placeholder() {
        let events: &[TimelineEvent<'_>] = &[];
        let src = SliceSource(events);
        let mut state = TimelineState::new();
        let mut raw = [Rgb565(0); 128 * 48];
        let mut buf = StripBuffer::new(IRect::new(0, 0, 128, 48), &mut raw).unwrap();
        let stats = draw_timeline(
            &mut buf,
            IRect::new(0, 0, 128, 48),
            &src,
            &mut state,
            &TimelineConfig::DEFAULT,
            &COLORS,
            &FONT_5X7,
        );
        assert!(stats.rendered_empty);
        assert_eq!(stats.visible_events, 0);
        assert_eq!(stats.connector_segments, 0);
        assert_eq!(state.anchor_id, None);
    }

    #[test]
    fn same_timestamp_multiple_events_and_cross_day() {
        let day1 = 1_700_000_000u64;
        let day2 = day1 + SECS_PER_DAY;
        let events = [
            TimelineEvent {
                id: 1,
                timestamp_secs: day1,
                time_label: "10:00",
                day_label: Some("Day 1"),
                tone: Tone::Info,
                text: "boot",
            },
            TimelineEvent {
                id: 2,
                timestamp_secs: day1,
                time_label: "10:00",
                day_label: Some("Day 1"),
                tone: Tone::Success,
                text: "wifi up",
            },
            TimelineEvent {
                id: 3,
                timestamp_secs: day2,
                time_label: "08:15",
                day_label: Some("Day 2"),
                tone: Tone::Warning,
                text: "temp high",
            },
        ];
        let src = SliceSource(&events);
        let mut state = TimelineState::new();
        let mut raw = [Rgb565(0); 128 * 100];
        let mut buf = StripBuffer::new(IRect::new(0, 0, 128, 100), &mut raw).unwrap();
        let stats = draw_timeline(
            &mut buf,
            IRect::new(0, 0, 128, 100),
            &src,
            &mut state,
            &TimelineConfig::DEFAULT,
            &COLORS,
            &FONT_5X7,
        );
        assert!(!stats.rendered_empty);
        assert_eq!(stats.visible_events, 3);
        assert_eq!(stats.visible_day_headers, 2);
        // 3 event segments + 1 day-header connector segment between Day 1 and Day 2
        assert!(stats.connector_segments >= 4);
    }

    #[test]
    fn anchor_prevents_viewport_jump_on_insert() {
        let day = 1_700_000_000u64;
        let initial = [
            TimelineEvent {
                id: 10,
                timestamp_secs: day + 300,
                time_label: "10:05",
                day_label: None,
                tone: Tone::Info,
                text: "e10",
            },
            TimelineEvent {
                id: 11,
                timestamp_secs: day + 200,
                time_label: "10:03",
                day_label: None,
                tone: Tone::Info,
                text: "e11",
            },
            TimelineEvent {
                id: 12,
                timestamp_secs: day + 100,
                time_label: "10:01",
                day_label: None,
                tone: Tone::Success,
                text: "e12",
            },
        ];
        let cfg = TimelineConfig::DEFAULT;
        let mut state = TimelineState::new();
        state.scroll_by(18, 36, &SliceSource(&initial), &cfg);
        assert_eq!(state.anchor_id, Some(11));
        assert_eq!(state.anchor_offset, 0);
        assert_eq!(state.scroll_y, 18);

        // Prepend two newer events (id 8, id 9).
        let updated = [
            TimelineEvent {
                id: 8,
                timestamp_secs: day + 500,
                time_label: "10:08",
                day_label: None,
                tone: Tone::Warning,
                text: "new8",
            },
            TimelineEvent {
                id: 9,
                timestamp_secs: day + 400,
                time_label: "10:06",
                day_label: None,
                tone: Tone::Info,
                text: "new9",
            },
            initial[0],
            initial[1],
            initial[2],
        ];
        state.sync_anchor(&SliceSource(&updated), &cfg);
        // Event 11 moved down by 2 rows (36 px), so scroll_y shifts from 18 -> 54.
        assert_eq!(state.anchor_id, Some(11));
        assert_eq!(state.scroll_y, 18 + 2 * cfg.row_height);
    }

    #[test]
    fn clipped_viewport_keeps_continuous_connector_line() {
        let day = 1_700_000_000u64;
        let events = [
            TimelineEvent {
                id: 1,
                timestamp_secs: day,
                time_label: "10:00",
                day_label: None,
                tone: Tone::Info,
                text: "a",
            },
            TimelineEvent {
                id: 2,
                timestamp_secs: day + 60,
                time_label: "10:01",
                day_label: None,
                tone: Tone::Info,
                text: "b",
            },
            TimelineEvent {
                id: 3,
                timestamp_secs: day + 120,
                time_label: "10:02",
                day_label: None,
                tone: Tone::Info,
                text: "c",
            },
        ];
        let cfg = TimelineConfig::DEFAULT;
        let mut state = TimelineState::new();
        // Scroll halfway through row 0, viewport shows parts of row 0, 1, 2.
        state.scroll_y = 9;
        state.update_anchor(&SliceSource(&events), &cfg);
        let vp = IRect::new(0, 0, 128, 36);
        let mut raw = [Rgb565(0); 128 * 36];
        let mut buf = StripBuffer::new(vp, &mut raw).unwrap();
        let stats = draw_timeline(&mut buf, vp, &SliceSource(&events), &mut state, &cfg, &COLORS, &FONT_5X7);
        assert!(stats.visible_events >= 2);
        // Every pixel along the connector column between row 0's node center (y=0)
        // and the bottom edge of the viewport (y=35) must be non-background.
        let cx = vp.x0 + cfg.time_width + cfg.status_width / 2;
        let bg = Rgb565(0);
        for y in 0..vp.height() {
            assert_ne!(raw[(y * vp.width() + cx) as usize], bg, "connector broke at y={y}");
        }
    }
}
