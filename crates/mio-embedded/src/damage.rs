//! Fixed-capacity `no_std` damage tracking and strip/page slicers.
//!
//! Supports:
//! - u8g2-style 8-pixel vertical pages (`PageIter`) for 1-bit OLEDs (e.g. 128 bytes for 128x64)
//! - horizontal row strips (`StripIter`) for SPI TFTs (e.g. 4 rows = 2272 bytes for 284x240 RGB565)
//! - direct dirty rectangles for Linux `/dev/fb0`, DRM/KMS, and desktop surfaces

use crate::IRect;

/// Cost model for choosing between disjoint splitting and bounding-box merging.
///
/// The total cost of a damage list is `len * window_overhead_pixels + total_pixels`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DamageCost {
    /// Equivalent pixel cost of flushing one additional window (command/addressing overhead).
    pub window_overhead_pixels: u64,
}

impl DamageCost {
    /// Always prefer exact disjoint decomposition whenever capacity permits.
    pub const EXACT: Self = Self {
        window_overhead_pixels: 0,
    };

    /// Creates a cost model with the given per-window overhead in equivalent pixels.
    #[inline]
    pub const fn new(window_overhead_pixels: u64) -> Self {
        Self {
            window_overhead_pixels,
        }
    }
}

/// Fixed-capacity scratch buffer size for disjoint fragment decomposition (`32 * 16 = 512` bytes).
const DISJOINT_SCRATCH_CAP: usize = 32;

#[inline]
fn rect_area(r: IRect) -> u64 {
    if r.is_empty() {
        0
    } else {
        (r.width() as u64) * (r.height() as u64)
    }
}

#[inline]
fn rect_contains(outer: IRect, inner: IRect) -> bool {
    !inner.is_empty()
        && outer.x0 <= inner.x0
        && outer.y0 <= inner.y0
        && outer.x1 >= inner.x1
        && outer.y1 >= inner.y1
}

/// Subtracts `b` from `a`, returning up to 4 mutually disjoint non-empty remnants.
fn subtract_rect(a: IRect, b: IRect) -> ([IRect; 4], usize) {
    let inter = a.intersect(b);
    if inter.is_empty() {
        return ([a, IRect::EMPTY, IRect::EMPTY, IRect::EMPTY], 1);
    }
    let mut out = [IRect::EMPTY; 4];
    let mut len = 0;

    // Top strip
    if a.y0 < inter.y0 {
        out[len] = IRect {
            x0: a.x0,
            y0: a.y0,
            x1: a.x1,
            y1: inter.y0,
        };
        len += 1;
    }
    // Bottom strip
    if inter.y1 < a.y1 {
        out[len] = IRect {
            x0: a.x0,
            y0: inter.y1,
            x1: a.x1,
            y1: a.y1,
        };
        len += 1;
    }
    // Left strip
    if a.x0 < inter.x0 {
        out[len] = IRect {
            x0: a.x0,
            y0: inter.y0,
            x1: inter.x0,
            y1: inter.y1,
        };
        len += 1;
    }
    // Right strip
    if inter.x1 < a.x1 {
        out[len] = IRect {
            x0: inter.x1,
            y0: inter.y0,
            x1: a.x1,
            y1: inter.y1,
        };
        len += 1;
    }

    (out, len)
}

/// Fixed-capacity list of physical-pixel dirty rectangles, with zero heap allocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DamageList<const N: usize> {
    rects: [IRect; N],
    len: usize,
    bounds: Option<IRect>,
}

impl<const N: usize> Default for DamageList<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> DamageList<N> {
    /// Creates an empty damage list with no clipping bounds.
    pub const fn new() -> Self {
        Self {
            rects: [IRect::EMPTY; N],
            len: 0,
            bounds: None,
        }
    }

    /// Creates an empty damage list clipped to `bounds`.
    pub const fn with_bounds(bounds: IRect) -> Self {
        Self {
            rects: [IRect::EMPTY; N],
            len: 0,
            bounds: Some(bounds),
        }
    }

    /// Removes all recorded damage rectangles.
    #[inline]
    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Returns `true` if no dirty pixels are recorded.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Number of stored dirty rectangles.
    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    /// Recorded dirty rectangles.
    #[inline]
    pub fn as_slice(&self) -> &[IRect] {
        &self.rects[..self.len]
    }

    /// Bounding box covering all recorded dirty rectangles.
    pub fn union_bounds(&self) -> Option<IRect> {
        let mut iter = self.as_slice().iter().copied();
        let first = iter.next()?;
        Some(iter.fold(first, IRect::union))
    }

    /// Records a dirty rectangle.
    ///
    /// Empty rectangles (and those outside `bounds`) are ignored. If the new rectangle
    /// overlaps or touches an existing one, they are merged. If the list is full, it
    /// collapses into a single bounding rectangle so no damaged pixel is ever lost.
    pub fn push(&mut self, rect: IRect) {
        if N == 0 {
            return;
        }
        let mut r = match self.bounds {
            Some(b) => rect.intersect(b),
            None => rect,
        };
        if r.is_empty() {
            return;
        }

        // Iteratively absorb any existing rectangles that overlap or touch `r`.
        let mut i = 0;
        while i < self.len {
            if self.rects[i].intersects_or_touches(r) {
                r = r.union(self.rects[i]);
                self.len -= 1;
                self.rects[i] = self.rects[self.len];
                // Restart scan because the expanded `r` may now touch earlier entries.
                i = 0;
            } else {
                i += 1;
            }
        }

        if self.len < N {
            self.rects[self.len] = r;
            self.len += 1;
        } else {
            // Capacity exhausted: collapse all entries + `r` into one bounding box.
            let mut merged = r;
            for existing in &self.rects[..self.len] {
                merged = merged.union(*existing);
            }
            self.rects[0] = merged;
            self.len = 1;
        }
    }

    /// Records a dirty rectangle using fixed-capacity disjoint decomposition.
    ///
    /// Returns `true` if `rect` was covered exactly (already contained, kept disjoint, or split
    /// into non-overlapping remnants with no extra pixels). Returns `false` if a bounding-box
    /// merge fallback occurred due to capacity limits or [`DamageCost`] overhead.
    ///
    /// In all cases, no damaged pixel is ever lost.
    pub fn push_disjoint(&mut self, rect: IRect, cost: DamageCost) -> bool {
        if N == 0 {
            return false;
        }
        let r = match self.bounds {
            Some(b) => rect.intersect(b),
            None => rect,
        };
        if r.is_empty() {
            return true;
        }

        // Fast path: already completely contained by an existing rectangle.
        if self.rects[..self.len]
            .iter()
            .any(|existing| rect_contains(*existing, r))
        {
            return true;
        }

        // Decompose `r` into non-overlapping remnants by subtracting all existing rectangles.
        let mut pending = [IRect::EMPTY; DISJOINT_SCRATCH_CAP];
        pending[0] = r;
        let mut plen = 1usize;
        let mut scratch_overflow = false;

        'outer: for existing in &self.rects[..self.len] {
            if !existing.intersect(r).is_empty() {
                let mut next = [IRect::EMPTY; DISJOINT_SCRATCH_CAP];
                let mut nlen = 0usize;
                for piece in &pending[..plen] {
                    let (parts, count) = subtract_rect(*piece, *existing);
                    if nlen + count > DISJOINT_SCRATCH_CAP {
                        scratch_overflow = true;
                        break 'outer;
                    }
                    next[nlen..nlen + count].copy_from_slice(&parts[..count]);
                    nlen += count;
                }
                pending = next;
                plen = nlen;
                if plen == 0 {
                    return true;
                }
            }
        }

        if !scratch_overflow && self.len + plen <= N {
            // Compare exact split cost vs merging `r` into the single best existing rectangle.
            let pending_pixels: u64 = pending[..plen].iter().copied().map(rect_area).sum();
            let exact_cost = (plen as u64)
                .saturating_mul(cost.window_overhead_pixels)
                .saturating_add(pending_pixels);

            let mut best_merge: Option<(usize, u64)> = None;
            if cost.window_overhead_pixels > 0 {
                for (i, existing) in self.rects[..self.len].iter().copied().enumerate() {
                    let u = existing.union(r);
                    let added_pixels = rect_area(u).saturating_sub(rect_area(existing));
                    // Only consider merging when the added window cost exceeds the wasted area.
                    if added_pixels < exact_cost {
                        match best_merge {
                            None => best_merge = Some((i, added_pixels)),
                            Some((_, best_px)) if added_pixels < best_px => {
                                best_merge = Some((i, added_pixels));
                            }
                            _ => {}
                        }
                    }
                }
            }

            if let Some((idx, _)) = best_merge {
                self.rects[idx] = self.rects[idx].union(r);
                self.absorb_contained_and_overlaps(idx);
                return false;
            }

            self.rects[self.len..self.len + plen].copy_from_slice(&pending[..plen]);
            self.len += plen;
            return true;
        }

        // Capacity or scratch exhausted: merge using minimum union cost, accounting for any
        // third rectangle swallowed by the merged bounding box.
        self.push_capacity_merge(r);
        false
    }

    /// Inserts `r` by merging the pair with minimum added pixel cost (including any third
    /// rectangle swallowed by the candidate union).
    fn push_capacity_merge(&mut self, r: IRect) {
        if self.len == 0 {
            self.rects[0] = r;
            self.len = 1;
            return;
        }

        // Option 1: merge `r` directly into some existing `rects[i]`.
        let mut best_idx = 0usize;
        let mut best_cost = u64::MAX;
        for i in 0..self.len {
            let u = self.rects[i].union(r);
            let mut cost = rect_area(u).saturating_sub(rect_area(self.rects[i]));
            for (k, other) in self.rects[..self.len].iter().enumerate() {
                if k != i && rect_contains(u, *other) {
                    cost = cost.saturating_add(rect_area(*other));
                }
            }
            if cost < best_cost {
                best_cost = cost;
                best_idx = i;
            }
        }

        // Option 2: merge two existing rects `(a, b)` to free a slot for `r`, if cheaper.
        if self.len >= 2 && self.len == N {
            let mut best_pair: Option<(usize, usize, u64)> = None;
            for a in 0..self.len {
                for b in (a + 1)..self.len {
                    let u = self.rects[a].union(self.rects[b]);
                    let mut cost = rect_area(u)
                        .saturating_sub(rect_area(self.rects[a]))
                        .saturating_sub(rect_area(self.rects[b]));
                    for (k, other) in self.rects[..self.len].iter().enumerate() {
                        if k != a && k != b && rect_contains(u, *other) {
                            cost = cost.saturating_add(rect_area(*other));
                        }
                    }
                    cost = cost.saturating_add(rect_area(r));
                    match best_pair {
                        None => best_pair = Some((a, b, cost)),
                        Some((_, _, prev)) if cost < prev => best_pair = Some((a, b, cost)),
                        _ => {}
                    }
                }
            }

            if let Some((a, b, pair_cost)) = best_pair
                && pair_cost < best_cost
            {
                self.rects[a] = self.rects[a].union(self.rects[b]);
                self.len -= 1;
                self.rects[b] = self.rects[self.len];
                self.absorb_contained_and_overlaps(a);
                if self.len < N {
                    self.rects[self.len] = r;
                    self.len += 1;
                    return;
                }
            }
        }

        self.rects[best_idx] = self.rects[best_idx].union(r);
        self.absorb_contained_and_overlaps(best_idx);
    }

    /// Removes any rectangles that are fully contained inside `self.rects[idx]`.
    fn absorb_contained_and_overlaps(&mut self, mut idx: usize) {
        let mut i = 0;
        while i < self.len {
            if i != idx && rect_contains(self.rects[idx], self.rects[i]) {
                self.len -= 1;
                self.rects[i] = self.rects[self.len];
                if idx == self.len {
                    idx = i;
                }
            } else {
                i += 1;
            }
        }
    }
    /// Records dirty rectangles for an appearing, moving, resizing, or disappearing
    /// hollow marquee stroke.
    ///
    /// Conservatively falls back to invalidating the full `old_outer` and/or `new_outer`
    /// rectangles whenever `fill_changed`, `has_shadow`, or `ambiguous_outset` is set.
    pub fn push_stroke_damage(&mut self, spec: StrokeDamageSpec) {
        let fallback = spec.fill_changed
            || spec.has_shadow
            || spec.ambiguous_outset
            || spec.stroke_px <= 0;
        for outer in [spec.old_outer, spec.new_outer].into_iter().flatten() {
            if fallback {
                self.push(outer);
            } else {
                for edge in hollow_rect_edges(outer, spec.stroke_px) {
                    self.push(edge);
                }
            }
        }
    }
}

/// Parameters describing a hollow marquee stroke transition for damage tracking.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StrokeDamageSpec {
    /// Previous outer bounds (`None` when first appearing).
    pub old_outer: Option<IRect>,
    /// New outer bounds (`None` when disappearing).
    pub new_outer: Option<IRect>,
    /// Inward stroke width in physical pixels.
    pub stroke_px: i32,
    /// If `true`, fall back to full rectangle invalidation.
    pub fill_changed: bool,
    /// If `true`, fall back to full rectangle invalidation.
    pub has_shadow: bool,
    /// If `true` (e.g. unknown outset/AA bleed), fall back to full rectangle invalidation.
    pub ambiguous_outset: bool,
}

/// Decomposes a hollow rectangle with an inward stroke of `stroke_px` into up to
/// four non-overlapping edge bands (`[top, bottom, left, right]`).
///
/// - If `outer` is empty or `stroke_px <= 0`, returns four empty rectangles.
/// - If the stroke covers the entire box (`stroke_px * 2 >= min(w, h)`), returns
///   `[outer, EMPTY, EMPTY, EMPTY]`.
pub fn hollow_rect_edges(outer: IRect, stroke_px: i32) -> [IRect; 4] {
    if outer.is_empty() || stroke_px <= 0 {
        return [IRect::EMPTY; 4];
    }
    let s = stroke_px;
    if s.saturating_mul(2) >= outer.width() || s.saturating_mul(2) >= outer.height() {
        return [outer, IRect::EMPTY, IRect::EMPTY, IRect::EMPTY];
    }
    let top = IRect {
        x0: outer.x0,
        y0: outer.y0,
        x1: outer.x1,
        y1: outer.y0 + s,
    };
    let bottom = IRect {
        x0: outer.x0,
        y0: outer.y1 - s,
        x1: outer.x1,
        y1: outer.y1,
    };
    let left = IRect {
        x0: outer.x0,
        y0: outer.y0 + s,
        x1: outer.x0 + s,
        y1: outer.y1 - s,
    };
    let right = IRect {
        x0: outer.x1 - s,
        y0: outer.y0 + s,
        x1: outer.x1,
        y1: outer.y1 - s,
    };
    [top, bottom, left, right]
}

/// Splits an `IRect` into horizontal strips that fit inside a fixed pixel buffer.
#[derive(Debug, Clone, Copy)]
pub struct StripIter {
    x0: i32,
    x1: i32,
    next_y: i32,
    y1: i32,
    max_rows: i32,
}

impl StripIter {
    /// Creates a strip iterator with at most `max_rows` rows per strip.
    pub fn by_rows(rect: IRect, max_rows: u32) -> Self {
        if rect.is_empty() || max_rows == 0 {
            return Self {
                x0: 0,
                x1: 0,
                next_y: 0,
                y1: 0,
                max_rows: 1,
            };
        }
        let max_rows = max_rows.min(i32::MAX as u32) as i32;
        Self {
            x0: rect.x0,
            x1: rect.x1,
            next_y: rect.y0,
            y1: rect.y1,
            max_rows,
        }
    }

    /// Creates a strip iterator sized so each strip has at most `max_pixels` pixels.
    ///
    /// If `rect.width() > max_pixels`, returns an empty iterator (the caller's buffer
    /// cannot hold even a single scanline of `rect`).
    pub fn by_pixel_budget(rect: IRect, max_pixels: usize) -> Self {
        let w = rect.width() as usize;
        if rect.is_empty() || w == 0 || max_pixels < w {
            return Self::by_rows(IRect::EMPTY, 1);
        }
        let rows = (max_pixels / w).min(u32::MAX as usize) as u32;
        Self::by_rows(rect, rows)
    }
}

impl Iterator for StripIter {
    type Item = IRect;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_y >= self.y1 || self.x0 >= self.x1 {
            return None;
        }
        let y0 = self.next_y;
        let y1 = y0.saturating_add(self.max_rows).min(self.y1);
        self.next_y = y1;
        Some(IRect {
            x0: self.x0,
            y0,
            x1: self.x1,
            y1,
        })
    }
}

/// A single u8g2/SSD1306 8-pixel-tall horizontal page slice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct MonoPage {
    /// Page index (`y0 / 8`).
    pub page: u8,
    /// Physical pixel bounds of this page slice (`y0 = page * 8`, `y1 <= y0 + 8`).
    pub rect: IRect,
}

/// Splits an `IRect` into 8-pixel-aligned vertical-byte pages (u8g2 / SSD1306 format).
///
/// Each yielded page covers `x0..x1` and `(page * 8)..min((page + 1) * 8, screen_height)`.
#[derive(Debug, Clone, Copy)]
pub struct PageIter {
    x0: i32,
    x1: i32,
    next_page: i32,
    end_page: i32,
    screen_height: i32,
}

impl PageIter {
    /// Creates a page iterator for `rect` clamped to `x >= 0` and `0..screen_height`.
    pub fn new(rect: IRect, screen_height: i32) -> Self {
        let clamped = rect.intersect(IRect {
            x0: 0,
            y0: 0,
            x1: rect.x1.max(0),
            y1: screen_height.max(0),
        });
        if clamped.is_empty() {
            return Self {
                x0: 0,
                x1: 0,
                next_page: 0,
                end_page: 0,
                screen_height: 0,
            };
        }
        let first_page = clamped.y0 / 8;
        let last_page_excl = (clamped.y1 + 7) / 8;
        Self {
            x0: clamped.x0,
            x1: clamped.x1,
            next_page: first_page,
            end_page: last_page_excl.min(256),
            screen_height,
        }
    }
}

impl Iterator for PageIter {
    type Item = MonoPage;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next_page >= self.end_page || self.x0 >= self.x1 {
            return None;
        }
        let page = self.next_page;
        self.next_page += 1;
        let y0 = page * 8;
        let y1 = (y0 + 8).min(self.screen_height);
        Some(MonoPage {
            page: page as u8,
            rect: IRect {
                x0: self.x0,
                y0,
                x1: self.x1,
                y1,
            },
        })
    }
}

/// Inverse-transforms the visible portion of `clip_rect` into `canvas_rect`'s local coordinates.
///
/// Returns [`IRect::EMPTY`] when `canvas_rect` and `clip_rect` do not overlap.
#[inline]
pub const fn canvas_local_clip(canvas_rect: IRect, clip_rect: IRect) -> IRect {
    let visible = canvas_rect.intersect(clip_rect);
    if visible.is_empty() {
        IRect::EMPTY
    } else {
        IRect {
            x0: visible.x0 - canvas_rect.x0,
            y0: visible.y0 - canvas_rect.y0,
            x1: visible.x1 - canvas_rect.x0,
            y1: visible.y1 - canvas_rect.y0,
        }
    }
}

/// Fixed-capacity local-coordinate damage tracker for custom `canvas_area` regions.
///
/// Records dirty rectangles in local `(0..w, 0..h)` coordinates and tracks a monotonic
/// content `version` plus the previous screen-space rectangle so layout moves and parent
/// scrolling automatically invalidate both the old and new bounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CanvasDamage<const N: usize> {
    local_rects: DamageList<N>,
    version: u64,
    last_version: u64,
    last_screen_rect: Option<IRect>,
    overflowed: bool,
    initialized: bool,
}

impl<const N: usize> Default for CanvasDamage<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> CanvasDamage<N> {
    /// Creates an empty local damage tracker at version `0`.
    pub const fn new() -> Self {
        Self {
            local_rects: DamageList::new(),
            version: 0,
            last_version: 0,
            last_screen_rect: None,
            overflowed: false,
            initialized: false,
        }
    }

    /// Current content version.
    #[inline]
    pub const fn version(&self) -> u64 {
        self.version
    }

    /// Last committed screen-space rectangle, if any.
    #[inline]
    pub const fn last_screen_rect(&self) -> Option<IRect> {
        self.last_screen_rect
    }

    /// Returns `true` if no local dirty rectangles are currently queued.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.local_rects.is_empty()
    }

    /// Number of queued local dirty rectangles.
    #[inline]
    pub fn len(&self) -> usize {
        self.local_rects.len()
    }

    /// Queued local dirty rectangles.
    #[inline]
    pub fn as_slice(&self) -> &[IRect] {
        self.local_rects.as_slice()
    }

    /// Returns `true` if capacity `N` was exceeded since the last commit.
    #[inline]
    pub const fn is_overflowed(&self) -> bool {
        self.overflowed
    }

    /// Updates the content version. A version change triggers a full region rebuild on commit.
    #[inline]
    pub fn set_version(&mut self, version: u64) {
        self.version = version;
    }

    /// Increments the content version, triggering a full region rebuild on commit.
    #[inline]
    pub fn bump_version(&mut self) -> u64 {
        self.version = self.version.wrapping_add(1);
        self.version
    }

    /// Records a dirty rectangle in local coordinates `(0..w, 0..h)`.
    ///
    /// If adding the rectangle would overflow the fixed capacity `N`, marks the tracker
    /// as overflowed so the next commit safely falls back to the full canvas bounds.
    pub fn push_local(&mut self, rect: IRect) {
        if rect.is_empty() {
            return;
        }
        if N == 0 {
            self.overflowed = true;
            return;
        }
        if self.local_rects.len() >= N
            && !self
                .local_rects
                .as_slice()
                .iter()
                .any(|existing| existing.intersects_or_touches(rect))
        {
            self.overflowed = true;
        }
        self.local_rects.push(rect);
    }

    /// Clears queued local dirty rectangles and the overflow flag without altering version or bounds.
    #[inline]
    pub fn clear_local(&mut self) {
        self.local_rects.clear();
        self.overflowed = false;
    }

    /// Transforms queued local damage into screen space for the final `screen_rect` and
    /// pushes the resulting physical rectangles into `out`.
    ///
    /// Returns `true` if any screen-space damage was emitted:
    /// - First commit or version change emits `screen_rect` (and the previous bounds if moved).
    /// - Move or parent scroll (`last_screen_rect != Some(screen_rect)`) emits both old and new bounds.
    /// - Capacity overflow emits `screen_rect` so no dirty pixel is dropped.
    /// - Empty local list with unchanged version and position emits nothing and returns `false`.
    pub fn take_screen_damage<const M: usize>(
        &mut self,
        screen_rect: IRect,
        out: &mut DamageList<M>,
    ) -> bool {
        let prev_rect = self.last_screen_rect;
        let version_changed = !self.initialized || self.version != self.last_version;
        let moved = prev_rect != Some(screen_rect);

        self.initialized = true;
        self.last_version = self.version;
        self.last_screen_rect = Some(screen_rect);

        if version_changed || moved || self.overflowed {
            if let Some(prev) = prev_rect {
                out.push(prev);
            }
            out.push(screen_rect);
            self.local_rects.clear();
            self.overflowed = false;
            return true;
        }

        if self.local_rects.is_empty() {
            return false;
        }

        let mut emitted = false;
        for local in self.local_rects.as_slice() {
            let screen = IRect {
                x0: screen_rect.x0.saturating_add(local.x0),
                y0: screen_rect.y0.saturating_add(local.y0),
                x1: screen_rect.x0.saturating_add(local.x1),
                y1: screen_rect.y0.saturating_add(local.y1),
            }
            .intersect(screen_rect);
            if !screen.is_empty() {
                out.push(screen);
                emitted = true;
            }
        }
        self.local_rects.clear();
        emitted
    }
}

/// Caller-managed version key for a reusable static region (e.g. background or icon group).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct CacheVersion {
    /// Theme generation or revision.
    pub theme: u32,
    /// Font generation or revision.
    pub font: u32,
    /// Content generation or revision (caller-defined counter or hash).
    pub content: u32,
    /// Scale factor in caller-defined units (e.g. Q16 fixed-point or DPI).
    pub scale: u32,
}

impl CacheVersion {
    /// Creates a new version key.
    #[inline]
    pub const fn new(theme: u32, font: u32, content: u32, scale: u32) -> Self {
        Self {
            theme,
            font,
            content,
            scale,
        }
    }
}

/// Outcome of validating a cached static region across frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum InvalidationReason {
    /// Cache had not been populated yet.
    Cold,
    /// Caller explicitly requested forced invalidation.
    Forced,
    /// Theme version changed.
    ThemeChanged,
    /// Font version changed.
    FontChanged,
    /// Content version changed.
    ContentChanged,
    /// Scale version changed.
    ScaleChanged,
    /// Region width or height changed.
    SizeChanged,
    /// Region moved and move-only reuse was disabled.
    Moved,
    /// Region moved and move-only reuse was permitted (cached pixels remain valid).
    MovedReused,
    /// Region and version matched exactly; cache hit.
    Hit,
}

impl InvalidationReason {
    /// Returns `true` when the cached pixels can be reused without re-rasterizing.
    #[inline]
    pub const fn is_hit(self) -> bool {
        matches!(self, Self::Hit | Self::MovedReused)
    }
}

/// Cross-frame static-region cache validator (zero-heap, metadata only).
///
/// Tracks the previous region bounds, caller-managed [`CacheVersion`], forced invalidation,
/// and hit/invalidation counters without storing pixel buffers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct StaticRegionCache {
    last_rect: Option<IRect>,
    last_version: CacheVersion,
    allow_move_reuse: bool,
    force_next: bool,
    hits: u32,
    invalidations: u32,
    last_reason: InvalidationReason,
}

impl Default for StaticRegionCache {
    fn default() -> Self {
        Self::new(false)
    }
}

impl StaticRegionCache {
    /// Creates an empty cache validator.
    ///
    /// When `allow_move_reuse` is `true`, moving the region without changing its size or
    /// [`CacheVersion`] returns [`InvalidationReason::MovedReused`] instead of invalidating.
    #[inline]
    pub const fn new(allow_move_reuse: bool) -> Self {
        Self {
            last_rect: None,
            last_version: CacheVersion::new(0, 0, 0, 0),
            allow_move_reuse,
            force_next: false,
            hits: 0,
            invalidations: 0,
            last_reason: InvalidationReason::Cold,
        }
    }

    /// Forces the next validation to invalidate while keeping the previous rect for damage.
    #[inline]
    pub fn invalidate(&mut self) {
        self.force_next = true;
    }

    /// Validates `rect` and `version` against the previous frame and updates internal state.
    pub fn validate(&mut self, rect: IRect, version: CacheVersion) -> InvalidationReason {
        let reason = match self.last_rect {
            None => InvalidationReason::Cold,
            Some(_) if self.force_next => InvalidationReason::Forced,
            Some(_) if version.theme != self.last_version.theme => InvalidationReason::ThemeChanged,
            Some(_) if version.font != self.last_version.font => InvalidationReason::FontChanged,
            Some(_) if version.content != self.last_version.content => {
                InvalidationReason::ContentChanged
            }
            Some(_) if version.scale != self.last_version.scale => InvalidationReason::ScaleChanged,
            Some(prev) if rect.width() != prev.width() || rect.height() != prev.height() => {
                InvalidationReason::SizeChanged
            }
            Some(prev) if rect.x0 != prev.x0 || rect.y0 != prev.y0 => {
                if self.allow_move_reuse {
                    InvalidationReason::MovedReused
                } else {
                    InvalidationReason::Moved
                }
            }
            Some(_) => InvalidationReason::Hit,
        };

        self.last_rect = Some(rect);
        self.last_version = version;
        self.force_next = false;
        self.last_reason = reason;
        if reason.is_hit() {
            self.hits = self.hits.saturating_add(1);
        } else {
            self.invalidations = self.invalidations.saturating_add(1);
        }
        reason
    }

    /// Validates `rect` and `version`, pushing affected screen regions into `damage`.
    ///
    /// On [`InvalidationReason::Hit`] no damage is recorded. On invalidation or
    /// [`InvalidationReason::MovedReused`], both the previous rect (if any) and the new rect
    /// are recorded so the compositor refreshes both positions.
    pub fn validate_and_record<const N: usize>(
        &mut self,
        rect: IRect,
        version: CacheVersion,
        damage: &mut DamageList<N>,
    ) -> InvalidationReason {
        let prev = self.last_rect;
        let reason = self.validate(rect, version);
        if reason != InvalidationReason::Hit {
            if let Some(old) = prev {
                damage.push(old);
            }
            damage.push(rect);
        }
        reason
    }

    /// Total number of cache hits (including [`InvalidationReason::MovedReused`]).
    #[inline]
    pub const fn hits(&self) -> u32 {
        self.hits
    }

    /// Total number of cache invalidations.
    #[inline]
    pub const fn invalidations(&self) -> u32 {
        self.invalidations
    }

    /// Reason recorded by the most recent [`Self::validate`] call.
    #[inline]
    pub const fn last_reason(&self) -> InvalidationReason {
        self.last_reason
    }

    /// Bounds recorded by the most recent [`Self::validate`] call.
    #[inline]
    pub const fn last_rect(&self) -> Option<IRect> {
        self.last_rect
    }

    /// Version key recorded by the most recent [`Self::validate`] call.
    #[inline]
    pub const fn last_version(&self) -> CacheVersion {
        self.last_version
    }

    /// Resets hit and invalidation counters without discarding cached metadata.
    #[inline]
    pub fn reset_stats(&mut self) {
        self.hits = 0;
        self.invalidations = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_region_cache_version_and_move_rules() {
        let base_rect = IRect::new(10, 20, 64, 32);
        let moved_rect = IRect::new(30, 20, 64, 32);
        let resized_rect = IRect::new(30, 20, 80, 32);
        let v1 = CacheVersion::new(1, 1, 1, 1);

        let mut cache = StaticRegionCache::new(true);
        let mut damage = DamageList::<4>::new();

        // Cold start
        assert_eq!(
            cache.validate_and_record(base_rect, v1, &mut damage),
            InvalidationReason::Cold
        );
        assert_eq!(damage.as_slice(), &[base_rect]);
        damage.clear();

        // Exact hit
        assert_eq!(
            cache.validate_and_record(base_rect, v1, &mut damage),
            InvalidationReason::Hit
        );
        assert!(damage.is_empty());

        // Move only with allow_move_reuse = true
        let reason = cache.validate_and_record(moved_rect, v1, &mut damage);
        assert_eq!(reason, InvalidationReason::MovedReused);
        assert!(reason.is_hit());
        assert_eq!(damage.union_bounds(), Some(base_rect.union(moved_rect)));
        damage.clear();

        // Theme change invalidates
        let v_theme = CacheVersion::new(2, 1, 1, 1);
        assert_eq!(
            cache.validate(moved_rect, v_theme),
            InvalidationReason::ThemeChanged
        );

        // Font change invalidates
        let v_font = CacheVersion::new(2, 2, 1, 1);
        assert_eq!(
            cache.validate(moved_rect, v_font),
            InvalidationReason::FontChanged
        );

        // Content change invalidates
        let v_content = CacheVersion::new(2, 2, 2, 1);
        assert_eq!(
            cache.validate(moved_rect, v_content),
            InvalidationReason::ContentChanged
        );

        // Scale change invalidates
        let v_scale = CacheVersion::new(2, 2, 2, 2);
        assert_eq!(
            cache.validate(moved_rect, v_scale),
            InvalidationReason::ScaleChanged
        );

        // Size change invalidates
        assert_eq!(
            cache.validate(resized_rect, v_scale),
            InvalidationReason::SizeChanged
        );

        // Forced invalidation keeps previous rect for damage
        cache.invalidate();
        assert_eq!(
            cache.validate_and_record(resized_rect, v_scale, &mut damage),
            InvalidationReason::Forced
        );
        assert_eq!(damage.as_slice(), &[resized_rect]);

        assert_eq!(cache.hits(), 2);
        assert_eq!(cache.invalidations(), 7);
        assert_eq!(cache.last_reason(), InvalidationReason::Forced);

        // Disallow move reuse
        let mut strict = StaticRegionCache::new(false);
        assert_eq!(strict.validate(base_rect, v1), InvalidationReason::Cold);
        assert_eq!(strict.validate(moved_rect, v1), InvalidationReason::Moved);
        assert_eq!(strict.hits(), 0);
        assert_eq!(strict.invalidations(), 2);
    }

    const W: usize = 40;
    const H: usize = 40;

    fn mark_rect(grid: &mut [[u32; W]; H], r: IRect) {
        for y in r.y0..r.y1 {
            for x in r.x0..r.x1 {
                grid[y as usize][x as usize] += 1;
            }
        }
    }

    fn verify_exact<const N: usize>(list: &DamageList<N>, inputs: &[IRect]) {
        let mut target = [[0u32; W]; H];
        for r in inputs {
            mark_rect(&mut target, *r);
        }
        let mut actual = [[0u32; W]; H];
        for r in list.as_slice() {
            mark_rect(&mut actual, *r);
        }
        for y in 0..H {
            for x in 0..W {
                let want = if target[y][x] > 0 { 1 } else { 0 };
                assert_eq!(
                    actual[y][x], want,
                    "pixel ({x}, {y}) expected coverage {want}, got {} (rects={:?})",
                    actual[y][x],
                    list.as_slice()
                );
            }
        }
    }

    fn verify_no_miss<const N: usize>(list: &DamageList<N>, inputs: &[IRect]) {
        let mut target = [[0u32; W]; H];
        for r in inputs {
            mark_rect(&mut target, *r);
        }
        let mut actual = [[0u32; W]; H];
        for r in list.as_slice() {
            mark_rect(&mut actual, *r);
        }
        for y in 0..H {
            for x in 0..W {
                if target[y][x] > 0 {
                    assert!(
                        actual[y][x] >= 1,
                        "missed dirty pixel ({x}, {y}) (rects={:?})",
                        list.as_slice()
                    );
                }
            }
        }
    }

    fn rect_area(r: IRect) -> i64 {
        i64::from(r.width()) * i64::from(r.height())
    }

    #[test]
    fn hollow_rect_first_paint_200x100_stroke_2() {
        let outer = IRect::new(10, 20, 200, 100);
        let edges = hollow_rect_edges(outer, 2);
        let ideal_area: i64 = edges.iter().copied().map(rect_area).sum();
        let inner = IRect::new(12, 22, 196, 96);
        assert_eq!(ideal_area, rect_area(outer) - rect_area(inner));
        assert_eq!(ideal_area, 1184);

        // Verify the four bands are pairwise disjoint.
        for i in 0..4 {
            for j in (i + 1)..4 {
                assert!(edges[i].intersect(edges[j]).is_empty());
            }
        }
    }

    #[test]
    fn disjoint_cross_exact() {
        let inputs = [IRect::new(10, 4, 4, 24), IRect::new(2, 12, 24, 4)];
        let mut list = DamageList::<8>::new();
        for r in inputs {
            assert!(list.push_disjoint(r, DamageCost::EXACT));
        }
        assert_eq!(list.len(), 3);
        verify_exact(&list, &inputs);
    }

    #[test]
    fn disjoint_l_shape_exact() {
        let inputs = [IRect::new(4, 4, 6, 16), IRect::new(4, 14, 16, 6)];
        let mut list = DamageList::<8>::new();
        for r in inputs {
            assert!(list.push_disjoint(r, DamageCost::EXACT));
        }
        verify_exact(&list, &inputs);
    }

    #[test]
    fn disjoint_containment_exact() {
        let inputs = [IRect::new(2, 2, 20, 20), IRect::new(6, 6, 6, 6)];
        let mut list = DamageList::<4>::new();
        for r in inputs {
            assert!(list.push_disjoint(r, DamageCost::EXACT));
        }
        assert_eq!(list.len(), 1);
        verify_exact(&list, &inputs);
    }

    #[test]
    fn disjoint_touching_edge_exact() {
        let inputs = [IRect::new(2, 2, 8, 8), IRect::new(10, 2, 8, 8)];
        let mut list = DamageList::<4>::new();
        for r in inputs {
            assert!(list.push_disjoint(r, DamageCost::EXACT));
        }
        assert_eq!(list.len(), 2);
        verify_exact(&list, &inputs);
    }

    #[test]
    fn disjoint_two_squares_and_thin_strip() {
        // Two small squares flanking a thin vertical strip in between.
        let inputs = [
            IRect::new(2, 10, 4, 4),
            IRect::new(20, 10, 4, 4),
            IRect::new(10, 2, 2, 24),
        ];
        let mut list = DamageList::<8>::new();
        for r in inputs {
            assert!(list.push_disjoint(r, DamageCost::EXACT));
        }
        assert_eq!(list.len(), 3);
        verify_exact(&list, &inputs);
    }

    #[test]
    fn disjoint_capacity_overflow_no_miss() {
        let inputs = [
            IRect::new(2, 2, 4, 4),
            IRect::new(18, 2, 4, 4),
            IRect::new(10, 2, 2, 20),
            IRect::new(2, 18, 4, 4),
        ];
        let mut list = DamageList::<2>::new();
        let mut any_fallback = false;
        for r in inputs {
            if !list.push_disjoint(r, DamageCost::EXACT) {
                any_fallback = true;
            }
        }
        assert!(any_fallback);
        assert!(list.len() <= 2);
        verify_no_miss(&list, &inputs);
    }

    #[test]
    fn disjoint_cost_prefers_merge_when_window_overhead_high() {
        let inputs = [IRect::new(2, 2, 10, 10), IRect::new(3, 2, 10, 10)];
        let mut list = DamageList::<8>::new();
        assert!(list.push_disjoint(inputs[0], DamageCost::new(100)));
        // Adding the second rect would add a tiny 1x10=10px strip, much cheaper to merge when
        // window overhead is 100px.
        let exact = list.push_disjoint(inputs[1], DamageCost::new(100));
        assert!(!exact);
        assert_eq!(list.len(), 1);
        verify_no_miss(&list, &inputs);
    }

    #[test]
    fn stroke_damage_move_resize_tiny_and_clip() {
        // 1px move
        let old_r = IRect::new(10, 20, 200, 100);
        let new_r = IRect::new(11, 20, 200, 100);
        let mut dl_move = DamageList::<8>::new();
        dl_move.push_stroke_damage(StrokeDamageSpec {
            old_outer: Some(old_r),
            new_outer: Some(new_r),
            stroke_px: 2,
            fill_changed: false,
            has_shadow: false,
            ambiguous_outset: false,
        });
        let moved_merged: i64 = dl_move.as_slice().iter().copied().map(rect_area).sum();
        let moved_windows = dl_move.len();
        assert!(moved_windows >= 1);
        assert_eq!(moved_merged, rect_area(old_r.union(new_r)));

        // Resize
        let resized = IRect::new(10, 20, 220, 110);
        let mut dl_resize = DamageList::<8>::new();
        dl_resize.push_stroke_damage(StrokeDamageSpec {
            old_outer: Some(old_r),
            new_outer: Some(resized),
            stroke_px: 2,
            fill_changed: false,
            has_shadow: false,
            ambiguous_outset: false,
        });
        let resize_merged: i64 = dl_resize.as_slice().iter().copied().map(rect_area).sum();
        assert!(!dl_resize.is_empty());
        assert_eq!(resize_merged, rect_area(old_r.union(resized)));

        // Tiny box: stroke covers entire box
        let tiny = IRect::new(5, 5, 3, 3);
        let tiny_edges = hollow_rect_edges(tiny, 2);
        assert_eq!(tiny_edges, [tiny, IRect::EMPTY, IRect::EMPTY, IRect::EMPTY]);
        assert_eq!(rect_area(tiny_edges[0]), 9);

        // Off-screen clipping
        let screen = IRect::new(0, 0, 100, 60);
        let partial = IRect::new(-10, -10, 60, 40);
        let mut dl_clip = DamageList::<8>::with_bounds(screen);
        dl_clip.push_stroke_damage(StrokeDamageSpec {
            old_outer: None,
            new_outer: Some(partial),
            stroke_px: 2,
            fill_changed: false,
            has_shadow: false,
            ambiguous_outset: false,
        });
        for r in dl_clip.as_slice() {
            assert!(r.x0 >= 0 && r.y0 >= 0 && r.x1 <= 100 && r.y1 <= 60);
        }
        let clip_area: i64 = dl_clip.as_slice().iter().copied().map(rect_area).sum();
        assert!(clip_area > 0 && clip_area <= rect_area(partial.intersect(screen)));
    }

    #[test]
    fn stroke_damage_conservative_fallback() {
        let outer = IRect::new(10, 20, 200, 100);
        for spec in [
            StrokeDamageSpec {
                old_outer: None,
                new_outer: Some(outer),
                stroke_px: 2,
                fill_changed: true,
                has_shadow: false,
                ambiguous_outset: false,
            },
            StrokeDamageSpec {
                old_outer: None,
                new_outer: Some(outer),
                stroke_px: 2,
                fill_changed: false,
                has_shadow: true,
                ambiguous_outset: false,
            },
            StrokeDamageSpec {
                old_outer: None,
                new_outer: Some(outer),
                stroke_px: 2,
                fill_changed: false,
                has_shadow: false,
                ambiguous_outset: true,
            },
        ] {
            let mut dl = DamageList::<8>::new();
            dl.push_stroke_damage(spec);
            assert_eq!(dl.as_slice(), &[outer]);
        }
    }
}
