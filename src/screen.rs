//! Where finished pixels go: the same few calls for X11 and Wayland.

use crate::canvas::Rect;
use crate::wayland;
use std::num::NonZeroU32;
use std::ops::{Deref, DerefMut};
use std::rc::Rc;
use winit::window::Window;

pub enum Surface {
    X11(softbuffer::Surface<Rc<Window>, Rc<Window>>),
    Wayland(wayland::Surface),
}

pub enum Buffer<'a> {
    X11(softbuffer::Buffer<'a, Rc<Window>, Rc<Window>>),
    Wayland(&'a mut wayland::Surface),
}

impl Surface {
    pub fn new(window: &Rc<Window>) -> Result<Surface, String> {
        if let Some(surface) = wayland::Surface::new(window) {
            return surface.map(Surface::Wayland);
        }
        softbuffer::Context::new(window.clone())
            .and_then(|context| softbuffer::Surface::new(&context, window.clone()))
            .map(Surface::X11)
            .map_err(|e| e.to_string())
    }

    pub fn buffer(&mut self, w: NonZeroU32, h: NonZeroU32) -> Option<Buffer<'_>> {
        match self {
            Surface::X11(s) => {
                s.resize(w, h).ok()?;
                s.buffer_mut().ok().map(Buffer::X11)
            }
            Surface::Wayland(s) => {
                s.resize(w.get() as usize, h.get() as usize);
                Some(Buffer::Wayland(s))
            }
        }
    }
}

impl Buffer<'_> {
    pub fn age(&self) -> u8 {
        match self {
            Buffer::X11(b) => b.age(),
            Buffer::Wayland(s) => s.age(),
        }
    }

    pub fn present(self, areas: &[Rect]) -> Result<(), String> {
        match self {
            Buffer::X11(b) => {
                let rects: Vec<_> = areas
                    .iter()
                    .filter_map(|r| {
                        Some(softbuffer::Rect {
                            x: r.x as u32,
                            y: r.y as u32,
                            width: NonZeroU32::new(r.w as u32)?,
                            height: NonZeroU32::new(r.h as u32)?,
                        })
                    })
                    .collect();
                b.present_with_damage(&rects).map_err(|e| e.to_string())
            }
            Buffer::Wayland(s) => s.present(areas),
        }
    }
}

impl Deref for Buffer<'_> {
    type Target = [u32];
    fn deref(&self) -> &[u32] {
        match self {
            Buffer::X11(b) => b,
            Buffer::Wayland(s) => s.shown(),
        }
    }
}

impl DerefMut for Buffer<'_> {
    fn deref_mut(&mut self) -> &mut [u32] {
        match self {
            Buffer::X11(b) => b,
            Buffer::Wayland(s) => s.pixels(),
        }
    }
}
