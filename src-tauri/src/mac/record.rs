//! Recording part of a screen to an MP4, with what macOS itself offers: ScreenCaptureKit sends the
//! frames, AVAssetWriter puts them in the file.
//!
//! macOS has a ready-made recorder too (SCRecordingOutput). It is not used: the video it writes
//! ends at the last change on the screen, so a still ending is cut off.

use super::Screen;
use crate::capture::Rect;
use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObject, NSObjectProtocol, ProtocolObject};
use objc2::{define_class, msg_send, AnyThread, DefinedClass};
use objc2_av_foundation::*;
use objc2_core_foundation::CFRetained;
use objc2_core_media::{kCMTimeInvalid, CMClock, CMSampleBuffer, CMSampleTimingInfo, CMTime};
use objc2_foundation::{NSDictionary, NSError, NSNumber, NSString, NSURL};
use objc2_screen_capture_kit::{SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput, SCStreamOutputType};
use std::path::Path;
use std::ptr::NonNull;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

enum News {
    Started,
    Failed(String),
}

/// The file being written.
struct File {
    writer: Retained<AVAssetWriter>,
    input: Retained<AVAssetWriterInput>,
    /// The newest frame. macOS sends a frame only when the picture changes, so this is also what
    /// the screen still shows when the recording stops.
    last: Option<CFRetained<CMSampleBuffer>>,
    done: bool,
}

fn seconds(time: CMTime) -> f64 {
    time.value as f64 / f64::from(time.timescale.max(1))
}

impl File {
    fn new(path: &Path, width: u32, height: u32, fps: u32) -> anyhow::Result<Self> {
        let key = |key: Option<&'static NSString>| key.ok_or_else(|| anyhow::anyhow!("macOS lacks a video setting"));
        // About a tenth of a bit per pixel: text stays sharp, and still parts cost next to nothing.
        let bits = (u64::from(width) * u64::from(height) * u64::from(fps) / 10).clamp(2_000_000, 40_000_000);
        // SAFETY: constants of AVFoundation, and plain constructors and setters.
        unsafe {
            let compression = NSDictionary::<NSString, AnyObject>::from_slices(
                &[key(AVVideoAverageBitRateKey)?],
                &[&NSNumber::new_u64(bits)],
            );
            let colour = NSDictionary::<NSString, AnyObject>::from_slices(
                &[key(AVVideoColorPrimariesKey)?, key(AVVideoTransferFunctionKey)?, key(AVVideoYCbCrMatrixKey)?],
                &[
                    key(AVVideoColorPrimaries_ITU_R_709_2)?,
                    key(AVVideoTransferFunction_ITU_R_709_2)?,
                    key(AVVideoYCbCrMatrix_ITU_R_709_2)?,
                ],
            );
            let settings = NSDictionary::<NSString, AnyObject>::from_slices(
                &[
                    key(AVVideoCodecKey)?,
                    key(AVVideoWidthKey)?,
                    key(AVVideoHeightKey)?,
                    key(AVVideoCompressionPropertiesKey)?,
                    key(AVVideoColorPropertiesKey)?,
                ],
                &[
                    key(AVVideoCodecTypeH264)?,
                    &NSNumber::new_u32(width),
                    &NSNumber::new_u32(height),
                    &compression,
                    &colour,
                ],
            );
            let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
            let writer = AVAssetWriter::assetWriterWithURL_fileType_error(&url, key(AVFileTypeMPEG4)?)
                .map_err(|e| anyhow::anyhow!("The video file could not be made: {}", e.localizedDescription()))?;
            let input = AVAssetWriterInput::assetWriterInputWithMediaType_outputSettings(
                key(AVMediaTypeVideo)?,
                Some(&settings),
            );
            input.setExpectsMediaDataInRealTime(true);
            anyhow::ensure!(writer.canAddInput(&input), "macOS refused the video settings");
            writer.addInput(&input);
            // Every few seconds the file becomes playable up to there, so a full disk or a crash cannot
            // take the whole recording.
            writer.setMovieFragmentInterval(CMTime::new(5, 1));
            let file = Self { writer, input, last: None, done: false };
            anyhow::ensure!(file.writer.startWriting(), "{}", file.problem());
            Ok(file)
        }
    }

    fn problem(&self) -> String {
        // SAFETY: a plain property.
        unsafe { self.writer.error() }
            .map_or_else(|| "The video could not be written".into(), |e| e.localizedDescription().to_string())
    }

    /// Returns true for the first frame.
    fn frame(&mut self, frame: &CMSampleBuffer) -> Result<bool, String> {
        // SAFETY: a live sample buffer, and calls in the order AVAssetWriter asks for.
        unsafe {
            // Without a picture it only says that nothing changed.
            if self.done || frame.image_buffer().is_none() {
                return Ok(false);
            }
            let time = frame.presentation_time_stamp();
            let first = self.last.is_none();
            if first {
                self.writer.startSessionAtSourceTime(time);
            } else if self.last.as_ref().is_some_and(|l| seconds(l.presentation_time_stamp()) >= seconds(time)) {
                return Ok(false);
            }
            self.last = Some(CFRetained::retain(NonNull::from(frame)));
            // A busy encoder skips frames rather than holding up the screen.
            if self.input.isReadyForMoreMediaData() && !self.input.appendSampleBuffer(frame) {
                return Err(self.problem());
            }
            Ok(first)
        }
    }

    /// Close the video at `end`. After this only the file itself has to be written out.
    fn finish(&mut self, end: CMTime) -> anyhow::Result<()> {
        self.done = true;
        let last = self.last.take().ok_or_else(|| anyhow::anyhow!("macOS sent no picture"))?;
        // Without the still ending there is still a video to keep.
        if let Err(e) = self.hold(&last, end) {
            log::warn!("the recording ends at its last change: {e:#}");
        }
        // SAFETY: plain calls; on a writer that is not writing any more they would throw.
        unsafe {
            anyhow::ensure!(self.writer.status() == AVAssetWriterStatus::Writing, "{}", self.problem());
            self.input.markAsFinished();
        }
        Ok(())
    }

    /// Repeat the last picture at `end`, so the video lasts as long as the recording did.
    fn hold(&self, last: &CMSampleBuffer, end: CMTime) -> anyhow::Result<()> {
        // SAFETY: as in `frame`; the timing and the copy live through the call that uses them.
        unsafe {
            anyhow::ensure!(self.writer.status() == AVAssetWriterStatus::Writing, "{}", self.problem());
            if seconds(end) > seconds(last.presentation_time_stamp()) {
                let timing =
                    CMSampleTimingInfo { duration: kCMTimeInvalid, presentationTimeStamp: end, decodeTimeStamp: kCMTimeInvalid };
                let mut copy: *mut CMSampleBuffer = std::ptr::null_mut();
                CMSampleBuffer::create_copy_with_new_timing(None, last, 1, &timing, NonNull::from(&mut copy));
                let copy = NonNull::new(copy).ok_or_else(|| anyhow::anyhow!("macOS did not copy the last picture"))?;
                let copy = CFRetained::from_raw(copy);
                let waiting = Instant::now();
                while !self.input.isReadyForMoreMediaData() && waiting.elapsed() < Duration::from_secs(1) {
                    std::thread::sleep(Duration::from_millis(5));
                }
                anyhow::ensure!(
                    self.input.isReadyForMoreMediaData() && self.input.appendSampleBuffer(&copy),
                    "{}",
                    self.problem()
                );
                self.writer.endSessionAtSourceTime(end);
            }
        }
        Ok(())
    }
}

struct Inner {
    news: Sender<News>,
    file: Mutex<File>,
}

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "CaptusRecordingDelegate"]
    #[ivars = Inner]
    struct Delegate;

    unsafe impl NSObjectProtocol for Delegate {}

    unsafe impl SCStreamDelegate for Delegate {
        #[unsafe(method(stream:didStopWithError:))]
        fn stopped(&self, _stream: &SCStream, error: &NSError) {
            let _ = self.ivars().news.send(News::Failed(error.localizedDescription().to_string()));
        }
    }

    unsafe impl SCStreamOutput for Delegate {
        #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
        fn frame(&self, _stream: &SCStream, frame: &CMSampleBuffer, kind: SCStreamOutputType) {
            if kind != SCStreamOutputType::Screen {
                return;
            }
            let news = match self.file().frame(frame) {
                Ok(true) => News::Started,
                Ok(false) => return,
                Err(why) => News::Failed(why),
            };
            let _ = self.ivars().news.send(news);
        }
    }
);

impl Delegate {
    fn new(news: Sender<News>, file: File) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Inner { news, file: Mutex::new(file) });
        // SAFETY: the plain init of NSObject.
        unsafe { msg_send![super(this), init] }
    }

    fn file(&self) -> MutexGuard<'_, File> {
        self.ivars().file.lock().unwrap_or_else(|e| e.into_inner())
    }
}

pub struct Recording {
    stream: Retained<SCStream>,
    delegate: Retained<Delegate>,
    news: Receiver<News>,
    problem: Option<String>,
}

// SAFETY: these objects may be used from any thread; the file is behind a lock.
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
    /// Returns once the first frame is in the file.
    pub fn start(rect: Rect, fps: u32, output: &Path) -> anyhow::Result<Self> {
        let fps = fps.clamp(1, 60);
        let (screen, part) =
            area(&super::screens()?, rect).ok_or_else(|| anyhow::anyhow!("That area is outside every screen"))?;
        let filter = crate::capture::display_filter(screen.id)?;
        let (send, news) = channel();
        let delegate = Delegate::new(send, File::new(output, part.width, part.height, fps)?);
        // SAFETY: plain setters and calls on objects made here.
        let stream = unsafe {
            let settings = SCStreamConfiguration::new();
            settings.setSourceRect(screen.local_points(part));
            settings.setWidth(part.width as usize);
            settings.setHeight(part.height as usize);
            settings.setMinimumFrameInterval(CMTime::new(1, fps as i32));
            settings.setShowsCursor(true);
            settings.setColorSpaceName(objc2_core_graphics::kCGColorSpaceSRGB);
            settings.setQueueDepth(6);
            let stream = SCStream::initWithFilter_configuration_delegate(
                SCStream::alloc(),
                &filter,
                &settings,
                Some(ProtocolObject::from_ref(&*delegate)),
            );
            stream
                .addStreamOutput_type_sampleHandlerQueue_error(
                    ProtocolObject::from_ref(&*delegate),
                    SCStreamOutputType::Screen,
                    None,
                )
                .map_err(|e| anyhow::anyhow!("macOS refused the recording: {}", e.localizedDescription()))?;
            stream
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
            Err(_) => {
                // It may still start later, with nobody left to stop it.
                Self { stream, delegate, news, problem: None }.stop();
                anyhow::bail!("Recording did not start in time")
            }
        }
        let this = Self { stream, delegate, news, problem: None };
        match this.news.recv_timeout(Duration::from_secs(5)) {
            Ok(News::Started) => Ok(this),
            Ok(News::Failed(why)) => {
                this.stop();
                anyhow::bail!("Recording did not start: {why}")
            }
            Err(_) => {
                this.stop();
                anyhow::bail!("Recording did not start: macOS sent no picture")
            }
        }
    }

    /// True when it ended without being asked to.
    pub fn ended(&mut self) -> bool {
        while let Ok(news) = self.news.try_recv() {
            if let News::Failed(why) = news {
                self.problem = Some(why);
            }
        }
        self.problem.is_some()
    }

    /// Why it ended by itself.
    pub fn why(&self) -> String {
        self.problem.clone().unwrap_or_default()
    }

    fn stop(&self) {
        let (done, stopped) = channel();
        let block = RcBlock::new(move |_: *mut NSError| {
            let _ = done.send(());
        });
        // SAFETY: the block takes the documented argument.
        unsafe { self.stream.stopCaptureWithCompletionHandler(Some(&block)) };
        let _ = stopped.recv_timeout(Duration::from_secs(2));
    }

    /// Stop, and wait until the file is complete. Also after it ended by itself (a screen unplugged,
    /// "Stop sharing" in the menu bar): what was recorded until then is worth keeping.
    pub fn quit(self, timeout: Duration) -> anyhow::Result<()> {
        // SAFETY: the clock that also stamps the frames.
        let end = unsafe { CMClock::host_time_clock().time() };
        self.stop();
        let mut file = self.delegate.file();
        file.finish(end)?;
        let (done, written) = channel();
        let block = RcBlock::new(move || {
            let _ = done.send(());
        });
        // SAFETY: the input is marked as finished; the block takes no argument.
        unsafe { file.writer.finishWritingWithCompletionHandler(&block) };
        written.recv_timeout(timeout).map_err(|_| anyhow::anyhow!("macOS did not finish the file in time"))?;
        // SAFETY: a plain property.
        anyhow::ensure!(unsafe { file.writer.status() } == AVAssetWriterStatus::Completed, "{}", file.problem());
        Ok(())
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

    /// Records a part of the screen where nothing moves, "x,y,width,height" in CAPTUS_STILL:
    /// `CAPTUS_STILL=240,500,800,600 cargo test --lib a_still_screen -- --ignored --nocapture`
    #[test]
    #[ignore = "needs the Screen Recording permission, ffprobe and a still part of the screen"]
    fn a_still_screen_keeps_its_length() {
        let part: Vec<i32> = std::env::var("CAPTUS_STILL").unwrap().split(',').map(|n| n.parse().unwrap()).collect();
        let part = Rect { x: part[0], y: part[1], width: part[2] as u32, height: part[3] as u32 };
        let file = std::env::temp_dir().join(format!("captus-test-still-{}.mp4", std::process::id()));
        let recording = Recording::start(part, 30, &file).unwrap();
        std::thread::sleep(Duration::from_secs(3));
        let stopped = recording.quit(Duration::from_secs(10));
        let probe = std::process::Command::new("ffprobe")
            .args(["-v", "error", "-count_packets", "-select_streams", "v:0"])
            .args(["-show_entries", "stream=nb_read_packets:format=duration", "-of", "csv=p=0"])
            .arg(&file)
            .output();
        let _ = std::fs::remove_file(&file);
        stopped.unwrap();
        let probe = String::from_utf8_lossy(&probe.unwrap().stdout).trim().to_string();
        println!("frames and seconds: {probe}");
        let seconds: f64 = probe.lines().last().unwrap().trim().parse().unwrap();
        assert!((2.7..4.0).contains(&seconds), "{seconds} seconds");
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
