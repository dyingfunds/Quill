//! What only Wayland needs: choosing it, and giving it pixels. X11 uses softbuffer for that, which cannot
//! do see-through windows on Wayland and may wait for a hidden window.

use crate::canvas::Rect;
use std::ffi::OsString;
use std::fs::File;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use wayland_backend::client::{Backend, ObjectId};
use wayland_client::globals::{registry_queue_init, GlobalListContents};
use wayland_client::protocol::{wl_buffer, wl_registry, wl_shm, wl_shm_pool, wl_surface};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use winit::raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
use winit::window::Window;

/// One on screen, one waiting to be, and one to draw in.
const BUFFERS: usize = 3;

/// Whether Wayland is asked for but nothing answers there, while X11 is an option. Happens when its variable
/// outlives the desktop it came from.
pub fn is_stale() -> bool {
    let var = |name| std::env::var_os(name).filter(|v: &OsString| !v.is_empty());
    if var("WAYLAND_SOCKET").is_some() || var("DISPLAY").is_none() {
        return false;
    }
    let Some(path) = socket(var("WAYLAND_DISPLAY"), var("XDG_RUNTIME_DIR")) else { return false };
    UnixStream::connect(path).is_err()
}

/// Where Wayland should be answering. An absolute name does not need the folder.
fn socket(display: Option<OsString>, dir: Option<OsString>) -> Option<PathBuf> {
    display.map(|d| PathBuf::from(dir.unwrap_or_default()).join(d))
}

/// libwayland's display, if that is what the window is on.
pub fn display(window: &Window) -> Option<*mut std::ffi::c_void> {
    match window.display_handle().ok()?.as_raw() {
        RawDisplayHandle::Wayland(h) => Some(h.display.as_ptr()),
        _ => None,
    }
}

struct Buffer {
    buffer: wl_buffer::WlBuffer,
    map: memmap2::MmapMut,
    size: (usize, usize),
    alpha: u32,
    free: Arc<AtomicBool>,
    /// What changed since this was last shown.
    missing: Vec<Rect>,
}

impl Drop for Buffer {
    fn drop(&mut self) {
        self.buffer.destroy();
    }
}

pub struct Surface {
    buffers: Vec<Buffer>,
    /// The latest frame, in full.
    pixels: Vec<u32>,
    size: (usize, usize),
    age: u8,
    alpha: u32,
    shm: wl_shm::WlShm,
    surface: wl_surface::WlSurface,
    queue: EventQueue<State>,
    _connection: Connection,
    /// Last, since the surface above is its.
    _window: Rc<Window>,
}

impl Surface {
    /// Nothing if the window is not on Wayland.
    pub fn new(window: &Rc<Window>) -> Option<Result<Surface, String>> {
        let display = display(window)?;
        let RawWindowHandle::Wayland(handle) = window.window_handle().ok()?.as_raw() else { return None };
        let make = || -> Result<Surface, Box<dyn std::error::Error>> {
            // Both belong to the window, which is kept for as long as they are used.
            let backend = unsafe { Backend::from_foreign_display(display.cast()) };
            let id = unsafe { ObjectId::from_ptr(wl_surface::WlSurface::interface(), handle.surface.as_ptr().cast()) }?;
            let connection = Connection::from_backend(backend);
            let (globals, queue) = registry_queue_init::<State>(&connection)?;
            Ok(Surface {
                buffers: vec![],
                pixels: vec![],
                size: (0, 0),
                age: 0,
                alpha: 255,
                shm: globals.bind(&queue.handle(), 1..=1, ())?,
                surface: wl_surface::WlSurface::from_id(&connection, id)?,
                queue,
                _connection: connection,
                _window: window.clone(),
            })
        };
        Some(make().map_err(|e| e.to_string()))
    }

    pub fn resize(&mut self, w: usize, h: usize) {
        if self.size != (w, h) {
            self.size = (w, h);
            self.age = 0;
            self.pixels.clear();
            self.pixels.resize(w * h, 0);
        }
    }

    /// 255 is solid.
    pub fn set_alpha(&mut self, alpha: u32) {
        self.alpha = alpha;
    }

    /// 0 if the pixels are not last frame's.
    pub fn age(&self) -> u8 {
        self.age
    }

    pub fn shown(&self) -> &[u32] {
        &self.pixels
    }

    pub fn pixels(&mut self) -> &mut [u32] {
        &mut self.pixels
    }

    /// Shows what changed in the pixels. Never waits: fails if every buffer is in use, to be tried again later.
    pub fn present(&mut self, areas: &[Rect]) -> Result<(), String> {
        self.age = 1;
        self.queue.dispatch_pending(&mut State).map_err(|e| e.to_string())?;
        let (size, alpha) = (self.size, self.alpha);
        // Old ones are let go of once they are off the screen.
        self.buffers.retain(|b| (b.size == size && b.alpha == alpha) || !b.free.load(Ordering::Acquire));
        for b in &mut self.buffers {
            b.missing.extend(areas);
            if b.missing.len() > 64 {
                b.missing = vec![b.missing.iter().fold(Rect::default(), |a, r| if a.empty() { *r } else { a.union(*r) })];
            }
        }
        let usable = |b: &Buffer| b.size == size && b.alpha == alpha && b.free.load(Ordering::Acquire);
        let i = match self.buffers.iter().position(usable) {
            Some(i) => i,
            None if self.buffers.iter().filter(|b| b.size == size && b.alpha == alpha).count() >= BUFFERS => {
                return Err("every buffer is in use".into());
            }
            None => {
                let made = self.buffer().map_err(|e| e.to_string())?;
                self.buffers.push(made);
                self.buffers.len() - 1
            }
        };
        let b = &mut self.buffers[i];
        // Page-aligned and exactly this long, so it is as good as a slice of pixels.
        let (_, map, _) = unsafe { b.map.align_to_mut::<u32>() };
        for r in b.missing.drain(..) {
            copy(map, &self.pixels, size, r, alpha);
        }
        b.free.store(false, Ordering::Release);
        self.surface.attach(Some(&b.buffer), 0, 0);
        for r in areas {
            if self.surface.version() >= 4 {
                self.surface.damage_buffer(r.x, r.y, r.w, r.h);
            } else {
                // Older ones measure this differently.
                self.surface.damage(0, 0, i32::MAX, i32::MAX);
            }
        }
        self.surface.commit();
        Ok(())
    }

    fn buffer(&self) -> std::io::Result<Buffer> {
        let (w, h) = self.size;
        let bytes = i32::try_from(w * h * 4).map_err(std::io::Error::other)?;
        let file = File::from(rustix::fs::memfd_create("quill", rustix::fs::MemfdFlags::CLOEXEC)?);
        file.set_len(bytes as u64)?;
        // Nobody else writes to it, and it never shrinks.
        let map = unsafe { memmap2::MmapMut::map_mut(&file)? };
        let qh = self.queue.handle();
        let free = Arc::new(AtomicBool::new(true));
        let format = if self.alpha < 255 { wl_shm::Format::Argb8888 } else { wl_shm::Format::Xrgb8888 };
        let pool = self.shm.create_pool(file.as_fd(), bytes, &qh, ());
        let buffer = pool.create_buffer(0, w as i32, h as i32, w as i32 * 4, format, &qh, free.clone());
        pool.destroy();
        Ok(Buffer { buffer, map, size: self.size, alpha: self.alpha, free, missing: vec![Rect::new(0, 0, w as i32, h as i32)] })
    }
}

/// Copies an area, making it see-through on the way. Wayland wants colors already multiplied by their alpha.
fn copy(to: &mut [u32], from: &[u32], size: (usize, usize), r: Rect, alpha: u32) {
    let r = r.intersect(Rect::new(0, 0, size.0 as i32, size.1 as i32));
    if r.empty() {
        return;
    }
    for y in r.y as usize..r.bottom() as usize {
        let row = y * size.0 + r.x as usize..y * size.0 + r.right() as usize;
        for (to, from) in to[row.clone()].iter_mut().zip(&from[row]) {
            *to = fade(*from, alpha).to_le();
        }
    }
}

fn fade(c: u32, alpha: u32) -> u32 {
    if alpha >= 255 {
        return c | 0xff000000;
    }
    let part = |shift: u32| ((c >> shift & 255) * alpha + 127) / 255 << shift;
    alpha << 24 | part(16) | part(8) | part(0)
}

struct State;

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(_: &mut State, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(_: &mut State, _: &wl_shm::WlShm, _: wl_shm::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(_: &mut State, _: &wl_shm_pool::WlShmPool, _: wl_shm_pool::Event, _: &(), _: &Connection, _: &QueueHandle<State>) {}
}

impl Dispatch<wl_buffer::WlBuffer, Arc<AtomicBool>> for State {
    fn event(_: &mut State, _: &wl_buffer::WlBuffer, event: wl_buffer::Event, free: &Arc<AtomicBool>, _: &Connection, _: &QueueHandle<State>) {
        if let wl_buffer::Event::Release = event {
            free.store(true, Ordering::Release);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn see_through_colors_are_already_multiplied() {
        assert_eq!(fade(0x123456, 255), 0xff123456);
        assert_eq!(fade(0xffffff, 128), 0x80808080);
        assert_eq!(fade(0x000000, 77), 0x4d000000);
        for alpha in 0..=255 {
            let c = fade(0xff8001, alpha);
            assert!([c >> 16 & 255, c >> 8 & 255, c & 255].iter().all(|p| *p <= c >> 24), "{alpha}");
        }
    }

    #[test]
    fn only_the_area_is_copied_and_never_out_of_bounds() {
        let from = vec![0x112233; 12];
        for r in [Rect::new(1, 1, 2, 1), Rect::new(-5, -5, 100, 100), Rect::new(3, 2, 9, 9), Rect::new(9, 9, 1, 1), Rect::new(0, 0, 0, 0)] {
            let mut to = vec![0; 12];
            copy(&mut to, &from, (4, 3), r, 255);
            for (i, p) in to.iter().enumerate() {
                let inside = r.contains((i % 4) as i32, (i / 4) as i32);
                assert_eq!(*p, if inside { 0xff112233 } else { 0 }, "{r:?} {i}");
            }
        }
    }

    #[test]
    fn finds_where_wayland_answers() {
        let os = |s: &str| Some(OsString::from(s));
        assert_eq!(socket(None, os("/run/user/1")), None);
        assert_eq!(socket(os("wayland-0"), os("/run/user/1")), Some("/run/user/1/wayland-0".into()));
        assert_eq!(socket(os("/tmp/way"), os("/run/user/1")), Some("/tmp/way".into()));
    }
}
