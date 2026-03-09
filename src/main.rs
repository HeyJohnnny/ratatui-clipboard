use arboard::Clipboard;
use chrono::{DateTime, Local};
use crossterm::event::{Event, KeyCode, KeyEventKind};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Style},
    text::{Line, Span},
    widgets::{Block, Borders, List, ListItem, Paragraph},
};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

const MAX_HISTORY: usize = 100;
const DATA_FILE: &str = "clipboard_history.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct ClipboardItem {
    content: String,
    timestamp: DateTime<Local>,
}

struct App {
    history: VecDeque<ClipboardItem>,
    selected_index: usize,
    is_list_focused: bool,
    running: Arc<AtomicBool>,
}

impl App {
    fn new() -> io::Result<Self> {
        let history = load_history().unwrap_or_default();
        let running = Arc::new(AtomicBool::new(true));

        Ok(Self {
            history,
            selected_index: 0,
            is_list_focused: true,
            running,
        })
    }

    fn add_item(&mut self, content: String) {
        if content.is_empty() {
            return;
        }

        if let Some(first) = self.history.front() {
            if first.content == content {
                return;
            }
        }

        let item = ClipboardItem {
            content,
            timestamp: Local::now(),
        };
        self.history.push_front(item);
        if self.history.len() > MAX_HISTORY {
            self.history.pop_back();
        }
        save_history(&self.history).ok();
    }

    fn copy_selected(&mut self, clipboard: &mut Clipboard) {
        if let Some(item) = self.history.get(self.selected_index) {
            clipboard.set_text(&item.content).ok();
        }
    }

    fn delete_selected(&mut self) {
        if self.selected_index < self.history.len() {
            self.history.remove(self.selected_index);
            if self.selected_index >= self.history.len() && self.selected_index > 0 {
                self.selected_index = self.history.len() - 1;
            }
            save_history(&self.history).ok();
        }
    }

    fn clear_all(&mut self) {
        self.history.clear();
        self.selected_index = 0;
        save_history(&self.history).ok();
    }

    fn move_up(&mut self) {
        if self.selected_index > 0 {
            self.selected_index -= 1;
        }
    }

    fn move_down(&mut self) {
        if self.selected_index < self.history.len().saturating_sub(1) {
            self.selected_index += 1;
        }
    }

    fn toggle_focus(&mut self) {
        self.is_list_focused = !self.is_list_focused;
    }

    fn quit(&mut self) {
        self.running.store(false, Ordering::SeqCst);
    }
}

fn get_data_path() -> PathBuf {
    let mut path = dirs::data_local_dir().unwrap_or_else(|| PathBuf::from("."));
    path.push("ratatui-demo");
    // println!("----{:?}", path);
    fs::create_dir_all(&path).ok();
    path.push(DATA_FILE);
    path
}

fn load_history() -> io::Result<VecDeque<ClipboardItem>> {
    let path = get_data_path();
    if path.exists() {
        let content = fs::read_to_string(&path)?;
        let items: Vec<ClipboardItem> = serde_json::from_str(&content)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        Ok(items.into())
    } else {
        Ok(VecDeque::new())
    }
}

fn save_history(history: &VecDeque<ClipboardItem>) -> io::Result<()> {
    let path = get_data_path();
    let items: Vec<_> = history.iter().cloned().collect();
    let content = serde_json::to_string_pretty(&items)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    fs::write(path, content)?;
    Ok(())
}

fn main() -> color_eyre::Result<()> {
    color_eyre::install()?;
    ratatui::run(app)?;
    Ok(())
}

fn app(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let mut app = App::new()?;
    let running = app.running.clone();

    let (tx, rx): (Sender<String>, Receiver<String>) = mpsc::channel();

    let bg_running = running.clone();
    thread::spawn(move || {
        let mut clipboard = match Clipboard::new() {
            Ok(c) => c,
            Err(_) => return,
        };

        let mut last_content = String::new();

        if let Ok(text) = clipboard.get_text() {
            last_content = text;
        }

        while bg_running.load(Ordering::SeqCst) {
            if let Ok(content) = clipboard.get_text() {
                if !content.is_empty() && content != last_content {
                    last_content = content.clone();
                    let _ = tx.send(content);
                }
            }
            thread::sleep(Duration::from_millis(500)); // Poll every 500ms
        }
    });

    loop {
        while let Ok(content) = rx.try_recv() {
            app.add_item(content);
        }
        terminal.draw(|f| render(f, &app))?;

        if let Event::Key(key) = crossterm::event::read()? {
            if key.kind == KeyEventKind::Press {
                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => {
                        app.quit();
                        break Ok(());
                    }
                    KeyCode::Char('j') | KeyCode::Down if app.is_list_focused => app.move_down(),
                    KeyCode::Char('k') | KeyCode::Up if app.is_list_focused => app.move_up(),
                    KeyCode::Enter => {
                        if let Ok(mut clipboard) = Clipboard::new() {
                            app.copy_selected(&mut clipboard);
                        }
                    }
                    KeyCode::Char('d') | KeyCode::Delete => app.delete_selected(),
                    KeyCode::Char('c')
                        if key
                            .modifiers
                            .contains(crossterm::event::KeyModifiers::CONTROL) =>
                    {
                        app.clear_all();
                    }
                    KeyCode::Tab => app.toggle_focus(),
                    KeyCode::Char('h') | KeyCode::Left => app.is_list_focused = true,
                    KeyCode::Char('l') | KeyCode::Right => app.is_list_focused = false,
                    _ => {}
                }
            }
        }
    }
}

fn render(f: &mut Frame, app: &App) {
    f.render_widget(
        Paragraph::new("").style(Style::default().bg(Color::Black)),
        f.area(),
    );
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([
            Constraint::Length(3),
            Constraint::Min(0),
            Constraint::Length(3),
        ])
        .split(f.area());

    // Title
    let title = Paragraph::new(" Clipboard Manager ")
        .style(Style::default().fg(Color::Cyan))
        .block(
            Block::default()
                .borders(Borders::ALL)
                .border_style(if app.is_list_focused {
                    Style::default().fg(Color::LightBlue)
                } else {
                    Style::default().fg(Color::DarkGray)
                }),
        );
    f.render_widget(title, chunks[0]);

    // History
    let items: Vec<ListItem> = app
        .history
        .iter()
        .enumerate()
        .map(|(i, item)| {
            let prefix = if i == app.selected_index {
                "▶ "
            } else {
                "  "
            };
            let preview: String = item.content.chars().take(20).collect();
            let preview = if item.content.chars().count() > 20 {
                format!("{}...", preview)
            } else {
                item.content.clone()
            };
            let time = item.timestamp.format("%H:%M:%S").to_string();

            ListItem::new(Line::from(vec![
                Span::raw(prefix),
                Span::raw(preview),
                Span::raw(" "),
                Span::styled(time, Style::default().fg(Color::DarkGray)),
            ]))
        })
        .collect();

    let list = List::new(items)
        .block(
            Block::default()
                .title(" History ")
                .borders(Borders::ALL)
                .border_style(if app.is_list_focused {
                    Style::default().fg(Color::LightBlue)
                } else {
                    Style::default().fg(Color::DarkGray)
                }),
        )
        .style(Style::default().fg(Color::White));

    f.render_widget(list, chunks[1]);

    // Help
    let help_text = Line::from(vec![
        Span::raw(" "),
        Span::styled("Enter", Style::default().fg(Color::Green)),
        Span::raw(" copy "),
        Span::styled("d/Del", Style::default().fg(Color::Red)),
        Span::raw(" delete "),
        Span::styled("Ctrl+C", Style::default().fg(Color::Red)),
        Span::raw(" clear "),
        Span::styled("q/Esc", Style::default().fg(Color::DarkGray)),
        Span::raw(" quit "),
    ]);
    let help = Paragraph::new(help_text)
        .block(Block::default().borders(Borders::NONE))
        .style(Style::default().fg(Color::White));
    f.render_widget(help, chunks[2]);
}
