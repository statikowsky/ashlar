//! Plays real files. The files are two seconds long: one second red, and one
//! second blue. No sound comes out.

use std::path::Path;
use std::time::{Duration, Instant};

use ashlar_media::{Frame, Play, Source, Status, open};

fn main() {
    let tests: [(&str, fn()); 5] = [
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
