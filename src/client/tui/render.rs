use super::{App, Facet, Focus, Page, ScanDialog, SettingsRow, settings_rows};
use crate::client::clock;
use crate::protocol::{Order, Repeat, Status};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{
        Block, Borders, Cell, Clear, List, ListState, Padding, Paragraph, Row, Table, TableState,
        Wrap,
    },
};
use std::cell::Cell as OffsetCell;

#[derive(Default)]
pub(super) struct ScrollOffsets {
    pub(super) main_height: OffsetCell<usize>,
    pub(super) facet_height: OffsetCell<usize>,
    pages: [OffsetCell<usize>; Page::TABS.len()],
    facets: [OffsetCell<usize>; Facet::ALL.len()],
}

fn remember_offset(offset: &OffsetCell<usize>, render: impl FnOnce(usize) -> usize) {
    offset.set(render(offset.get()));
}

fn render_scrolling_list(
    frame: &mut Frame,
    list: List<'_>,
    area: Rect,
    selected: Option<usize>,
    offset: &OffsetCell<usize>,
) {
    remember_offset(offset, |offset| {
        let mut state = ListState::default()
            .with_offset(offset)
            .with_selected(selected);
        frame.render_stateful_widget(list, area, &mut state);
        state.offset()
    });
}

impl App {
    fn panel(&self, name: String, focus: Focus) -> Block<'static> {
        let color = if self.focus == focus {
            Color::Cyan
        } else {
            Color::DarkGray
        };
        Block::default()
            .borders(Borders::ALL)
            .title(name)
            .border_style(color)
    }

    pub(super) fn render(&self, frame: &mut Frame) {
        let [top, playback, info, keys] = Layout::vertical([
            Constraint::Min(self.tabs().len() as u16 + 2),
            Constraint::Length(5),
            Constraint::Length(1),
            Constraint::Length(1),
        ])
        .areas(frame.area());
        let [sidebar, main] =
            Layout::horizontal([Constraint::Length(13), Constraint::Min(0)]).areas(top);
        frame.render_widget(
            Paragraph::new(
                self.tabs()
                    .iter()
                    .map(|&(page, label)| {
                        let active = self.page == page;
                        let prefix = if active { "> " } else { "  " };
                        let style = if active && self.focus == Focus::Sidebar {
                            Style::default().add_modifier(Modifier::BOLD)
                        } else {
                            Style::default()
                        };
                        Line::from(vec![Span::raw(prefix), Span::styled(label, style)])
                    })
                    .collect::<Vec<_>>(),
            )
            .block(self.panel("Tabs".into(), Focus::Sidebar)),
            sidebar,
        );
        match self.page {
            Page::Playing | Page::Browsing => self.render_list(frame, main),
            Page::Scanned => self.render_library(frame, main),
            Page::Scan => self.render_scan(frame, main),
        }
        self.render_playback(frame, playback);
        if let Some(notice) = self
            .info
            .as_ref()
            .filter(|notice| notice.visible(&self.config))
        {
            frame.render_widget(
                Paragraph::new(notice.text.as_str())
                    .right_aligned()
                    .style(notice.level.color()),
                info,
            );
        }
        let keys_text = match self.focus {
            Focus::Sidebar => "[Enter] Open",
            Focus::Filter(_) => "",
            Focus::Main if self.page == Page::Scan => "[Enter] Activate",
            Focus::Main => "[Enter] ▶   [Space] ▶/⏸",
            Focus::Playback
                if self
                    .snapshot
                    .as_ref()
                    .is_some_and(|state| state.status == Status::Stopping) =>
            {
                "[Enter] ↺   [Space] ▶/⏸   [n] Next   [p/N] Previous   [r] Repeat   [o] Order"
            }
            Focus::Playback => {
                "[Enter] ⏹   [Space] ▶/⏸   [n] Next   [p/N] Previous   [r] Repeat   [o] Order"
            }
        };
        let songs_key = if matches!(self.focus, Focus::Filter(_)) && self.page != Page::Scan {
            "   [S] Songs"
        } else {
            ""
        };
        let quit_action = if self.quit_key_stops_playback() {
            "Stop"
        } else {
            "Quit"
        };
        let hint_style = Style::default().fg(Color::DarkGray);
        let keys_text = if keys_text.is_empty() {
            String::new()
        } else {
            format!("   {keys_text}")
        };
        let hints = format!(
            "[Tab] Focus   [T] Tabs{songs_key}{keys_text}   [Esc] Detach   [q] {quit_action}"
        );
        frame.render_widget(
            Paragraph::new(footer_with_help(&hints, keys.width)).style(hint_style),
            keys,
        );
        if let Some(dialog) = &self.scan_dialog {
            self.render_scan_dialog(frame, dialog);
        }
        if self.help_open {
            let mut shortcuts = self.help_shortcuts(quit_action);
            if frame.area().width < 54 {
                shortcuts = shortcuts.replace("   ", "\n");
            }
            let height = shortcuts.lines().count() as u16 + 5;
            let title = concat!("Help · v", env!("CARGO_PKG_VERSION"));
            render_dialog(frame, title, &shortcuts, "[Esc] Close", height);
        }
        if let Some(info) = &self.song_info {
            render_song_info(frame, info);
        }
    }

    fn help_shortcuts(&self, quit_action: &str) -> String {
        let mut shortcuts = vec!["[Tab] Focus   [T] Tabs   [P] Playback"];
        if self.page == Page::Scanned {
            shortcuts.push("[F] Filters");
        }
        if self.page != Page::Scan {
            shortcuts.push("[S] Songs");
        }
        if self.page == Page::Scanned {
            shortcuts.push("[R] Reset filters");
        }
        match self.focus {
            Focus::Sidebar => shortcuts.extend(["[↑/k] Up   [↓/j] Down", "[Enter] Open"]),
            Focus::Filter(_) | Focus::Main => {
                shortcuts.extend([
                    "[↑/k] Up   [↓/j] Down   [Home/End] First/last",
                    "[PgUp/Ctrl+u] Page up   [PgDn/Ctrl+d] Page down",
                ]);
                shortcuts.push(match self.focus {
                    Focus::Filter(_) => "[Enter] Filter",
                    _ if self.page == Page::Scan => "[Enter] Activate",
                    _ => "[Enter] Play",
                });
            }
            Focus::Playback => {
                if let Some(state) = &self.snapshot {
                    shortcuts.push(if state.status == Status::Stopping {
                        "[Enter] Restart"
                    } else {
                        "[Enter] Stop"
                    });
                }
            }
        }
        if self.focus != Focus::Sidebar {
            shortcuts.push("[Space] Play/Pause");
        }
        if self.selected_song().is_some() {
            shortcuts.push("[i] Song info");
        }
        if self.focus == Focus::Playback && self.snapshot.is_some() {
            shortcuts.extend(["[n] Next   [p/N] Previous", "[r] Repeat   [o] Order"]);
        }
        if self
            .playback_command(crossterm::event::KeyCode::Left)
            .is_some()
        {
            shortcuts.extend(["[←/h] Seek backward", "[→/l] Seek forward"]);
        }
        let exit = format!("[Esc] Detach   [q] {quit_action}");
        shortcuts.extend([exit.as_str(), "[H] Help"]);
        shortcuts.join("\n")
    }

    fn render_scan(&self, frame: &mut Frame, area: Rect) {
        use ratatui::widgets::ListItem;
        self.scroll_offsets
            .main_height
            .set(area.height.saturating_sub(2) as usize);
        let directories = &self.config.scan_directories;
        let rows = settings_rows(directories.len());
        let selected = rows
            .enumerate()
            .filter(|(_, row)| *row != SettingsRow::Spacer)
            .nth(self.scan_cursor)
            .map(|(index, _)| index);
        let items = settings_rows(directories.len()).map(|row| match row {
            SettingsRow::Edit(index) => ListItem::new(format!("  {}", directories[index])),
            SettingsRow::Delete(_) => ListItem::new("  [ Delete ]"),
            SettingsRow::Add => ListItem::new("  [ Add directory ]"),
            SettingsRow::Scan => ListItem::new("  [ Scan ]"),
            SettingsRow::Spacer => ListItem::new(""),
        });
        let highlight = if self.focus == Focus::Main {
            Style::default().fg(Color::Black).bg(Color::Cyan)
        } else {
            Style::default().fg(Color::White).bg(Color::DarkGray)
        };
        let list = List::new(items)
            .block(self.panel("Recursive Scan Directories".into(), Focus::Main))
            .highlight_style(highlight);
        render_scrolling_list(
            frame,
            list,
            area,
            selected,
            &self.scroll_offsets.pages[Page::Scan as usize],
        );
    }

    fn render_scan_dialog(&self, frame: &mut Frame, dialog: &ScanDialog) {
        let (title, text, buttons) = match dialog {
            ScanDialog::ConfirmScan => (
                "Scan directories",
                "Scan directories and replace the music database?".into(),
                "[Enter/y] Scan    [Esc/n] Cancel",
            ),
            ScanDialog::Running(scan) => (
                "Scanning directories",
                scan.directory().map_or_else(
                    || "Starting scan…".into(),
                    |path| {
                        path_tail(
                            &path.to_string_lossy(),
                            frame.area().width.min(60).saturating_sub(4) as usize,
                        )
                    },
                ),
                "[Enter/Esc/N] Cancel",
            ),
            ScanDialog::Delete(index) => (
                "Delete directory",
                format!(
                    "Delete this scan directory?\n{}",
                    path_tail(
                        &self.config.scan_directories[*index],
                        frame.area().width.min(60).saturating_sub(4) as usize
                    )
                ),
                "[Enter/y] Delete    [Esc/n] Cancel",
            ),
            ScanDialog::Edit { index, text } => (
                if index.is_some() {
                    "Edit directory"
                } else {
                    "Add directory"
                },
                format!(
                    "Directory path:\n{}",
                    path_tail(text, frame.area().width.min(60).saturating_sub(4) as usize)
                ),
                "[Enter] Save    [Esc] Cancel",
            ),
        };
        render_dialog(frame, title, &text, buttons, 9);
    }

    fn render_library(&self, frame: &mut Frame, area: Rect) {
        let [facets, songs] =
            Layout::vertical([Constraint::Percentage(40), Constraint::Percentage(60)]).areas(area);
        self.scroll_offsets
            .facet_height
            .set(facets.height.saturating_sub(2) as usize);
        let columns = Layout::horizontal([Constraint::Fill(1); Facet::ALL.len()]).split(facets);
        for (index, (facet, &column)) in Facet::ALL.into_iter().zip(columns.iter()).enumerate() {
            let focus = Focus::Filter(facet);
            let filter = self.library.filter(facet);
            let items = filter.labels().enumerate().map(|(row, label)| {
                let marker = if row == filter.selected { "*" } else { " " };
                format!("{marker} {label}")
            });
            let list = List::new(items)
                .block(self.panel(facet.label().into(), focus))
                .highlight_style(self.selection_style(focus));
            render_scrolling_list(
                frame,
                list,
                column,
                Some(filter.cursor),
                &self.scroll_offsets.facets[index],
            );
        }
        self.render_list(frame, songs);
    }

    fn selection_style(&self, focus: Focus) -> Style {
        if self.focus == focus {
            Style::default().fg(Color::Black).bg(Color::Cyan)
        } else {
            Style::default().fg(Color::White).bg(Color::DarkGray)
        }
    }

    fn render_list(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        self.scroll_offsets
            .main_height
            .set(area.height.saturating_sub(3) as usize);
        let (tracks, cursor) = self.songs();
        let current = self
            .snapshot
            .as_ref()
            .and_then(|state| state.current.and_then(|index| state.queue.get(index)));
        let rows = tracks.iter().map(|track| {
            let playing = if current.is_some_and(|live| live.path == track.path) {
                "♪"
            } else {
                ""
            };
            Row::new(vec![
                Cell::from(playing),
                Cell::from(
                    Line::from(
                        track
                            .track_number
                            .map_or_else(String::new, |number| number.to_string()),
                    )
                    .right_aligned(),
                ),
                Cell::from(track.title.clone()),
                Cell::from(track.duration_ms.map_or_else(String::new, clock)),
                Cell::from(track.artist.clone().unwrap_or_default()),
                Cell::from(track.album.clone().unwrap_or_default()),
                Cell::from(track.genre.clone().unwrap_or_default()),
            ])
        });
        let time_width = tracks
            .iter()
            .filter_map(|track| track.duration_ms)
            .map(|duration| clock(duration).len().min(u16::MAX as usize) as u16)
            .max()
            .unwrap_or(0)
            .max(5);
        let track_width = tracks
            .iter()
            .filter_map(|track| track.track_number)
            .map(|number| number.to_string().len() as u16)
            .max()
            .unwrap_or(0)
            .max(5);
        let widths = [
            Constraint::Length(1),
            Constraint::Length(track_width),
            Constraint::Fill(3),
            Constraint::Length(time_width),
            Constraint::Fill(2),
            Constraint::Fill(2),
            Constraint::Min(5),
        ];
        let table = Table::new(rows, widths)
            .header(
                Row::new(["", "Track", "Title", "Time", "Artist", "Album", "Genre"])
                    .style(Style::default().fg(Color::DarkGray)),
            )
            .block(self.panel("Songs".into(), Focus::Main))
            .row_highlight_style(self.selection_style(Focus::Main));
        remember_offset(&self.scroll_offsets.pages[self.page as usize], |offset| {
            let mut state = TableState::default().with_offset(offset);
            state.select((!tracks.is_empty()).then_some(cursor));
            frame.render_stateful_widget(table, area, &mut state);
            state.offset()
        });
    }

    fn render_playback(&self, frame: &mut Frame, area: ratatui::layout::Rect) {
        let panel = self.panel("Playback".into(), Focus::Playback);
        let inner = panel.inner(area);
        frame.render_widget(panel, area);
        let Some(state) = &self.snapshot else {
            frame.render_widget(Paragraph::new("No live session"), inner);
            return;
        };
        let track = state
            .current
            .and_then(|index| state.queue.get(index))
            .map_or("—", |track| &track.title);
        let position = self.position();
        let duration = state.duration_ms.map_or_else(|| "—".into(), clock);
        let active_style = Style::default().fg(Color::LightCyan);
        let order = match state.order {
            Order::Sequential => Span::raw("→"),
            Order::Random => Span::styled("⤨", active_style),
        };
        let play = match state.status {
            Status::Playing => "⏸",
            Status::Pausing | Status::Stopping => "▶",
        };
        let repeat = match state.repeat {
            Repeat::Off => Span::raw("•"),
            Repeat::All => Span::styled("↻", active_style),
            Repeat::One => Span::styled("↻₁", active_style),
        };
        let [title, progress, controls] = Layout::vertical([Constraint::Length(1); 3]).areas(inner);
        frame.render_widget(Line::from(track).centered(), title);
        frame.render_widget(
            playback_progress(position, state.duration_ms, progress.width.min(100)),
            progress,
        );

        let time = Line::from(format!("{} / {duration}", clock(position)));
        let symbols = Line::from(vec![
            order,
            Span::raw(format!("   ≪   {play}   ≫   ")),
            repeat,
        ]);
        let time_width = (time.width() as u16).min(controls.width);
        let centered_offset = controls.width.saturating_sub(symbols.width() as u16) / 2;
        let available = controls.width.saturating_sub(time_width.saturating_add(1));
        let offset = centered_offset.min(available.saturating_sub(symbols.width() as u16));
        frame.render_widget(
            symbols,
            Rect::new(
                controls.x + offset,
                controls.y,
                available.saturating_sub(offset),
                controls.height,
            ),
        );
        frame.render_widget(time.right_aligned(), controls);
    }
}

fn path_tail(path: &str, width: usize) -> String {
    if Line::from(path).width() <= width {
        return path.to_owned();
    }
    if width == 0 {
        return String::new();
    }
    let mut tail = String::new();
    let mut remaining = width - 1;
    for character in path.chars().rev() {
        let character_width = Line::from(character.to_string()).width();
        if character_width > remaining {
            break;
        }
        remaining -= character_width;
        tail.push(character);
    }
    format!("…{}", tail.chars().rev().collect::<String>())
}

fn footer_with_help(hints: &str, width: u16) -> String {
    const HELP: &str = "[H] Help";
    const SEPARATOR: &str = "   ";
    let mut footer = String::new();
    let mut remaining = usize::from(width).saturating_sub(HELP.len());
    for hint in hints.split(SEPARATOR) {
        let required = Line::from(hint).width() + SEPARATOR.len();
        if required > remaining {
            break;
        }
        footer.push_str(hint);
        footer.push_str(SEPARATOR);
        remaining -= required;
    }
    footer.push_str(HELP);
    footer
}

const DIALOG_WIDTH: u16 = 60;

fn render_song_info(frame: &mut Frame, info: &super::SongInfo) {
    let track = &info.track;
    let path = track
        .path
        .to_str()
        .map_or_else(|| format!("{:?}", track.path.as_os_str()), str::to_owned);
    let fields = [
        ("Title", Some(track.title.clone())),
        ("Artist", track.artist.clone()),
        ("Album", track.album.clone()),
        ("Genre", track.genre.clone()),
        (
            "Track number",
            track.track_number.map(|number| number.to_string()),
        ),
        ("Duration", track.duration_ms.map(clock)),
        ("Path", Some(path)),
    ];
    let width = DIALOG_WIDTH.min(frame.area().width).saturating_sub(4);
    let lines: Vec<String> = fields
        .into_iter()
        .filter_map(|(label, value)| value.map(|value| format!("{label}: {value}")))
        .flat_map(|field| wrap_song_field(&field, usize::from(width)))
        .collect();
    let visible = lines
        .len()
        .min(usize::from(frame.area().height.saturating_sub(5)));
    let max_scroll = lines.len() - visible;
    let scroll = info.scroll.get().min(max_scroll);
    info.scroll.set(scroll);
    let buttons = if max_scroll > 0 && width >= 24 {
        "[↑/↓] Scroll   [Esc] Close"
    } else {
        "[Esc] Close"
    };
    let text = lines[scroll..scroll + visible].join("\n");
    render_dialog(frame, "Song info", &text, buttons, visible as u16 + 5);
}

fn wrap_song_field(field: &str, width: usize) -> Vec<String> {
    if width == 0 {
        return Vec::new();
    }
    let mut escaped = String::with_capacity(field.len());
    for character in field.chars() {
        if character.is_control() {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    let mut lines = vec![String::new()];
    let mut line_width = 0;
    for grapheme in unicode_segmentation::UnicodeSegmentation::graphemes(escaped.as_str(), true) {
        let grapheme_width = Line::from(grapheme).width();
        if line_width > 0 && line_width + grapheme_width > width {
            lines.push(String::new());
            line_width = 0;
        }
        lines.last_mut().unwrap().push_str(grapheme);
        line_width += grapheme_width;
    }
    lines
}

fn render_dialog(frame: &mut Frame, title: &str, text: &str, buttons: &str, height: u16) {
    let height = height.min(frame.area().height);
    let width = DIALOG_WIDTH.min(frame.area().width);
    let area = Rect::new(
        frame.area().x + (frame.area().width - width) / 2,
        frame.area().y + (frame.area().height - height) / 2,
        width,
        height,
    );
    frame.render_widget(Clear, area);
    let block = Block::bordered().title(title).padding(Padding::uniform(1));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    let [content, actions] =
        Layout::vertical([Constraint::Min(0), Constraint::Length(1)]).areas(inner);
    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: false }), content);
    frame.render_widget(
        Paragraph::new(buttons)
            .centered()
            .style(Style::default().add_modifier(Modifier::BOLD)),
        actions,
    );
}

fn playback_progress(position: u64, duration: Option<u64>, width: u16) -> Line<'static> {
    let filled = duration
        .filter(|&duration| duration > 0)
        .map_or(0, |duration| {
            (u128::from(position.min(duration)) * u128::from(width) / u128::from(duration)) as usize
        });
    Line::from(vec![
        Span::styled("█".repeat(filled), Style::default().fg(Color::Cyan)),
        Span::styled(
            "░".repeat(usize::from(width) - filled),
            Style::default().fg(Color::DarkGray),
        ),
    ])
    .centered()
}

#[cfg(test)]
mod tests {
    #[test]
    fn song_info_displays_selected_tags_and_scrolls_to_the_end_of_the_path() {
        use crate::protocol::Track;
        use crossterm::event::KeyCode;

        let mut app = App::new(None, Vec::new(), None);
        app.tracks = vec![
            Track {
                title: "Another song".into(),
                path: "/music/other.flac".into(),
                artist: None,
                album: None,
                genre: None,
                track_number: None,
                duration_ms: None,
            },
            Track {
                title: "Selected song".into(),
                path: format!("/music/{}ending.flac", "folder/".repeat(20)).into(),
                artist: Some("Example artist".into()),
                album: Some("Example album".into()),
                genre: Some("Example genre".into()),
                track_number: Some(3),
                duration_ms: Some(95_000),
            },
        ];
        app.cursor = 1;
        let mut terminal = Terminal::new(TestBackend::new(45, 14)).unwrap();
        let draw = |terminal: &mut Terminal<TestBackend>, app: &App| {
            terminal.draw(|frame| app.render(frame)).unwrap();
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>()
        };
        assert!(app.help_shortcuts("Quit").contains("[i] Song info"));
        let footer = draw(&mut terminal, &app);
        assert!(footer.contains("[Enter] ▶"));
        assert!(!footer.contains("[i] Song info"));
        assert!(!app.key(KeyCode::Char('i')));
        let view = draw(&mut terminal, &app);
        for field in [
            "Title: Selected song",
            "Artist: Example artist",
            "Album: Example album",
            "Genre: Example genre",
            "Track number: 3",
            "Duration: 1:35",
            "Path: /music/",
        ] {
            assert!(view.contains(field), "missing {field}");
        }
        assert!(!view.contains("ending.flac"));
        assert!(!app.key(KeyCode::Down));
        assert!(draw(&mut terminal, &app).contains("ending.flac"));
        assert!(!app.key(KeyCode::Esc));
        assert!(app.song_info.is_none());
        assert_eq!(app.cursor, 1);
    }

    #[test]
    fn footer_keeps_help_adjacent_to_whole_hints_at_any_width() {
        let hints = "[Tab] Focus   [T] Tabs";
        assert_eq!(
            footer_with_help(hints, 100),
            "[Tab] Focus   [T] Tabs   [H] Help"
        );
        assert_eq!(footer_with_help(hints, 30), "[Tab] Focus   [H] Help");
        assert_eq!(footer_with_help(hints, 12), "[H] Help");
    }

    #[test]
    fn footer_keeps_help_last_and_hides_secondary_shortcuts() {
        let mut app = App::new(None, Vec::new(), None);
        app.page = Page::Scanned;
        let mut terminal = Terminal::new(TestBackend::new(160, 24)).unwrap();

        for focus in [
            Focus::Playback,
            Focus::Filter(Facet::Genre),
            Focus::Main,
            Focus::Sidebar,
        ] {
            app.focus = focus;
            terminal.draw(|frame| app.render(frame)).unwrap();
            let buffer = terminal.backend().buffer();
            let footer: String = (0..160).map(|x| buffer[(x, 23)].symbol()).collect();
            assert!(footer.trim_end().ends_with("[q] Quit   [H] Help"));
            assert!(!footer.contains("Reset filters"));
            assert!(!footer.contains("[P] Playback"));
            assert!(!footer.contains("[Enter] Filter"));
            assert_eq!(
                footer.contains("[S] Songs"),
                matches!(focus, Focus::Filter(_))
            );
        }
    }

    #[test]
    fn help_title_shows_the_package_version() {
        let mut app = App::new(None, Vec::new(), None);
        app.help_open = true;
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();
        let view: String = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect();
        assert!(view.contains(concat!("Help · v", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn help_uses_uppercase_h_and_preserves_panel_focus() {
        use crossterm::event::KeyCode;

        let mut app = App::new(None, Vec::new(), None);
        assert!(!app.key(KeyCode::Char('h')));
        assert!(!app.help_open);
        assert!(!app.key(KeyCode::Char('H')));
        assert!(app.help_open);
        assert!(!app.key(KeyCode::Char('T')));
        assert!(!app.key(KeyCode::Char('q')));
        assert!(app.focus == Focus::Main);

        let shortcuts = app.help_shortcuts("Quit");
        assert!(shortcuts.contains("[P] Playback"));
        assert!(!shortcuts.contains("[F] Filters"));
        assert!(shortcuts.contains("[Enter] Play"));
        assert!(shortcuts.ends_with("[H] Help"));
        assert!(!shortcuts.contains("[n] Next"));

        app.page = Page::Scanned;
        assert!(app.help_shortcuts("Quit").contains("[F] Filters"));
        assert!(!app.key(KeyCode::Esc));
        assert!(!app.help_open);

        app.key(KeyCode::Char('T'));
        let shortcuts = app.help_shortcuts("Quit");
        assert!(shortcuts.contains("[Enter] Open"));
        assert!(!shortcuts.contains("[Space]"));
    }

    use super::*;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn playback_highlights_active_order_and_repeat_icons() {
        let mut app = App::new(Some("music".into()), Vec::new(), None);
        let mut terminal = Terminal::new(TestBackend::new(100, 6)).unwrap();
        for (order, repeat, icons) in [
            (
                Order::Sequential,
                Repeat::Off,
                [("→", Color::Reset), ("•", Color::Reset)],
            ),
            (
                Order::Random,
                Repeat::All,
                [("⤨", Color::LightCyan), ("↻", Color::LightCyan)],
            ),
            (
                Order::Sequential,
                Repeat::One,
                [("→", Color::Reset), ("₁", Color::LightCyan)],
            ),
        ] {
            app.snapshot = Some(crate::protocol::Snapshot {
                revision: 1,
                queue: Default::default(),
                current: None,
                status: Status::Stopping,
                position_ms: 0,
                duration_ms: None,
                repeat,
                order,
                error: None,
            });
            terminal
                .draw(|frame| app.render_playback(frame, frame.area()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            for (symbol, color) in icons {
                let cell = buffer
                    .content
                    .iter()
                    .find(|cell| cell.symbol() == symbol)
                    .unwrap();
                assert_eq!(cell.fg, color, "color of {symbol}");
            }
        }
    }

    #[test]
    fn song_lists_share_the_songs_panel_title() {
        let mut app = App::new(Some("music".into()), Vec::new(), None);
        let mut terminal = Terminal::new(TestBackend::new(100, 12)).unwrap();
        for page in [Page::Playing, Page::Browsing, Page::Scanned] {
            app.page = page;
            terminal
                .draw(|frame| app.render_list(frame, frame.area()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let title: String = (1..=5).map(|x| buffer[(x, 0)].symbol()).collect();
            assert_eq!(title, "Songs");
        }
    }

    #[test]
    fn settings_highlight_moves_before_scrolling_back() {
        let mut app = App::new(None, Vec::new(), None);
        app.config.scan_directories = (0..10).map(|index| format!("/music/{index}")).collect();
        let mut terminal = Terminal::new(TestBackend::new(40, 6)).unwrap();

        for (cursor, row) in [(9, 4), (8, 3), (6, 1), (5, 1)] {
            app.scan_cursor = cursor;
            terminal
                .draw(|frame| app.render_scan(frame, frame.area()))
                .unwrap();
            let buffer = terminal.backend().buffer();
            let highlighted_row = (1..5).find(|&y| buffer[(1, y)].bg == Color::Cyan);
            assert_eq!(highlighted_row, Some(row));
        }
    }

    #[test]
    fn narrow_directory_dialog_truncates_path_inside_padding() {
        let mut app = App::new(None, Vec::new(), None);
        app.scan_dialog = Some(ScanDialog::Edit {
            index: None,
            text: "/music/long/directory/abcdefghijklmnopqrs".into(),
        });
        let mut terminal = Terminal::new(TestBackend::new(24, 12)).unwrap();
        terminal.draw(|frame| app.render(frame)).unwrap();

        let buffer = terminal.backend().buffer();
        let row: String = (0..24).map(|x| buffer[(x, 4)].symbol()).collect();
        assert_eq!(row, "│ …abcdefghijklmnopqrs │");
    }
}
