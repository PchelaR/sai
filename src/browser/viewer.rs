use std::env;
use std::io::{self, Read, Write};
use std::sync::mpsc::{self, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, prelude::BASE64_STANDARD};
use ratatui::crossterm::{
    cursor::{Hide, MoveTo, Show},
    event::{
        self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
        Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton, MouseEvent,
        MouseEventKind,
    },
    execute,
    terminal::{self, Clear, ClearType, EnterAlternateScreen, LeaveAlternateScreen},
};

use super::rfb::{self, Screen, Size, Update};

const TICK: Duration = Duration::from_millis(25);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const END_UPDATE: &[u8] = b"\x1b[?2026l";

#[derive(Clone, Copy)]
pub enum Graphics {
    Kitty,
    ITerm,
}

impl Graphics {
    pub fn detect() -> Result<Self> {
        ensure!(
            env::var_os("TMUX").is_none() && env::var_os("STY").is_none(),
            "open sai directly in a terminal with image support to use the VPS browser"
        );
        let program = env::var("TERM_PROGRAM").unwrap_or_default();
        let term = env::var("TERM").unwrap_or_default();
        match program.as_str() {
            "iTerm.app" => Ok(Self::ITerm),
            "ghostty" | "WezTerm" | "kitty" => Ok(Self::Kitty),
            _ if matches!(term.as_str(), "xterm-kitty" | "xterm-ghostty" | "wezterm") => {
                Ok(Self::Kitty)
            }
            _ => bail!(
                "the VPS browser needs a terminal with image support, such as iTerm2, Kitty, Ghostty or WezTerm"
            ),
        }
    }

    fn clear(self, out: &mut impl Write) -> io::Result<()> {
        match self {
            Self::Kitty => {
                delete_kitty_image(out, 1)?;
                delete_kitty_image(out, 2)
            }
            Self::ITerm => execute!(out, Clear(ClearType::All)),
        }
    }
}

struct Display {
    graphics: Graphics,
    browser: &'static str,
    layout: Option<(u16, u16, u16)>,
    kitty_image: Option<u8>,
}

impl Display {
    fn new(graphics: Graphics, browser: &'static str) -> Self {
        Self {
            graphics,
            browser,
            layout: None,
            kitty_image: None,
        }
    }

    fn draw(
        &mut self,
        out: &mut impl Write,
        image: &[u8],
        viewport: Viewport,
        size: Size,
    ) -> io::Result<()> {
        let (columns, rows) = viewport.fit(size);
        let layout = (viewport.columns, columns, rows);
        let encoded = BASE64_STANDARD.encode(image);
        let mut frame = Vec::with_capacity(encoded.len() + 256);
        frame.extend_from_slice(b"\x1b[?2026h");
        if self.layout != Some(layout) {
            let help = format!(
                "{} on VPS   F10: back to sai   F9: copy browser clipboard",
                self.browser
            );
            write!(
                frame,
                "\x1b[H\x1b[2K{}",
                &help[..help.len().min(usize::from(viewport.columns))]
            )?;
        }
        frame.extend_from_slice(b"\x1b[2;1H");
        match self.graphics {
            Graphics::ITerm => {
                if self.layout.is_some_and(|(_, old_columns, old_rows)| {
                    columns < old_columns || rows < old_rows
                }) {
                    frame.extend_from_slice(b"\x1b[J");
                }
                write!(
                    frame,
                    "\x1b]1337;MultipartFile=inline=1;width={columns};height={rows};preserveAspectRatio=0\x07"
                )?;
                for chunk in encoded.as_bytes().chunks(4096) {
                    frame.extend_from_slice(b"\x1b]1337;FilePart=");
                    frame.extend_from_slice(chunk);
                    frame.push(b'\x07');
                }
                frame.extend_from_slice(b"\x1b]1337;FileEnd\x07");
            }
            Graphics::Kitty => {
                let image_id = if self.kitty_image == Some(1) { 2 } else { 1 };
                let count = encoded.len().div_ceil(4096);
                for (index, chunk) in encoded.as_bytes().chunks(4096).enumerate() {
                    let more = u8::from(index + 1 < count);
                    if index == 0 {
                        write!(
                            frame,
                            "\x1b_Ga=T,f=100,q=2,i={image_id},C=1,c={columns},r={rows},m={more};"
                        )?;
                    } else {
                        write!(frame, "\x1b_Gm={more};")?;
                    }
                    frame.extend_from_slice(chunk);
                    frame.extend_from_slice(b"\x1b\\");
                }
                if let Some(previous) = self.kitty_image {
                    delete_kitty_image(&mut frame, previous)?;
                }
                self.kitty_image = Some(image_id);
            }
        }
        self.layout = Some(layout);
        frame.extend_from_slice(END_UPDATE);
        out.write_all(&frame)?;
        out.flush()
    }
}

fn delete_kitty_image(out: &mut impl Write, image_id: u8) -> io::Result<()> {
    write!(out, "\x1b_Ga=d,d=I,i={image_id},q=2;\x1b\\")
}

#[derive(Clone, Copy)]
pub struct Viewport {
    columns: u16,
    rows: u16,
    pixels: Size,
}

impl Viewport {
    pub fn read() -> Result<Self> {
        let (columns, rows) = terminal::size()?;
        ensure!(
            columns >= 2 && rows >= 4,
            "the terminal window is too small"
        );
        let pixels = terminal::window_size()
            .ok()
            .filter(|size| size.width > 0 && size.height > 0)
            .map_or(
                Size {
                    width: columns.saturating_mul(9),
                    height: rows.saturating_mul(18),
                },
                |size| Size {
                    width: size.width,
                    height: size.height,
                },
            );
        Ok(Self {
            columns,
            rows,
            pixels,
        })
    }

    pub fn browser_size(self) -> Size {
        Size {
            width: self.pixels.width.clamp(640, 1600),
            height: ((u32::from(self.pixels.height) * u32::from(self.rows - 2)
                / u32::from(self.rows)) as u16)
                .clamp(480, 1200),
        }
    }

    fn fit(self, size: Size) -> (u16, u16) {
        let max_rows = self.rows - 2;
        let horizontal = f64::from(self.pixels.width) / f64::from(size.width);
        let vertical = f64::from(self.pixels.height) * f64::from(max_rows)
            / (f64::from(self.rows) * f64::from(size.height));
        let scale = horizontal.min(vertical);
        let columns = (f64::from(self.columns) * f64::from(size.width) * scale
            / f64::from(self.pixels.width))
        .round() as u16;
        let rows = (f64::from(self.rows) * f64::from(size.height) * scale
            / f64::from(self.pixels.height))
        .round() as u16;
        (columns.clamp(1, self.columns), rows.clamp(1, max_rows))
    }
}

pub fn run<R: Read + Send + 'static>(
    graphics: Graphics,
    browser: &'static str,
    reader: R,
    writer: impl Write + Send + 'static,
) -> Result<()> {
    let _terminal = TerminalGuard::enter(graphics)?;
    let mut out = io::stdout().lock();
    execute!(out, MoveTo(0, 0))?;
    write!(out, "Connecting to {browser}...   F10: back to sai")?;
    out.flush()?;
    let Some((mut screen, mut writer)) = connect(reader, writer, browser)? else {
        return Ok(());
    };
    let size = screen.size();
    let (sender, updates) = mpsc::sync_channel(2);
    thread::spawn(move || {
        loop {
            let update = screen.update();
            let done = update.is_err();
            if sender.send(update).is_err() || done {
                break;
            }
        }
    });
    let mut display = Display::new(graphics, browser);
    let mut viewport = Viewport::read()?;
    let mut image = None;
    let mut input = Input::default();
    let mut clipboard = String::new();
    rfb::request(&mut writer, size, false)?;
    let first_frame = Instant::now();
    loop {
        match updates.try_recv() {
            Ok(Ok(Update::Frame(data))) => {
                if image.as_ref() != Some(&data) {
                    display.draw(&mut out, &data, viewport, size)?;
                    image = Some(data);
                }
                rfb::request(&mut writer, size, true)?;
            }
            Ok(Ok(Update::Clipboard(text))) => clipboard = text,
            Ok(Ok(Update::Bell)) | Err(TryRecvError::Empty) => (),
            Ok(Err(error)) => {
                return Err(error)
                    .with_context(|| format!("the {browser} session on the VPS ended"));
            }
            Err(TryRecvError::Disconnected) => bail!("lost the {browser} session on the VPS"),
        }
        ensure!(
            image.is_some() || first_frame.elapsed() < CONNECT_TIMEOUT,
            "{browser} did not send the first frame within {} seconds",
            CONNECT_TIMEOUT.as_secs()
        );
        if !event::poll(TICK)? {
            continue;
        }
        match event::read()? {
            Event::Key(key) if key.kind != KeyEventKind::Release => match key.code {
                KeyCode::F(10) => break,
                KeyCode::F(9) if !clipboard.is_empty() => {
                    let text = BASE64_STANDARD.encode(clipboard.trim());
                    write!(out, "\x1b]52;c;{text}\x07")?;
                    out.flush()?;
                }
                KeyCode::F(9) => (),
                _ => send_key(&mut writer, key)?,
            },
            Event::Mouse(mouse) => input.mouse(&mut writer, mouse, viewport.fit(size), size)?,
            Event::Resize(..) => {
                if let Ok(new_viewport) = Viewport::read() {
                    viewport = new_viewport;
                    if let Some(data) = &image {
                        display.draw(&mut out, data, viewport, size)?;
                    }
                }
            }
            Event::Paste(text) => {
                for character in text.chars().filter(|character| !character.is_control()) {
                    send_key(
                        &mut writer,
                        KeyEvent::new(KeyCode::Char(character), KeyModifiers::NONE),
                    )?;
                }
            }
            _ => (),
        }
    }
    Ok(())
}

fn connect<R: Read + Send + 'static, W: Write + Send + 'static>(
    reader: R,
    mut writer: W,
    browser: &str,
) -> Result<Option<(Screen<R>, W)>> {
    let (sender, result) = mpsc::channel();
    thread::spawn(move || {
        let screen = Screen::connect(reader, &mut writer).map(|screen| (screen, writer));
        sender.send(screen).ok();
    });
    let started = Instant::now();
    loop {
        match result.try_recv() {
            Ok(screen) => {
                return screen
                    .map(Some)
                    .with_context(|| format!("could not connect to {browser} on the VPS"));
            }
            Err(TryRecvError::Disconnected) => bail!("lost the connection to {browser} on the VPS"),
            Err(TryRecvError::Empty) => (),
        }
        if event::poll(TICK)?
            && let Event::Key(key) = event::read()?
            && key.kind != KeyEventKind::Release
            && key.code == KeyCode::F(10)
        {
            return Ok(None);
        }
        ensure!(
            started.elapsed() < CONNECT_TIMEOUT,
            "{browser} on the VPS did not respond within {} seconds",
            CONNECT_TIMEOUT.as_secs()
        );
    }
}

struct TerminalGuard(Graphics);

impl TerminalGuard {
    fn enter(graphics: Graphics) -> Result<Self> {
        terminal::enable_raw_mode()?;
        let guard = Self(graphics);
        execute!(
            io::stdout(),
            EnterAlternateScreen,
            EnableMouseCapture,
            EnableBracketedPaste,
            Hide
        )?;
        Ok(guard)
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        out.write_all(END_UPDATE).ok();
        self.0.clear(&mut out).ok();
        execute!(
            out,
            Show,
            DisableBracketedPaste,
            DisableMouseCapture,
            LeaveAlternateScreen
        )
        .ok();
        terminal::disable_raw_mode().ok();
    }
}

#[derive(Default)]
struct Input {
    buttons: u8,
}

impl Input {
    fn mouse(
        &mut self,
        writer: &mut impl Write,
        mouse: MouseEvent,
        area: (u16, u16),
        size: Size,
    ) -> io::Result<()> {
        let (columns, rows) = area;
        let within = mouse.column < columns && (1..=rows).contains(&mouse.row);
        if !within && self.buttons == 0 {
            return Ok(());
        }
        let x = position(mouse.column, columns, size.width);
        let y = position(mouse.row.saturating_sub(1), rows, size.height);
        let wheel = match mouse.kind {
            MouseEventKind::Down(button) => {
                self.buttons |= button_mask(button);
                0
            }
            MouseEventKind::Up(button) => {
                self.buttons &= !button_mask(button);
                0
            }
            MouseEventKind::ScrollUp => 8,
            MouseEventKind::ScrollDown => 16,
            MouseEventKind::ScrollLeft => 32,
            MouseEventKind::ScrollRight => 64,
            MouseEventKind::Drag(_) | MouseEventKind::Moved => 0,
        };
        if wheel != 0 {
            rfb::pointer(writer, x, y, self.buttons | wheel)?;
        }
        rfb::pointer(writer, x, y, self.buttons)
    }
}

fn position(cell: u16, cells: u16, pixels: u16) -> u16 {
    let cell = u32::from(cell.min(cells - 1));
    let cells = u32::from(cells);
    ((cell * u32::from(pixels) + u32::from(pixels) / 2) / cells) as u16
}

fn button_mask(button: MouseButton) -> u8 {
    match button {
        MouseButton::Left => 1,
        MouseButton::Middle => 2,
        MouseButton::Right => 4,
    }
}

fn send_key(writer: &mut impl Write, key: KeyEvent) -> io::Result<()> {
    let Some(symbol) = keysym(key.code) else {
        return Ok(());
    };
    let modifiers = [
        (KeyModifiers::SHIFT, 0xffe1),
        (KeyModifiers::CONTROL, 0xffe3),
        (KeyModifiers::ALT, 0xffe9),
        (KeyModifiers::SUPER, 0xffeb),
    ];
    let active = |modifier| {
        key.modifiers.contains(modifier)
            || (modifier == KeyModifiers::SHIFT && key.code == KeyCode::BackTab)
    };
    for (modifier, symbol) in modifiers {
        if active(modifier) {
            rfb::key(writer, symbol, true)?;
        }
    }
    rfb::key(writer, symbol, true)?;
    rfb::key(writer, symbol, false)?;
    for (modifier, symbol) in modifiers.into_iter().rev() {
        if active(modifier) {
            rfb::key(writer, symbol, false)?;
        }
    }
    Ok(())
}

fn keysym(code: KeyCode) -> Option<u32> {
    Some(match code {
        KeyCode::Char(character) if u32::from(character) <= 0xff => u32::from(character),
        KeyCode::Char(character) => 0x0100_0000 | u32::from(character),
        KeyCode::Backspace => 0xff08,
        KeyCode::Tab | KeyCode::BackTab => 0xff09,
        KeyCode::Enter => 0xff0d,
        KeyCode::Esc => 0xff1b,
        KeyCode::Home => 0xff50,
        KeyCode::Left => 0xff51,
        KeyCode::Up => 0xff52,
        KeyCode::Right => 0xff53,
        KeyCode::Down => 0xff54,
        KeyCode::PageUp => 0xff55,
        KeyCode::PageDown => 0xff56,
        KeyCode::End => 0xff57,
        KeyCode::Insert => 0xff63,
        KeyCode::Delete => 0xffff,
        KeyCode::F(number @ 1..=24) => 0xffbd + u32::from(number),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::{Display, END_UPDATE, Graphics, Size, Viewport};

    const SIZE: Size = Size {
        width: 800,
        height: 480,
    };
    const VIEWPORT: Viewport = Viewport {
        columns: 100,
        rows: 30,
        pixels: SIZE,
    };

    #[test]
    fn iterm_replaces_frames_without_erasing_the_picture() {
        let mut display = Display::new(Graphics::ITerm, "Firefox ESR");
        display
            .draw(&mut Vec::new(), b"old", VIEWPORT, SIZE)
            .unwrap();
        let mut frame = Vec::new();
        display.draw(&mut frame, b"new", VIEWPORT, SIZE).unwrap();
        let output = std::str::from_utf8(&frame).unwrap();
        assert!(output.starts_with("\x1b[?2026h\x1b[2;1H\x1b]1337;MultipartFile="));
        assert!(!output.contains("\x1b[J") && !output.contains("\x1b[2J"));
        assert!(frame.ends_with(END_UPDATE));
    }

    #[test]
    fn kitty_hides_the_previous_image_after_placing_the_next_one() {
        let mut display = Display::new(Graphics::Kitty, "Firefox ESR");
        display
            .draw(&mut Vec::new(), b"old", VIEWPORT, SIZE)
            .unwrap();
        let mut frame = Vec::new();
        display.draw(&mut frame, b"new", VIEWPORT, SIZE).unwrap();
        let output = std::str::from_utf8(&frame).unwrap();
        let new = output.find("a=T,f=100,q=2,i=2").unwrap();
        let delete = output.find("a=d,d=I,i=1").unwrap();
        assert!(new < delete);
        assert!(frame.ends_with(END_UPDATE));
    }
}
