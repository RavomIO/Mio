//! Form field metadata, validation focus targeting, and per-container error measurement.
//!
//! Keeps a stable association between a logical [`FormFieldId`], its interactive
//! control (`control_id`), label, description, required state, and non-color
//! error text so keyboard focus, touch hit-testing, and accessibility snapshots
//! all resolve to the same field.

/// Stable logical identifier for a form field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub struct FormFieldId(pub u16);

/// Error returned when registering a field into [`FormState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum FormError {
    /// No free slots remain in the fixed-capacity form state.
    CapacityExceeded,
    /// A field with the same [`FormFieldId`] already exists.
    DuplicateFieldId,
    /// A field is already bound to the same `control_id`.
    DuplicateControlId,
}

/// Metadata and measurement state for a single form field container.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormFieldMeta<'a> {
    pub id: FormFieldId,
    pub control_id: u16,
    pub label: &'a str,
    pub description: Option<&'a str>,
    pub error: Option<&'a str>,
    pub required: bool,
    pub hidden: bool,
    pub measured_error_height: i32,
    pub dirty_measure: bool,
}

impl<'a> FormFieldMeta<'a> {
    /// Creates a new visible, non-required field with no error.
    pub const fn new(id: FormFieldId, control_id: u16, label: &'a str) -> Self {
        Self {
            id,
            control_id,
            label,
            description: None,
            error: None,
            required: false,
            hidden: false,
            measured_error_height: 0,
            dirty_measure: false,
        }
    }

    /// Sets the helper description text.
    pub const fn with_description(mut self, description: &'a str) -> Self {
        self.description = Some(description);
        self
    }

    /// Marks whether the field is required.
    pub const fn with_required(mut self, required: bool) -> Self {
        self.required = required;
        self
    }

    /// Marks whether the field is hidden.
    pub const fn with_hidden(mut self, hidden: bool) -> Self {
        self.hidden = hidden;
        self
    }

    /// Sets the initial error message and marks the error container for measurement.
    pub const fn with_error(mut self, error: &'a str) -> Self {
        self.error = Some(error);
        self.dirty_measure = true;
        self
    }

    /// Returns `true` when this field currently has an error message.
    #[inline]
    pub const fn is_invalid(&self) -> bool {
        self.error.is_some()
    }
}

/// Accessibility / semantic snapshot for a form field (compatible with #78).
///
/// Errors are always exposed through `invalid`, `error_prefix`, and `error_text`
/// rather than relying on color alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldSemanticSnapshot<'a> {
    pub field_id: FormFieldId,
    pub control_id: u16,
    pub label: &'a str,
    pub description: Option<&'a str>,
    pub required: bool,
    pub hidden: bool,
    pub invalid: bool,
    pub error_prefix: &'static str,
    pub error_text: Option<&'a str>,
}

/// Fixed-capacity, zero-heap form state managing field-to-control associations,
/// validation focus jumps, and incremental error text measurement.
pub struct FormState<'a, const N: usize> {
    fields: [Option<FormFieldMeta<'a>>; N],
    focused_control: Option<u16>,
    container_width: i32,
}

impl<'a, const N: usize> FormState<'a, N> {
    /// Creates an empty form with the given default container width in pixels.
    pub const fn new(container_width: i32) -> Self {
        Self {
            fields: [None; N],
            focused_control: None,
            container_width: if container_width < 0 { 0 } else { container_width },
        }
    }

    /// Returns the currently focused control ID, if any.
    #[inline]
    pub const fn focused_control(&self) -> Option<u16> {
        self.focused_control
    }

    /// Returns the default container width in pixels.
    #[inline]
    pub const fn container_width(&self) -> i32 {
        self.container_width
    }

    /// Registers a field metadata record.
    pub fn add_field(&mut self, meta: FormFieldMeta<'a>) -> Result<usize, FormError> {
        let mut free_slot = None;
        for (idx, slot) in self.fields.iter().enumerate() {
            match slot {
                Some(existing) => {
                    if existing.id == meta.id {
                        return Err(FormError::DuplicateFieldId);
                    }
                    if existing.control_id == meta.control_id {
                        return Err(FormError::DuplicateControlId);
                    }
                }
                None => {
                    if free_slot.is_none() {
                        free_slot = Some(idx);
                    }
                }
            }
        }
        let idx = free_slot.ok_or(FormError::CapacityExceeded)?;
        self.fields[idx] = Some(meta);
        Ok(idx)
    }

    /// Looks up a field by its stable [`FormFieldId`].
    pub fn field(&self, id: FormFieldId) -> Option<&FormFieldMeta<'a>> {
        self.fields
            .iter()
            .filter_map(|s| s.as_ref())
            .find(|f| f.id == id)
    }

    /// Looks up a mutable field by its stable [`FormFieldId`].
    pub fn field_mut(&mut self, id: FormFieldId) -> Option<&mut FormFieldMeta<'a>> {
        self.fields
            .iter_mut()
            .filter_map(|s| s.as_mut())
            .find(|f| f.id == id)
    }

    /// Looks up a field by its bound interactive `control_id` (used by keyboard/touch).
    pub fn field_by_control(&self, control_id: u16) -> Option<&FormFieldMeta<'a>> {
        self.fields
            .iter()
            .filter_map(|s| s.as_ref())
            .find(|f| f.control_id == control_id)
    }

    /// Updates a field's error message.
    ///
    /// Marks only the affected field container `dirty_measure = true` when the
    /// error text actually changes. Returns `true` if the field was found.
    pub fn set_error(&mut self, id: FormFieldId, error: Option<&'a str>) -> bool {
        let Some(field) = self.field_mut(id) else {
            return false;
        };
        if field.error != error {
            field.error = error;
            field.dirty_measure = true;
            if error.is_none() {
                field.measured_error_height = 0;
            }
        }
        true
    }

    /// Updates a field's hidden state. Returns `true` if the field was found.
    pub fn set_hidden(&mut self, id: FormFieldId, hidden: bool) -> bool {
        let Some(field) = self.field_mut(id) else {
            return false;
        };
        field.hidden = hidden;
        let control_id = field.control_id;
        if hidden && self.focused_control == Some(control_id) {
            self.focused_control = None;
        }
        true
    }

    /// Updates a field's required state. Returns `true` if the field was found.
    pub fn set_required(&mut self, id: FormFieldId, required: bool) -> bool {
        let Some(field) = self.field_mut(id) else {
            return false;
        };
        field.required = required;
        true
    }

    /// Moves focus to the control if it belongs to a visible field.
    pub fn set_focus(&mut self, control_id: u16) -> bool {
        if let Some(field) = self.field_by_control(control_id)
            && !field.hidden
        {
            self.focused_control = Some(control_id);
            return true;
        }
        false
    }

    /// Returns the field corresponding to the currently focused control.
    pub fn focused_field(&self) -> Option<&FormFieldMeta<'a>> {
        let control_id = self.focused_control?;
        self.field_by_control(control_id)
    }

    /// Returns the first visible field that currently has an error.
    pub fn first_invalid_visible(&self) -> Option<&FormFieldMeta<'a>> {
        self.fields
            .iter()
            .filter_map(|s| s.as_ref())
            .find(|f| !f.hidden && f.error.is_some())
    }

    /// Validates the form and moves focus to the first visible invalid field.
    ///
    /// Hidden fields are skipped. Returns the focused invalid field's ID, or
    /// `None` if all visible fields are valid.
    pub fn validate_and_focus_first_invalid(&mut self) -> Option<FormFieldId> {
        let first = self.first_invalid_visible().map(|f| (f.id, f.control_id));
        if let Some((field_id, control_id)) = first {
            self.focused_control = Some(control_id);
            Some(field_id)
        } else {
            None
        }
    }

    /// Returns the number of visible fields currently in an error state.
    pub fn error_count(&self) -> usize {
        self.fields
            .iter()
            .filter_map(|s| s.as_ref())
            .filter(|f| !f.hidden && f.error.is_some())
            .count()
    }

    /// Returns `true` when no visible field has an error.
    pub fn is_valid(&self) -> bool {
        self.error_count() == 0
    }

    /// Re-measures wrapped error text height only for fields marked `dirty_measure`.
    ///
    /// Returns the number of containers that were actually re-measured.
    pub fn measure_dirty_errors(
        &mut self,
        max_width: i32,
        line_height: i32,
        char_width: i32,
    ) -> usize {
        let width = if max_width > 0 {
            max_width
        } else {
            self.container_width
        };
        let char_w = if char_width > 0 { char_width } else { 1 };
        let line_h = if line_height > 0 { line_height } else { 1 };
        let chars_per_line = (width / char_w).max(1) as usize;

        let mut remeasured = 0usize;
        for field in self.fields.iter_mut().filter_map(|s| s.as_mut()) {
            if !field.dirty_measure {
                continue;
            }
            field.measured_error_height = match field.error {
                Some(text) if !field.hidden => {
                    let lines = wrapped_line_count(text, chars_per_line);
                    (lines as i32).saturating_mul(line_h)
                }
                _ => 0,
            };
            field.dirty_measure = false;
            remeasured += 1;
        }
        remeasured
    }

    /// Produces a semantic/accessibility snapshot for a field by ID.
    pub fn semantic_snapshot(&self, id: FormFieldId) -> Option<FieldSemanticSnapshot<'a>> {
        let f = self.field(id)?;
        Some(FieldSemanticSnapshot {
            field_id: f.id,
            control_id: f.control_id,
            label: f.label,
            description: f.description,
            required: f.required,
            hidden: f.hidden,
            invalid: f.error.is_some(),
            error_prefix: if f.error.is_some() { "ERROR: " } else { "" },
            error_text: f.error,
        })
    }
}

fn wrapped_line_count(text: &str, chars_per_line: usize) -> usize {
    if text.is_empty() {
        return 0;
    }
    let mut lines = 0usize;
    for raw_line in text.split('\n') {
        let count = raw_line.chars().count();
        if count == 0 {
            lines += 1;
        } else {
            lines += count.div_ceil(chars_per_line);
        }
    }
    lines.max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_ids_and_capacity_are_rejected() {
        let mut form: FormState<'_, 2> = FormState::new(120);
        assert_eq!(form.add_field(FormFieldMeta::new(FormFieldId(1), 10, "Email")), Ok(0));
        assert_eq!(
            form.add_field(FormFieldMeta::new(FormFieldId(1), 11, "Dup")),
            Err(FormError::DuplicateFieldId)
        );
        assert_eq!(
            form.add_field(FormFieldMeta::new(FormFieldId(2), 10, "DupCtl")),
            Err(FormError::DuplicateControlId)
        );
        assert_eq!(form.add_field(FormFieldMeta::new(FormFieldId(2), 20, "Name")), Ok(1));
        assert_eq!(
            form.add_field(FormFieldMeta::new(FormFieldId(3), 30, "Extra")),
            Err(FormError::CapacityExceeded)
        );
    }

    #[test]
    fn multi_error_repair_and_hidden_field_focus_jump() {
        let mut form: FormState<'_, 4> = FormState::new(100);
        let hidden = FormFieldMeta::new(FormFieldId(1), 101, "Internal")
            .with_hidden(true)
            .with_error("hidden error");
        let email = FormFieldMeta::new(FormFieldId(2), 102, "Email")
            .with_description("For receipts")
            .with_required(true)
            .with_error("Invalid email");
        let name = FormFieldMeta::new(FormFieldId(3), 103, "Name")
            .with_required(true)
            .with_error("Required");

        form.add_field(hidden).unwrap();
        form.add_field(email).unwrap();
        form.add_field(name).unwrap();

        assert_eq!(form.error_count(), 2);
        assert!(!form.is_valid());
        assert_eq!(form.validate_and_focus_first_invalid(), Some(FormFieldId(2)));
        assert_eq!(form.focused_control(), Some(102));
        assert!(!form.set_focus(101)); // cannot focus hidden field

        // Repair first visible error; focus jumps to next invalid visible field.
        assert!(form.set_error(FormFieldId(2), None));
        assert_eq!(form.error_count(), 1);
        assert_eq!(form.validate_and_focus_first_invalid(), Some(FormFieldId(3)));
        assert_eq!(form.focused_control(), Some(103));

        // Repair last visible error; form becomes valid even though hidden field has error.
        assert!(form.set_error(FormFieldId(3), None));
        assert!(form.is_valid());
        assert_eq!(form.validate_and_focus_first_invalid(), None);
    }

    #[test]
    fn only_dirty_error_container_is_remeasured() {
        let mut form: FormState<'_, 3> = FormState::new(60);
        form.add_field(FormFieldMeta::new(FormFieldId(1), 10, "A")).unwrap();
        form.add_field(FormFieldMeta::new(FormFieldId(2), 20, "B")).unwrap();

        assert_eq!(form.measure_dirty_errors(60, 10, 6), 0);

        form.set_error(FormFieldId(1), Some("123456789012345678901")); // 21 chars at 10 chars/line => 3 lines
        assert_eq!(form.measure_dirty_errors(60, 10, 6), 1);
        assert_eq!(form.field(FormFieldId(1)).unwrap().measured_error_height, 30);
        assert_eq!(form.field(FormFieldId(2)).unwrap().measured_error_height, 0);

        // Second pass does no redundant measurement.
        assert_eq!(form.measure_dirty_errors(60, 10, 6), 0);
    }

    #[test]
    fn keyboard_touch_and_semantic_snapshot_point_to_same_field() {
        let mut form: FormState<'_, 2> = FormState::new(120);
        form.add_field(
            FormFieldMeta::new(FormFieldId(7), 77, "Password")
                .with_description("At least 8 chars")
                .with_required(true)
                .with_error("Too short"),
        )
        .unwrap();

        assert!(form.set_focus(77));
        let focused = form.focused_field().unwrap();
        let by_control = form.field_by_control(77).unwrap();
        let snap = form.semantic_snapshot(FormFieldId(7)).unwrap();

        assert_eq!(focused.id, by_control.id);
        assert_eq!(focused.id, snap.field_id);
        assert_eq!(snap.control_id, 77);
        assert!(snap.required);
        assert!(snap.invalid);
        assert_eq!(snap.error_prefix, "ERROR: ");
        assert_eq!(snap.error_text, Some("Too short"));
    }
}
