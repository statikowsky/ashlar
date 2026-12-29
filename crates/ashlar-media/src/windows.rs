//! Media Foundation. GPUI has no way to show a video texture on Windows, so
//! a worker thread copies each frame to the memory. The thread owns the media
//! engine; the app only sends it orders and reads the last status.

use std::cell::Cell;
use std::os::windows::ffi::OsStrExt;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::Duration;

use windows::Win32::Foundation::{E_POINTER, HMODULE, RECT, S_OK};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D10::ID3D10Multithread;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_FLAG, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Media::MediaFoundation::{
    CLSID_MFMediaEngineClassFactory, IMFDXGIDeviceManager, IMFMediaEngine,
    IMFMediaEngineClassFactory, IMFMediaEngineNotify, IMFMediaEngineNotify_Impl,
    MF_MEDIA_ENGINE_CALLBACK, MF_MEDIA_ENGINE_DXGI_MANAGER, MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
    MF_VERSION, MFCreateAttributes, MFCreateDXGIDeviceManager, MFSTARTUP_FULL, MFShutdown,
    MFStartup,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::core::{BSTR, Interface, implement};

use crate::{Play, Source, Status};

/// The copy of a larger frame is too slow, and few screens show it.
const MAX_SIDE: u32 = 1920;
/// How often the thread looks for a new frame.
const TICK: Duration = Duration::from_millis(4);
/// The same, when nothing plays or loads.
const REST: Duration = Duration::from_millis(100);
/// The states of the media engine, as in HTML.
const HAS_THIS_FRAME: u16 = 2;
const HAS_NEXT_FRAMES: u16 = 3;

/// A picture of the video, with 4 bytes for each pixel.
#[derive(Clone, Debug)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

enum Order {
    Play,
    Pause,
    Seek(f64),
    Mute(bool),
}

/// What the thread tells the app.
struct News {
    status: Status,
    frame: Option<Frame>,
    /// The number of the orders that the engine followed.
    done: u64,
}

pub struct Player {
    orders: Sender<Order>,
    news: Arc<Mutex<News>>,
    sent: u64,
    plays: bool,
    /// The place of the last seek, and the number of this order.
    goal: Cell<Option<(f64, u64)>>,
}

fn lock(news: &Mutex<News>) -> MutexGuard<'_, News> {
    news.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl Player {
    pub fn open(source: &Source) -> Result<Self, String> {
        let address: Vec<u16> = match source {
            Source::File(path) => path.as_os_str().encode_wide().collect(),
            Source::Web(url) => url.encode_utf16().collect(),
            Source::Page(_) => return Err("Ashlar cannot show this page on Windows".into()),
        };
        let news = Arc::new(Mutex::new(News {
            status: Status {
                waits: true,
                ..Status::default()
            },
            frame: None,
            done: 0,
        }));
        let (orders, receiver) = channel();
        let shared = news.clone();
        thread::Builder::new()
            .name("media".into())
            .spawn(move || {
                if let Err(error) = work(&BSTR::from_wide(&address), &receiver, &shared) {
                    let mut news = lock(&shared);
                    news.status.error = Some(error.message());
                    news.status.waits = false;
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            orders,
            news,
            sent: 0,
            plays: false,
            goal: Cell::new(None),
        })
    }

    fn send(&mut self, order: Order) {
        self.sent += 1;
        // The thread ends only after an error, which is in the status.
        let _ = self.orders.send(order);
    }
}

impl Play for Player {
    fn status(&self) -> Status {
        let news = lock(&self.news);
        let mut status = news.status.clone();
        if let Some((time, order)) = self.goal.get() {
            if news.done >= order {
                self.goal.set(None);
            } else if status.error.is_none() {
                (status.time, status.waits, status.ended) = (time, true, false);
            }
        }
        // The engine follows an order a moment later.
        let ended = status.ended && news.done >= self.sent;
        status.ended = ended;
        status.plays = self.plays && !ended && status.error.is_none();
        status
    }

    fn new_frame(&mut self) -> Option<Frame> {
        lock(&self.news).frame.take()
    }

    fn play(&mut self) {
        if self.status().ended {
            self.seek(0.0);
        }
        self.plays = true;
        self.send(Order::Play);
    }

    fn pause(&mut self) {
        self.plays = false;
        self.send(Order::Pause);
    }

    fn seek(&mut self, time: f64) {
        let length = lock(&self.news).status.length;
        let time = time.clamp(0.0, length.unwrap_or(f64::MAX));
        self.send(Order::Seek(time));
        self.goal.set(Some((time, self.sent)));
    }

    fn set_muted(&mut self, muted: bool) {
        self.send(Order::Mute(muted));
    }
}

/// Media Foundation and COM, for the life of the thread.
struct System;

impl System {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: `drop` has the opposite calls, on the same thread.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            let system = Self;
            MFStartup(MF_VERSION, MFSTARTUP_FULL)?;
            Ok(system)
        }
    }
}

impl Drop for System {
    fn drop(&mut self) {
        // SAFETY: see `start`. All objects of this thread are gone.
        unsafe {
            let _ = MFShutdown();
            CoUninitialize();
        }
    }
}

struct Engine {
    engine: IMFMediaEngine,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    /// The engine draws on the first one, and the processor reads the other.
    textures: Option<(ID3D11Texture2D, ID3D11Texture2D, (u32, u32))>,
    /// The engine finds its device with it.
    _manager: IMFDXGIDeviceManager,
}

impl Engine {
    fn new(address: &BSTR) -> windows::core::Result<Self> {
        // SAFETY: each pointer is to a value that lives through its call, and
        // the attributes have the types that the documentation gives.
        unsafe {
            let (device, context) = match device(D3D_DRIVER_TYPE_HARDWARE, true) {
                Ok(device) => device,
                // For example, a virtual computer.
                Err(_) => device(D3D_DRIVER_TYPE_WARP, false)?,
            };
            let _ = device
                .cast::<ID3D10Multithread>()?
                .SetMultithreadProtected(true);
            let (mut token, mut manager) = (0, None);
            MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
            let manager = manager.ok_or(E_POINTER)?;
            manager.ResetDevice(&device, token)?;
            let mut attributes = None;
            MFCreateAttributes(&mut attributes, 3)?;
            let attributes = attributes.ok_or(E_POINTER)?;
            let listener: IMFMediaEngineNotify = Listener.into();
            attributes.SetUnknown(&MF_MEDIA_ENGINE_CALLBACK, &listener)?;
            attributes.SetUnknown(&MF_MEDIA_ENGINE_DXGI_MANAGER, &manager)?;
            attributes.SetUINT32(
                &MF_MEDIA_ENGINE_VIDEO_OUTPUT_FORMAT,
                DXGI_FORMAT_B8G8R8A8_UNORM.0 as u32,
            )?;
            let factory: IMFMediaEngineClassFactory =
                CoCreateInstance(&CLSID_MFMediaEngineClassFactory, None, CLSCTX_INPROC_SERVER)?;
            let engine = factory.CreateInstance(0, &attributes)?;
            engine.SetSource(address)?;
            Ok(Self {
                engine,
                device,
                context,
                textures: None,
                _manager: manager,
            })
        }
    }

    fn status(&self, seeks: bool) -> Status {
        // SAFETY: the engine lives, and its functions accept calls at all
        // times.
        unsafe {
            let engine = &self.engine;
            let error = engine.GetError().ok().map(|error| {
                let error = error.GetExtendedErrorCode().err();
                let text = error.map(|error| error.message()).unwrap_or_default();
                if text.is_empty() {
                    "Windows cannot play this file".into()
                } else {
                    text
                }
            });
            let (state, plays) = (engine.GetReadyState(), !engine.IsPaused().as_bool());
            let ended = engine.IsEnded().as_bool();
            let needs = if plays && !ended {
                HAS_NEXT_FRAMES
            } else {
                HAS_THIS_FRAME
            };
            let length = engine.GetDuration();
            Status {
                size: self.size(),
                length: (length.is_finite() && length > 0.0).then_some(length),
                time: engine.GetCurrentTime().max(0.0),
                plays,
                waits: error.is_none() && (seeks || state < needs),
                ended,
                error,
            }
        }
    }

    fn size(&self) -> Option<(u32, u32)> {
        let (mut width, mut height) = (0, 0);
        // SAFETY: as in `status`.
        unsafe {
            if !self.engine.HasVideo().as_bool() {
                return None;
            }
            self.engine
                .GetNativeVideoSize(Some(&mut width), Some(&mut height))
                .ok()?;
        }
        (width > 0 && height > 0).then_some((width, height))
    }

    fn new_frame(&mut self) -> windows::core::Result<Option<Frame>> {
        let Some(size) = self.size() else {
            return Ok(None);
        };
        // SAFETY: the pointers are to values that live through their calls.
        // The copy reads `height` rows of `width` pixels from a texture of
        // this size, before `Unmap`.
        unsafe {
            let mut time = 0;
            // The usual function of the crate does not tell "no new frame".
            let tick = Interface::vtable(&self.engine).OnVideoStreamTick;
            if tick(Interface::as_raw(&self.engine), &mut time) != S_OK {
                return Ok(None);
            }
            let (target, copy, (width, height)) = self.textures(size)?;
            let place = RECT {
                left: 0,
                top: 0,
                right: width as i32,
                bottom: height as i32,
            };
            self.engine
                .TransferVideoFrame(&target, None, &place, None)?;
            self.context.CopyResource(&copy, &target);
            let mut data = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut data))?;
            let row = width as usize * 4;
            let mut bgra = Vec::with_capacity(row * height as usize);
            for index in 0..height as usize {
                let start = data.pData.cast::<u8>().add(index * data.RowPitch as usize);
                bgra.extend_from_slice(std::slice::from_raw_parts(start, row));
            }
            self.context.Unmap(&copy, 0);
            for pixel in bgra.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
            Ok(Some(Frame {
                width,
                height,
                bgra,
            }))
        }
    }

    /// The two textures for a video of this size.
    fn textures(
        &mut self,
        (width, height): (u32, u32),
    ) -> windows::core::Result<(ID3D11Texture2D, ID3D11Texture2D, (u32, u32))> {
        let scale = f64::from(MAX_SIDE) / f64::from(width.max(height));
        let scaled = |side: u32| (f64::from(side) * scale.min(1.0)).round().max(1.0) as u32;
        let size = (scaled(width), scaled(height));
        if let Some(textures) = self.textures.as_ref().filter(|(.., old)| *old == size) {
            return Ok(textures.clone());
        }
        let target = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            ..Default::default()
        };
        let copy = D3D11_TEXTURE2D_DESC {
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            ..target
        };
        let create = |kind: &D3D11_TEXTURE2D_DESC| {
            let mut texture = None;
            // SAFETY: both pointers are to values that live through the call.
            unsafe {
                self.device
                    .CreateTexture2D(kind, None, Some(&mut texture))?;
            }
            texture.ok_or(windows::core::Error::from(E_POINTER))
        };
        let textures = (create(&target)?, create(&copy)?, size);
        self.textures = Some(textures.clone());
        Ok(textures)
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        // SAFETY: nothing uses the engine after this.
        unsafe {
            let _ = self.engine.Shutdown();
        }
    }
}

fn device(
    kind: D3D_DRIVER_TYPE,
    video: bool,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT;
    if video {
        flags = D3D11_CREATE_DEVICE_FLAG(flags.0 | D3D11_CREATE_DEVICE_VIDEO_SUPPORT.0);
    }
    let (mut device, mut context) = (None, None);
    // SAFETY: the pointers are to values that live through the call.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((device.ok_or(E_POINTER)?, context.ok_or(E_POINTER)?))
}

/// The engine wants a listener, but `work` reads the state of the engine.
#[implement(IMFMediaEngineNotify)]
struct Listener;

impl IMFMediaEngineNotify_Impl for Listener_Impl {
    fn EventNotify(&self, _: u32, _: usize, _: u32) -> windows::core::Result<()> {
        Ok(())
    }
}

/// The thread: it follows the orders, and it looks for new frames.
fn work(address: &BSTR, orders: &Receiver<Order>, news: &Mutex<News>) -> windows::core::Result<()> {
    let _system = System::start()?;
    let mut engine = Engine::new(address)?;
    let (mut done, mut next, mut busy) = (0, None, true);
    loop {
        let first = if busy {
            thread::sleep(TICK);
            match orders.try_recv() {
                Ok(order) => Some(order),
                Err(TryRecvError::Empty) => None,
                // The app dropped the player.
                Err(TryRecvError::Disconnected) => return Ok(()),
            }
        } else {
            match orders.recv_timeout(REST) {
                Ok(order) => Some(order),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
        };
        // SAFETY: the engine lives, and its functions accept calls at all
        // times.
        unsafe {
            for order in first.into_iter().chain(orders.try_iter()) {
                done += 1;
                match order {
                    Order::Play => engine.engine.Play()?,
                    Order::Pause => engine.engine.Pause()?,
                    Order::Mute(muted) => engine.engine.SetMuted(muted)?,
                    // Only the last place counts.
                    Order::Seek(time) => next = Some(time),
                }
            }
            let ready = engine.engine.GetReadyState() >= HAS_THIS_FRAME;
            let mut seeks = engine.engine.IsSeeking().as_bool();
            if ready
                && !seeks
                && let Some(time) = next.take()
            {
                engine.engine.SetCurrentTime(time)?;
                seeks = true;
            }
            let status = engine.status(seeks);
            let failed = status.error.is_some();
            busy = !failed && (status.waits || !engine.engine.IsPaused().as_bool());
            let frame = if failed { None } else { engine.new_frame()? };
            let mut news = lock(news);
            news.status = status;
            if frame.is_some() {
                news.frame = frame;
            }
            if !seeks && next.is_none() {
                news.done = done;
            }
        }
    }
}
