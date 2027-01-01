//! Stable binding contexts, independent of the terminal dependency.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Screen {
    #[default]
    Workspace,
    Problem,
    Live,
    History,
    Comparison,
    PaletteResult,
    Stress,
    Transcript,
    Guided,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Context {
    Screen(Screen),
    Palette,
    PaletteConfirm,
    Form,
    FormReview,
    StressForm,
    StressConfirm,
    StressControl,
    Picker,
    Contests,
    Tasks,
    Submission,
    Help,
}

impl Screen {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Workspace => "workspace",
            Self::Problem => "problem",
            Self::Live => "live",
            Self::History => "history",
            Self::Comparison => "comparison",
            Self::PaletteResult => "palette_result",
            Self::Stress => "stress",
            Self::Transcript => "transcript",
            Self::Guided => "guided",
        }
    }
}
impl Context {
    pub const fn scope_name(self) -> &'static str {
        match self {
            Self::Screen(screen) => screen.name(),
            Self::Picker => "picker",
            Self::Contests => "contests",
            Self::Tasks => "tasks",
            Self::Form | Self::FormReview => "guided",
            Self::StressForm | Self::StressConfirm | Self::StressControl => "stress",
            _ => "",
        }
    }
}
