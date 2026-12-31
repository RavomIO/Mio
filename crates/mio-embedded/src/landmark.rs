//! APG-style semantic landmark regions for direct navigation on long pages.
//!
//! Provides a fixed-capacity, zero-heap registry of named page regions
//! (`Main`, `Navigation`, `Status`, etc.) and host jump actions that skip
//! repeated controls without modifying normal focus traversal order.

use crate::text::FixedText;

/// Maximum number of landmarks tracked simultaneously.
pub const MAX_LANDMARKS: usize = 8;

/// Maximum UTF-8 byte length of a landmark's base label.
pub const MAX_LANDMARK_LABEL: usize = 32;

/// Semantic role of a page landmark region (WAI-ARIA APG landmarks).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LandmarkRole {
    /// Primary content area of the page.
    Main,
    /// Primary or secondary navigation links/controls.
    Navigation,
    /// Status, telemetry, or live notification area.
    Status,
    /// Supporting content such as a sidebar.
    Complementary,
    /// Search controls and results.
    Search,
    /// Top-level banner / header region.
    Banner,
    /// Footer / metadata region.
    ContentInfo,
}

impl LandmarkRole {
    /// Canonical short name for this landmark role.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Navigation => "navigation",
            Self::Status => "status",
            Self::Complementary => "complementary",
            Self::Search => "search",
            Self::Banner => "banner",
            Self::ContentInfo => "contentinfo",
        }
    }
}

/// Host navigation action produced when jumping to a landmark.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct LandmarkAction {
    /// Identifier of the destination landmark region.
    pub id: u32,
    /// Target widget id to receive focus inside the region.
    pub focus_target: u32,
    /// Semantic role of the destination region.
    pub role: LandmarkRole,
}

/// A single registered landmark entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandmarkEntry {
    /// Stable caller-assigned region identifier.
    pub id: u32,
    /// Target widget id to focus when jumping to this landmark.
    pub focus_target: u32,
    /// Semantic role of the region.
    pub role: LandmarkRole,
    /// Base human-readable label (non-empty).
    pub label: FixedText<MAX_LANDMARK_LABEL>,
    /// `0` when unique among visible entries with the same `(role, label)`,
    /// otherwise `1..=MAX_LANDMARKS` to disambiguate duplicates.
    pub disambiguator: u8,
    /// Whether this region is currently visible and exported.
    pub visible: bool,
}

impl LandmarkEntry {
    /// Returns the display label, appending ` #N` when disambiguation is needed.
    pub fn display_label(&self) -> FixedText<MAX_LANDMARK_LABEL> {
        let mut out = FixedText::new();
        let _ = out.push_str(self.label.as_str());
        if self.disambiguator > 0 {
            let _ = out.push_str(" #");
            let mut buf = [0u8; 3];
            let s = format_u8(self.disambiguator, &mut buf);
            let _ = out.push_str(s);
        }
        out
    }

    /// Builds a [`LandmarkAction`] targeting this entry.
    #[inline]
    pub const fn to_action(&self) -> LandmarkAction {
        LandmarkAction {
            id: self.id,
            focus_target: self.focus_target,
            role: self.role,
        }
    }
}

/// Fixed-capacity registry of named page landmarks.
///
/// Only non-empty, visible regions are exported by the query and jump APIs.
/// Normal focus traversal is never altered by this registry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandmarkMap {
    entries: [Option<LandmarkEntry>; MAX_LANDMARKS],
    count: usize,
}

impl Default for LandmarkMap {
    fn default() -> Self {
        Self::new()
    }
}

impl LandmarkMap {
    /// Creates an empty landmark map.
    pub const fn new() -> Self {
        Self {
            entries: [const { None }; MAX_LANDMARKS],
            count: 0,
        }
    }

    /// Registers or updates a landmark region.
    ///
    /// Rejects empty or whitespace-only labels so only meaningful regions are exported.
    /// Returns `false` if the label is blank or the map is already full.
    pub fn register(
        &mut self,
        id: u32,
        focus_target: u32,
        role: LandmarkRole,
        label: &str,
    ) -> bool {
        let trimmed = label.trim();
        if trimmed.is_empty() {
            return false;
        }
        let mut fixed = FixedText::new();
        let _ = fixed.push_str(trimmed);

        for slot in self.entries.iter_mut().take(self.count) {
            if let Some(entry) = slot
                && entry.id == id
            {
                entry.focus_target = focus_target;
                entry.role = role;
                entry.label = fixed;
                self.recompute_disambiguators();
                return true;
            }
        }

        if self.count >= MAX_LANDMARKS {
            return false;
        }

        self.entries[self.count] = Some(LandmarkEntry {
            id,
            focus_target,
            role,
            label: fixed,
            disambiguator: 0,
            visible: true,
        });
        self.count += 1;
        self.recompute_disambiguators();
        true
    }

    /// Shows or hides a registered landmark and updates duplicate disambiguators.
    pub fn set_visible(&mut self, id: u32, visible: bool) -> bool {
        for slot in self.entries.iter_mut().take(self.count) {
            if let Some(entry) = slot
                && entry.id == id
            {
                entry.visible = visible;
                self.recompute_disambiguators();
                return true;
            }
        }
        false
    }

    /// Removes a landmark by `id`, compacting remaining entries and updating indices.
    pub fn remove(&mut self, id: u32) -> bool {
        let mut found = None;
        for (i, slot) in self.entries.iter().take(self.count).enumerate() {
            if let Some(entry) = slot
                && entry.id == id
            {
                found = Some(i);
                break;
            }
        }
        let Some(idx) = found else {
            return false;
        };
        for i in idx..(self.count - 1) {
            self.entries[i] = self.entries[i + 1].take();
        }
        self.entries[self.count - 1] = None;
        self.count -= 1;
        self.recompute_disambiguators();
        true
    }

    /// Clears all landmarks.
    pub fn clear(&mut self) {
        for slot in self.entries.iter_mut().take(self.count) {
            *slot = None;
        }
        self.count = 0;
    }

    /// Number of currently visible (exported) landmarks.
    pub fn len(&self) -> usize {
        self.entries
            .iter()
            .take(self.count)
            .filter_map(|e| e.as_ref())
            .filter(|e| e.visible)
            .count()
    }

    /// Returns `true` when there are no visible landmarks.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Returns the visible landmark at the given compact index.
    pub fn visible_at(&self, index: usize) -> Option<&LandmarkEntry> {
        self.iter_visible().nth(index)
    }

    /// Iterates over all currently visible landmarks in registration order.
    pub fn iter_visible(&self) -> impl Iterator<Item = &LandmarkEntry> {
        self.entries
            .iter()
            .take(self.count)
            .filter_map(|e| e.as_ref())
            .filter(|e| e.visible)
    }

    /// Returns a jump action to the first visible landmark with the given role.
    pub fn jump_to_role(&self, role: LandmarkRole) -> Option<LandmarkAction> {
        self.iter_visible()
            .find(|e| e.role == role)
            .map(LandmarkEntry::to_action)
    }

    /// Returns a jump action to the first visible `Main` region.
    #[inline]
    pub fn jump_to_main(&self) -> Option<LandmarkAction> {
        self.jump_to_role(LandmarkRole::Main)
    }

    /// Returns a jump action to the first visible `Navigation` region.
    #[inline]
    pub fn jump_to_navigation(&self) -> Option<LandmarkAction> {
        self.jump_to_role(LandmarkRole::Navigation)
    }

    /// Returns a jump action to the first visible `Status` region.
    #[inline]
    pub fn jump_to_status(&self) -> Option<LandmarkAction> {
        self.jump_to_role(LandmarkRole::Status)
    }

    /// Returns a jump action to the visible landmark at `visible_index`.
    pub fn jump_to_index(&self, visible_index: usize) -> Option<LandmarkAction> {
        self.visible_at(visible_index).map(LandmarkEntry::to_action)
    }

    /// Cycles to the next visible landmark after `current_id`, wrapping around.
    pub fn next_after(&self, current_id: Option<u32>) -> Option<LandmarkAction> {
        let first = self.iter_visible().next()?;
        let Some(cur) = current_id else {
            return Some(first.to_action());
        };
        let mut seen = false;
        for entry in self.iter_visible() {
            if seen {
                return Some(entry.to_action());
            }
            if entry.id == cur {
                seen = true;
            }
        }
        Some(first.to_action())
    }

    fn recompute_disambiguators(&mut self) {
        let n = self.count;
        for i in 0..n {
            let Some(ref cur) = self.entries[i] else {
                continue;
            };
            if !cur.visible {
                if let Some(ref mut e) = self.entries[i] {
                    e.disambiguator = 0;
                }
                continue;
            }
            let role = cur.role;
            let mut label = [0u8; MAX_LANDMARK_LABEL];
            let label_len = cur.label.as_str().len();
            label[..label_len].copy_from_slice(cur.label.as_str().as_bytes());

            let mut total = 0u8;
            let mut rank = 0u8;
            for (j, slot) in self.entries.iter().enumerate().take(n) {
                if let Some(other) = slot
                    && other.visible
                    && other.role == role
                    && other.label.as_str().as_bytes() == &label[..label_len]
                {
                    total = total.saturating_add(1);
                    if j <= i {
                        rank = total;
                    }
                }
            }

            if let Some(ref mut e) = self.entries[i] {
                e.disambiguator = if total > 1 { rank } else { 0 };
            }
        }
    }
}

fn format_u8(mut value: u8, buf: &mut [u8; 3]) -> &str {
    let mut i = 3;
    if value == 0 {
        i -= 1;
        buf[i] = b'0';
    } else {
        while value > 0 {
            i -= 1;
            buf[i] = b'0' + (value % 10);
            value /= 10;
        }
    }
    core::str::from_utf8(&buf[i..]).unwrap_or("0")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skips_blank_labels_and_jumps_to_main() {
        let mut map = LandmarkMap::new();
        assert!(!map.register(1, 10, LandmarkRole::Complementary, "   "));
        assert!(map.register(2, 20, LandmarkRole::Navigation, "Sidebar"));
        assert!(map.register(3, 30, LandmarkRole::Main, "Content"));
        assert!(map.register(4, 40, LandmarkRole::Status, "System"));

        assert_eq!(map.len(), 3);
        let main = map.jump_to_main().expect("main landmark");
        assert_eq!(main.id, 3);
        assert_eq!(main.focus_target, 30);
        assert_eq!(main.role, LandmarkRole::Main);

        let nav = map.jump_to_navigation().expect("nav landmark");
        assert_eq!(nav.id, 2);

        let status = map.jump_to_status().expect("status landmark");
        assert_eq!(status.id, 4);
    }

    #[test]
    fn disambiguates_duplicate_labels() {
        let mut map = LandmarkMap::new();
        assert!(map.register(1, 10, LandmarkRole::Navigation, "Sidebar"));
        assert!(map.register(2, 20, LandmarkRole::Navigation, "Sidebar"));
        assert!(map.register(3, 30, LandmarkRole::Main, "Article"));

        assert_eq!(map.visible_at(0).unwrap().display_label().as_str(), "Sidebar #1");
        assert_eq!(map.visible_at(1).unwrap().display_label().as_str(), "Sidebar #2");
        assert_eq!(map.visible_at(2).unwrap().display_label().as_str(), "Article");
    }

    #[test]
    fn hide_and_remove_update_indices_and_disambiguators() {
        let mut map = LandmarkMap::new();
        assert!(map.register(1, 10, LandmarkRole::Navigation, "Sidebar"));
        assert!(map.register(2, 20, LandmarkRole::Navigation, "Sidebar"));
        assert!(map.register(3, 30, LandmarkRole::Main, "Body"));

        assert!(map.set_visible(1, false));
        assert_eq!(map.len(), 2);
        assert_eq!(map.visible_at(0).unwrap().id, 2);
        assert_eq!(map.visible_at(0).unwrap().display_label().as_str(), "Sidebar");
        assert_eq!(map.jump_to_index(1).unwrap().id, 3);
        assert_eq!(map.jump_to_index(2), None);

        assert!(map.remove(2));
        assert_eq!(map.len(), 1);
        assert_eq!(map.visible_at(0).unwrap().id, 3);
        assert_eq!(map.next_after(Some(3)).unwrap().id, 3);
    }
}
