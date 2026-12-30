// Screen capture and Vision OCR on one background worker thread for macOS 14 and newer.
use crate::Rect;
use crate::screen::{Line, Reply, Request, ScreenError, ScreenPath};
use block2::RcBlock;
use catalog::RecognitionName;
use objc2::encode::{Encoding, RefEncode};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Bool};
use objc2::{class, msg_send, sel};
use objc2_foundation::{NSPoint, NSRect, NSSize, NSString};
use std::os::raw::{c_char, c_int, c_void};
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(1);
const RTLD_LAZY: c_int = 0x1;
const CAPTURE_WIDTH: usize = 1600;
const MINIMUM_TEXT_HEIGHT: f32 = 0.016;
const FAST_MINIMUM_TEXT_HEIGHT: f32 = 0.008;

#[repr(C)]
pub struct CGImage {
    _private: [u8; 0],
}

unsafe impl RefEncode for CGImage {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("CGImage", &[]));
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGImageRetain(image: *mut CGImage) -> *mut CGImage;
    fn CGImageRelease(image: *mut CGImage);
    fn CGImageCreateWithImageInRect(image: *mut CGImage, rect: NSRect) -> *mut CGImage;
    fn CGImageGetWidth(image: *mut CGImage) -> usize;
    fn CGImageGetHeight(image: *mut CGImage) -> usize;
    fn CGBitmapContextCreate(
        data: *mut c_void,
        width: usize,
        height: usize,
        bits_per_component: usize,
        bytes_per_row: usize,
        space: *mut c_void,
        bitmap_info: u32,
    ) -> *mut c_void;
    fn CGColorSpaceCreateDeviceRGB() -> *mut c_void;
    fn CGBitmapContextCreateImage(ctx: *mut c_void) -> *mut CGImage;
    fn CGContextRelease(ctx: *mut c_void);
    fn CGColorSpaceRelease(space: *mut c_void);
}

#[link(name = "CoreML", kind = "framework")]
unsafe extern "C" {}

unsafe extern "C" {
    fn dlopen(path: *const c_char, mode: c_int) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

pub fn available() -> bool {
    objc2::available!(macos = 14.0)
}

fn compute_stage_main() -> Option<&'static AnyObject> {
    unsafe {
        let handle = dlopen(
            c"/System/Library/Frameworks/Vision.framework/Vision".as_ptr(),
            RTLD_LAZY,
        );
        if handle.is_null() {
            return None;
        }
        let symbol = dlsym(handle, c"VNComputeStageMain".as_ptr());
        if symbol.is_null() {
            return None;
        }
        let value = *(symbol as *const *mut AnyObject);
        (!value.is_null()).then(|| &*value)
    }
}

fn load_framework(path: &str) -> bool {
    unsafe {
        let bundle: *mut AnyObject = msg_send![
            class!(NSBundle),
            bundleWithPath: &*NSString::from_str(path)
        ];
        if bundle.is_null() {
            return false;
        }
        let loaded: Bool = msg_send![bundle, load];
        loaded.as_bool()
    }
}

pub fn has_permission() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}

pub fn request_permission() {
    let granted = unsafe { CGRequestScreenCaptureAccess() };
    if !granted {
        unsafe {
            let url: *mut AnyObject = msg_send![
                class!(NSURL),
                URLWithString: &*NSString::from_str(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
                )
            ];
            if !url.is_null() {
                let workspace: *mut AnyObject = msg_send![class!(NSWorkspace), sharedWorkspace];
                let _: Bool = msg_send![workspace, openURL: url];
            }
        }
    }
}

pub struct ScreenWorker {
    tx: Sender<Request>,
    rx: Receiver<Reply>,
    ready: Arc<AtomicBool>,
}

impl ScreenWorker {
    pub fn new(names: Vec<RecognitionName>) -> Self {
        let (tx, requests) = mpsc::channel::<Request>();
        let (replies, rx) = mpsc::channel::<Reply>();
        let ready = Arc::new(AtomicBool::new(false));
        let worker_ready = Arc::clone(&ready);
        thread::Builder::new()
            .name("screen".into())
            .spawn(move || worker(requests, replies, names, worker_ready))
            .expect("screen worker thread");
        Self { tx, rx, ready }
    }

    pub fn send(&self, request: Request) {
        let _ = self.tx.send(request);
    }

    pub fn try_recv(&self) -> Option<Reply> {
        self.rx.try_recv().ok()
    }

    pub fn ready(&self) -> bool {
        self.ready.load(Ordering::Acquire)
    }
}

fn warm_up() {
    unsafe {
        let space = CGColorSpaceCreateDeviceRGB();
        let ctx = CGBitmapContextCreate(null_mut(), 64, 64, 8, 64 * 4, space, 1);
        if !ctx.is_null() {
            let image = CGBitmapContextCreateImage(ctx);
            if !image.is_null() {
                let _ = recognize(
                    image,
                    Rect::new(0., 0., 64., 64.),
                    false,
                    MINIMUM_TEXT_HEIGHT,
                );
                let _ = recognize(
                    image,
                    Rect::new(0., 0., 64., 64.),
                    true,
                    FAST_MINIMUM_TEXT_HEIGHT,
                );
                CGImageRelease(image);
            }
            CGContextRelease(ctx);
        }
        if !space.is_null() {
            CGColorSpaceRelease(space);
        }
    }
}

fn worker(
    requests: Receiver<Request>,
    replies: Sender<Reply>,
    names: Vec<RecognitionName>,
    ready: Arc<AtomicBool>,
) {
    let loaded = load_framework("/System/Library/Frameworks/ScreenCaptureKit.framework");
    let _vision = load_framework("/System/Library/Frameworks/Vision.framework");
    let _coreml = load_framework("/System/Library/Frameworks/CoreML.framework");
    let catalog = crate::screen::Catalog::new(names);
    if has_permission() {
        warm_up();
    }
    ready.store(true, Ordering::Release);
    let mut cache: Option<(i64, Retained<AnyObject>)> = None;
    while let Ok(mut request) = requests.recv() {
        while let Ok(next) = requests.try_recv() {
            request = next;
        }
        let (result, capture_ms, read_ms, path) =
            objc2::rc::autoreleasepool(|_| handle(&request, &catalog, &mut cache, loaded));
        if replies
            .send(Reply {
                result,
                capture_ms,
                read_ms,
                path,
            })
            .is_err()
        {
            break;
        }
    }
}

fn find_window(id: i64) -> Option<Retained<AnyObject>> {
    let (tx, rx) = mpsc::channel::<usize>();
    let block = RcBlock::new(move |content: *mut AnyObject, _error: *mut AnyObject| {
        if content.is_null() {
            let _ = tx.send(0);
            return;
        }
        unsafe {
            let windows: *mut AnyObject = msg_send![&*content, windows];
            if windows.is_null() {
                let _ = tx.send(0);
                return;
            }
            let count: usize = msg_send![windows, count];
            for index in 0..count {
                let window: *mut AnyObject = msg_send![windows, objectAtIndex: index];
                let window_id: u32 = msg_send![window, windowID];
                if window_id as i64 == id {
                    if let Some(retained) = Retained::retain(window) {
                        let raw = Retained::into_raw(retained) as usize;
                        if tx.send(raw).is_err() {
                            drop(Retained::from_raw(raw as *mut AnyObject));
                        }
                    } else {
                        let _ = tx.send(0);
                    }
                    return;
                }
            }
            let _ = tx.send(0);
        }
    });
    unsafe {
        let _: () = msg_send![
            class!(SCShareableContent),
            getShareableContentWithCompletionHandler: &*block
        ];
    }
    match rx.recv_timeout(TIMEOUT) {
        Ok(0) | Err(_) => None,
        Ok(raw) => unsafe { Retained::from_raw(raw as *mut AnyObject) },
    }
}

fn capture(window: &AnyObject, frame: Rect) -> Result<usize, ScreenError> {
    unsafe {
        if frame.width <= 0. || frame.height <= 0. {
            return Err(ScreenError::CaptureFailed);
        }
        let alloc: *mut AnyObject = msg_send![class!(SCContentFilter), alloc];
        let filter_raw: *mut AnyObject = msg_send![alloc, initWithDesktopIndependentWindow: window];
        let Some(filter) = Retained::from_raw(filter_raw) else {
            return Err(ScreenError::CaptureFailed);
        };
        let height = (CAPTURE_WIDTH as f64 * frame.height / frame.width)
            .round()
            .max(1.) as usize;
        let config: Retained<AnyObject> = msg_send![class!(SCStreamConfiguration), new];
        let _: () = msg_send![&*config, setWidth: CAPTURE_WIDTH];
        let _: () = msg_send![&*config, setHeight: height];
        let _: () = msg_send![&*config, setShowsCursor: Bool::NO];
        let _: () = msg_send![&*config, setIgnoreShadowsSingleWindow: Bool::YES];
        let child_selector = sel!(setIncludeChildWindows:);
        let responds: Bool = msg_send![&*config, respondsToSelector: child_selector];
        if responds.as_bool() {
            let _: () = msg_send![&*config, setIncludeChildWindows: Bool::NO];
        }

        let (tx, rx) = mpsc::channel::<usize>();
        let block = RcBlock::new(move |image: *mut CGImage, _error: *mut AnyObject| {
            let ptr = if image.is_null() {
                0
            } else {
                CGImageRetain(image) as usize
            };
            if tx.send(ptr).is_err() && ptr != 0 {
                CGImageRelease(ptr as *mut CGImage);
            }
        });
        let _: () = msg_send![
            class!(SCScreenshotManager),
            captureImageWithFilter: &*filter,
            configuration: &*config,
            completionHandler: &*block
        ];
        match rx.recv_timeout(TIMEOUT) {
            Ok(0) | Err(_) => Err(ScreenError::CaptureFailed),
            Ok(ptr) => Ok(ptr),
        }
    }
}

fn recognize(image: *mut CGImage, frame: Rect, fast: bool, minimum_height: f32) -> Vec<Line> {
    unsafe {
        let request: Retained<AnyObject> = msg_send![class!(VNRecognizeTextRequest), new];
        let level: isize = if fast { 1 } else { 0 };
        let _: () = msg_send![&*request, setRecognitionLevel: level];
        let languages: *mut AnyObject =
            msg_send![class!(NSArray), arrayWithObject: &*NSString::from_str("en-US")];
        let _: () = msg_send![&*request, setRecognitionLanguages: languages];
        let _: () = msg_send![&*request, setUsesLanguageCorrection: Bool::NO];
        let _: () = msg_send![&*request, setMinimumTextHeight: minimum_height];

        let mut error: *mut AnyObject = null_mut();
        let devices: *mut AnyObject =
            msg_send![&*request, supportedComputeStageDevicesAndReturnError: &mut error];
        if devices.is_null() {
            return Vec::new();
        }
        let Some(stage) = compute_stage_main() else {
            return Vec::new();
        };
        let list: *mut AnyObject = msg_send![devices, objectForKey: stage];
        if list.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![list, count];
        let cpu_class = class!(MLCPUComputeDevice);
        let mut cpu: *mut AnyObject = null_mut();
        for index in 0..count {
            let device: *mut AnyObject = msg_send![list, objectAtIndex: index];
            let device_class: *const AnyClass = msg_send![device, class];
            if std::ptr::eq(device_class, cpu_class) {
                cpu = device;
                break;
            }
        }
        if cpu.is_null() {
            return Vec::new();
        }
        let _: () = msg_send![&*request, setComputeDevice: cpu, forComputeStage: stage];
        let assigned: *mut AnyObject = msg_send![&*request, computeDeviceForComputeStage: stage];
        if assigned.is_null() {
            return Vec::new();
        }

        let options: *mut AnyObject = msg_send![class!(NSDictionary), dictionary];
        let alloc: *mut AnyObject = msg_send![class!(VNImageRequestHandler), alloc];
        let handler_raw: *mut AnyObject =
            msg_send![alloc, initWithCGImage: &*image, options: options];
        let Some(handler) = Retained::from_raw(handler_raw) else {
            return Vec::new();
        };
        let requests: *mut AnyObject = msg_send![class!(NSArray), arrayWithObject: &*request];
        let mut error: *mut AnyObject = null_mut();
        let ok: Bool = msg_send![&*handler, performRequests: requests, error: &mut error];
        if !ok.as_bool() {
            return Vec::new();
        }
        let results: *mut AnyObject = msg_send![&*request, results];
        if results.is_null() {
            return Vec::new();
        }
        let count: usize = msg_send![results, count];
        let mut lines = Vec::with_capacity(count);
        for index in 0..count {
            let observation: *mut AnyObject = msg_send![results, objectAtIndex: index];
            let candidates: *mut AnyObject = msg_send![observation, topCandidates: 1usize];
            let candidate_count: usize = msg_send![candidates, count];
            if candidate_count == 0 {
                continue;
            }
            let candidate: *mut AnyObject = msg_send![candidates, objectAtIndex: 0usize];
            let text_obj: *mut AnyObject = msg_send![candidate, string];
            if text_obj.is_null() {
                continue;
            }
            let text = (&*(text_obj as *const NSString)).to_string();
            let bbox: NSRect = msg_send![observation, boundingBox];
            let cx = frame.x + (bbox.origin.x + bbox.size.width / 2.) * frame.width;
            let cy = frame.y + (1. - (bbox.origin.y + bbox.size.height / 2.)) * frame.height;
            let width = bbox.size.width * frame.width;
            let height = bbox.size.height * frame.height;
            lines.push(Line {
                text,
                rect: Rect::new(cx - width / 2., cy - height / 2., width, height),
            });
        }
        lines
    }
}

fn crop_recognize(image: *mut CGImage, frame: Rect, type_line: &Line) -> Option<Vec<Line>> {
    let region = crate::screen::card_region(frame, type_line);
    if region.width <= 0. || region.height <= 0. {
        return None;
    }
    unsafe {
        let image_width = CGImageGetWidth(image) as f64;
        let image_height = CGImageGetHeight(image) as f64;
        if image_width <= 0. || image_height <= 0. {
            return None;
        }
        let sx = image_width / frame.width;
        let sy = image_height / frame.height;
        let px0 = ((region.x - frame.x) * sx).floor().max(0.) as usize;
        let py0 = ((region.y - frame.y) * sy).floor().max(0.) as usize;
        let px1 =
            (((region.right() - frame.x) * sx).ceil().max(0.) as usize).min(image_width as usize);
        let py1 =
            (((region.bottom() - frame.y) * sy).ceil().max(0.) as usize).min(image_height as usize);
        if px1 <= px0 || py1 <= py0 {
            return None;
        }
        let pixel_rect = NSRect::new(
            NSPoint::new(px0 as f64, py0 as f64),
            NSSize::new((px1 - px0) as f64, (py1 - py0) as f64),
        );
        let crop = CGImageCreateWithImageInRect(image, pixel_rect);
        if crop.is_null() {
            return None;
        }
        let crop_frame = Rect::new(
            frame.x + px0 as f64 / sx,
            frame.y + py0 as f64 / sy,
            (px1 - px0) as f64 / sx,
            (py1 - py0) as f64 / sy,
        );
        let lines = recognize(crop, crop_frame, false, MINIMUM_TEXT_HEIGHT);
        CGImageRelease(crop);
        Some(lines)
    }
}

fn handle(
    request: &Request,
    catalog: &crate::screen::Catalog,
    cache: &mut Option<(i64, Retained<AnyObject>)>,
    loaded: bool,
) -> (
    Result<Option<crate::screen::Found>, ScreenError>,
    u32,
    u32,
    Option<ScreenPath>,
) {
    if !has_permission() {
        return (Err(ScreenError::NoPermission), 0, 0, None);
    }
    if !loaded {
        return (Err(ScreenError::CaptureFailed), 0, 0, None);
    }
    let window = match cache.take() {
        Some((id, window)) if id == request.window.id => window,
        old => {
            drop(old);
            match find_window(request.window.id) {
                Some(window) => window,
                None => return (Err(ScreenError::NoWindow), 0, 0, None),
            }
        }
    };
    let capture_started = Instant::now();
    let captured = match capture(&window, request.window.frame) {
        Ok(ptr) => ptr,
        Err(error) => return (Err(error), 0, 0, None),
    };
    let capture_ms = u32::try_from(capture_started.elapsed().as_millis()).unwrap_or(u32::MAX);
    *cache = Some((request.window.id, window));
    let image_ptr = captured as *mut CGImage;
    let read_started = Instant::now();
    let frame = request.window.frame;
    let fast_lines = recognize(image_ptr, frame, true, FAST_MINIMUM_TEXT_HEIGHT);
    let labels: Vec<Line> = fast_lines
        .iter()
        .filter_map(|line| {
            crate::screen::fast_label(&line.text).map(|canonical| Line {
                text: canonical.to_owned(),
                rect: line.rect,
            })
        })
        .collect();
    let probable = crate::screen::ordered_type_lines(frame, &fast_lines);
    let mut found = None;
    let mut path = ScreenPath::Full;
    for (index, type_line) in probable.iter().take(2).enumerate() {
        let Some(cropped) = crop_recognize(image_ptr, frame, type_line) else {
            continue;
        };
        let mut attempt = labels.clone();
        attempt.extend(cropped);
        if let Some(result) = crate::screen::find(frame, &attempt, catalog) {
            found = Some(result);
            path = if index == 0 {
                ScreenPath::Crop
            } else {
                ScreenPath::Crop2
            };
            break;
        }
    }
    if found.is_none() {
        let full = recognize(image_ptr, frame, false, MINIMUM_TEXT_HEIGHT);
        found = crate::screen::find(frame, &full, catalog);
        path = ScreenPath::Full;
    }
    let read_ms = u32::try_from(read_started.elapsed().as_millis()).unwrap_or(u32::MAX);
    unsafe { CGImageRelease(image_ptr) };
    (Ok(found), capture_ms, read_ms, Some(path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGContextSetRGBFillColor(ctx: *mut c_void, r: f64, g: f64, b: f64, a: f64);
        fn CGContextFillRect(ctx: *mut c_void, rect: NSRect);
        fn CGContextSetTextPosition(ctx: *mut c_void, x: f64, y: f64);
    }

    #[link(name = "CoreText", kind = "framework")]
    unsafe extern "C" {
        static kCTFontAttributeName: *const c_void;
        fn CTFontCreateWithName(
            name: *const c_void,
            size: f64,
            matrix: *const c_void,
        ) -> *mut c_void;
        fn CFAttributedStringCreate(
            allocator: *const c_void,
            string: *const c_void,
            attributes: *const c_void,
        ) -> *mut c_void;
        fn CTLineCreateWithAttributedString(attributes: *const c_void) -> *mut c_void;
        fn CTLineDraw(line: *mut c_void, context: *mut c_void);
        fn CTLineGetBoundsWithOptions(line: *mut c_void, options: usize) -> NSRect;
    }

    #[test]
    #[ignore]
    fn vision_reads_drawn_text_with_its_box() {
        unsafe {
            let width = 600usize;
            let height = 200usize;
            let space = CGColorSpaceCreateDeviceRGB();
            let ctx = CGBitmapContextCreate(null_mut(), width, height, 8, width * 4, space, 1);
            assert!(!ctx.is_null());
            CGContextSetRGBFillColor(ctx, 1., 1., 1., 1.);
            CGContextFillRect(
                ctx,
                NSRect::new(
                    objc2_foundation::NSPoint::new(0., 0.),
                    objc2_foundation::NSSize::new(width as f64, height as f64),
                ),
            );
            CGContextSetRGBFillColor(ctx, 0., 0., 0., 1.);

            let font_name = NSString::from_str("Helvetica");
            let font =
                CTFontCreateWithName((&*font_name as *const NSString).cast(), 40., null_mut());
            let key = kCTFontAttributeName;
            let dict: *mut AnyObject = msg_send![class!(NSMutableDictionary), dictionary];
            let _: () = msg_send![
                dict,
                setObject: font as *mut AnyObject,
                forKey: key as *mut AnyObject
            ];
            let text = NSString::from_str("Lightning Bolt");
            let attributes = CFAttributedStringCreate(
                null_mut(),
                (&*text as *const NSString).cast(),
                dict.cast(),
            );
            let line = CTLineCreateWithAttributedString(attributes);
            let bounds = CTLineGetBoundsWithOptions(line, 0);
            CGContextSetTextPosition(ctx, 30., 40.);
            CTLineDraw(line, ctx);
            let image = CGBitmapContextCreateImage(ctx);
            assert!(!image.is_null());
            let lines = recognize(
                image,
                Rect::new(0., 0., width as f64, height as f64),
                false,
                MINIMUM_TEXT_HEIGHT,
            );
            CGImageRelease(image);
            CGContextRelease(ctx);
            CGColorSpaceRelease(space);
            let line = lines
                .iter()
                .find(|l| l.text.contains("Lightning Bolt"))
                .expect("Lightning Bolt recognized");
            let expected_x = 30. + bounds.origin.x + bounds.size.width / 2.;
            let expected_y = height as f64 - (40. + bounds.origin.y + bounds.size.height / 2.);
            let cx = line.rect.x + line.rect.width / 2.;
            let cy = line.rect.y + line.rect.height / 2.;
            assert!((cx - expected_x).abs() < 30., "x {cx} vs {expected_x}");
            assert!((cy - expected_y).abs() < 30., "y {cy} vs {expected_y}");
        }
    }

    #[test]
    #[ignore]
    fn screen_capture_classes_and_selectors_exist() {
        assert!(available());
        assert!(load_framework(
            "/System/Library/Frameworks/ScreenCaptureKit.framework"
        ));
        unsafe {
            let responds =
                |name: &std::ffi::CStr, selector: objc2::runtime::Sel, class_method: bool| {
                    let cls = objc2::runtime::AnyClass::get(name).expect("class exists");
                    let ok: Bool = if class_method {
                        msg_send![cls, respondsToSelector: selector]
                    } else {
                        msg_send![cls, instancesRespondToSelector: selector]
                    };
                    assert!(ok.as_bool(), "{name:?} selector");
                };
            responds(
                c"SCShareableContent",
                sel!(getShareableContentWithCompletionHandler:),
                true,
            );
            responds(c"SCWindow", sel!(windowID), false);
            responds(
                c"SCContentFilter",
                sel!(initWithDesktopIndependentWindow:),
                false,
            );
            responds(c"SCStreamConfiguration", sel!(setWidth:), false);
            responds(c"SCStreamConfiguration", sel!(setHeight:), false);
            responds(c"SCStreamConfiguration", sel!(setShowsCursor:), false);
            responds(
                c"SCStreamConfiguration",
                sel!(setIgnoreShadowsSingleWindow:),
                false,
            );
            responds(
                c"SCStreamConfiguration",
                sel!(setIncludeChildWindows:),
                false,
            );
            responds(
                c"SCScreenshotManager",
                sel!(captureImageWithFilter:configuration:completionHandler:),
                true,
            );
        }
    }
}
