#![cfg_attr(not(feature = "std"), no_std)]

pub mod a11y;
pub mod accel;
pub mod animated;
pub mod cjk_fonts;
pub mod contacts;
pub mod damage;
pub mod declarative;
pub mod dnd;
pub mod font;
pub mod frame;
mod geometry;
pub mod gesture_arena;
#[cfg(feature = "embedded")]
pub mod hal;
pub mod i18n;
pub mod icon;
#[cfg(all(feature = "linux-fb", target_os = "linux"))]
pub mod linux_fb;
pub mod marquee;
pub mod motion;
pub mod multithumb_a11y;
#[cfg(feature = "os")]
pub mod os;
pub mod overlay;
pub mod pal;
pub mod phase;
pub mod pixel;
pub mod popup;
pub mod render;
pub mod semantics_merge;
pub mod surface;
pub mod term_cell;
pub mod text;
pub mod thumb_cache;
pub mod tier;
pub mod tricolor;
pub mod ui;
pub mod vlist_draft;

pub use a11y::{
    A11yTree, MAX_SEMANTIC_NODES, MAX_TRAVERSAL_GROUPS, SemanticNode, TraversalGroup,
};
pub use accel::{
    AccelStats, AcceleratedStripBuffer, AsyncDisplaySink, BackendCost, ChromArt2dSim,
    DmaFrameStats, DrawCostModel, DrawOp, DrawTarget, HwAccel2d, render_strips_accelerated_dma,
    render_strips_dma_ping_pong, select_draw_target,
};
pub use animated::{
    AnimFrameStats, AnimatedCanvasEntry, AnimatedCanvasRegistry, CanvasPaintFn, FrameAction,
};
pub use cjk_fonts::{FONT_CJK_12_1BPP, FONT_CJK_15_4BPP, FONT_CJK_20_4BPP};
pub use contacts::{Contact, ContactError, ContactId, ContactPhase, ContactTable};
pub use cpui_icons::{Category as IconCategory, IconName, Placement as IconPlacement, Shape as IconShape};
pub use damage::{CanvasDamage, DamageList, MonoPage, PageIter, StripIter, canvas_local_clip};
pub use declarative::{
    LayoutAxis, LayoutConstraint, LocalOrientation, MAX_UI_NODES, NodeKind, ParseErrorKind,
    RenderSummary, ResponsiveTokens, ScreenTier, SizeConstraint, SpecError, ThemeToken,
    UI_SPEC_VERSION, UiNode, UiSpec, VisibilityMask,
};
pub use dnd::{DEFAULT_DRAG_THRESHOLD, DragOutcome, DragSession, DragState, DropCommit};
pub use font::{
    BitmapFont, FONT_5X7, Font5x7, KernPair, PackedFont, PackedGlyph, TextFont, WrappedLineIter,
    draw_text_line, draw_text_wrapped, is_cjk_breakable, measure_text_wrapped,
};
pub use geometry::{Corners, Rect, RoundSafeArea};
pub use icon::{
    draw_icon, draw_icon_aa, draw_icon_rotated, draw_icon_rotated_aa, draw_shapes_rotated_aa,
    rasterize_icon_ssaa,
};
pub use marquee::{
    MarqueeConfig, MarqueePhase, MarqueeState, MarqueeUpdate, draw_marquee,
    truncate_prefix_for_width,
};
pub use motion::{
    AnimContext, AnimKey, Animator, CircularReveal, CircularTransition, CurtainTransition,
    DiffCrossfade, DirectionalWipe, Easing, FixedEasing, FixedGlide, FixedScalarTransition,
    FixedTransition, Glide, Motion, Q16_ONE, RasterFade, SpriteDirection, SpriteError,
    SpriteFrame, SpriteLoop, SpritePlayer, SpriteStep, Transition, WipeDirection, WipeStep,
    apply_soft_leading_edge, lerp_i32_q16, mix_rgb565, q16_mul,
};
pub use overlay::{BackRequest, MAX_OVERLAYS, OverlayId, OverlayStack};
pub use pal::{
    AgentContext, AgentState, Clock, EmbeddedPal, FrameInput, GestureDirection, GestureKind,
    InputSource, InputTracker, MergedInput, MergedInputPolicy, NullInput, Pal, PalError, PalEvent,
    VoiceIntent,
};
pub use phase::{MeasureConstraints, MeasuredSize, PhaseDamage, PhaseFlags, PhaseNode, PhaseStats};
pub use pixel::{Color, Mono1, Pixel, Rgb565, Xrgb8888};
pub use popup::{AnchoredPopup, PopupConfig, PopupPlacement, PopupSide, place_popup};
pub use render::{DisplaySink, FrameStats, MonoPageSink, render_mono_pages, render_strips};
pub use surface::{
    Canvas, ClippedCanvas, MonoBitOrder, MonoPageBuffer, MonoPolarity, MonoRowBuffer, StripBuffer,
};
pub use text::FixedText;
pub use tier::{
    AccelDmaBackend, BudgetError, LowRamMonoPageBackend, LowRamStripBackend, RenderBackend,
    RenderProfile, RenderTier, TierFrameStats,
};
pub use tricolor::{
    TricolorInk, TricolorPalette, TricolorSink, encode_tricolor_colors, encode_tricolor_strip,
    planes_are_mutually_exclusive, render_tricolor_strips, row_stride_bytes,
};
pub use ui::{App, Axis, ButtonVariant, DialogAction, Input, Response, StatusState, Style, Theme, Tone, Ui};
pub use vlist_draft::{DraftEntry, DraftError, DraftStore, RowKey};

/// Nine anchor points on an [`IRect`]'s exclusive bounds `[x0, x1) × [y0, y1)`.
///
/// Along each axis with origin `start` and clamped non-negative extent `len`:
/// - `Left` / `Top`: `start`
/// - `Center`: `start + len / 2` (floor midpoint)
/// - `Right` / `Bottom`: `start + len` (the exclusive right/bottom edge)
///
/// Because [`IRect::from_anchor`] places the start edge at `anchor - len / 2` for
/// centered axes, repeatedly calling [`IRect::resized`] with the same anchor
/// preserves the anchor coordinate exactly without accumulating rounding drift.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum AnchorPoint {
    #[default]
    TopLeft,
    TopCenter,
    TopRight,
    CenterLeft,
    Center,
    CenterRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl AnchorPoint {
    /// All nine anchor points in row-major order.
    pub const ALL: [Self; 9] = [
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::CenterLeft,
        Self::Center,
        Self::CenterRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    /// Horizontal offset inside `[0, width]` using floor midpoint for `Center`.
    #[inline]
    const fn offset_x(self, width: i32) -> i32 {
        match self {
            Self::TopLeft | Self::CenterLeft | Self::BottomLeft => 0,
            Self::TopCenter | Self::Center | Self::BottomCenter => width / 2,
            Self::TopRight | Self::CenterRight | Self::BottomRight => width,
        }
    }

    /// Vertical offset inside `[0, height]` using floor midpoint for `Center`.
    #[inline]
    const fn offset_y(self, height: i32) -> i32 {
        match self {
            Self::TopLeft | Self::TopCenter | Self::TopRight => 0,
            Self::CenterLeft | Self::Center | Self::CenterRight => height / 2,
            Self::BottomLeft | Self::BottomCenter | Self::BottomRight => height,
        }
    }
}

/// Physical pixel bounds, exclusive right and bottom.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    /// Canonical empty rectangle.
    pub const EMPTY: Self = Self {
        x0: 0,
        y0: 0,
        x1: 0,
        y1: 0,
    };

    /// Creates a physical-pixel rectangle from top-left `(x, y)` and size `(w, h)`.
    #[inline]
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        let w = if w < 0 { 0 } else { w };
        let h = if h < 0 { 0 } else { h };
        Self {
            x0: x,
            y0: y,
            x1: x.saturating_add(w),
            y1: y.saturating_add(h),
        }
    }

    /// Width in physical pixels (`0` if empty).
    #[inline]
    pub const fn width(self) -> i32 {
        if self.x1 > self.x0 {
            self.x1 - self.x0
        } else {
            0
        }
    }

    /// Height in physical pixels (`0` if empty).
    #[inline]
    pub const fn height(self) -> i32 {
        if self.y1 > self.y0 {
            self.y1 - self.y0
        } else {
            0
        }
    }

    /// Returns `true` when width or height is zero or negative.
    #[inline]
    pub const fn is_empty(self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    /// Returns whether physical pixel `(x, y)` lies inside `[x0, x1) × [y0, y1)`.
    #[inline]
    pub const fn contains(self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }

    /// Returns the intersection of two physical rectangles (or [`Self::EMPTY`] if disjoint).
    #[inline]
    pub const fn intersect(self, other: Self) -> Self {
        let x0 = if self.x0 > other.x0 {
            self.x0
        } else {
            other.x0
        };
        let y0 = if self.y0 > other.y0 {
            self.y0
        } else {
            other.y0
        };
        let x1 = if self.x1 < other.x1 {
            self.x1
        } else {
            other.x1
        };
        let y1 = if self.y1 < other.y1 {
            self.y1
        } else {
            other.y1
        };
        if x0 >= x1 || y0 >= y1 {
            Self::EMPTY
        } else {
            Self { x0, y0, x1, y1 }
        }
    }

    /// Returns the smallest rectangle enclosing both `self` and `other`.
    #[inline]
    pub const fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        Self {
            x0: if self.x0 < other.x0 {
                self.x0
            } else {
                other.x0
            },
            y0: if self.y0 < other.y0 {
                self.y0
            } else {
                other.y0
            },
            x1: if self.x1 > other.x1 {
                self.x1
            } else {
                other.x1
            },
            y1: if self.y1 > other.y1 {
                self.y1
            } else {
                other.y1
            },
        }
    }

    /// Returns `true` if two non-empty rectangles overlap or share an edge.
    #[inline]
    pub const fn intersects_or_touches(self, other: Self) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        self.x0 <= other.x1 && other.x0 <= self.x1 && self.y0 <= other.y1 && other.y0 <= self.y1
    }

    /// Changed pixels of a stationary, opaque, square-ended horizontal bar.
    /// Both lengths are in pixels. Initial paint, style or layout changes need full redraw.
    pub fn bar_damage(self, old: u32, new: u32) -> Option<Self> {
        let edge = |n| self.x0.saturating_add_unsigned(n).min(self.x1);
        let x0 = edge(old.min(new));
        let x1 = edge(old.max(new));
        (self.y0 < self.y1 && x0 < x1).then_some(Self { x0, x1, ..self })
    }

    /// Returns the coordinate of `anchor` on this rectangle's exclusive bounds.
    ///
    /// For empty rectangles, the collapsed axis has extent `0`, so all anchors along
    /// that axis return `x0` / `y0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::{AnchorPoint, IRect};
    ///
    /// let r = IRect::new(10, 20, 5, 4);
    /// assert_eq!(r.anchor_point(AnchorPoint::TopLeft), (10, 20));
    /// assert_eq!(r.anchor_point(AnchorPoint::Center), (12, 22));
    /// assert_eq!(r.anchor_point(AnchorPoint::BottomRight), (15, 24));
    /// ```
    #[inline]
    pub const fn anchor_point(self, anchor: AnchorPoint) -> (i32, i32) {
        (
            self.x0.saturating_add(anchor.offset_x(self.width())),
            self.y0.saturating_add(anchor.offset_y(self.height())),
        )
    }

    /// Creates a rectangle of size `(w, h)` whose `anchor` lies at `point`.
    ///
    /// Negative `w` or `h` are clamped to `0`.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::{AnchorPoint, IRect};
    ///
    /// let r = IRect::from_anchor((12, 22), 5, 4, AnchorPoint::Center);
    /// assert_eq!(r, IRect::new(10, 20, 5, 4));
    /// assert_eq!(r.anchor_point(AnchorPoint::Center), (12, 22));
    /// ```
    #[inline]
    pub const fn from_anchor(point: (i32, i32), w: i32, h: i32, anchor: AnchorPoint) -> Self {
        let w = if w < 0 { 0 } else { w };
        let h = if h < 0 { 0 } else { h };
        let x0 = point.0.saturating_sub(anchor.offset_x(w));
        let y0 = point.1.saturating_sub(anchor.offset_y(h));
        Self::new(x0, y0, w, h)
    }

    /// Resizes this rectangle to `(w, h)` while keeping `anchor` fixed.
    ///
    /// Repeatedly resizing with the same `anchor` across odd and even dimensions
    /// never accumulates rounding drift.
    ///
    /// # Examples
    ///
    /// ```
    /// use mio_embedded::{AnchorPoint, IRect};
    ///
    /// let r = IRect::new(10, 20, 5, 4);
    /// let grown = r.resized(8, 7, AnchorPoint::Center);
    /// assert_eq!(grown, IRect::new(8, 19, 8, 7));
    /// assert_eq!(grown.anchor_point(AnchorPoint::Center), r.anchor_point(AnchorPoint::Center));
    /// ```
    #[inline]
    pub const fn resized(self, w: i32, h: i32, anchor: AnchorPoint) -> Self {
        Self::from_anchor(self.anchor_point(anchor), w, h, anchor)
    }

    /// Moves this rectangle so that its `anchor` lies at `point`, keeping its size.
    #[inline]
    pub const fn placed_at(self, point: (i32, i32), anchor: AnchorPoint) -> Self {
        Self::from_anchor(point, self.width(), self.height(), anchor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rounding() {
        for (v, expected) in [
            (-1.5, -1),
            (-0.5, 0),
            (0.5, 1),
            (0.5_f32.next_down(), 0),
            (f32::MAX, 1 << 28),
            (f32::NAN, 0),
        ] {
            assert_eq!(Rect::new(v, 0., 1., 1.).to_pixels(1.).x0, expected);
        }
        let left = Rect::new(-1.25, 0., 3., 1.);
        let right = Rect::new(left.right(), 0., 2., 1.);
        assert_eq!(left.to_pixels(1.5).x1, right.to_pixels(1.5).x0);
        assert_eq!(left.to_pixels_outer(1.).x0, -2);
    }
    #[test]
    fn compare_full_redraw() {
        let rect = IRect {
            x0: 16,
            y0: 40,
            x1: 268,
            y1: 72,
        };
        for old in 0..=253 {
            for new in 0..=253 {
                let damage = rect.bar_damage(old, new);
                for x in 0..284 {
                    let filled = |length: u32| (16..268).contains(&x) && x - 16 < length as i32;
                    assert_eq!(
                        damage.is_some_and(|r| (r.x0..r.x1).contains(&x)),
                        filled(old) != filled(new)
                    );
                }
            }
        }
        assert_eq!(rect.bar_damage(252, u32::MAX), None);
    }

    #[test]
    fn anchor_points_odd_even_negative_and_empty() {
        for &origin_x in &[-10, -5, -1, 0, 1, 7] {
            for &origin_y in &[-9, -2, 0, 3] {
                for w in 0..=6 {
                    for h in 0..=6 {
                        let rect = IRect::new(origin_x, origin_y, w, h);
                        for anchor in AnchorPoint::ALL {
                            let pt = rect.anchor_point(anchor);
                            let rebuilt = IRect::from_anchor(pt, w, h, anchor);
                            assert_eq!(rebuilt, rect);
                            assert_eq!(rect.placed_at(pt, anchor), rect);
                        }
                    }
                }
            }
        }

        let inverted = IRect {
            x0: 10,
            y0: 20,
            x1: 5,
            y1: 12,
        };
        assert!(inverted.is_empty());
        for anchor in AnchorPoint::ALL {
            assert_eq!(inverted.anchor_point(anchor), (10, 20));
            assert_eq!(IRect::EMPTY.anchor_point(anchor), (0, 0));
        }
    }

    #[test]
    fn anchor_resize_has_no_drift() {
        let sizes = [(0, 0), (1, 1), (2, 3), (5, 4), (8, 7), (3, 6), (4, 5), (1, 2)];
        let start = IRect::new(-7, 13, 5, 4);
        for anchor in AnchorPoint::ALL {
            let expected = start.anchor_point(anchor);
            let mut cur = start;
            for _ in 0..4 {
                for &(w, h) in &sizes {
                    cur = cur.resized(w, h, anchor);
                    assert_eq!(cur.width(), w);
                    assert_eq!(cur.height(), h);
                    assert_eq!(cur.anchor_point(anchor), expected);
                }
            }
        }
    }
}

pub use motion::{
    AnimContext, AnimKey, Animator, CircularReveal, CircularTransition, CurtainTransition,
    DiffCrossfade, DirectionalWipe, Easing, FilterConfig, FilteredReading, FixedEasing,
    FixedGlide, FixedLowPassFilter, FixedScalarTransition, FixedTransition, Glide, Motion,
    Q16_ONE, RasterFade, Transition, WipeDirection, WipeStep, apply_soft_leading_edge,
    lerp_i32_q16, mix_rgb565, q16_mul,
};

pub use ui::{App, Axis, ButtonVariant, DialogAction, Input, Response, SpinnerClock, StatusState, Style, Theme, Tone, Ui};

pub mod stroke_cache;
pub use stroke_cache::{CacheOutcome, StrokeCacheStats, StrokeGenCache, StrokeMaskKey};

pub mod reorder;
pub use reorder::{ReorderKey, ReorderLift, ReorderMove, ReorderSession, apply_reorder_move};

pub mod tooltip;
pub use tooltip::{TooltipConfig, TooltipSlot, TooltipUpdate};

pub mod breadcrumb;
pub use breadcrumb::{
    BreadcrumbNav, BreadcrumbView, ConfirmChoice, CrumbItem, LeaveGuard, NavOutcome,
};

pub mod time_editor;
pub use time_editor::{InvalidDigit, TimeBounds, TimeEditor, TimeSegment, TimeValue};

pub mod color_picker;
pub use color_picker::{
    ColorComponent, ColorPickerDirty, ColorPickerLayout, ColorPickerState, HSV_MAX_PERMILLE,
    HUE_MODULUS, HsvColor,
};

pub mod arc_progress;
pub use arc_progress::{ArcProgress, atan2_deg10, sin_cos_deg10_q16};

pub mod timeline;
pub use timeline::{
    TimelineColors, TimelineConfig, TimelineEvent, TimelineRenderStats, TimelineSource,
    TimelineState, draw_timeline,
};

pub mod form;
pub use form::{FieldSemanticSnapshot, FormError, FormFieldId, FormFieldMeta, FormState};

pub use text::{
    FixedText, STYLE_SPAN_FORMAT_VERSION, StyleSpan, StyleSpanError, StyleSpanTable,
    align_style_spans, align_to_cluster_start, collect_cluster_starts, is_cluster_continuation,
};

pub mod list_anchor;
pub use list_anchor::{AnchoredListState, HeightCache, RowAnchor, RowKey};

pub use motion::{
    AnimContext, AnimKey, Animator, CircularReveal, CircularTransition, CurtainTransition,
    DiffCrossfade, DirectionalWipe, Easing, FixedEasing, FixedGlide, FixedScalarTransition,
    FixedTransition, Glide, IndicatorFrame, Motion, Q16_ONE, RasterFade, SelectionIndicator,
    SelectionIndicatorTable, Transition, WipeDirection, WipeStep, apply_soft_leading_edge,
    lerp_i32_q16, mix_rgb565, q16_mul,
};

pub use ui::{
    App, Axis, ButtonVariant, DialogAction, Input, Response, SortDirection, StatusState, Style,
    TableColumn, TableDataSource, TableOutput, TableSort, TableState, Theme, Tone, Ui,
};

pub use ui::{
    App, Axis, ButtonVariant, DialogAction, Input, LogFollowState, Response, StatusState, Style,
    Theme, Tone, Ui,
};

pub mod combobox;
pub use combobox::{ComboCommit, ComboOption, ComboboxDraft};

pub mod toggle_group;
pub use toggle_group::{ToggleGroupAction, ToggleGroupKey, ToggleGroupState};

pub mod touch_select;
pub use touch_select::{
    ActiveHandle, EditAction, EditMenuCaps, HandleGeometry, MAX_EDIT_ACTIONS, SelectionRange,
    TouchSelectConfig, TouchSelectEvent, TouchSelectionState, snap_to_char_boundary,
};

pub mod rich_text;
pub use rich_text::{
    RichParagraphLayout, RichRun, RichSegment, RichStyle, is_combining_mark, layout_rich_paragraph,
};

pub mod draw_queue;
pub use draw_queue::{AccessRange, DrawFootprint, DrawQueue, DrawState};

pub mod spatial_nav;
pub use spatial_nav::{EdgePolicy, NavDirection, NavItem, NavResult, navigate};

pub mod button_matrix;
pub use button_matrix::{ButtonCell, ButtonCtrl, ButtonMatrix};

pub mod keyboard;
pub use keyboard::{KeyAction, KeyCap, KeyEventOutcome, KeyboardLayout, SoftKeyboard};

pub mod roller;
pub use roller::{Roller, RollerRow};

pub mod tileview;
pub use tileview::{
    TileAllowedDirs, TileDir, TileError, TileId, TileNeighbors, TileTransition, TileView,
};

pub mod scale;
pub use scale::{
    ScaleMapping, ScaleTick, ScaleTickIter, ScaleZone, SparseLabelFilter, TickKind,
    angle_deg_to_point, find_zone,
};

pub mod chart;
pub use chart::{
    ChartCursor, ChartViewport, ColumnBucket, CursorMove, RingSeries, SampleId, SampleLookup,
    downsample_columns,
};

pub mod spinbox;
pub use spinbox::{MAX_SPINBOX_DIGITS, Spinbox};

pub use frame::{
    CapacityError, Frame, NodeId, SnapshotError, SnapshotInfo, SnapshotOptions, SubtreeRecorder,
};

pub mod model_diff;
pub use model_diff::{DirtyRows, ModelChange, ModelTracker, VisibleRange};

pub mod model;
pub use model::{ModelProjection, ProjectionError};

pub use render::{
    DisplaySink, FrameStats, LineBufferProvider, MonoPageSink, render_lines, render_mono_pages,
    render_strips,
};

pub mod lazy_page;
pub use lazy_page::{LazyPageHost, LifecycleEvent, PageDef, PageError, PageStats};

pub mod relayout;
pub use relayout::{
    DEFAULT_MAX_RELAYOUT_PASSES, DiscardReason, RelayoutDiagnostic, RelayoutPass, RelayoutStatus,
    render_mono_pages_bounded, render_strips_bounded, run_bounded_relayout,
};

pub mod event;
pub use event::{
    EventDispatchResult, EventNode, EventStatus, EventTree, NavDirection, NodeId, UiEvent,
};

pub mod subview_cache;
pub use subview_cache::{DepKey, SubviewCache};

pub mod flow;
pub use flow::{FlowWrap, OversizePolicy, PlacedItem, WrapAlign, WrapConfig, WrapDirection, WrapItem};

pub mod list_exit_anim;
pub use list_exit_anim::{ExitSlot, ExitSnapshot, ListChange, ListExitAnimator};

pub mod viewport;
pub use viewport::ContentTransform;

pub mod bottom_sheet;
pub use bottom_sheet::{BottomSheetConfig, BottomSheetState, SheetDetent};

pub mod draft_history;
pub use draft_history::{DraftDelta, DraftHistory};

pub mod action;
pub use action::{ActionBinding, ActionError, ActionIntent, ActionScope, ActionTarget};

pub mod theme_variant;
pub use theme_variant::{
    MAX_INHERIT_DEPTH, ResolvedStyle, ResolvedVariant, StyleOverride, StyleSources, ThemeError,
    ValueSource, VariantDef, VariantId, flash_delta_bytes, resolve_all_into, resolve_variant,
};

pub mod hit_mask;
pub use hit_mask::{HitMask, HitPolicy, hit_test_button, mask_bytes_for};

pub mod range;
pub use range::RangeModel;

pub mod curve;
pub use curve::{CurveError, CurveErrorReport, CurveLut, Monotonicity, OutOfBoundsPolicy};

pub mod texture_progress;
pub use texture_progress::{FillDirection, TextureLayer, TextureMask, TextureProgress};

pub mod aspect;
pub use aspect::{AspectAlign, AspectBox, AspectFitMode, AspectLayout};

pub mod visibility;
pub use visibility::{LatestValueSlot, VisibilityEvent, VisibilityScope, VisualComputeGate};

pub mod trimmed_sprite;
pub use trimmed_sprite::{TrimBounds, TrimStats, TrimmedSprite};

pub mod derived;
pub use derived::{DerivedSlot, DerivedTable, quantize_f32};

pub mod row_pool;
pub use row_pool::{RowKey, RowLayout, RowPoolStats, RowSlotPool, RowType};

pub mod scroll_prefetch;
pub use scroll_prefetch::{
    PrefetchConfig, PrefetchPlanner, PrefetchStats, PrefetchWindow, ScrollDirection,
};

pub mod pager;
pub use pager::{PagerEvent, PagerSnapshot, PagerState};

pub mod alignment;
pub use alignment::{
    AlignmentAxis, AlignmentLine, AlignmentLineKey, AlignmentLines, DEFAULT_ALIGNMENT_LINE_CAP,
    MergePolicy, align_children_to_line, align_offset,
};

pub mod modifier;
pub use modifier::{
    Modifier, ModifierConstraints, ModifierError, ModifierLayout, expand_modifiers,
    resolve_modifiers,
};

pub mod tile_brush;
pub use tile_brush::{TileBrush, TileMode};

pub mod interaction;
pub use interaction::{
    CompositeButtonFeedback, InteractionEvent, InteractionId, InteractionSource, InteractionState,
    MAX_ACTIVE_INTERACTIONS, StripEventGuard,
};

pub mod carousel;
pub use carousel::{CarouselController, CarouselPauseReason};

pub mod grid_edit;
pub use grid_edit::{GridEditor, GridEvent, GridMode, GridOutcome};

pub mod typeahead;
pub use typeahead::{
    AsciiPrefixMatcher, DEFAULT_TYPEAHEAD_CAPACITY, DEFAULT_TYPEAHEAD_TIMEOUT_MS, Typeahead,
    TypeaheadMatcher,
};

pub mod meter;
pub use meter::{MeterSpec, MeterStatus, RangeRole, RangeSemantics};

pub mod menu_nav;

pub mod landmark;
pub use landmark::{
    LandmarkAction, LandmarkEntry, LandmarkMap, LandmarkRole, MAX_LANDMARK_LABEL, MAX_LANDMARKS,
};

pub mod live_region;
pub use live_region::{
    AlertChannel, AlertChannelDiag, AlertNotification, AlertReason, AlertSeverity,
    LiveRegionError, LiveRegionSink, NullLiveRegionSink,
};

pub mod feed;
pub use feed::{BoundaryState, FeedAction, FeedBoundary, FeedState};

pub mod treegrid;
pub use treegrid::{TreeGrid, TreeGridA11y, TreeGridKey, TreeGridRow};

pub mod draw_target;
pub use draw_target::{CanvasDrawTarget, CanvasTarget, DrawArea, DrawPoint, DrawSize, Drawable};

pub mod eg_sink;
pub use eg_sink::{EgDrawTarget, EgPoint, EgRect, EgSink, EgSize};

pub use surface::{Canvas, ClippedCanvas, MonoPageBuffer, StripBuffer, TranslatedCanvas};

pub mod pixel_stream;
pub use pixel_stream::{
    StreamClip, StreamReport, StreamStatus, for_each_clipped_row, for_each_clipped_row_drain,
};

pub mod strict_canvas;
pub use strict_canvas::{
    DrawOpKind, OverdrawPolicy, StrictCanvas, StrictStats, StrictViolation, ViolationKind,
};

pub use pal::{
    AgentContext, AgentState, Clock, EmbeddedPal, FrameInput, GestureDirection, GestureKind,
    InputSource, InputTracker, MergedInput, NullInput, Pal, PalError, PalEvent,
    PointerCancelReason, PointerCapture, PointerDispatch, PointerEventKind, VoiceIntent,
};

pub use pal::{
    AgentContext, AgentState, Clock, EmbeddedPal, FrameInput, GestureDirection, GestureKind,
    InputSource, InputTracker, KeyRepeater, MergedInput, NullInput, Pal, PalError, PalEvent,
    RepeatConfig, VoiceIntent,
};

pub use ui::{
    App, Axis, ButtonVariant, DialogAction, FocusScope, FocusScopeStack, Input, MAX_FOCUS_SCOPES,
    Response, StatusState, Style, Theme, Tone, Ui, wrap_focus_index,
};

pub mod layer;
pub use layer::{LayerError, LayerSurface, composite_layer};

pub use surface::{Canvas, ClippedCanvas, MonoDitherMode, MonoPageBuffer, StripBuffer, bayer4x4_threshold};

pub mod rle_image;
pub use rle_image::{RleDecodeStats, RleError, RleFormat, RleImage, encode_rgb565};

pub mod shaped;
pub use shaped::{
    SHAPED_RUN_VERSION, ShapedGlyph, ShapedGlyphRun, ShapedRunError, draw_shaped_run,
    measure_shaped_run,
};

pub mod waveform;
pub use waveform::{
    ColumnMinMax, WaveformMode, WaveformRing, WaveformStats, draw_waveform_columns,
};

pub mod touch;
pub use touch::{TouchCandidate, TouchTargetConfig, expand_hit_rect, resolve_touch_hit};

pub mod settings;
pub use settings::{SettingsDraft, SettingsError, SettingsPhase, WriteCommand};

pub mod invalidation;
pub use invalidation::{
    InvalidationPlan, NodeId, PropertyChangeSet, PropertyId, PropertyKind, ValueDigest,
};

pub mod nav;
pub use nav::{BackOutcome, NavEntry, NavError, NavStack, PageState};

pub mod grid;
pub use grid::{
    GridConfig, GridItem, GridLayoutResult, grid_column_width, grid_column_x, layout_grid,
};

pub mod stack;
pub use stack::{LayerRole, StackItem, StackLayout};

pub mod scroll;
pub use scroll::{ScrollViewport, scroll_into_view_offset};

pub mod rtl;
pub use rtl::{
    LayoutDirection, LogicalEdges, MirrorPolicy, PhysicalEdges, is_directional_icon,
    mirrored_icon_pair, resolve_directional_icon,
};

pub mod toast;
pub use toast::{
    MAX_TOAST_TITLE_BYTES, PushOutcome, ToastItem, ToastQueue, ToastSeverity, ToastStats,
};

pub mod telemetry;
pub use telemetry::{TelemetrySlot, TelemetryState, TelemetryStatus};

pub mod range_slider;
pub use range_slider::{
    RangeSliderConfig, RangeSliderState, RangeThumb, px_to_value, value_to_px,
};

pub mod calendar;
pub use calendar::{
    CALENDAR_CELLS, CALENDAR_COLS, CALENDAR_ROWS, CalendarCell, CalendarDate, CalendarGrid,
    CalendarKey, CalendarState, DateRange, Weekday,
};

pub mod arbitration;
pub use arbitration::{
    ActionSource, ArbiterOutput, ArbitrationReason, FrameArbiter, SemanticAction,
};

pub mod nine_slice;
pub use nine_slice::{NineSlice, NineSliceCenter, NineSliceInsets};

pub mod accel_conformance;
pub use accel_conformance::{
    AccelConformanceFailure, AccelConformanceReport, AccelOp, run_hw_accel_conformance,
};
