//! Bounded, zero-heap multi-touch contact tracking for opt-in canvases.
//!
//! Ordinary widgets continue to consume single-pointer [`crate::Input`].
//! Self-drawn canvases (e.g. touch instruments, two-finger drawing surfaces)
//! can opt in to independent multi-touch tracking via [`ContactTable`].
//!
//! Every press generates a fresh monotonic [`ContactId`] even when the
//! underlying hardware slot ID is reused, preventing stale gestures from
//! attaching to a new finger. When the fixed slot table is full, new presses
//! return [`ContactError::Overflow`] and never evict already-captured fingers.

/// Monotonic identity assigned to a single touch lifecycle (Down -> Move* -> Up/Cancel).
///
/// Reusing the same hardware slot after release or cancel always yields a new
/// `ContactId`, so callers can safely detect stale references.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct ContactId(u32);

impl ContactId {
    /// Returns the raw non-zero identifier value.
    #[inline]
    pub const fn get(self) -> u32 {
        self.0
    }
}

/// Lifecycle phase of a multi-touch contact event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ContactPhase {
    /// Contact pressed down on a canvas.
    Down,
    /// Contact moved while active.
    Move,
    /// Contact lifted normally.
    Up,
    /// Contact aborted (e.g. focus lost, app backgrounded, owner destroyed).
    Cancel,
}

/// Tracked state of a single active contact slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct Contact {
    /// Unique monotonic contact identity for this press.
    pub id: ContactId,
    /// Hardware/driver slot identifier.
    pub slot_id: u16,
    /// Current lifecycle phase.
    pub phase: ContactPhase,
    /// Owning canvas identifier (used to cancel contacts when a canvas is destroyed).
    pub owner: u32,
    /// X coordinate in physical pixels.
    pub x: i32,
    /// Y coordinate in physical pixels.
    pub y: i32,
    /// Starting X coordinate recorded at `Down`.
    pub start_x: i32,
    /// Starting Y coordinate recorded at `Down`.
    pub start_y: i32,
}

impl Contact {
    /// Returns the size in bytes of one [`Contact`] slot entry.
    #[inline]
    pub const fn size_bytes() -> usize {
        core::mem::size_of::<Self>()
    }
}

/// Error returned when a contact operation cannot be applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum ContactError {
    /// Table is at capacity; existing captured contacts are preserved.
    Overflow,
    /// No active contact matches the given hardware slot.
    UnknownSlot,
    /// A `Down` arrived for a hardware slot that is already active.
    SlotAlreadyActive,
}

/// Fixed-capacity, zero-heap table tracking independent multi-touch contacts.
///
/// The default capacity is 8 simultaneous contacts, which fits touch instruments
/// and two-finger drawing canvases without dynamic allocation.
#[derive(Debug, Clone, Copy)]
pub struct ContactTable<const N: usize = 8> {
    slots: [Option<Contact>; N],
    next_id: u32,
    overflow_count: u32,
}

impl<const N: usize> Default for ContactTable<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> ContactTable<N> {
    /// Creates an empty contact table.
    #[inline]
    pub const fn new() -> Self {
        Self {
            slots: [None; N],
            next_id: 1,
            overflow_count: 0,
        }
    }

    /// Maximum number of simultaneous contacts.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Static RAM footprint of the contact table in bytes.
    #[inline]
    pub const fn table_size_bytes() -> usize {
        core::mem::size_of::<Self>()
    }

    /// Static RAM footprint of a single optional slot entry in bytes.
    #[inline]
    pub const fn slot_size_bytes() -> usize {
        core::mem::size_of::<Option<Contact>>()
    }

    /// Number of currently active contacts.
    pub fn active_count(&self) -> usize {
        let mut count = 0;
        for slot in &self.slots {
            if slot.is_some() {
                count += 1;
            }
        }
        count
    }

    /// Total number of `Down` events dropped due to table overflow.
    #[inline]
    pub const fn overflow_count(&self) -> u32 {
        self.overflow_count
    }

    /// Records a new contact press for an opted-in canvas `owner`.
    ///
    /// Assigns a fresh monotonic [`ContactId`] even if `slot_id` was previously used.
    /// If the table is full, returns [`ContactError::Overflow`] without evicting
    /// any existing contact.
    pub fn down(
        &mut self,
        slot_id: u16,
        owner: u32,
        x: i32,
        y: i32,
    ) -> Result<Contact, ContactError> {
        if self.find_index_by_slot(slot_id).is_some() {
            return Err(ContactError::SlotAlreadyActive);
        }
        let Some(free_idx) = self.slots.iter().position(|s| s.is_none()) else {
            self.overflow_count = self.overflow_count.saturating_add(1);
            return Err(ContactError::Overflow);
        };
        let id = self.alloc_id();
        let contact = Contact {
            id,
            slot_id,
            phase: ContactPhase::Down,
            owner,
            x,
            y,
            start_x: x,
            start_y: y,
        };
        self.slots[free_idx] = Some(contact);
        Ok(contact)
    }

    /// Updates the position of an active contact identified by `slot_id`.
    pub fn move_contact(&mut self, slot_id: u16, x: i32, y: i32) -> Result<Contact, ContactError> {
        let Some(idx) = self.find_index_by_slot(slot_id) else {
            return Err(ContactError::UnknownSlot);
        };
        let contact = self.slots[idx].as_mut().expect("checked occupied");
        contact.phase = ContactPhase::Move;
        contact.x = x;
        contact.y = y;
        Ok(*contact)
    }

    /// Releases an active contact identified by `slot_id`, freeing its slot.
    pub fn up(&mut self, slot_id: u16, x: i32, y: i32) -> Result<Contact, ContactError> {
        let Some(idx) = self.find_index_by_slot(slot_id) else {
            return Err(ContactError::UnknownSlot);
        };
        let mut contact = self.slots[idx].take().expect("checked occupied");
        contact.phase = ContactPhase::Up;
        contact.x = x;
        contact.y = y;
        Ok(contact)
    }

    /// Cancels a single active contact identified by `slot_id`, freeing its slot.
    pub fn cancel(&mut self, slot_id: u16) -> Option<Contact> {
        let idx = self.find_index_by_slot(slot_id)?;
        let mut contact = self.slots[idx].take()?;
        contact.phase = ContactPhase::Cancel;
        Some(contact)
    }

    /// Cancels all active contacts belonging to `owner` (e.g. when a canvas is destroyed).
    ///
    /// Returns the number of contacts cancelled.
    pub fn cancel_owner(&mut self, owner: u32) -> usize {
        let mut cancelled = 0;
        for slot in &mut self.slots {
            if slot.is_some_and(|c| c.owner == owner) {
                *slot = None;
                cancelled += 1;
            }
        }
        cancelled
    }

    /// Cancels all active contacts (e.g. when the finger leaves the app or focus is lost).
    ///
    /// Returns the number of contacts cancelled.
    pub fn cancel_all(&mut self) -> usize {
        let mut cancelled = 0;
        for slot in &mut self.slots {
            if slot.take().is_some() {
                cancelled += 1;
            }
        }
        cancelled
    }

    /// Looks up an active contact by its unique [`ContactId`].
    pub fn get_by_id(&self, id: ContactId) -> Option<Contact> {
        self.slots
            .iter()
            .filter_map(|s| *s)
            .find(|c| c.id == id)
    }

    /// Looks up an active contact by its hardware `slot_id`.
    pub fn get_by_slot(&self, slot_id: u16) -> Option<Contact> {
        let idx = self.find_index_by_slot(slot_id)?;
        self.slots[idx]
    }

    /// Iterates over all currently active contacts.
    pub fn iter(&self) -> impl Iterator<Item = Contact> + '_ {
        self.slots.iter().filter_map(|s| *s)
    }

    fn find_index_by_slot(&self, slot_id: u16) -> Option<usize> {
        self.slots
            .iter()
            .position(|s| s.is_some_and(|c| c.slot_id == slot_id))
    }

    fn alloc_id(&mut self) -> ContactId {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        if self.next_id == 0 {
            self.next_id = 1;
        }
        ContactId(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slot_reuse_gets_fresh_identity() {
        let mut table = ContactTable::<4>::new();
        let c1 = table.down(0, 10, 12, 24).unwrap();
        let moved = table.move_contact(0, 20, 30).unwrap();
        assert_eq!(moved.id, c1.id);
        assert_eq!(moved.phase, ContactPhase::Move);
        assert_eq!(moved.start_x, 12);
        assert_eq!(moved.start_y, 24);

        let up = table.up(0, 22, 31).unwrap();
        assert_eq!(up.id, c1.id);
        assert_eq!(up.phase, ContactPhase::Up);
        assert_eq!(table.active_count(), 0);
        assert_eq!(table.get_by_id(c1.id), None);

        let c2 = table.down(0, 10, 50, 60).unwrap();
        assert_ne!(c1.id, c2.id);
        assert_eq!(c2.slot_id, 0);
        assert_eq!(table.get_by_id(c1.id), None);
        assert_eq!(table.get_by_id(c2.id), Some(c2));
    }

    #[test]
    fn crossing_moves_remain_independent() {
        let mut table = ContactTable::<4>::new();
        let a = table.down(1, 7, 10, 100).unwrap();
        let b = table.down(2, 7, 200, 100).unwrap();

        let a1 = table.move_contact(1, 210, 105).unwrap();
        let b1 = table.move_contact(2, 5, 95).unwrap();

        assert_eq!(a1.id, a.id);
        assert_eq!(b1.id, b.id);
        assert_eq!((a1.x, a1.y), (210, 105));
        assert_eq!((b1.x, b1.y), (5, 95));
        assert_eq!(table.active_count(), 2);
    }

    #[test]
    fn overflow_does_not_evict_captured_contacts() {
        let mut table = ContactTable::<2>::new();
        let c1 = table.down(0, 1, 10, 10).unwrap();
        let c2 = table.down(1, 1, 20, 20).unwrap();

        assert_eq!(table.down(2, 1, 30, 30), Err(ContactError::Overflow));
        assert_eq!(table.overflow_count(), 1);
        assert_eq!(table.active_count(), 2);
        assert_eq!(table.get_by_id(c1.id), Some(c1));
        assert_eq!(table.get_by_id(c2.id), Some(c2));
    }

    #[test]
    fn cancel_owner_and_cancel_all_leave_no_dangling_contacts() {
        let mut table = ContactTable::<4>::new();
        let c_a1 = table.down(0, 100, 1, 1).unwrap();
        let c_b1 = table.down(1, 200, 2, 2).unwrap();
        let c_a2 = table.down(2, 100, 3, 3).unwrap();

        assert_eq!(table.cancel_owner(100), 2);
        assert_eq!(table.get_by_id(c_a1.id), None);
        assert_eq!(table.get_by_id(c_a2.id), None);
        assert_eq!(table.get_by_id(c_b1.id), Some(c_b1));
        assert_eq!(table.active_count(), 1);

        assert_eq!(table.cancel_all(), 1);
        assert_eq!(table.active_count(), 0);
        assert_eq!(table.get_by_id(c_b1.id), None);
    }

    #[test]
    fn per_contact_ram_is_bounded() {
        let contact_bytes = Contact::size_bytes();
        let slot_bytes = ContactTable::<8>::slot_size_bytes();
        let table_bytes = ContactTable::<8>::table_size_bytes();
        assert!(contact_bytes <= 32, "contact too large: {contact_bytes} B");
        assert!(slot_bytes <= 36, "slot too large: {slot_bytes} B");
        assert!(table_bytes <= 300, "8-slot table too large: {table_bytes} B");
    }
}
