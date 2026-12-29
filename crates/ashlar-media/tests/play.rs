//! Plays real files. The files are two seconds long: one second red, and one
//! second blue. No sound comes out.

use std::path::Path;
use std::time::{Duration, Instant};

use ashlar_media::{Frame, Play, Source, Status, open};

fn main() {
    let tests: &[(&str, fn())] = &[
        ("a_video_plays_to_its_end", a_video_plays_to_its_end),
        ("a_seek_shows_the_right_frame", a_seek_shows_the_right_frame),
        (
            "a_video_on_its_side_stands_up",
            a_video_on_its_side_stands_up,
        ),
        ("a_sound_file_has_no_picture", a_sound_file_has_no_picture),
        (
            "a_damaged_file_gives_an_error",
            a_damaged_file_gives_an_error,
        ),
        #[cfg(target_os = "macos")]
        ("a_web_view_plays_a_file", web::a_web_view_plays_a_file),
        #[cfg(target_os = "macos")]
        ("a_page_keeps_its_controls", web::a_page_keeps_its_controls),
        #[cfg(target_os = "macos")]
        ("a_page_can_be_missing", web::a_page_can_be_missing),
    ];
    for (name, test) in tests {
        test();
        println!("test {name} ... ok");
    }
}

fn file(name: &str) -> Box<dyn Play> {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let mut player = open(&Source::File(folder.join(name))).unwrap();
    player.set_muted(true);
    player
}

/// Lets the system work, until `done` gives a value.
fn wait<T>(player: &mut dyn Play, mut done: impl FnMut(&mut dyn Play, Status) -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        pump();
        let status = player.status();
        if let Some(value) = done(player, status.clone()) {
            return value;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "{status:?}");
    }
}

fn ready(_: &mut dyn Play, status: Status) -> Option<Status> {
    assert_eq!(status.error, None);
    (!status.waits).then_some(status)
}

fn a_video_plays_to_its_end() {
    let mut player = file("colors.mp4");
    let status = wait(&mut *player, ready);
    assert_eq!(status.size, Some((192, 108)));
    assert!((status.length.unwrap() - 2.0).abs() < 0.1, "{status:?}");
    assert!(!status.plays);
    player.play();
    let start = Instant::now();
    let mut colors = Vec::new();
    wait(&mut *player, |player, status| {
        colors.extend(player.new_frame().map(|frame| color(&frame)));
        status.ended.then_some(())
    });
    let time = start.elapsed().as_secs_f32();
    assert!((1.7..4.0).contains(&time), "{time} s");
    // 25 frames in one second.
    assert!((40..=55).contains(&colors.len()), "{} frames", colors.len());
    is_near(colors[0], [255, 0, 0]);
    is_near(*colors.last().unwrap(), [0, 0, 255]);

    // Again from the start.
    player.play();
    let frame = wait(&mut *player, |player, status| {
        player.new_frame().filter(|_| !status.waits)
    });
    is_near(color(&frame), [255, 0, 0]);
    player.pause();
    assert!(!player.status().plays);
}

fn a_seek_shows_the_right_frame() {
    let mut player = file("colors.mp4");
    wait(&mut *player, ready);
    // As a drag on the timeline: only the last place counts.
    for step in 0..40 {
        player.seek(f64::from(step) * 0.04);
        assert!((player.status().time - f64::from(step) * 0.04).abs() < 0.05);
    }
    wait(&mut *player, |player, status| {
        let blue = player
            .new_frame()
            .is_some_and(|frame| color(&frame)[2] > 200);
        assert!(!status.plays);
        (blue && (status.time - 1.56).abs() < 0.05).then_some(())
    });
}

fn a_video_on_its_side_stands_up() {
    let mut player = file("turned.mp4");
    wait(&mut *player, ready);
    player.play();
    let size = wait(&mut *player, |player, _| {
        player.new_frame().map(|frame| size(&frame))
    });
    assert_eq!(size, (108, 192));
    assert_eq!(player.status().size, Some((108, 192)));
}

fn a_sound_file_has_no_picture() {
    // Windows needs its "Web Media Extensions" for OGG.
    let files: &[&str] = match cfg!(windows) {
        true => &["tone.mp3"],
        false => &["tone.mp3", "tone.ogg"],
    };
    for name in files {
        let mut player = file(name);
        let status = wait(&mut *player, ready);
        assert_eq!(status.size, None);
        assert!((status.length.unwrap() - 2.0).abs() < 0.2, "{status:?}");
        player.play();
        wait(&mut *player, |player, status| {
            assert!(player.new_frame().is_none());
            (status.time > 0.3).then_some(())
        });
    }
}

fn a_damaged_file_gives_an_error() {
    let path = std::env::temp_dir().join(format!("ashlar-media-{}.mp4", std::process::id()));
    std::fs::write(&path, b"this is not a video").unwrap();
    let mut player = open(&Source::File(path.clone())).unwrap();
    let error = wait(&mut *player, |_, status| status.error);
    assert!(!error.is_empty());
    std::fs::remove_file(path).unwrap();
}

fn is_near(color: [u8; 3], wanted: [u8; 3]) {
    let near = color.iter().zip(wanted).all(|(a, b)| a.abs_diff(b) < 24);
    assert!(near, "{color:?} is not {wanted:?}");
}

#[cfg(target_os = "macos")]
fn pump() {
    use objc2_core_foundation::{CFRunLoop, kCFRunLoopDefaultMode};
    // SAFETY: the constant lives as long as the program.
    let mode = unsafe { kCFRunLoopDefaultMode };
    CFRunLoop::run_in_mode(mode, 0.005, false);
}

#[cfg(not(target_os = "macos"))]
fn pump() {
    std::thread::sleep(Duration::from_millis(5));
}

#[cfg(target_os = "macos")]
fn size(frame: &Frame) -> (usize, usize) {
    use objc2_core_video::{CVPixelBufferGetHeight, CVPixelBufferGetWidth};
    (CVPixelBufferGetWidth(frame), CVPixelBufferGetHeight(frame))
}

#[cfg(not(target_os = "macos"))]
fn size(frame: &Frame) -> (usize, usize) {
    (frame.width as usize, frame.height as usize)
}

/// The color in the middle, with the math of GPUI's shader.
#[cfg(target_os = "macos")]
fn color(frame: &Frame) -> [u8; 3] {
    use objc2_core_video::{
        CVPixelBufferGetBaseAddressOfPlane, CVPixelBufferGetBytesPerRowOfPlane,
        CVPixelBufferLockBaseAddress, CVPixelBufferLockFlags, CVPixelBufferUnlockBaseAddress,
    };
    let (width, height) = size(frame);
    let byte = |plane: usize, x: usize, y: usize| {
        let row = CVPixelBufferGetBytesPerRowOfPlane(frame, plane);
        // SAFETY: the buffer is locked, and the place is in the plane.
        unsafe {
            *CVPixelBufferGetBaseAddressOfPlane(frame, plane)
                .cast::<u8>()
                .add(y * row + x)
        }
    };
    // SAFETY: each lock has its unlock.
    unsafe { CVPixelBufferLockBaseAddress(frame, CVPixelBufferLockFlags::ReadOnly) };
    let (x, y) = (width / 2, height / 2);
    let luma = f32::from(byte(0, x, y)) / 255.0;
    let cb = f32::from(byte(1, x / 2 * 2, y / 2)) / 255.0 - 0.5;
    let cr = f32::from(byte(1, x / 2 * 2 + 1, y / 2)) / 255.0 - 0.5;
    // SAFETY: see above.
    unsafe { CVPixelBufferUnlockBaseAddress(frame, CVPixelBufferLockFlags::ReadOnly) };
    let color = [
        luma + 1.402 * cr,
        luma - 0.3441 * cb - 0.7141 * cr,
        luma + 1.772 * cb,
    ];
    color.map(|part| (part.clamp(0.0, 1.0) * 255.0) as u8)
}

#[cfg(not(target_os = "macos"))]
fn color(frame: &Frame) -> [u8; 3] {
    let middle = (frame.height / 2 * frame.width + frame.width / 2) as usize * 4;
    let pixel = &frame.bgra[middle..middle + 3];
    [pixel[2], pixel[1], pixel[0]]
}

/// The player in a web view. It needs a window, or WebKit loads no video: this
/// one is invisible and does not take the focus.
#[cfg(target_os = "macos")]
mod web {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    use objc2::rc::Retained;
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSView, NSWindow,
        NSWindowStyleMask,
    };
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    use super::*;

    fn show(player: &dyn Play) -> Retained<NSWindow> {
        let main = MainThreadMarker::new().unwrap();
        let app = NSApplication::sharedApplication(main);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
        let place = NSRect::new(NSPoint::new(100.0, 100.0), NSSize::new(384.0, 216.0));
        // SAFETY: the window has no close button, so nothing releases it. The
        // view is an NSView that is in no window.
        unsafe {
            let window = NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(main),
                place,
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            );
            window.setReleasedWhenClosed(false);
            window.setAlphaValue(0.0);
            window.setIgnoresMouseEvents(true);
            window.setHasShadow(false);
            window.setLevel(101);
            window.setContentView(Some(player.view().unwrap().cast::<NSView>().as_ref()));
            window.orderFrontRegardless();
            window
        }
    }

    /// Gives a WebM file, in parts, and a page that plays it. Tells the headers
    /// of the first request for the page.
    fn serve() -> (String, std::sync::mpsc::Receiver<String>) {
        let film = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/colors.webm"));
        let film = film.unwrap();
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", server.local_addr().unwrap());
        let (sender, headers) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in server.incoming().flatten() {
                let lines = BufReader::new(&stream).lines().map_while(Result::ok);
                let request: Vec<String> = lines.take_while(|line| !line.is_empty()).collect();
                let text = request.join("\n").to_ascii_lowercase();
                let (kind, part, more) = if text.starts_with("get /page") {
                    let _ = sender.send(text);
                    let page = &b"<video controls autoplay src=/film.webm></video>"[..];
                    ("200 OK\r\nContent-Type: text/html", page, String::new())
                } else {
                    let range = text.split("range: bytes=").nth(1).unwrap_or("0-");
                    let range = range.lines().next().unwrap();
                    let (start, end) = range.split_once('-').unwrap();
                    let last = film.len() - 1;
                    let (start, end) = (start.parse().unwrap(), end.parse().unwrap_or(last));
                    let more = format!("Content-Range: bytes {start}-{end}/{}\r\n", film.len());
                    let kind = "206 Partial Content\r\nContent-Type: video/webm";
                    (kind, &film[start..=end.min(last)], more)
                };
                let length = part.len();
                let head = format!(
                    "HTTP/1.1 {kind}\r\n{more}Content-Length: {length}\r\nConnection: close\r\n\r\n"
                );
                let _ = (&stream).write_all(&[head.as_bytes(), part].concat());
            }
        });
        (address, headers)
    }

    pub fn a_web_view_plays_a_file() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
        let (address, _headers) = serve();
        for source in [
            Source::File(folder.join("colors.webm")),
            Source::Web(format!("{address}/film.webm?a=1&b=\"2")),
        ] {
            let mut player = open(&source).unwrap();
            player.set_muted(true);
            let _window = show(&*player);
            player.play();
            let status = wait(&mut *player, |_, status| {
                assert_eq!(status.error, None);
                (status.time > 0.3).then_some(status)
            });
            assert_eq!(status.size, Some((192, 108)));
            assert!((status.length.unwrap() - 2.0).abs() < 0.1, "{status:?}");
            assert!(status.plays);
            player.pause();
            player.seek(1.5);
            wait(&mut *player, |_, status| {
                (!status.waits && !status.plays && (status.time - 1.5).abs() < 0.05).then_some(())
            });
            player.play();
            wait(&mut *player, |_, status| status.ended.then_some(()));
            // Again from the start.
            player.play();
            wait(&mut *player, |_, status| {
                (status.plays && status.time < 1.0).then_some(())
            });
        }
    }

    pub fn a_page_keeps_its_controls() {
        let (address, headers) = serve();
        let mut player = open(&Source::Page(format!("{address}/page"))).unwrap();
        player.set_muted(true);
        let _window = show(&*player);
        pump();
        // Nothing loads before the user wants it.
        assert!(headers.try_recv().is_err());
        player.play();
        let status = wait(&mut *player, |_, status| {
            (status.time > 0.2).then_some(status)
        });
        assert_eq!((status.size, status.error), (None, None));
        let headers = headers.try_recv().unwrap();
        assert!(
            headers.contains("referer: https://app.invalid/"),
            "{headers}"
        );
        player.pause();
        wait(&mut *player, |_, status| (!status.plays).then_some(()));
    }

    pub fn a_page_can_be_missing() {
        // The server is gone, so nothing listens at its port.
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}/", server.local_addr().unwrap());
        drop(server);
        let mut player = open(&Source::Page(address)).unwrap();
        player.play();
        let error = wait(&mut *player, |_, status| status.error);
        assert!(!error.is_empty());
    }
}
