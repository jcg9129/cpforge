//! One key map supplies both compact footers and the full per-screen overlay.
use super::state::Screen;

pub type Entry = (&'static str, &'static str, &'static str);
const COMMON: &[Entry] = &[
    (": / Ctrl-P", "palette", "Open command palette"),
    (
        "Ctrl-F (palette)",
        "form",
        "Open guided form for typed command",
    ),
    ("j/k / Up/Down", "move", "Move selection / scroll detail"),
    ("L", "stderr", "Show last job stderr"),
    ("? / Esc", "keys", "Close help"),
    ("q", "quit", "Quit"),
    ("Tab (palette)", "complete", "Complete selected command"),
    ("Up/Down (palette)", "select", "Choose completion"),
    ("Ctrl-Up/Down (palette)", "recall", "Recall command history"),
    (
        "Enter (palette)",
        "run",
        "Run command / review confirmation",
    ),
    (
        "Esc (palette)",
        "close",
        "Close palette / cancel confirmation",
    ),
    ("y Enter (confirm)", "execute", "Execute reviewed command"),
];
pub fn entries(screen: Screen) -> Vec<Entry> {
    let local: &[Entry] = match screen {
        Screen::Workspace => &[
            ("W", "watch", "Toggle watch for selected problem"),
            (
                "A",
                "cancel on change",
                "Watch: cancel running job on change",
            ),
            ("F / a / D", "flows", "Fetch / archive / doctor and config"),
            ("H", "history", "Open job History"),
            ("Enter / l / Right", "open", "Open problem / fold contest"),
            ("h / Left / Space", "fold", "Fold contest"),
            ("t", "test", "Run tests"),
            ("/", "filter (query)", "Words, tag:dp, -status:solved, OR"),
            ("e", "edit", "Edit solution"),
            ("r", "refresh", "Refresh workspace"),
        ],
        Screen::Problem => &[
            ("W", "watch", "Toggle watch for selected problem"),
            (
                "A",
                "cancel on change",
                "Watch: cancel running job on change",
            ),
            ("u", "stage submit", "Prepare and test stage submission"),
            ("H", "history", "Open job History"),
            ("S", "stress", "Open stress failures"),
            ("I", "timeline", "Open retained transcript timeline"),
            ("t / T", "test", "Run all / failed tests"),
            ("Enter", "test one", "Run selected test"),
            ("R", "rerun", "Rerun failed sessions"),
            ("e / s", "edit/copy", "Edit / prepare source copy"),
            ("Tab / Shift-Tab", "focus", "Switch pane focus"),
            ("[ / ]", "detail tab", "Previous / next detail tab"),
            (
                "h/l / Left/Right",
                "horizontal",
                "Scroll detail horizontally",
            ),
            ("0", "left edge", "Reset horizontal scroll"),
            ("d / w", "diff/spaces", "Diff mode / show whitespace"),
            ("PgUp / PgDn", "page", "Scroll detail by a page"),
            ("Esc", "back", "Back to workspace / previous screen"),
        ],
        Screen::Live => &[
            (
                "A",
                "cancel on change",
                "Watch: cancel running job on change",
            ),
            ("Ctrl-C / x", "cancel", "Cancel; repeat to kill"),
            ("Esc", "back", "Back to workspace"),
        ],
        Screen::History => &[
            ("c", "mark", "Mark / unmark job"),
            ("C", "compare", "Compare marked / previous job"),
            ("Enter", "open", "Open historical job"),
            ("Esc", "back", "Back to previous screen"),
        ],
        Screen::Comparison => &[
            ("Enter", "Diff", "Open test Diff in historical job"),
            ("Esc", "back", "Back to History"),
        ],
        Screen::PaletteResult => &[
            ("Up/Down / PgUp/PgDn", "scroll", "Scroll command output"),
            ("Esc", "back", "Back to previous screen"),
        ],
        Screen::Stress => &[
            ("n", "search", "New stress search"),
            ("Enter / b", "replay", "Replay / use retained programs"),
            ("p", "promote", "Confirm promotion to test"),
            ("o", "input", "Open saved / minimized input"),
            ("Tab / Shift-Tab", "focus", "Switch input pane focus"),
            ("PgUp / PgDn", "scroll", "Scroll saved input"),
            ("Ctrl-C / x", "cancel", "Cancel; repeat to kill"),
            ("Esc", "back", "Close input / back to Problem"),
            (
                "Tab / Up/Down (form)",
                "field",
                "Choose stress search field",
            ),
            ("Enter (form)", "search", "Start stress search"),
        ],
        Screen::Transcript => &[
            ("f", "direction", "Cycle all / S to I / I to S"),
            ("g / G", "first/last", "First / last event"),
            ("n / N", "gap/marker", "Next / previous gap or marker"),
            ("P", "play current", "Play back current solution"),
            ("B", "play preserved", "Play back preserved binaries"),
            ("E", "play eager", "Play back eagerly"),
            ("D", "divergence", "Jump to report divergence offset"),
            ("PgUp / PgDn", "chunk", "Scroll full selected chunk"),
            ("Esc", "back", "Back to source test"),
        ],
        Screen::Guided => &[
            ("Tab / Up / Down", "field", "Choose form field"),
            (
                "Space / Left / Right",
                "value",
                "Toggle flag / choose value",
            ),
            ("Enter", "review/run", "Review argv / run / confirm yes"),
            ("Backspace", "edit", "Edit focused value"),
            ("PgUp / PgDn", "scroll", "Scroll argv, plan or result"),
            ("Esc", "back", "Back to previous screen"),
        ],
    };
    local.iter().chain(COMMON).copied().collect()
}
