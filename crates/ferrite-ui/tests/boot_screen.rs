//! Orjux 0.9.16-beta13: the owner's full-screen boot picture (FIMG format 2, 240 x 320, 256 colours) read back
//! through `ferrite_core::part` draws pixel for pixel, skips the logo animation and leaves no version/footer over the
//! picture; a slow step's note and a failed check still paint the bottom band. A separate test process: `part`'s
//! reader and mounted lengths are process-wide.

use ferrite_core::part;
use ferrite_ui::boot::{self, BootInfo, Check, State};
use ferrite_ui::fb::FrameBuffer;
use ferrite_ui::logo;
use std::sync::OnceLock;

const W: usize = 240;
const H: usize = 320;

static FILE: OnceLock<Vec<u8>> = OnceLock::new();

fn read(addr: u32, buf: &mut [u8]) -> bool {
    let f = FILE.get().unwrap();
    let start = part::SCREEN.slot.start as u64;
    for (i, d) in buf.iter_mut().enumerate() {
        let a = addr as u64 + i as u64;
        *d = if a >= start && a < start + f.len() as u64 { f[(a - start) as usize] } else { 0xFF };
    }
    true
}

/// 256 distinct RGB565 colours: colour i is (i << 7) | i | 1, so no two entries match and none is BG (0x0000).
fn palette() -> [u16; 256] {
    core::array::from_fn(|i| ((i as u16) << 7) | (i as u16) | 0x0001)
}

fn index(x: usize, y: usize) -> u8 {
    ((x * 3 + y * 5 + x * y / 7) & 0xFF) as u8
}

fn info<'a>(checks: &'a [Check], note: Option<&'a [u8]>) -> BootInfo<'a> {
    BootInfo { version: "v0.9.16-beta13", callsign: Some(b"bg7nzl"), line: Some(b"Hello"), owner: None, checks, note }
}

#[test]
fn the_full_screen_picture_mounts_and_draws_pixel_for_pixel() {
    let pal = palette();
    let mut body = Vec::with_capacity(512 + W * H);
    for c in &pal {
        body.extend_from_slice(&c.to_le_bytes());
    }
    for y in 0..H {
        for x in 0..W {
            body.push(index(x, y));
        }
    }
    let mut f = part::header_format(&part::SCREEN, part::FORMAT_SCREEN, ferrite_core::BUILD, &body).to_vec();
    f.extend_from_slice(&body);
    let _ = FILE.set(f);
    part::set_reader(read);
    part::mount();
    assert!(part::screen_ok(), "the full-screen picture mounted");
    assert!(!part::custom_ok(), "the old 112 px slot is empty");
    logo::set_custom(true);
    assert!(logo::screen());

    // The whole picture, row by row.
    let mut fb = FrameBuffer::new();
    logo::draw_screen(&mut fb, 0, H as i32);
    for y in 0..H {
        for x in 0..W {
            assert_eq!(fb.at(x as i32, y as i32), pal[index(x, y) as usize], "pixel {x},{y}");
        }
    }

    // Boot screen, checks fine: the picture and nothing over it (no version line, no footer, no note).
    let ok = [Check { label: "Flash", value: "", state: State::Ok }];
    let plain = info(&ok, None);
    let mut fb = FrameBuffer::new();
    boot::draw(&mut fb, &plain);
    let diff = (0..H).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x as i32, y as i32) != pal[index(x, y) as usize]).count();
    assert_eq!(diff, 0, "the boot screen is the picture alone");

    // frame() draws nothing: no logo animation over the owner's picture.
    let before = fb.px.clone();
    for t in [0, 400, 1000, 1300] {
        boot::frame(&mut fb, &plain, t);
    }
    assert_eq!(fb.px, before, "no animation frames over the picture");

    // update() with a slow step's note repaints the bottom band from the picture, then paints the note's line.
    let note = info(&ok, Some(b"Checking flash"));
    boot::update(&mut fb, &note);
    let (mut top, mut bottom) = (0, 0);
    for y in 0..H {
        for x in 0..W {
            if fb.at(x as i32, y as i32) != pal[index(x, y) as usize] {
                if y < 276 {
                    top += 1
                } else {
                    bottom += 1
                }
            }
        }
    }
    assert_eq!(top, 0, "the note leaves the picture above 276 untouched");
    assert!(bottom > 30, "the note paints in the bottom band: {bottom}");

    // A failed check: the picture stays, with the red line and "Any key: continue" in the bottom band.
    let bad = [Check { label: "Flash", value: "", state: State::Fail }];
    let fail = info(&bad, None);
    let mut fb = FrameBuffer::new();
    boot::draw(&mut fb, &fail);
    let above = (0..276).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x as i32, y as i32) != pal[index(x, y) as usize]).count();
    assert_eq!(above, 0, "a failed check keeps the picture above the lines");
    let lit = (276..320).flat_map(|y| (0..W).map(move |x| (x, y))).filter(|&(x, y)| fb.at(x as i32, y as i32) != pal[index(x, y) as usize]).count();
    assert!(lit > 50, "the failed line and the foot are drawn in the bottom band: {lit}");
}