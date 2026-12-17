//! Text projections respect the terminal width of each leading glyph.
use ratatui::{
    buffer::{Buffer, Cell},
    text::Span,
};

pub fn row_text(row: &[Cell]) -> String {
    let mut x = 0;
    let mut line = String::new();
    while let Some(cell) = row.get(x) {
        line.push_str(cell.symbol());
        // Continuation cells occupy columns, but are not additional text.
        x += Span::raw(cell.symbol()).width().max(1);
    }
    assert!(Span::raw(line.as_str()).width() <= row.len(), "{line}");
    assert!(!line.chars().any(char::is_control));
    line
}
pub fn buffer_text(buffer: &Buffer) -> String {
    let mut text = String::new();
    for row in buffer.content.chunks(usize::from(buffer.area.width).max(1)) {
        text.push_str(&row_text(row));
        text.push('\n');
    }
    text
}
