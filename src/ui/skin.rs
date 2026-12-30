//! Rendering strategies. A strategy owns composition only; data collection and
//! interaction state stay in `App` and are shared by every skin.

use ratatui::Frame;
use ratatui::layout::Rect;

use crate::app::App;

/// Selectable presentation strategy, persisted by id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkinKind {
    Classic,
    Signal,
    Compact,
    Telemetry,
    Cards,
}

impl SkinKind {
    pub const ALL: [SkinKind; 5] = [
        Self::Classic,
        Self::Signal,
        Self::Compact,
        Self::Telemetry,
        Self::Cards,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Signal => "signal",
            Self::Compact => "compact",
            Self::Telemetry => "telemetry",
            Self::Cards => "cards",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Classic => "Classic",
            Self::Signal => "Signal",
            Self::Compact => "Compact",
            Self::Telemetry => "Telemetry",
            Self::Cards => "Cards",
        }
    }

    /// Palette suggested when selecting the strategy. `t/T` remain independent.
    pub fn default_theme(self) -> &'static str {
        match self {
            Self::Classic => "horizon",
            Self::Signal => "violet-alert",
            Self::Compact => "cyan-phosphor",
            Self::Telemetry => "amber-crt",
            Self::Cards => "soft-dusk",
        }
    }

    pub fn next(self, forward: bool) -> Self {
        let n = Self::ALL.len();
        let i = Self::ALL.iter().position(|kind| *kind == self).unwrap_or(0);
        Self::ALL[if forward {
            (i + 1) % n
        } else {
            (i + n - 1) % n
        }]
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.id() == id)
    }
}

pub trait Skin {
    fn draw(&self, frame: &mut Frame, area: Rect, app: &mut App);
}

struct Classic;
struct Signal;
struct Compact;
struct Telemetry;
struct Cards;

impl Skin for Classic {
    fn draw(&self, frame: &mut Frame, area: Rect, app: &mut App) {
        crate::ui::skins::classic::draw(frame, area, app);
    }
}
impl Skin for Signal {
    fn draw(&self, frame: &mut Frame, area: Rect, app: &mut App) {
        crate::ui::skins::signal::draw(frame, area, app);
    }
}
impl Skin for Compact {
    fn draw(&self, frame: &mut Frame, area: Rect, app: &mut App) {
        crate::ui::skins::compact::draw(frame, area, app);
    }
}
impl Skin for Telemetry {
    fn draw(&self, frame: &mut Frame, area: Rect, app: &mut App) {
        crate::ui::skins::telemetry::draw(frame, area, app);
    }
}
impl Skin for Cards {
    fn draw(&self, frame: &mut Frame, area: Rect, app: &mut App) {
        crate::ui::skins::cards::draw(frame, area, app);
    }
}

pub fn strategy(kind: SkinKind) -> &'static dyn Skin {
    match kind {
        SkinKind::Classic => &Classic,
        SkinKind::Signal => &Signal,
        SkinKind::Compact => &Compact,
        SkinKind::Telemetry => &Telemetry,
        SkinKind::Cards => &Cards,
    }
}

#[cfg(test)]
mod tests {
    use super::SkinKind;
    #[test]
    fn registry_has_five_stable_round_tripping_strategies() {
        assert_eq!(SkinKind::ALL.len(), 5);
        for kind in SkinKind::ALL {
            assert_eq!(SkinKind::from_id(kind.id()), Some(kind));
            assert_eq!(kind.next(true).next(false), kind);
            assert!(!kind.default_theme().is_empty());
        }
        assert_eq!(SkinKind::from_id("not-a-skin"), None);
        assert_eq!(SkinKind::ALL[0], SkinKind::Classic);
        assert_eq!(SkinKind::Classic.next(false), SkinKind::Cards);
    }

    /// The four skins with a reference comp must suggest the palette derived
    /// from that comp; Classic defaults to the upstream library's horizon
    /// palette until it gets a comp of its own.
    #[test]
    fn design_backed_skins_default_to_their_reference_palettes() {
        assert_eq!(SkinKind::Classic.default_theme(), "horizon");
        assert_eq!(SkinKind::Signal.default_theme(), "violet-alert");
        assert_eq!(SkinKind::Compact.default_theme(), "cyan-phosphor");
        assert_eq!(SkinKind::Telemetry.default_theme(), "amber-crt");
        assert_eq!(SkinKind::Cards.default_theme(), "soft-dusk");
    }
}
