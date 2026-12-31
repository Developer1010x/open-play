//! macOS: the extra, empty display of a "Second Screen", made with Apple's private
//! `CGVirtualDisplay` classes. It is there exactly as long as its handle.
//!
//! EXPERIMENTAL. The four classes used here (`CGVirtualDisplayDescriptor`,
//! `CGVirtualDisplaySettings`, `CGVirtualDisplayMode`, `CGVirtualDisplay`) are
//! in CoreGraphics but in no public header, so Apple may change or remove
//! them in any macOS update. Nothing is linked against them: each class and
//! each selector is looked up at run time, and when one is missing the caller
//! gets [`CANNOT`] as an error and no message is sent.
//!
//! What cannot be checked at run time is the type of an argument. A macOS
//! that kept a selector's name and changed its arguments would not be caught
//! in a release build (a debug build checks every message against the
//! runtime's own signature and panics).

use std::ffi::{c_void, CStr};
use std::time::{Duration, Instant};

use objc2::encode::{Encode, Encoding};
use objc2::rc::{autoreleasepool, Allocated, Retained};
use objc2::runtime::{AnyClass, AnyObject, Sel};
use objc2::{msg_send, sel};
use tracing::{info, warn};

use crate::CaptureError;

/// What the user is told when this Mac has no such classes, or they changed.
pub(crate) const CANNOT: &str = "This Mac cannot make an extra screen.";

/// Name of the new display, as System Settings shows it.
const NAME: &CStr = c"OpenPlay Second Screen";

/// Size of the screen when none was picked ("Automatic"). The display must
/// have a size before the receiver has said its own.
const UNPICKED_SIZE: (u32, u32) = (1920, 1080);

/// How long the new display may take to be listed, and to be gone again.
const SETTLE: Duration = Duration::from_secs(3);
const SETTLE_STEP: Duration = Duration::from_millis(50);

/// A point in CoreGraphics, declared here as in `desktop.rs`: no wrapper crate
/// is needed for two structs.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGPoint {
    x: f64,
    y: f64,
}

// SAFETY: `CGPoint` is two doubles on every 64-bit Mac, and this struct is
// `repr(C)` with exactly those.
unsafe impl Encode for CGPoint {
    const ENCODING: Encoding = Encoding::Struct("CGPoint", &[f64::ENCODING, f64::ENCODING]);
}

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq)]
struct CGSize {
    width: f64,
    height: f64,
}

// SAFETY: `CGSize` is two doubles on every 64-bit Mac, and this struct is
// `repr(C)` with exactly those.
unsafe impl Encode for CGSize {
    const ENCODING: Encoding = Encoding::Struct("CGSize", &[f64::ENCODING, f64::ENCODING]);
}

type CGDirectDisplayID = u32;

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGGetOnlineDisplayList(max: u32, displays: *mut CGDirectDisplayID, count: *mut u32) -> i32;
    fn CGDisplayPixelsWide(display: CGDirectDisplayID) -> usize;
    fn CGDisplayPixelsHigh(display: CGDirectDisplayID) -> usize;
    fn CGDisplayIsInMirrorSet(display: CGDirectDisplayID) -> u32;
    fn CGBeginDisplayConfiguration(config: *mut *mut c_void) -> i32;
    fn CGConfigureDisplayMirrorOfDisplay(
        config: *mut c_void,
        display: CGDirectDisplayID,
        master: CGDirectDisplayID,
    ) -> i32;
    fn CGCompleteDisplayConfiguration(config: *mut c_void, option: u32) -> i32;
    fn CGCancelDisplayConfiguration(config: *mut c_void) -> i32;
}

// `NSScreen` is in AppKit and `NSString`/`NSArray` in Foundation. Nothing else
// in this crate links them, and a class that is not loaded cannot be found.
#[link(name = "AppKit", kind = "framework")]
extern "C" {}
#[link(name = "Foundation", kind = "framework")]
extern "C" {}

extern "C" {
    /// libdispatch, part of libSystem. A queue is an Objective-C object.
    fn dispatch_get_global_queue(identifier: isize, flags: usize) -> *mut AnyObject;
}

/// `kCGConfigureForAppOnly`: the change lasts as long as this program.
const CONFIGURE_FOR_APP_ONLY: u32 = 0;
/// `kCGNullDirectDisplay`: "mirror of no display".
const NO_DISPLAY: CGDirectDisplayID = 0;

/// Everything the new display is described with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DisplaySpec {
    pub width: u32,
    pub height: u32,
    pub refresh_hz: f64,
    pub width_mm: f64,
    pub height_mm: f64,
    pub name: &'static CStr,
}

impl DisplaySpec {
    /// For the size picked under "Size of the extra screen", or
    /// [`UNPICKED_SIZE`]. The size in millimetres is the one of a 96 dpi
    /// monitor, so that macOS draws text at its usual size.
    pub(crate) fn for_size(size: Option<(u32, u32)>) -> Self {
        let (width, height) = size.unwrap_or(UNPICKED_SIZE);
        // Even, as 4:2:0 video needs, and never nothing.
        let (width, height) = ((width & !1).max(2), (height & !1).max(2));
        let mm = |pixels: u32| (f64::from(pixels) * 25.4 / 96.0).round();
        Self {
            width,
            height,
            refresh_hz: 60.0,
            width_mm: mm(width),
            height_mm: mm(height),
            name: NAME,
        }
    }
}

/// Place of display `id` in `screens` (the display ids of `[NSScreen screens]`,
/// in that order). This is what `avfvideosrc` calls `device-index`.
pub(crate) fn screen_index_of(id: CGDirectDisplayID, screens: &[CGDirectDisplayID]) -> Option<u32> {
    let index = screens.iter().position(|&screen| screen == id)?;
    u32::try_from(index).ok()
}

/// The private classes, each checked to have the selectors used below.
#[derive(Debug)]
struct Classes {
    descriptor: &'static AnyClass,
    settings: &'static AnyClass,
    mode: &'static AnyClass,
    display: &'static AnyClass,
}

impl Classes {
    /// `lookup` is `AnyClass::get`, or a stand-in in a test. Fails with
    /// [`CANNOT`] if a class is not there or lacks a selector.
    fn find(lookup: impl Fn(&CStr) -> Option<&'static AnyClass>) -> Result<Self, CaptureError> {
        let class = |name: &CStr, selectors: &[Sel]| {
            let class = lookup(name).ok_or_else(|| {
                warn!(class = ?name, "No such class on this macOS");
                cannot()
            })?;
            for &selector in selectors {
                if class.instance_method(selector).is_none() {
                    warn!(class = ?name, selector = ?selector, "The class lacks a selector");
                    return Err(cannot());
                }
            }
            Ok(class)
        };
        Ok(Self {
            descriptor: class(
                c"CGVirtualDisplayDescriptor",
                &[
                    sel!(setQueue:),
                    sel!(setName:),
                    sel!(setWhitePoint:),
                    sel!(setRedPrimary:),
                    sel!(setGreenPrimary:),
                    sel!(setBluePrimary:),
                    sel!(setMaxPixelsWide:),
                    sel!(setMaxPixelsHigh:),
                    sel!(setSizeInMillimeters:),
                    sel!(setVendorID:),
                    sel!(setProductID:),
                    sel!(setSerialNum:),
                ],
            )?,
            settings: class(
                c"CGVirtualDisplaySettings",
                &[sel!(setHiDPI:), sel!(setModes:)],
            )?,
            mode: class(
                c"CGVirtualDisplayMode",
                &[sel!(initWithWidth:height:refreshRate:)],
            )?,
            display: class(
                c"CGVirtualDisplay",
                &[
                    sel!(initWithDescriptor:),
                    sel!(applySettings:),
                    sel!(displayID),
                ],
            )?,
        })
    }
}

fn cannot() -> CaptureError {
    CaptureError::SecondScreen(CANNOT.to_string())
}

/// A new object of `class`, or [`CANNOT`].
fn new_object(class: &'static AnyClass) -> Result<Retained<AnyObject>, CaptureError> {
    // SAFETY: every Objective-C class answers `alloc`, and the classes used
    // here are `NSObject`s whose plain `init` is their designated one
    // (`Classes::find` checked the setters that follow exist).
    let object: Option<Retained<AnyObject>> = unsafe {
        let allocated: Allocated<AnyObject> = msg_send![class, alloc];
        msg_send![allocated, init]
    };
    object.ok_or_else(cannot)
}

/// The extra display. Dropping it takes the display away again; so does the
/// end of this program by any route, because the display belongs to the
/// process that made it (as macOS is known to work, not tested here).
pub(crate) struct VirtualDisplay {
    /// The `CGVirtualDisplay`. Only held: releasing it is what removes the
    /// display.
    _display: Retained<AnyObject>,
    id: CGDirectDisplayID,
    width: u32,
    height: u32,
}

// SAFETY: the object is used from one thread at a time (there is no `Sync`),
// and after `create` returns the only message it ever gets is `release`, which
// is thread-safe for every Objective-C object. The display itself lives in the
// window server, not in a thread of this process.
unsafe impl Send for VirtualDisplay {}

impl VirtualDisplay {
    /// Adds an extra display of the size in `spec`, extending the desktop.
    /// May wait up to [`SETTLE`] for macOS to list it.
    pub(crate) fn create(spec: &DisplaySpec) -> Result<Self, CaptureError> {
        Self::create_with(spec, AnyClass::get)
    }

    fn create_with(
        spec: &DisplaySpec,
        lookup: impl Fn(&CStr) -> Option<&'static AnyClass>,
    ) -> Result<Self, CaptureError> {
        let classes = Classes::find(lookup)?;
        let display = autoreleasepool(|_| Self::build(&classes, spec))?;

        // SAFETY: `Classes::find` checked that the class has `displayID`; it
        // takes nothing and returns the `CGDirectDisplayID`, a `uint32_t`.
        let id: CGDirectDisplayID = unsafe { msg_send![&*display, displayID] };
        if id == NO_DISPLAY {
            warn!("macOS gave the extra screen no display id");
            return Err(cannot());
        }
        let mut made = Self {
            _display: display,
            id,
            width: spec.width,
            height: spec.height,
        };
        if !wait_until(|| online_displays().contains(&id)) {
            warn!(id, "The extra screen was made but macOS does not list it");
            return Err(cannot());
        }
        made.stop_mirroring();
        // What macOS really made, should it differ from what was asked.
        (made.width, made.height) = pixel_size(id).unwrap_or((spec.width, spec.height));
        info!(
            id,
            width = made.width,
            height = made.height,
            "Extra screen added"
        );
        Ok(made)
    }

    /// Describes the display and makes it. Runs inside an autorelease pool.
    fn build(classes: &Classes, spec: &DisplaySpec) -> Result<Retained<AnyObject>, CaptureError> {
        let string = AnyClass::get(c"NSString").ok_or_else(cannot)?;
        let array = AnyClass::get(c"NSArray").ok_or_else(cannot)?;

        let descriptor = new_object(classes.descriptor)?;
        // SAFETY: `NSString` and `NSArray` are public Foundation classes with
        // these class methods; `spec.name` is a NUL-terminated UTF-8 string
        // that outlives the call.
        let name: Option<Retained<AnyObject>> =
            unsafe { msg_send![string, stringWithUTF8String: spec.name.as_ptr()] };
        let name = name.ok_or_else(cannot)?;
        // SAFETY: `Classes::find` checked that every selector sent here
        // exists on its class. The arguments are the types of the properties
        // as declared by the classes: a dispatch queue (an object), a string,
        // `CGPoint`s, `CGSize`, and `unsigned int`s. The queue is a global one,
        // which lives for ever; the descriptor retains the string.
        unsafe {
            let queue = dispatch_get_global_queue(0, 0);
            let _: () = msg_send![&*descriptor, setQueue: queue];
            let _: () = msg_send![&*descriptor, setName: &*name];
            // sRGB, so that colours are the usual ones.
            let point = |x, y| CGPoint { x, y };
            let _: () = msg_send![&*descriptor, setWhitePoint: point(0.3127, 0.3290)];
            let _: () = msg_send![&*descriptor, setRedPrimary: point(0.64, 0.33)];
            let _: () = msg_send![&*descriptor, setGreenPrimary: point(0.30, 0.60)];
            let _: () = msg_send![&*descriptor, setBluePrimary: point(0.15, 0.06)];
            let _: () = msg_send![&*descriptor, setMaxPixelsWide: spec.width];
            let _: () = msg_send![&*descriptor, setMaxPixelsHigh: spec.height];
            let size = CGSize {
                width: spec.width_mm,
                height: spec.height_mm,
            };
            let _: () = msg_send![&*descriptor, setSizeInMillimeters: size];
            // Any numbers do: they only tell macOS this is the same monitor
            // as last time. "OP", second screen, number one.
            let _: () = msg_send![&*descriptor, setVendorID: 0x4F50u32];
            let _: () = msg_send![&*descriptor, setProductID: 2u32];
            let _: () = msg_send![&*descriptor, setSerialNum: 1u32];
        }

        // SAFETY: `alloc` is answered by every class, and `Classes::find`
        // checked the two `init...` selectors. They take the descriptor
        // (an object), and two `unsigned int`s and a `double`.
        let (display, mode): (Option<Retained<AnyObject>>, Option<Retained<AnyObject>>) = unsafe {
            let allocated: Allocated<AnyObject> = msg_send![classes.display, alloc];
            let display = msg_send![allocated, initWithDescriptor: &*descriptor];
            let allocated: Allocated<AnyObject> = msg_send![classes.mode, alloc];
            let mode = msg_send![
                allocated,
                initWithWidth: spec.width,
                height: spec.height,
                refreshRate: spec.refresh_hz
            ];
            (display, mode)
        };
        let (Some(display), Some(mode)) = (display, mode) else {
            warn!("macOS refused to make the extra screen or its mode");
            return Err(cannot());
        };

        let settings = new_object(classes.settings)?;
        // SAFETY: selectors checked by `Classes::find`. `hiDPI` is an
        // `unsigned int` (0: one pixel for each point, so the picture has
        // exactly the size asked for), `modes` an `NSArray` of modes, and
        // `applySettings:` takes the settings and returns a `BOOL`.
        let applied: bool = unsafe {
            let modes: Option<Retained<AnyObject>> = msg_send![array, arrayWithObject: &*mode];
            let modes = modes.ok_or_else(cannot)?;
            let _: () = msg_send![&*settings, setHiDPI: 0u32];
            let _: () = msg_send![&*settings, setModes: &*modes];
            msg_send![&*display, applySettings: &*settings]
        };
        if !applied {
            warn!(
                width = spec.width,
                height = spec.height,
                "macOS did not take the size of the extra screen"
            );
            return Err(cannot());
        }
        Ok(display)
    }

    /// macOS remembers how a monitor was arranged. If it was left as a copy
    /// of another one, make it an extra screen again, for this program only.
    fn stop_mirroring(&self) {
        // SAFETY: public CoreGraphics calls with a display id macOS just
        // listed. The configuration is completed or cancelled on every path,
        // as the API requires, and `config` is written before it is read.
        unsafe {
            if CGDisplayIsInMirrorSet(self.id) == 0 {
                return;
            }
            let mut config = std::ptr::null_mut();
            if CGBeginDisplayConfiguration(&mut config) != 0 {
                warn!("Could not begin to take the extra screen out of mirroring");
                return;
            }
            if CGConfigureDisplayMirrorOfDisplay(config, self.id, NO_DISPLAY) != 0 {
                CGCancelDisplayConfiguration(config);
                warn!("Could not take the extra screen out of mirroring");
                return;
            }
            if CGCompleteDisplayConfiguration(config, CONFIGURE_FOR_APP_ONLY) != 0 {
                warn!("Could not take the extra screen out of mirroring");
            }
        }
    }

    /// The `CGDirectDisplayID` of the extra display.
    pub(crate) fn id(&self) -> CGDirectDisplayID {
        self.id
    }

    /// Its size in pixels.
    pub(crate) fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Its place in `[NSScreen screens]`, which `avfvideosrc` wants. AppKit
    /// hears of a new display a moment after CoreGraphics, so this may wait
    /// up to [`SETTLE`].
    pub(crate) fn screen_index(&self) -> Option<u32> {
        let mut index = None;
        wait_until(|| {
            index = screen_index_of(self.id, &screen_display_ids());
            index.is_some()
        });
        index
    }
}

impl Drop for VirtualDisplay {
    fn drop(&mut self) {
        // The release of `_display`, right after this, removes the display.
        info!(id = self.id, "Extra screen removed");
    }
}

/// Tries `done` every [`SETTLE_STEP`] for up to [`SETTLE`]. A blocking wait:
/// it is short, and this crate has no async runtime on macOS.
fn wait_until(mut done: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + SETTLE;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(SETTLE_STEP);
    }
}

/// The ids of all displays macOS has now, mirrored ones too.
pub(crate) fn online_displays() -> Vec<CGDirectDisplayID> {
    let mut ids = [0 as CGDirectDisplayID; 32];
    let mut count = 0u32;
    // SAFETY: `ids` has room for the 32 ids we say it has, and `count` is a
    // valid place for the number written.
    let error = unsafe { CGGetOnlineDisplayList(ids.len() as u32, ids.as_mut_ptr(), &mut count) };
    if error != 0 {
        return Vec::new();
    }
    ids[..(count as usize).min(ids.len())].to_vec()
}

/// Size of display `id` in pixels, if macOS knows it.
fn pixel_size(id: CGDirectDisplayID) -> Option<(u32, u32)> {
    // SAFETY: both take any display id and return 0 for one that is gone.
    let (width, height) = unsafe { (CGDisplayPixelsWide(id), CGDisplayPixelsHigh(id)) };
    let size = (u32::try_from(width).ok()?, u32::try_from(height).ok()?);
    (size.0 > 0 && size.1 > 0).then_some(size)
}

/// The display id of each of `[NSScreen screens]`, in order. Empty if AppKit
/// cannot be asked.
fn screen_display_ids() -> Vec<CGDirectDisplayID> {
    let (Some(screen), Some(string)) = (AnyClass::get(c"NSScreen"), AnyClass::get(c"NSString"))
    else {
        return Vec::new();
    };
    autoreleasepool(|_| {
        let mut ids = Vec::new();
        // SAFETY: public AppKit and Foundation API, with the argument and
        // return types of their headers: `+[NSScreen screens]` is an
        // `NSArray` of screens, `deviceDescription` an `NSDictionary`, and
        // its "NSScreenNumber" an `NSNumber` holding the display id. Only
        // read, never changed; GStreamer's `avfvideosrc` reads the same list
        // from its own thread.
        unsafe {
            let key: Option<Retained<AnyObject>> =
                msg_send![string, stringWithUTF8String: c"NSScreenNumber".as_ptr()];
            let screens: Option<Retained<AnyObject>> = msg_send![screen, screens];
            let (Some(key), Some(screens)) = (key, screens) else {
                return ids;
            };
            let count: usize = msg_send![&*screens, count];
            for at in 0..count {
                let one: Option<Retained<AnyObject>> = msg_send![&*screens, objectAtIndex: at];
                let Some(one) = one else { continue };
                let about: Option<Retained<AnyObject>> = msg_send![&*one, deviceDescription];
                let Some(about) = about else { continue };
                let number: Option<Retained<AnyObject>> = msg_send![&*about, objectForKey: &*key];
                // A screen with no number keeps its place, with an id no
                // display has.
                ids.push(match number {
                    Some(number) => msg_send![&*number, unsignedIntValue],
                    None => NO_DISPLAY,
                });
            }
        }
        ids
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picked_size_is_the_size_of_the_display_at_60_hz() {
        let spec = DisplaySpec::for_size(Some((2560, 1440)));
        assert_eq!((spec.width, spec.height), (2560, 1440));
        assert_eq!(spec.refresh_hz, 60.0);
        assert_eq!(spec.name.to_str().unwrap(), "OpenPlay Second Screen");
        // 96 pixels to the inch: 2560 pixels are 677 mm.
        assert_eq!((spec.width_mm, spec.height_mm), (677.0, 381.0));
    }

    #[test]
    fn no_picked_size_is_full_hd() {
        let spec = DisplaySpec::for_size(None);
        assert_eq!((spec.width, spec.height), (1920, 1080));
        assert_eq!((spec.width_mm, spec.height_mm), (508.0, 286.0));
    }

    #[test]
    fn a_size_is_made_even_and_never_nothing() {
        let spec = DisplaySpec::for_size(Some((1281, 0)));
        assert_eq!((spec.width, spec.height), (1280, 2));
    }

    #[test]
    fn a_display_is_found_by_its_place_among_the_screens() {
        assert_eq!(screen_index_of(7, &[1, 7, 9]), Some(1));
        assert_eq!(screen_index_of(1, &[1, 7, 9]), Some(0));
        assert_eq!(screen_index_of(4, &[1, 7, 9]), None);
        assert_eq!(screen_index_of(4, &[]), None);
    }

    fn refusal(result: Result<VirtualDisplay, CaptureError>) -> String {
        match result {
            Ok(_) => panic!("a display was made"),
            Err(e) => e.to_string(),
        }
    }

    #[test]
    fn a_missing_class_is_an_error_and_not_a_crash() {
        let spec = DisplaySpec::for_size(None);
        // A macOS with none of the classes.
        assert_eq!(
            refusal(VirtualDisplay::create_with(&spec, |_| None)),
            CANNOT
        );
        // A macOS that lost only the last one.
        let all_but_one = |name: &CStr| {
            (name != c"CGVirtualDisplay")
                .then(|| AnyClass::get(name))
                .flatten()
        };
        assert_eq!(
            refusal(VirtualDisplay::create_with(&spec, all_but_one)),
            CANNOT
        );
    }

    #[test]
    fn a_class_without_the_selectors_is_an_error_and_not_a_crash() {
        // A macOS where the names are there, and mean something else.
        let spec = DisplaySpec::for_size(None);
        let something_else = |_: &CStr| AnyClass::get(c"NSObject");
        assert_eq!(
            refusal(VirtualDisplay::create_with(&spec, something_else)),
            CANNOT
        );
    }

    /// Really adds a display to this Mac for 3 seconds. Run it by hand:
    /// `cargo test -p openplay-capture -- --ignored --nocapture a_real_extra_screen`
    #[test]
    #[ignore = "adds a real, empty display to this Mac for 3 seconds"]
    fn a_real_extra_screen_comes_and_goes() {
        let before = online_displays();
        println!("displays before: {before:?}");

        let spec = DisplaySpec::for_size(Some((1280, 720)));
        let display = VirtualDisplay::create(&spec).expect("the extra screen");
        let id = display.id();
        let during = online_displays();
        println!("displays during: {during:?}, the new one is {id}");
        assert!(!before.contains(&id));
        assert_eq!(during.len(), before.len() + 1);
        assert!(during.contains(&id));
        println!("its size: {:?}", pixel_size(id));
        assert_eq!(pixel_size(id), Some((1280, 720)));
        assert_eq!(display.size(), (1280, 720));
        // SAFETY: takes any display id.
        let mirrored = unsafe { CGDisplayIsInMirrorSet(id) } != 0;
        println!("mirrored: {mirrored}");
        assert!(!mirrored);
        println!(
            "screens of AppKit: {:?}, its place: {:?}",
            screen_display_ids(),
            display.screen_index()
        );

        std::thread::sleep(Duration::from_secs(3));
        drop(display);
        let gone = wait_until(|| !online_displays().contains(&id));
        let after = online_displays();
        println!("displays after: {after:?}");
        assert!(gone, "the display is still there");
        assert_eq!(after.len(), before.len());
    }
}
