use mio_embedded::{
    IRect, Input, Rgb565, SortDirection, StripBuffer, TableColumn, TableDataSource, TableSort,
    TableState, Theme, Ui,
};

struct CountingSource {
    total: usize,
    fetched_rows: Vec<usize>,
    key_base: u64,
    reversed: bool,
}

impl CountingSource {
    fn new(total: usize) -> Self {
        Self {
            total,
            fetched_rows: Vec::new(),
            key_base: 10_000,
            reversed: false,
        }
    }
}

impl TableDataSource<3> for CountingSource {
    fn row_count(&self) -> usize {
        self.total
    }

    fn row_key(&self, row: usize) -> u64 {
        let logical = if self.reversed {
            self.total - 1 - row
        } else {
            row
        };
        self.key_base + logical as u64
    }

    fn cell_text(&mut self, row: usize, _col: usize) -> &str {
        self.fetched_rows.push(row);
        if self.reversed { "rev" } else { "row" }
    }
}

const COLS: [TableColumn<'static>; 3] = [
    TableColumn {
        header: "ID",
        width: 40,
        sortable: true,
    },
    TableColumn {
        header: "Name",
        width: 70,
        sortable: true,
    },
    TableColumn {
        header: "Info",
        width: 60,
        sortable: false,
    },
];

#[test]
fn data_table_ten_thousand_rows_fetches_only_visible() {
    let screen = IRect::new(0, 0, 160, 80);
    let mut pixels = vec![Rgb565(0); 160 * 80];
    let mut strip = StripBuffer::new(screen, &mut pixels).expect("strip");
    let theme = Theme::DARK;
    let mut src = CountingSource::new(10_000);
    let mut state = TableState {
        scroll_y: 5000 * 12,
        scroll_x: 0,
        selected_key: None,
        sort: None,
    };

    let out = {
        let mut ui = Ui::new(&mut strip, screen, theme, Input::default());
        ui.data_table(&COLS, &mut src, &mut state, 120, 62, 12)
    };

    assert_eq!(out.header_rect.y0, out.rect.y0 + 1);
    assert_eq!(out.visible_range.0, 5000);
    assert!(out.visible_range.1 <= 5005);
    assert!(!src.fetched_rows.is_empty());
    assert!(
        src.fetched_rows
            .iter()
            .all(|&r| r >= out.visible_range.0 && r < out.visible_range.1)
    );
}

#[test]
fn data_table_header_click_emits_single_sort_intent_and_empty_keeps_header() {
    let screen = IRect::new(0, 0, 160, 80);
    let mut pixels = vec![Rgb565(0); 160 * 80];
    let mut strip = StripBuffer::new(screen, &mut pixels).expect("strip");
    let theme = Theme::DARK;
    let mut empty = CountingSource::new(0);
    let mut state = TableState::default();

    // Click first sortable column ("ID", x=1..41, y=1..12).
    let input = Input {
        pointer: Some((10, 6)),
        pointer_down: false,
        pointer_clicked: true,
        confirm: false,
    };
    let out = {
        let mut ui = Ui::new(&mut strip, screen, theme, input);
        ui.data_table(&COLS, &mut empty, &mut state, 120, 62, 12)
    };

    assert!(out.header_rect.height() > 0);
    assert_eq!(out.visible_range, (0, 0));
    assert!(empty.fetched_rows.is_empty());
    assert_eq!(
        out.sort_request,
        Some(TableSort {
            column: 0,
            direction: SortDirection::Ascending,
        })
    );

    // Apply sort and click again -> toggles to Descending.
    state.sort = out.sort_request;
    let out2 = {
        let mut ui = Ui::new(&mut strip, screen, theme, input);
        ui.data_table(&COLS, &mut empty, &mut state, 120, 62, 12)
    };
    assert_eq!(
        out2.sort_request,
        Some(TableSort {
            column: 0,
            direction: SortDirection::Descending,
        })
    );

    // Non-sortable column ("Info") with shared horizontal scroll_x = 50 -> emits None.
    state.scroll_x = 50;
    let input_non_sort = Input {
        pointer: Some((80, 6)),
        pointer_down: false,
        pointer_clicked: true,
        confirm: false,
    };
    let out3 = {
        let mut ui = Ui::new(&mut strip, screen, theme, input_non_sort);
        ui.data_table(&COLS, &mut empty, &mut state, 120, 62, 12)
    };
    assert_eq!(out3.sort_request, None);
}

#[test]
fn data_table_selection_persists_by_key_after_resort() {
    let screen = IRect::new(0, 0, 160, 80);
    let mut pixels = vec![Rgb565(0); 160 * 80];
    let mut strip = StripBuffer::new(screen, &mut pixels).expect("strip");
    let theme = Theme::DARK;
    let mut src = CountingSource::new(10);
    let mut state = TableState::default();

    // Click row 1 (body starts at y=13, row 1 is y=25..37).
    let click_row1 = Input {
        pointer: Some((20, 30)),
        pointer_down: false,
        pointer_clicked: true,
        confirm: false,
    };
    let out = {
        let mut ui = Ui::new(&mut strip, screen, theme, click_row1);
        ui.data_table(&COLS, &mut src, &mut state, 120, 62, 12)
    };
    assert_eq!(out.selected_key, Some(10_001));

    // Caller re-sorts the data source in reverse; selected_key stays 10_001.
    src.reversed = true;
    state.scroll_y = 8 * 12;
    let out2 = {
        let mut ui = Ui::new(&mut strip, screen, theme, Input::default());
        ui.data_table(&COLS, &mut src, &mut state, 120, 62, 12)
    };
    assert_eq!(out2.selected_key, Some(10_001));
    assert_eq!(state.selected_key, Some(10_001));
}
