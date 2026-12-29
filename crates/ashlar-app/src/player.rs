//! The player of an open block: a video or a sound file, and its controls.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ashlar_media::{Frame, Play, Source, Status};
use gpui::{
    AnyElement, IntoElement, ParentElement, PathBuilder, RenderImage, Rgba, Styled, canvas, div,
    point, px,
};

/// Gives a player for a file. The tests have their own one.
pub type Open = fn(&Source) -> Result<Box<dyn Play>, String>;

/// A frame can come a moment after the player says that all is done.
const AFTER: Duration = Duration::from_millis(500);

/// The frame of this moment, ready to draw.
#[cfg(target_os = "macos")]
type Picture = Frame;
#[cfg(not(target_os = "macos"))]
type Picture = Arc<RenderImage>;

pub struct Player {
    play: Box<dyn Play>,
    /// What the screen shows.
    status: Status,
    picture: Option<Picture>,
    /// Look at the player until this time.
    until: Instant,
}

impl Player {
    pub fn open(open: Open, source: &Source, muted: bool) -> Result<Self, String> {
        let mut play = open(source)?;
        play.set_muted(muted);
        play.play();
        Ok(Self {
            status: play.status(),
            play,
            picture: None,
            until: Instant::now(),
        })
    }

    pub fn status(&self) -> &Status {
        &self.status
    }

    /// The part of the file before this moment, from 0 to 1.
    pub fn part(&self) -> f32 {
        let length = self.status.length.unwrap_or(f64::INFINITY);
        (self.status.time / length).clamp(0.0, 1.0) as f32
    }

    /// The screen can change without the user.
    pub fn is_busy(&self) -> bool {
        self.status.plays || self.status.waits || Instant::now() < self.until
    }

    /// Asks the player for its news. True when the screen must change; a
    /// timeline with this width moves only by whole points. Puts images that
    /// nothing draws now in `unused`.
    pub fn look(&mut self, width: f32, unused: &mut Vec<Arc<RenderImage>>) -> bool {
        let frame = self.play.new_frame().and_then(picture);
        let status = self.play.status();
        let length = status.length.unwrap_or(f64::INFINITY);
        let moved = (status.time - self.status.time).abs() / length * f64::from(width) >= 0.5;
        let same = Status {
            time: self.status.time,
            ..status.clone()
        } == self.status;
        let second = status.time as u64 != self.status.time as u64;
        let changes = frame.is_some() || moved || !same || second;
        if self.status.waits && !status.waits {
            self.until = Instant::now() + AFTER;
        }
        if changes {
            self.status = status;
        }
        if frame.is_some() {
            let old = std::mem::replace(&mut self.picture, frame);
            free(old, unused);
        }
        changes
    }

    pub fn toggle(&mut self) {
        if self.status.plays {
            self.play.pause();
        } else {
            self.play.play();
        }
        self.changed();
    }

    /// Goes to a part of the file, from 0 to 1.
    pub fn seek(&mut self, part: f32) {
        if let Some(length) = self.status.length {
            self.play.seek(length * f64::from(part.clamp(0.0, 1.0)));
            self.changed();
        }
    }

    /// Goes some seconds forward, or back.
    pub fn jump(&mut self, seconds: f64) {
        let end = self.status.length.unwrap_or(f64::MAX);
        self.play.seek((self.status.time + seconds).clamp(0.0, end));
        self.changed();
    }

    pub fn set_muted(&mut self, muted: bool) {
        self.play.set_muted(muted);
    }

    fn changed(&mut self) {
        self.status = self.play.status();
        self.until = Instant::now() + AFTER;
    }

    /// The frame, in the full size of its parent.
    pub fn picture(&self) -> Option<AnyElement> {
        let picture = self.picture.clone()?;
        #[cfg(target_os = "macos")]
        let element = gpui::surface(picture).object_fit(gpui::ObjectFit::Fill);
        #[cfg(not(target_os = "macos"))]
        let element = {
            use gpui::StyledImage as _;
            gpui::img(gpui::ImageSource::Render(picture)).object_fit(gpui::ObjectFit::Fill)
        };
        Some(element.size_full().into_any_element())
    }

    pub fn close(self, unused: &mut Vec<Arc<RenderImage>>) {
        free(self.picture, unused);
    }
}

/// The frame is on the GPU, and gpui draws it from there.
#[cfg(target_os = "macos")]
fn picture(frame: Frame) -> Option<Picture> {
    Some(frame)
}

#[cfg(target_os = "macos")]
fn free(_: Option<Picture>, _: &mut Vec<Arc<RenderImage>>) {}

#[cfg(windows)]
fn picture(frame: Frame) -> Option<Picture> {
    crate::thumbs::render_image(ashlar_core::Pixels {
        width: frame.width,
        height: frame.height,
        bgra: frame.bgra,
    })
}

#[cfg(not(any(target_os = "macos", windows)))]
fn picture(frame: Frame) -> Option<Picture> {
    match frame {}
}

#[cfg(not(target_os = "macos"))]
fn free(old: Option<Picture>, unused: &mut Vec<Arc<RenderImage>>) {
    unused.extend(old);
}

/// "1:04", or "1:02:09".
pub fn clock(seconds: f64) -> String {
    let seconds = seconds as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// A triangle, or two lines while it plays.
pub fn sign(plays: bool, side: f32, color: Rgba) -> AnyElement {
    if plays {
        let line = || div().w(px(side * 0.3)).h_full().bg(color);
        return div()
            .size(px(side))
            .flex()
            .justify_between()
            .child(line())
            .child(line())
            .into_any_element();
    }
    let triangle = canvas(
        |_, _, _| (),
        move |bounds, (), window, _| {
            let (left, top) = (bounds.left() + bounds.size.width * 0.12, bounds.top());
            let mut path = PathBuilder::fill();
            path.add_polygon(
                &[
                    point(left, top),
                    point(bounds.right(), top + bounds.size.height / 2.0),
                    point(left, bounds.bottom()),
                ],
                true,
            );
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        },
    );
    triangle.size(px(side)).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn a_clock_shows_hours_only_when_there_are_some() {
        assert_eq!(clock(0.9), "0:00");
        assert_eq!(clock(64.2), "1:04");
        assert_eq!(clock(3729.0), "1:02:09");
    }
}
