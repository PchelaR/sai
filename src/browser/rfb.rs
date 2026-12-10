use std::io::{self, Read, Write};

use anyhow::{Result, bail, ensure};

const VERSION: &[u8; 12] = b"RFB 003.008\n";
const MAX_CLIPBOARD: usize = 64 * 1024;

#[derive(Clone, Copy)]
pub struct Size {
    pub width: u16,
    pub height: u16,
}

pub enum Update {
    Frame(Vec<u8>),
    Clipboard(String),
    Bell,
}

pub struct Screen<R> {
    reader: R,
    size: Size,
    pixels: Vec<u8>,
    row: Vec<u8>,
}

impl<R: Read> Screen<R> {
    pub fn connect(mut reader: R, writer: &mut impl Write) -> Result<Self> {
        ensure!(
            read::<12>(&mut reader)? == *VERSION,
            "unsupported VNC version"
        );
        writer.write_all(VERSION)?;
        let count = read::<1>(&mut reader)?[0];
        ensure!(count > 0, "the VNC server rejected the connection");
        let mut methods = vec![0; usize::from(count)];
        reader.read_exact(&mut methods)?;
        ensure!(methods.contains(&1), "unsupported VNC security type");
        writer.write_all(&[1])?;
        ensure!(read::<4>(&mut reader)? == [0; 4], "VNC handshake failed");
        writer.write_all(&[0])?;
        let init = read::<24>(&mut reader)?;
        let size = Size {
            width: u16::from_be_bytes([init[0], init[1]]),
            height: u16::from_be_bytes([init[2], init[3]]),
        };
        ensure!(
            (1..=2048).contains(&size.width) && (1..=1536).contains(&size.height),
            "invalid VNC display dimensions"
        );
        let length = u32::from_be_bytes(init[20..24].try_into()?);
        ensure!(length <= 4096, "invalid VNC display name");
        reader.read_exact(&mut vec![0; length as usize])?;
        writer.write_all(&[
            0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
        ])?;
        writer.write_all(&[2, 0, 0, 1, 0, 0, 0, 0])?;
        let pixels = vec![0; usize::from(size.width) * usize::from(size.height) * 3];
        let row = vec![0; usize::from(size.width) * 4];
        Ok(Self {
            reader,
            size,
            pixels,
            row,
        })
    }

    pub fn size(&self) -> Size {
        self.size
    }

    pub fn update(&mut self) -> Result<Update> {
        match read::<1>(&mut self.reader)?[0] {
            0 => {
                let [_, high, low] = read::<3>(&mut self.reader)?;
                for _ in 0..u16::from_be_bytes([high, low]) {
                    self.rectangle()?;
                }
                let mut bytes = Vec::new();
                let mut encoder =
                    png::Encoder::new(&mut bytes, self.size.width.into(), self.size.height.into());
                encoder.set_color(png::ColorType::Rgb);
                encoder.set_compression(png::Compression::Fast);
                let mut png = encoder.write_header()?;
                png.write_image_data(&self.pixels)?;
                png.finish()?;
                Ok(Update::Frame(bytes))
            }
            2 => Ok(Update::Bell),
            3 => {
                let header = read::<7>(&mut self.reader)?;
                let length = u32::from_be_bytes(header[3..7].try_into()?) as usize;
                ensure!(length <= MAX_CLIPBOARD, "invalid VNC clipboard size");
                let mut text = vec![0; length];
                self.reader.read_exact(&mut text)?;
                Ok(Update::Clipboard(
                    text.into_iter().map(char::from).collect(),
                ))
            }
            message => bail!("unsupported VNC message {message}"),
        }
    }

    fn rectangle(&mut self) -> Result<()> {
        let header = read::<12>(&mut self.reader)?;
        let [x, y, width, height] = std::array::from_fn(|index| {
            let index = index * 2;
            u16::from_be_bytes([header[index], header[index + 1]])
        });
        ensure!(
            header[8..] == [0; 4]
                && x <= self.size.width
                && y <= self.size.height
                && width <= self.size.width - x
                && height <= self.size.height - y,
            "invalid VNC framebuffer rectangle"
        );
        let row = &mut self.row[..usize::from(width) * 4];
        for line in y..y + height {
            self.reader.read_exact(row)?;
            let start = (usize::from(line) * usize::from(self.size.width) + usize::from(x)) * 3;
            let end = start + usize::from(width) * 3;
            let (pixels, _) = self.pixels[start..end].as_chunks_mut::<3>();
            let (colors, _) = row.as_chunks::<4>();
            for (pixel, &[blue, green, red, _]) in pixels.iter_mut().zip(colors) {
                *pixel = [red, green, blue];
            }
        }
        Ok(())
    }
}

pub fn request(writer: &mut impl Write, size: Size, incremental: bool) -> io::Result<()> {
    let [width_hi, width_lo] = size.width.to_be_bytes();
    let [height_hi, height_lo] = size.height.to_be_bytes();
    writer.write_all(&[
        3,
        u8::from(incremental),
        0,
        0,
        0,
        0,
        width_hi,
        width_lo,
        height_hi,
        height_lo,
    ])
}

pub fn key(writer: &mut impl Write, symbol: u32, pressed: bool) -> io::Result<()> {
    let [a, b, c, d] = symbol.to_be_bytes();
    writer.write_all(&[4, u8::from(pressed), 0, 0, a, b, c, d])
}

pub fn pointer(writer: &mut impl Write, x: u16, y: u16, buttons: u8) -> io::Result<()> {
    let [x_hi, x_lo] = x.to_be_bytes();
    let [y_hi, y_lo] = y.to_be_bytes();
    writer.write_all(&[5, buttons, x_hi, x_lo, y_hi, y_lo])
}

fn read<const N: usize>(reader: &mut impl Read) -> io::Result<[u8; N]> {
    let mut data = [0; N];
    reader.read_exact(&mut data)?;
    Ok(data)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{Screen, Update, VERSION};

    fn server_init() -> Vec<u8> {
        let mut data = VERSION.to_vec();
        data.extend_from_slice(&[1, 1, 0, 0, 0, 0]);
        data.extend_from_slice(&[0, 2, 0, 1]);
        data.extend_from_slice(&[0; 20]);
        data
    }

    #[test]
    fn decodes_incremental_rectangles_and_clipboard() {
        let mut data = server_init();
        data.extend_from_slice(&[0, 0, 0, 1, 0, 0, 0, 0, 0, 2, 0, 1, 0, 0, 0, 0]);
        data.extend_from_slice(&[3, 2, 1, 0, 6, 5, 4, 0]);
        data.extend_from_slice(&[0, 0, 0, 1, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0]);
        data.extend_from_slice(&[9, 8, 7, 0]);
        data.extend_from_slice(b"\x03\x00\x00\x00\x00\x00\x00\x04code");
        let mut requests = Vec::new();
        let mut screen = Screen::connect(data.as_slice(), &mut requests).unwrap();
        assert_eq!(&requests[..14], b"RFB 003.008\n\x01\x00");
        assert!(matches!(screen.update().unwrap(), Update::Frame(_)));
        let Update::Frame(frame) = screen.update().unwrap() else {
            panic!("expected the updated frame");
        };
        let mut reader = png::Decoder::new(Cursor::new(frame)).read_info().unwrap();
        let mut pixels = [0; 6];
        reader.next_frame(&mut pixels).unwrap();
        assert_eq!(pixels, [1, 2, 3, 7, 8, 9]);
        assert!(matches!(screen.update().unwrap(), Update::Clipboard(text) if text == "code"));
    }

    #[test]
    fn rejects_rectangles_outside_the_display() {
        let mut data = server_init();
        data.extend_from_slice(&[0, 0, 0, 1, 0, 2, 0, 0, 0, 1, 0, 1, 0, 0, 0, 0]);
        let mut screen = Screen::connect(data.as_slice(), &mut Vec::new()).unwrap();
        assert!(screen.update().is_err());
    }
}
