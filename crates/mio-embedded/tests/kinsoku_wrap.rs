use mio_embedded::{Canvas, Color, IRect, TextFont, WrappedLineIter};

struct FixedAdvanceFont(i32);

impl TextFont for FixedAdvanceFont {
    fn line_height(&self) -> i32 {
        10
    }
    fn ascent(&self) -> i32 {
        8
    }
    fn char_advance(&self, _ch: char) -> i32 {
        self.0
    }
    fn draw_line_dyn(
        &self,
        _canvas: &mut dyn Canvas,
        x: i32,
        y: i32,
        text: &str,
        _fg: Color,
        _bg: Option<Color>,
    ) -> IRect {
        let (w, h) = self.measure_line(text);
        IRect::new(x, y, w, h)
    }
}

#[test]
fn kinsoku_avoids_leading_closing_punctuation() {
    let font = FixedAdvanceFont(10);
    let text = "控制面板。你好";
    let default_lines: Vec<&str> = WrappedLineIter::new(&font, text, 40).collect();
    assert_eq!(default_lines, vec!["控制面板", "。你好"]);

    let kinsoku_lines: Vec<&str> = WrappedLineIter::new(&font, text, 40)
        .with_kinsoku(true)
        .collect();
    assert_eq!(kinsoku_lines, vec!["控制面", "板。你好"]);
    assert!(!kinsoku_lines[1].starts_with('。'));
}

#[test]
fn kinsoku_avoids_trailing_opening_punctuation() {
    let font = FixedAdvanceFont(10);
    let text = "控制面（你好）";
    let default_lines: Vec<&str> = WrappedLineIter::new(&font, text, 40).collect();
    assert_eq!(default_lines, vec!["控制面（", "你好）"]);

    let kinsoku_lines: Vec<&str> = WrappedLineIter::new(&font, text, 40)
        .with_kinsoku(true)
        .collect();
    assert_eq!(kinsoku_lines, vec!["控制面", "（你好）"]);
    assert!(!kinsoku_lines[0].ends_with('（'));
}

#[test]
fn kinsoku_consecutive_punctuation_and_forward_progress() {
    let font = FixedAdvanceFont(10);
    let text = "。。。。。。";
    let lines: Vec<&str> = WrappedLineIter::new(&font, text, 20)
        .with_kinsoku(true)
        .collect();
    assert_eq!(lines.concat(), text);
    assert!(lines.len() >= 3);

    let mixed = "控（（好））制";
    let mixed_lines: Vec<&str> = WrappedLineIter::new(&font, mixed, 40)
        .with_kinsoku(true)
        .collect();
    assert_eq!(mixed_lines.concat(), mixed);
    assert_eq!(mixed_lines[0], "控");
}

#[test]
fn kinsoku_single_char_width_always_advances() {
    let font = FixedAdvanceFont(10);
    let text = "你好。控制！";
    let lines: Vec<&str> = WrappedLineIter::new(&font, text, 10)
        .with_kinsoku(true)
        .collect();
    assert_eq!(lines, vec!["你", "好", "。", "控", "制", "！"]);
}

#[test]
fn kinsoku_mixed_ascii_digits_and_newlines() {
    let font = FixedAdvanceFont(10);
    let text = "ab12。cd\n控制面（好）";
    let lines: Vec<&str> = WrappedLineIter::new(&font, text, 40)
        .with_kinsoku(true)
        .collect();
    assert!(lines.iter().any(|l| l.contains("cd")));
    assert!(!lines.iter().any(|l| l.ends_with('（')));
    assert_eq!(lines.join(""), "ab12。cd控制面（好）");
}
