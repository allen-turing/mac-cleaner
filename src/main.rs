use std::{
    env,
    error::Error,
    fs,
    io,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    },
    thread,
    time::Duration,
};

use std::collections::HashMap;
use crossterm::{
    event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    layout::{Alignment, Constraint, Direction, Layout, Rect},
    style::{Color, Modifier, Style},
    text::Line,
    widgets::{Block, Borders, Clear, List, ListItem, ListState, Paragraph, Wrap},
    Frame, Terminal,
};
use walkdir::WalkDir;

enum WorkerEvent {
    DirSize(PathBuf, u64),
    DirProgress(PathBuf, u64),
    FoundLargeItem(DirItem),
    ScanComplete,
}

#[derive(Clone)]
struct DirItem {
    name: String,
    path: PathBuf,
    is_dir: bool,
    size: u64,
    size_computed: bool,
}

struct App {
    current_path: PathBuf,
    items: Vec<DirItem>,
    state: ListState,
    scanning: bool,
    error_msg: Option<String>,
    show_delete_confirm: bool,
    cancel_flag: Arc<AtomicBool>,
    rx: Option<mpsc::Receiver<WorkerEvent>>,
    is_deep_search: bool,
    deep_search_min_size: u64,
    is_hotspots_view: bool,
    size_cache: HashMap<PathBuf, u64>,
}

impl App {
    fn new(min_size_mb: u64, flat_mode: bool) -> App {
        let current_path = env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        App {
            current_path,
            items: Vec::new(),
            state: ListState::default(),
            scanning: false,
            error_msg: None,
            show_delete_confirm: false,
            cancel_flag: Arc::new(AtomicBool::new(false)),
            rx: None,
            is_deep_search: flat_mode,
            deep_search_min_size: min_size_mb * 1024 * 1024,
            is_hotspots_view: false,
            size_cache: HashMap::new(),
        }
    }

    fn enter_dir(&mut self) {
        if let Some(selected) = self.state.selected() {
            if let Some(item) = self.items.get(selected) {
                if item.is_dir {
                    let new_path = item.path.clone();
                    self.load_dir(new_path);
                }
            }
        }
    }

    fn go_up(&mut self) {
        if self.is_deep_search { return; } // No going up from deep search
        if let Some(parent) = self.current_path.parent() {
            self.load_dir(parent.to_path_buf());
        }
    }

    fn load_hotspots(&mut self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        self.rx = None;

        self.current_path = PathBuf::from("Hotspots Overview");
        self.items.clear();
        self.state.select(Some(0));
        self.scanning = true;
        self.error_msg = None;
        self.is_deep_search = false;
        self.is_hotspots_view = true;

        let home_dir = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()));

        let hotspots = vec![
            ("Downloads", home_dir.join("Downloads")),
            ("Caches", home_dir.join("Library/Caches")),
            ("Logs", home_dir.join("Library/Logs")),
            ("Trash", home_dir.join(".Trash")),
            ("Xcode DerivedData", home_dir.join("Library/Developer/Xcode/DerivedData")),
            ("Xcode Archives", home_dir.join("Library/Developer/Xcode/Archives")),
            ("iOS DeviceSupport", home_dir.join("Library/Developer/Xcode/iOS DeviceSupport")),
            ("Docker Volumes", home_dir.join("Library/Containers/com.docker.docker/Data/vms")),
        ];

        let mut dirs_to_scan = Vec::new();

        for (name, path) in hotspots {
            if path.exists() {
                let cached = self.size_cache.get(&path).copied();
                self.items.push(DirItem {
                    name: format!("🔥 {}", name),
                    path,
                    is_dir: true,
                    size: cached.unwrap_or(0),
                    size_computed: cached.is_some(),
                });
            }
        }

        self.items.sort_by(|a, b| a.name.cmp(&b.name));

        for item in self.items.iter() {
            if !item.size_computed {
                dirs_to_scan.push(item.path.clone());
            }
        }

        if dirs_to_scan.is_empty() {
            self.scanning = false;
            return;
        }

        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel_flag.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        thread::spawn(move || {
            use rayon::prelude::*;
            dirs_to_scan.into_par_iter().for_each_with(tx.clone(), |sender, dir_path| {
                if cancel.load(Ordering::SeqCst) { return; }
                
                let mut total = 0;
                let mut files_scanned = 0;
                for entry in WalkDir::new(&dir_path).min_depth(1).into_iter().filter_map(|e| e.ok()) {
                    if cancel.load(Ordering::SeqCst) { return; }
                    if let Ok(metadata) = entry.metadata() {
                        if metadata.is_file() {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::MetadataExt;
                                total += metadata.blocks() * 512;
                            }
                            #[cfg(not(unix))]
                            {
                                total += metadata.len();
                            }
                        }
                    }
                    files_scanned += 1;
                    if files_scanned % 500 == 0 {
                        let _ = sender.send(WorkerEvent::DirProgress(dir_path.clone(), total));
                    }
                }
                if !cancel.load(Ordering::SeqCst) {
                    let _ = sender.send(WorkerEvent::DirSize(dir_path.clone(), total));
                }
            });
            let _ = tx.send(WorkerEvent::ScanComplete);
        });
    }

    fn load_deep_search(&mut self) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        self.rx = None;

        let home_dir = PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/".into()));
        self.current_path = home_dir.clone();
        self.items.clear();
        self.state.select(Some(0));
        self.scanning = true;
        self.error_msg = None;
        self.is_deep_search = true;
        self.is_hotspots_view = false;

        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel_flag.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        let min_size = self.deep_search_min_size;

        thread::spawn(move || {
            // Recursive function to walk and find both large files AND large directories
            fn scan_large(
                path: &Path,
                min_size: u64,
                tx: &mpsc::Sender<WorkerEvent>,
                cancel: &AtomicBool,
            ) -> u64 {
                if cancel.load(Ordering::SeqCst) {
                    return 0;
                }

                let mut total_size = 0;
                let Ok(entries) = fs::read_dir(path) else {
                    return 0;
                };

                for entry in entries.flatten() {
                    if cancel.load(Ordering::SeqCst) {
                        return 0;
                    }

                    let name = entry.file_name();
                    let name_str = name.to_string_lossy();
                    // Optional: skip some unhelpful system dirs to speed up
                    if name_str == ".Trash" || name_str == ".git" {
                        continue;
                    }

                    let path = entry.path();
                    let Ok(metadata) = entry.metadata() else {
                        continue;
                    };

                    let size = if metadata.is_dir() {
                        scan_large(&path, min_size, tx, cancel)
                    } else {
                        #[cfg(unix)]
                        {
                            use std::os::unix::fs::MetadataExt;
                            metadata.blocks() * 512
                        }
                        #[cfg(not(unix))]
                        {
                            metadata.len()
                        }
                    };

                    total_size += size;

                    // Only send nodes > min_size
                    if size >= min_size {
                        let mut display_name = path.to_string_lossy().into_owned();
                        // Format with ~ if possible
                        if let Ok(home) = std::env::var("HOME") {
                            if display_name.starts_with(&home) {
                                display_name = format!("~{}", &display_name[home.len()..]);
                            }
                        }

                        let _ = tx.send(WorkerEvent::FoundLargeItem(DirItem {
                            name: display_name,
                            path: path.clone(),
                            is_dir: metadata.is_dir(),
                            size,
                            size_computed: true,
                        }));
                    }
                }
                total_size
            }

            scan_large(&home_dir, min_size, &tx, &cancel);
            let _ = tx.send(WorkerEvent::ScanComplete);
        });
    }

    fn load_dir(&mut self, path: PathBuf) {
        self.cancel_flag.store(true, Ordering::SeqCst);
        self.rx = None;

        self.current_path = path.clone();
        self.items.clear();
        self.state.select(Some(0));
        self.scanning = true;
        self.error_msg = None;
        self.is_deep_search = false;
        self.is_hotspots_view = false;

        let Ok(entries) = fs::read_dir(&path) else {
            self.error_msg = Some("Permission denied".into());
            self.scanning = false;
            return;
        };

        for entry in entries.flatten() {
            let metadata = entry.metadata().ok();
            let is_dir = metadata.as_ref().map(|m| m.is_dir()).unwrap_or(false);

            let mut size = 0;
            let mut size_computed = false;

            if !is_dir {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    size = metadata.as_ref().map(|m| m.blocks() * 512).unwrap_or(0);
                }
                #[cfg(not(unix))]
                {
                    size = metadata.as_ref().map(|m| m.len()).unwrap_or(0);
                }
                size_computed = true;

                if self.deep_search_min_size > 0 && size < self.deep_search_min_size {
                    continue;
                }
            } else if let Some(&cached) = self.size_cache.get(&entry.path()) {
                size = cached;
                size_computed = true;

                if self.deep_search_min_size > 0 && size < self.deep_search_min_size {
                    continue;
                }
            }

            self.items.push(DirItem {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: entry.path(),
                is_dir,
                size,
                size_computed,
            });
        }

        self.items.sort_by(|a, b| a.name.cmp(&b.name));

        let mut dirs_to_scan = Vec::new();
        for item in self.items.iter() {
            if item.is_dir && !item.size_computed {
                dirs_to_scan.push(item.path.clone());
            }
        }

        if dirs_to_scan.is_empty() {
            self.scanning = false;
            return;
        }

        self.cancel_flag = Arc::new(AtomicBool::new(false));
        let cancel = self.cancel_flag.clone();
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);

        thread::spawn(move || {
            use rayon::prelude::*;
            dirs_to_scan.into_par_iter().for_each_with(tx.clone(), |sender, dir_path| {
                if cancel.load(Ordering::SeqCst) { return; }

                let mut total = 0;
                let mut files_scanned = 0;
                for entry in WalkDir::new(&dir_path).min_depth(1).into_iter().filter_map(|e| e.ok()) {
                    if cancel.load(Ordering::SeqCst) { return; }
                    if let Ok(metadata) = entry.metadata() {
                        if metadata.is_file() {
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::MetadataExt;
                                total += metadata.blocks() * 512;
                            }
                            #[cfg(not(unix))]
                            {
                                total += metadata.len();
                            }
                        }
                    }
                    files_scanned += 1;
                    if files_scanned % 500 == 0 {
                        let _ = sender.send(WorkerEvent::DirProgress(dir_path.clone(), total));
                    }
                }
                if !cancel.load(Ordering::SeqCst) {
                    let _ = sender.send(WorkerEvent::DirSize(dir_path.clone(), total));
                }
            });
            let _ = tx.send(WorkerEvent::ScanComplete);
        });
    }

    fn check_worker(&mut self) {
        let mut updated = false;
        if let Some(rx) = &self.rx {
            while let Ok(event) = rx.try_recv() {
                match event {
                    WorkerEvent::DirSize(path, size) => {
                        if let Some(item) = self.items.iter_mut().find(|i| i.path == path) {
                            item.size = size;
                            item.size_computed = true;
                            self.size_cache.insert(path, size);
                            updated = true;
                        }
                    }
                    WorkerEvent::DirProgress(path, size) => {
                        if let Some(item) = self.items.iter_mut().find(|i| i.path == path) {
                            item.size = size;
                            updated = true;
                        }
                    }
                    WorkerEvent::FoundLargeItem(item) => {
                        self.items.push(item);
                        updated = true;
                    }
                    WorkerEvent::ScanComplete => {
                        self.scanning = false;
                        self.rx = None;
                        updated = true;
                        break;
                    }
                }
            }
        }

        if updated {
            let selected_name = self.state.selected().and_then(|i| self.items.get(i)).map(|i| i.name.clone());

            if self.deep_search_min_size > 0 && !self.is_deep_search && !self.is_hotspots_view {
                self.items.retain(|i| !i.size_computed || i.size >= self.deep_search_min_size);
            }

            if !self.scanning {
                self.items.sort_by(|a, b| b.size.cmp(&a.size));
            }

            if let Some(name) = selected_name {
                if let Some(new_idx) = self.items.iter().position(|i| i.name == name) {
                    self.state.select(Some(new_idx));
                } else {
                    self.state.select(if self.items.is_empty() { None } else { Some(0) });
                }
            } else {
                self.state.select(if self.items.is_empty() { None } else { Some(0) });
            }
        }
    }

    fn go_top(&mut self) {
        if self.items.is_empty() { return; }
        self.state.select(Some(0));
    }

    fn go_bottom(&mut self) {
        if self.items.is_empty() { return; }
        self.state.select(Some(self.items.len().saturating_sub(1)));
    }

    fn next(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) => {
                if i >= self.items.len() - 1 {
                    0
                } else {
                    i + 1
                }
            }
            None => 0,
        };
        self.state.select(Some(i));
    }

    fn previous(&mut self) {
        if self.items.is_empty() {
            return;
        }
        let i = match self.state.selected() {
            Some(i) => {
                if i == 0 {
                    self.items.len() - 1
                } else {
                    i - 1
                }
            }
            None => 0,
        };
        self.state.select(Some(i));
    }

    fn delete_selected(&mut self) {
        if let Some(selected) = self.state.selected() {
            if let Some(item) = self.items.get(selected).cloned() {
                let path = item.path;
                let is_dir = item.is_dir;
                if is_dir {
                    let _ = fs::remove_dir_all(&path);
                } else {
                    let _ = fs::remove_file(&path);
                }
                
                self.size_cache.clear();

                self.items.remove(selected);
                if self.items.is_empty() {
                    self.state.select(None);
                } else if selected >= self.items.len() {
                    self.state.select(Some(self.items.len() - 1));
                }
            }
        }
        self.show_delete_confirm = false;
    }
}

fn format_size(size: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut s = size as f64;
    let mut i = 0;
    while s >= 1024.0 && i < units.len() - 1 {
        s /= 1024.0;
        i += 1;
    }
    format!("{:.2} {}", s, units[i])
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().collect();
    let mut min_size_mb = 500;
    let mut flat_mode = false;

    for i in 1..args.len() {
        if args[i] == "--help" || args[i] == "-h" {
            println!("Mac Storage Analyzer (TUI)");
            println!("Usage: mac-cleaner [OPTIONS]");
            println!("\nOptions:");
            println!("  -h, --help               Print this help menu and exit");
            println!("      --flat               Run a global deep-search starting from your Home directory instead of the Hotspots menu");
            println!("      --min-size <MB>      Set the minimum folder size to display in MB (Default: 500)");
            println!("\nExamples:");
            println!("  mac-cleaner                        (Launch fast interactive Hotspots view)");
            println!("  mac-cleaner --flat                 (Scan entire ~ directory recursively)");
            println!("  mac-cleaner --flat --min-size 1000 (Find everything over 1GB)");
            return Ok(());
        }
        if args[i] == "--flat" {
            flat_mode = true;
        }
        if args[i] == "--min-size" && i + 1 < args.len() {
            if let Ok(v) = args[i + 1].parse::<u64>() {
                min_size_mb = v;
            }
        }
    }

    enable_raw_mode()?;
    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen, EnableMouseCapture)?;
    let backend = CrosstermBackend::new(stdout);
    let mut terminal = Terminal::new(backend)?;

    let mut app = App::new(min_size_mb, flat_mode);

    if flat_mode {
        app.load_deep_search();
    } else {
        app.load_hotspots();
    }

    let res = run_app(&mut terminal, &mut app);

    disable_raw_mode()?;
    execute!(
        terminal.backend_mut(),
        LeaveAlternateScreen,
        DisableMouseCapture
    )?;
    terminal.show_cursor()?;

    if let Err(err) = res {
        println!("{:?}", err);
    }

    Ok(())
}

fn run_app<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> io::Result<()> {
    loop {
        app.check_worker();
        terminal.draw(|f| ui(f, app))?;

        if event::poll(Duration::from_millis(50))? {
            let ev = event::read()?;
            if let Event::Mouse(mouse_event) = ev {
                match mouse_event.kind {
                    crossterm::event::MouseEventKind::ScrollDown => app.next(),
                    crossterm::event::MouseEventKind::ScrollUp => app.previous(),
                    crossterm::event::MouseEventKind::Down(crossterm::event::MouseButton::Left) => {
                        let list_y_start = 4;
                        let row = mouse_event.row;
                        if row >= list_y_start {
                            let offset = app.state.offset();
                            let index = (row - list_y_start) as usize + offset;
                            if index < app.items.len() {
                                app.state.select(Some(index));
                            }
                        }
                    }
                    _ => {}
                }
            } else if let Event::Key(key) = ev {
                if app.show_delete_confirm {
                    match key.code {
                        KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => app.delete_selected(),
                        KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => app.show_delete_confirm = false,
                        _ => {}
                    }
                    continue;
                }

                match key.code {
                    KeyCode::Char('q') | KeyCode::Esc => return Ok(()),
                    KeyCode::Down | KeyCode::Char('j') => app.next(),
                    KeyCode::Up | KeyCode::Char('k') => app.previous(),
                    KeyCode::Char('t') => app.go_top(),
                    KeyCode::Char('b') => app.go_bottom(),
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => app.enter_dir(),
                    KeyCode::Backspace | KeyCode::Left => app.go_up(),
                    KeyCode::Char('h') => app.go_up(),
                    KeyCode::Char('m') => app.load_hotspots(),
                    KeyCode::Char('d') | KeyCode::Delete => {
                        if app.state.selected().is_some() {
                            app.show_delete_confirm = true;
                        }
                    }
                    KeyCode::Char('r') => {
                        if app.is_deep_search {
                            app.load_deep_search();
                        } else {
                            app.load_dir(app.current_path.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

fn ui(f: &mut Frame, app: &mut App) {
    let chunks = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Length(3), Constraint::Min(0), Constraint::Length(3)].as_ref())
        .split(f.size());

    let title_text = if app.is_deep_search {
        format!(" Mac Storage Analyzer - Deep Search (> {} MB) ", app.deep_search_min_size / 1024 / 1024)
    } else {
        format!(" Mac Storage Analyzer - {} ", app.current_path.to_string_lossy())
    };

    let title = Paragraph::new(title_text)
        .block(Block::default().borders(Borders::ALL).style(Style::default().fg(Color::Cyan)));
    f.render_widget(title, chunks[0]);

    let items: Vec<ListItem> = app
        .items
        .iter()
        .map(|i| {
            let icon = if i.is_dir { "📁" } else { "📄" };
            let size_str = if i.size_computed {
                format_size(i.size)
            } else if i.size > 0 {
                format!("~ {}", format_size(i.size))
            } else {
                "Calculating...".into()
            };
            
            // Allocate space dynamically to handle long paths elegantly in terminal bounds
            let available_width = f.size().width.saturating_sub(25) as usize; 
            let mut display_name = i.name.clone();
            if display_name.len() > available_width {
                if available_width > 5 {
                    display_name.truncate(available_width - 3);
                    display_name.push_str("...");
                }
            }

            let line_text = format!("{} {:width$} {:>15}", icon, display_name, size_str, width = available_width);
            ListItem::new(Line::from(line_text))
        })
        .collect();

    let mut list = List::new(items)
        .block(Block::default().borders(Borders::ALL).title(" Files "))
        .highlight_symbol(">> ");

    list = list.highlight_style(
        Style::default()
            .bg(Color::LightGreen)
            .fg(Color::Black)
            .add_modifier(Modifier::BOLD),
    );

    f.render_stateful_widget(list, chunks[1], &mut app.state);

    let info_text = if let Some(err) = &app.error_msg {
        format!("Error: {}", err)
    } else if app.scanning {
        "Scanning directories... (This may take a minute)".to_string()
    } else {
        if app.is_deep_search || app.is_hotspots_view {
            "q/Esc: Quit | d/Del: Delete | Enter/Right: Open | t/b: Top/Bottom | m: Hotspots".to_string()
        } else {
            "q/Esc: Quit | d/Del: Delete | Enter/Right: Open | Backspace/Left: Up | t/b: Top/Bottom | m: Hotspots".to_string()
        }
    };

    let footer = Paragraph::new(info_text)
        .block(Block::default().borders(Borders::ALL).style(Style::default().fg(Color::DarkGray)));
    f.render_widget(footer, chunks[2]);

    if app.show_delete_confirm {
        let block = Block::default().title(" Confirm Deletion ").borders(Borders::ALL);
        let text = if let Some(selected) = app.state.selected() {
            if let Some(item) = app.items.get(selected) {
                format!(
                    "Are you sure you want to permanently delete '{}'?\n\n(y/Enter to confirm, n/Esc to cancel)",
                    item.name
                )
            } else {
                "".to_string()
            }
        } else {
            "".to_string()
        };
        let paragraph = Paragraph::new(text)
            .block(block)
            .alignment(Alignment::Center)
            .wrap(Wrap { trim: true });

        let area = centered_rect(60, 20, f.size());
        f.render_widget(Clear, area);
        f.render_widget(paragraph, area);
    }
}

fn centered_rect(percent_x: u16, percent_y: u16, r: Rect) -> Rect {
    let popup_layout = Layout::default()
        .direction(Direction::Vertical)
        .constraints(
            [
                Constraint::Percentage((100 - percent_y) / 2),
                Constraint::Percentage(percent_y),
                Constraint::Percentage((100 - percent_y) / 2),
            ]
            .as_ref(),
        )
        .split(r);

    Layout::default()
        .direction(Direction::Horizontal)
        .constraints(
            [
                Constraint::Percentage((100 - percent_x) / 2),
                Constraint::Percentage(percent_x),
                Constraint::Percentage((100 - percent_x) / 2),
            ]
            .as_ref(),
        )
        .split(popup_layout[1])[1]
}
