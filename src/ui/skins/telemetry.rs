//! Skin placeholder; implementation replaces this module.
use crate::app::App;
use ratatui::Frame;
use ratatui::layout::Rect;
pub(in crate::ui) fn draw(f: &mut Frame, area: Rect, app: &mut App) {
    crate::ui::skins::compact::draw(f, area, app);
}
