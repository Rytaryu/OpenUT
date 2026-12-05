//! Platform-independent geometry and commands for the main window frame.

pub(super) const HEIGHT: f32 = 32.0;
pub(super) const BUTTON_WIDTH: f32 = 46.0;
const EDGE: f32 = 6.0;
const CORNER: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(super) enum WindowFrame {
    #[default]
    Custom,
    System,
}

impl WindowFrame {
    pub(super) fn height(self) -> f32 {
        match self {
            Self::Custom => HEIGHT,
            Self::System => 0.0,
        }
    }

    pub(super) fn client_size(self, content: [f32; 2]) -> [f32; 2] {
        [content[0], content[1] + self.height()]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Resize {
    North,
    NorthEast,
    East,
    SouthEast,
    South,
    SouthWest,
    West,
    NorthWest,
}

pub(super) fn resize_at(size: [f32; 2], point: [f32; 2], maximized: bool) -> Option<Resize> {
    let [width, height] = size;
    let [x, y] = point;
    if maximized || x < 0.0 || y < 0.0 || x >= width || y >= height {
        return None;
    }
    if y < CORNER {
        if x < CORNER {
            return Some(Resize::NorthWest);
        }
        if x >= width - CORNER {
            return Some(Resize::NorthEast);
        }
    }
    if y >= height - CORNER {
        if x < CORNER {
            return Some(Resize::SouthWest);
        }
        if x >= width - CORNER {
            return Some(Resize::SouthEast);
        }
    }
    if y < EDGE {
        Some(Resize::North)
    } else if y >= height - EDGE {
        Some(Resize::South)
    } else if x < EDGE {
        Some(Resize::West)
    } else if x >= width - EDGE {
        Some(Resize::East)
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Command {
    CancelClose,
    Minimize,
    Maximize(bool),
    StartDrag,
    BeginResize(Resize),
}

#[derive(Default)]
pub(super) struct Input {
    pub(super) close_requested: bool,
    pub(super) close_clicked: bool,
    pub(super) minimize_clicked: bool,
    pub(super) maximize_clicked: bool,
    pub(super) double_clicked: bool,
    pub(super) drag_started: bool,
    pub(super) maximized: bool,
    pub(super) resize: Option<Resize>,
    pub(super) primary_pressed: bool,
}

pub(super) struct Output {
    pub(super) close: bool,
    pub(super) commands: Vec<Command>,
}

pub(super) fn commands(input: Input) -> Output {
    let mut commands = Vec::new();
    if input.close_requested {
        commands.push(Command::CancelClose);
    }
    if input.primary_pressed
        && let Some(direction) = input.resize.filter(|_| !input.maximized)
    {
        commands.push(Command::BeginResize(direction));
    }
    if input.resize.is_none() {
        if input.minimize_clicked {
            commands.push(Command::Minimize);
        }
        if input.maximize_clicked || input.double_clicked {
            commands.push(Command::Maximize(!input.maximized));
        } else if input.drag_started {
            commands.push(Command::StartDrag);
        }
    }
    Output {
        close: input.close_requested || (input.close_clicked && input.resize.is_none()),
        commands,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_mode_preserves_content_size_and_has_one_default() {
        assert_eq!(WindowFrame::default(), WindowFrame::Custom);
        assert_eq!(BUTTON_WIDTH, 46.0);
        for (frame, expected) in [
            (WindowFrame::Custom, [1000.0, 632.0]),
            (WindowFrame::System, [1000.0, 600.0]),
        ] {
            assert_eq!(frame.client_size([1000.0, 600.0]), expected);
        }
    }

    #[test]
    fn all_eight_resize_regions_have_exact_edges_and_corners() {
        for (point, direction) in [
            ([0.0, 0.0], Resize::NorthWest),
            ([11.9, 11.9], Resize::NorthWest),
            ([500.0, 5.9], Resize::North),
            ([988.0, 11.9], Resize::NorthEast),
            ([999.9, 300.0], Resize::East),
            ([988.0, 620.0], Resize::SouthEast),
            ([500.0, 631.9], Resize::South),
            ([11.9, 620.0], Resize::SouthWest),
            ([5.9, 300.0], Resize::West),
        ] {
            assert_eq!(resize_at([1000.0, 632.0], point, false), Some(direction));
            assert_eq!(resize_at([1000.0, 632.0], point, true), None);
            assert_eq!(
                commands(Input {
                    resize: Some(direction),
                    primary_pressed: true,
                    ..Input::default()
                })
                .commands,
                [Command::BeginResize(direction)]
            );
        }
        for point in [
            [12.0, 6.0],
            [6.0, 12.0],
            [500.0, 32.0],
            [-1.0, 0.0],
            [1000.0, 0.0],
            [0.0, 632.0],
        ] {
            assert_eq!(resize_at([1000.0, 632.0], point, false), None);
        }
    }

    #[test]
    fn close_sources_are_coalesced_and_egui_close_is_cancelled_first() {
        for (os, button) in [(true, false), (false, true), (true, true), (false, false)] {
            let output = commands(Input {
                close_requested: os,
                close_clicked: button,
                ..Input::default()
            });
            assert_eq!(output.close, os || button);
            assert_eq!(
                output.commands,
                if os {
                    vec![Command::CancelClose]
                } else {
                    vec![]
                }
            );
        }
    }

    #[test]
    fn strip_commands_use_current_maximize_state_and_edges_override_buttons() {
        assert_eq!(
            commands(Input {
                minimize_clicked: true,
                ..Input::default()
            })
            .commands,
            [Command::Minimize]
        );
        assert_eq!(
            commands(Input {
                drag_started: true,
                ..Input::default()
            })
            .commands,
            [Command::StartDrag]
        );
        for maximized in [false, true] {
            for button in [false, true] {
                assert_eq!(
                    commands(Input {
                        maximize_clicked: button,
                        double_clicked: !button,
                        drag_started: true,
                        maximized,
                        ..Input::default()
                    })
                    .commands,
                    [Command::Maximize(!maximized)]
                );
            }
        }
        let output = commands(Input {
            resize: Some(Resize::NorthEast),
            primary_pressed: true,
            close_clicked: true,
            maximize_clicked: true,
            drag_started: true,
            ..Input::default()
        });
        assert_eq!(output.commands, [Command::BeginResize(Resize::NorthEast)]);
        assert!(!output.close);
    }
}
