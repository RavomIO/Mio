//! `#![no_std]`, zero-heap lazy page instantiation host.
//!
//! Stores multiple page definitions in read-only memory (`&'static` / `&'a` slices) and reuses a
//! single fixed-capacity active node pool `[T; CAP]`, so inactive views do not occupy node RAM.
//!
//! This module is intentionally decoupled from navigation state (stack/history). It only manages
//! the active page lifecycle and guarantees that when a switch fails pre-validation (capacity
//! exceeded or rejected by `preflight`), the previously active page stays intact and operable.

/// Error returned when switching to a lazy page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum PageError {
    /// The target page requires more nodes than the active pool capacity.
    CapacityExceeded { needed: usize, capacity: usize },
    /// The target page failed its preflight creation check before tearing down the active page.
    PreflightFailed { page_id: u16 },
    /// No page definition with the given id was registered.
    PageNotFound { page_id: u16 },
}

/// Lifecycle transition events emitted in order during page switches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum LifecycleEvent {
    /// Previously active page is being deactivated before release.
    Deactivate { page_id: u16 },
    /// Previously active page's nodes are released back to the pool.
    Release { page_id: u16, node_count: usize },
    /// New page's nodes are instantiated into the reused pool.
    Instantiate { page_id: u16, node_count: usize },
    /// New page is now active and ready to handle input/rendering.
    Activate { page_id: u16 },
    /// Switch failed before releasing the active page; the previous page remains operable.
    Rollback {
        failed_page_id: u16,
        kept_page_id: Option<u16>,
    },
}

/// Read-only definition of a declarative page stored in flash/rodata.
#[derive(Debug, Clone, Copy)]
pub struct PageDef<'a, T> {
    pub id: u16,
    pub nodes: &'a [T],
}

impl<'a, T> PageDef<'a, T> {
    /// Creates a new read-only page definition.
    pub const fn new(id: u16, nodes: &'a [T]) -> Self {
        Self { id, nodes }
    }

    /// Number of nodes required to instantiate this page.
    #[inline]
    pub const fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

/// Runtime accounting for a [`LazyPageHost`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PageStats {
    pub active_page_id: Option<u16>,
    pub active_nodes: usize,
    pub pool_capacity: usize,
    pub peak_nodes: usize,
    pub first_enter_nodes: usize,
    pub total_switches: usize,
    pub failed_switches: usize,
}

/// Fixed-capacity host that instantiates one page at a time into a single reused node pool.
///
/// Peak node RAM is strictly bounded by `CAP * core::mem::size_of::<T>()`, even when the sum of
/// all registered [`PageDef`] node counts exceeds `CAP`.
pub struct LazyPageHost<T, const CAP: usize> {
    pool: [Option<T>; CAP],
    active_page_id: Option<u16>,
    active_nodes: usize,
    peak_nodes: usize,
    first_enter_nodes: usize,
    total_switches: usize,
    failed_switches: usize,
}

impl<T: Copy, const CAP: usize> Default for LazyPageHost<T, CAP> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy, const CAP: usize> LazyPageHost<T, CAP> {
    /// Creates an empty host with no active page.
    pub const fn new() -> Self {
        Self {
            pool: [None; CAP],
            active_page_id: None,
            active_nodes: 0,
            peak_nodes: 0,
            first_enter_nodes: 0,
            total_switches: 0,
            failed_switches: 0,
        }
    }

    /// Returns the currently active page id, if any.
    #[inline]
    pub const fn active_page_id(&self) -> Option<u16> {
        self.active_page_id
    }

    /// Returns the slice of active node slots currently occupied in the pool.
    #[inline]
    pub fn active_nodes(&self) -> &[Option<T>] {
        &self.pool[..self.active_nodes]
    }

    /// Returns the pool capacity in nodes.
    #[inline]
    pub const fn pool_capacity(&self) -> usize {
        CAP
    }

    /// Returns current accounting statistics.
    #[inline]
    pub const fn stats(&self) -> PageStats {
        PageStats {
            active_page_id: self.active_page_id,
            active_nodes: self.active_nodes,
            pool_capacity: CAP,
            peak_nodes: self.peak_nodes,
            first_enter_nodes: self.first_enter_nodes,
            total_switches: self.total_switches,
            failed_switches: self.failed_switches,
        }
    }

    /// Switches to `def` using a two-phase protocol:
    ///
    /// 1. **Pre-validation**: verify `def.nodes.len() <= CAP` and run `preflight(def.id)`.
    ///    If either fails, the active page is NOT deactivated or released, so it remains
    ///    operable. A [`LifecycleEvent::Rollback`] is emitted and an error is returned.
    /// 2. **Transition**: emit `Deactivate` -> `Release` (if a page was active), clear the
    ///    reused pool slots, instantiate `def.nodes`, emit `Instantiate` -> `Activate`.
    pub fn switch_to<F, L>(
        &mut self,
        def: &PageDef<'_, T>,
        mut preflight: F,
        mut on_event: L,
    ) -> Result<(), PageError>
    where
        F: FnMut(u16) -> bool,
        L: FnMut(LifecycleEvent),
    {
        let needed = def.nodes.len();
        if needed > CAP {
            self.failed_switches = self.failed_switches.saturating_add(1);
            on_event(LifecycleEvent::Rollback {
                failed_page_id: def.id,
                kept_page_id: self.active_page_id,
            });
            return Err(PageError::CapacityExceeded {
                needed,
                capacity: CAP,
            });
        }
        if !preflight(def.id) {
            self.failed_switches = self.failed_switches.saturating_add(1);
            on_event(LifecycleEvent::Rollback {
                failed_page_id: def.id,
                kept_page_id: self.active_page_id,
            });
            return Err(PageError::PreflightFailed { page_id: def.id });
        }

        // Tear down the previous page only after pre-validation has succeeded.
        if let Some(prev_id) = self.active_page_id.take() {
            on_event(LifecycleEvent::Deactivate { page_id: prev_id });
            let prev_count = self.active_nodes;
            for slot in &mut self.pool[..prev_count] {
                *slot = None;
            }
            self.active_nodes = 0;
            on_event(LifecycleEvent::Release {
                page_id: prev_id,
                node_count: prev_count,
            });
        }

        // Instantiate the target page into the reused pool.
        for (slot, node) in self.pool.iter_mut().zip(def.nodes.iter()) {
            *slot = Some(*node);
        }
        self.active_nodes = needed;
        self.active_page_id = Some(def.id);
        if needed > self.peak_nodes {
            self.peak_nodes = needed;
        }
        if self.total_switches == 0 {
            self.first_enter_nodes = needed;
        }
        self.total_switches = self.total_switches.saturating_add(1);

        on_event(LifecycleEvent::Instantiate {
            page_id: def.id,
            node_count: needed,
        });
        on_event(LifecycleEvent::Activate { page_id: def.id });
        Ok(())
    }

    /// Looks up a page by `id` in a read-only slice of definitions and switches to it.
    pub fn switch_by_id<F, L>(
        &mut self,
        pages: &[PageDef<'_, T>],
        page_id: u16,
        preflight: F,
        mut on_event: L,
    ) -> Result<(), PageError>
    where
        F: FnMut(u16) -> bool,
        L: FnMut(LifecycleEvent),
    {
        let Some(def) = pages.iter().find(|p| p.id == page_id) else {
            self.failed_switches = self.failed_switches.saturating_add(1);
            on_event(LifecycleEvent::Rollback {
                failed_page_id: page_id,
                kept_page_id: self.active_page_id,
            });
            return Err(PageError::PageNotFound { page_id });
        };
        self.switch_to(def, preflight, on_event)
    }

    /// Releases the currently active page, freeing all pool slots.
    pub fn release_active<L>(&mut self, mut on_event: L)
    where
        L: FnMut(LifecycleEvent),
    {
        if let Some(prev_id) = self.active_page_id.take() {
            on_event(LifecycleEvent::Deactivate { page_id: prev_id });
            let prev_count = self.active_nodes;
            for slot in &mut self.pool[..prev_count] {
                *slot = None;
            }
            self.active_nodes = 0;
            on_event(LifecycleEvent::Release {
                page_id: prev_id,
                node_count: prev_count,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAGE_A: [u16; 3] = [10, 11, 12];
    const PAGE_B: [u16; 4] = [20, 21, 22, 23];
    const PAGE_C: [u16; 2] = [30, 31];
    const PAGE_TOO_BIG: [u16; 5] = [90, 91, 92, 93, 94];

    const PAGES: [PageDef<'static, u16>; 3] = [
        PageDef::new(1, &PAGE_A),
        PageDef::new(2, &PAGE_B),
        PageDef::new(3, &PAGE_C),
    ];

    #[test]
    fn visits_all_pages_when_total_exceeds_capacity() {
        // Total nodes = 3 + 4 + 2 = 9 > pool capacity 4.
        let mut host: LazyPageHost<u16, 4> = LazyPageHost::new();
        for def in &PAGES {
            assert!(host.switch_to(def, |_| true, |_| {}).is_ok());
            assert_eq!(host.active_page_id(), Some(def.id));
            assert_eq!(host.active_nodes().len(), def.nodes.len());
        }
        let stats = host.stats();
        assert_eq!(stats.peak_nodes, 4);
        assert_eq!(stats.pool_capacity, 4);
        assert_eq!(stats.first_enter_nodes, 3);
        assert_eq!(stats.total_switches, 3);
        assert_eq!(stats.failed_switches, 0);
    }

    #[test]
    fn lifecycle_order_on_switch_and_release() {
        let mut host: LazyPageHost<u16, 4> = LazyPageHost::new();
        let mut events = [LifecycleEvent::Activate { page_id: 0 }; 8];
        let mut n = 0;

        host.switch_by_id(&PAGES, 1, |_| true, |e| {
            events[n] = e;
            n += 1;
        })
        .unwrap();
        assert_eq!(
            &events[..n],
            &[
                LifecycleEvent::Instantiate {
                    page_id: 1,
                    node_count: 3
                },
                LifecycleEvent::Activate { page_id: 1 },
            ]
        );

        n = 0;
        host.switch_by_id(&PAGES, 2, |_| true, |e| {
            events[n] = e;
            n += 1;
        })
        .unwrap();
        assert_eq!(
            &events[..n],
            &[
                LifecycleEvent::Deactivate { page_id: 1 },
                LifecycleEvent::Release {
                    page_id: 1,
                    node_count: 3
                },
                LifecycleEvent::Instantiate {
                    page_id: 2,
                    node_count: 4
                },
                LifecycleEvent::Activate { page_id: 2 },
            ]
        );

        n = 0;
        host.release_active(|e| {
            events[n] = e;
            n += 1;
        });
        assert_eq!(
            &events[..n],
            &[
                LifecycleEvent::Deactivate { page_id: 2 },
                LifecycleEvent::Release {
                    page_id: 2,
                    node_count: 4
                },
            ]
        );
        assert_eq!(host.active_page_id(), None);
        assert!(host.active_nodes().is_empty());
    }

    #[test]
    fn failed_switch_keeps_active_page_operable() {
        let mut host: LazyPageHost<u16, 4> = LazyPageHost::new();
        host.switch_by_id(&PAGES, 1, |_| true, |_| {}).unwrap();

        let mut last = None;
        let big = PageDef::new(99, &PAGE_TOO_BIG);
        let err = host
            .switch_to(&big, |_| true, |e| last = Some(e))
            .unwrap_err();
        assert_eq!(
            err,
            PageError::CapacityExceeded {
                needed: 5,
                capacity: 4
            }
        );
        assert_eq!(
            last,
            Some(LifecycleEvent::Rollback {
                failed_page_id: 99,
                kept_page_id: Some(1)
            })
        );
        assert_eq!(host.active_page_id(), Some(1));
        assert_eq!(host.active_nodes(), &[Some(10), Some(11), Some(12)]);

        // Preflight rejection also keeps page 1 intact.
        let err = host
            .switch_by_id(&PAGES, 2, |_| false, |e| last = Some(e))
            .unwrap_err();
        assert_eq!(err, PageError::PreflightFailed { page_id: 2 });
        assert_eq!(host.active_page_id(), Some(1));
        assert_eq!(host.stats().failed_switches, 2);
    }
}
