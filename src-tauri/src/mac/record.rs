//! Recording part of a screen to an MP4, with what macOS itself offers (ScreenCaptureKit).

use super::Screen;
use crate::capture::Rect;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_core_media::CMTime;
use objc2_foundation::{NSError, NSString, NSURL};
use objc2_screen_capture_kit::{
    SCRecordingOutput, SCRecordingOutputConfiguration, SCRecordingOutputDelegate, SCStream, SCStreamConfiguration,
    SCStreamDelegate,
};
use std::path::Path;
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

enum News {
    Started,
    Finished,
    Failed(String),
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CaptusRecordingDelegate"]
    #[ivars = Sender<News>]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl SCStreamDelegate for Delegate {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            let _ = self.ivars().send(News::Failed(error.localizedDescription().to_string()));
        }
    }

    unsafe impl SCRecordingOutputDelegate for Delegate {
        #[unsafe(method(recordingOutputDidStartRecording:))]
        fn started(&self, _output: &SCRecordingOutput) {
            let _ = self.ivars().send(News::Started);
        }

        #[unsafe(method(recordingOutput:didFailWithError:))]
        fn failed(&self, _output: &SCRecordingOutput, error: &NSError) {
            let _ = self.ivars().send(News::Failed(error.localizedDescription().to_string()));
        }

        #[unsafe(method(recordingOutputDidFinishRecording:))]
        fn finished(&self, _output: &SCRecordingOutput) {
            let _ = self.ivars().send(News::Finished);
        }
    }
);

impl Delegate {
    fn new(news: Sender<News>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(news);
        // SAFETY: the plain init of NSObject.
        unsafe { msg_send![super(this), init] }
    }
}

pub struct Recording {
    stream: Retained<SCStream>,
    _output: Retained<SCRecordingOutput>,
    _delegate: Retained<Delegate>,
    news: Receiver<News>,
    problem: Option<String>,
}

// SAFETY: ScreenCaptureKit objects may be used from any thread; Captus uses one at a time.
unsafe impl Send for Recording {}

/// The part of `rect` on the screen that holds most of it, on whole points and with even sides in
/// pixels: anything else would be resampled, and H.264 refuses odd sides.
fn area(screens: &[Screen], rect: Rect) -> Option<(Screen, Rect)> {
    let (screen, part) = screens
        .iter()
        .filter_map(|s| Some((*s, rect.intersect(&s.pixels())?)))
        .max_by_key(|(_, part)| part.area())?;
    let unit = (screen.scale.ceil() as i32).max(1);
    let (dx, dy) = (part.x - screen.origin.0, part.y - screen.origin.1);
    let (x, y) = (dx - dx % unit, dy - dy % unit);
    let even = unit as u32 * if unit % 2 == 0 { 1 } else { 2 };
    let width = (part.width + (dx - x) as u32) / even * even;
    let height = (part.height + (dy - y) as u32) / even * even;
    Some((screen, Rect { x: screen.origin.0 + x, y: screen.origin.1 + y, width, height }))
}

impl Recording {
    /// Returns once the first frame is on its way to the file.
    pub fn start(rect: Rect, fps: u32, output: &Path) -> anyhow::Result<Self> {
        anyhow::ensure!(
            objc2::available!(macos = 15.0),
            "Recording needs macOS 15 or newer"
        );
        let (screen, part) =
            area(&super::screens()?, rect).ok_or_else(|| anyhow::anyhow!("That area is outside every screen"))?;
        let filter = crate::capture::display_filter(screen.id)?;
        let (send, news) = channel();
        let delegate = Delegate::new(send);
        // SAFETY: plain setters and calls on objects made here.
        let (stream, recording) = unsafe {
            let settings = SCStreamConfiguration::new();
            settings.setSourceRect(screen.local_points(part));
            settings.setWidth(part.width as usize);
            settings.setHeight(part.height as usize);
            settings.setMinimumFrameInterval(CMTime::new(1, fps.clamp(1, 60) as i32));
            settings.setShowsCursor(true);
            settings.setColorSpaceName(objc2_core_graphics::kCGColorSpaceSRGB);
            settings.setQueueDepth(6);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &settings,
                Some(ProtocolObject::from_ref(&*delegate)),
            );
            let to = SCRecordingOutputConfiguration::new();
            to.setOutputURL(&NSURL::fileURLWithPath(&NSString::from_str(&output.to_string_lossy())));
            let recording = SCRecordingOutput::initWithConfiguration_delegate(
                SCRecordingOutput::alloc(),
                &to,
                ProtocolObject::from_ref(&*delegate),
            );
            stream
                .addRecordingOutput_error(&recording)
                .map_err(|e| anyhow::anyhow!("macOS refused the recording: {}", e.localizedDescription()))?;
            (stream, recording)
        };
        let (done, started) = channel();
        let block = RcBlock::new(move |error: *mut NSError| {
            // SAFETY: null or a live error for the length of this call.
            let _ = done.send(unsafe { error.as_ref() }.map(|e| e.localizedDescription().to_string()));
        });
        // SAFETY: the block takes the documented argument.
        unsafe { stream.startCaptureWithCompletionHandler(Some(&block)) };
        match started.recv_timeout(Duration::from_secs(10)) {
            Ok(None) => {}
            Ok(Some(why)) => anyhow::bail!("Recording did not start: {why}"),
            Err(_) => anyhow::bail!("Recording did not start in time"),
        }
        let mut this = Self { stream, _output: recording, _delegate: delegate, news, problem: None };
        match this.news.recv_timeout(Duration::from_secs(5)) {
            Ok(News::Failed(why)) => anyhow::bail!("Recording did not start: {why}"),
            Ok(News::Finished) => this.problem = Some("it ended at once".into()),
            Ok(News::Started) | Err(_) => {}
        }
        Ok(this)
    }

    /// True when it ended without being asked to.
    pub fn ended(&mut self) -> bool {
        while let Ok(news) = self.news.try_recv() {
            match news {
                News::Failed(why) => self.problem = Some(why),
                News::Finished => self.problem = self.problem.take().or(Some("macOS ended it".into())),
                News::Started => {}
            }
        }
        self.problem.is_some()
    }

    pub fn why(self) -> String {
        self.problem.unwrap_or_default()
    }

    /// Stop, and wait until the file is complete.
    pub fn quit(mut self, timeout: Duration) -> anyhow::Result<()> {
        if self.ended() {
            anyhow::bail!("{}", self.why());
        }
        // SAFETY: no block is passed; the delegate hears when the file is done.
        unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
        let deadline = Instant::now() + timeout;
        loop {
            match self.news.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(News::Finished) => return Ok(()),
                Ok(News::Failed(why)) => anyhow::bail!("{why}"),
                Ok(News::Started) => {}
                Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                    anyhow::bail!("macOS did not finish the file in time")
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};

    fn screen(origin: (i32, i32), width: f64, scale: f64) -> Screen {
        let points = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(width, 1000.0));
        Screen { id: 1, points, scale, origin, primary: true }
    }

    #[test]
    fn the_area_lands_on_whole_points_with_even_sides() {
        let retina = [screen((0, 0), 1000.0, 2.0)];
        let (_, r) = area(&retina, Rect { x: 101, y: 50, width: 301, height: 201 }).unwrap();
        assert_eq!(r, Rect { x: 100, y: 50, width: 302, height: 200 });
        let plain = [screen((0, 0), 1000.0, 1.0)];
        let (_, r) = area(&plain, Rect { x: 101, y: 50, width: 301, height: 201 }).unwrap();
        assert_eq!(r, Rect { x: 101, y: 50, width: 300, height: 200 });
    }

    /// Records two seconds of the top-left corner and looks at the file, then deletes it:
    /// `cargo test --lib records_a_corner -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the Screen Recording permission and ffprobe"]
    fn records_a_corner() {
        let file = std::env::temp_dir().join(format!("captus-test-{}.mp4", std::process::id()));
        let started = Instant::now();
        let mut recording = Recording::start(Rect { x: 0, y: 0, width: 641, height: 401 }, 30, &file).unwrap();
        println!("started after {:?}", started.elapsed());
        std::thread::sleep(Duration::from_secs(2));
        assert!(!recording.ended());
        let stopping = Instant::now();
        let stopped = recording.quit(Duration::from_secs(10));
        println!("stopped after {:?}", stopping.elapsed());
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-select_streams", "v:0", "-show_entries"])
            .args(["stream=codec_name,width,height,pix_fmt:format=duration", "-of", "csv=p=0"])
            .arg(&file)
            .output();
        let _ = std::fs::remove_file(&file);
        stopped.unwrap();
        let probe = String::from_utf8_lossy(&probe.unwrap().stdout).trim().to_string();
        println!("ffprobe: {probe}");
        assert!(probe.starts_with("h264,640,400,yuv420p"), "{probe}");
        let seconds: f64 = probe.lines().last().unwrap().trim().parse().unwrap();
        assert!((1.5..3.5).contains(&seconds), "{seconds} seconds");
    }

    #[test]
    fn the_screen_with_most_of_the_area_wins() {
        let two = [screen((0, 0), 1000.0, 1.0), screen((1000, 0), 1000.0, 1.0)];
        let (s, r) = area(&two, Rect { x: 900, y: 0, width: 400, height: 100 }).unwrap();
        assert_eq!((s.origin.0, r), (1000, Rect { x: 1000, y: 0, width: 300, height: 100 }));
        assert!(area(&two, Rect { x: 5000, y: 0, width: 10, height: 10 }).is_none());
    }
}
