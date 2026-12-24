//! The date picker of a date or time field: `NSDatePicker` in a popover by the
//! field. What it is asked and what it answers is `SystemDate`'s.

use std::cell::RefCell;

use krate_doc::picker::SystemDate;
use krate_native_platform::layout::Rect;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, NSObjectProtocol};
use objc2::{DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel};
use objc2_app_kit::{
    NSDatePicker, NSDatePickerElementFlags, NSDatePickerStyle, NSPopover, NSPopoverBehavior,
    NSView, NSViewController,
};
use objc2_foundation::{NSDate, NSObject, NSPoint, NSRect, NSRectEdge, NSSize, NSTimeZone};

pub struct Chosen {
    picked: Box<dyn Fn(f64)>,
    popover: Retained<NSPopover>,
    /// A day is chosen with one press; a time takes several.
    once: bool,
}

define_class!(
    // SAFETY: NSObject has no rules for subclasses.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "KrateDateTarget"]
    #[ivars = Chosen]
    /// The target of one picker, which does not hold on to it.
    struct Target;

    // SAFETY: NSObjectProtocol has no rules of its own.
    unsafe impl NSObjectProtocol for Target {}

    impl Target {
        #[unsafe(method(krateDate:))]
        fn changed(&self, picker: &NSDatePicker) {
            let chosen = self.ivars();
            (chosen.picked)(picker.dateValue().timeIntervalSince1970());
            if chosen.once {
                chosen.popover.close();
            }
        }
    }
);

thread_local! {
    /// The one that is open, or was last.
    static OPEN: RefCell<Option<(Retained<NSPopover>, Retained<Target>)>> =
        const { RefCell::new(None) };
}

fn date(seconds: f64) -> Retained<NSDate> {
    NSDate::dateWithTimeIntervalSince1970(seconds)
}

pub fn show(
    mtm: MainThreadMarker,
    over: &NSView,
    asked: &SystemDate,
    at: Rect,
    picked: Box<dyn Fn(f64)>,
) {
    let picker = NSDatePicker::new(mtm);
    let mut elements = NSDatePickerElementFlags::empty();
    if asked.day {
        elements |= NSDatePickerElementFlags::YearMonthDay;
    }
    if asked.time {
        elements |= if asked.with_seconds {
            NSDatePickerElementFlags::HourMinuteSecond
        } else {
            NSDatePickerElementFlags::HourMinute
        };
    }
    picker.setDatePickerElements(elements);
    picker.setDatePickerStyle(if asked.day {
        NSDatePickerStyle::ClockAndCalendar
    } else {
        NSDatePickerStyle::TextFieldAndStepper
    });
    // The values of fields have no zone.
    picker.setTimeZone(Some(&NSTimeZone::timeZoneForSecondsFromGMT(0)));
    picker.setMinDate(asked.min.map(date).as_deref());
    picker.setMaxDate(asked.max.map(date).as_deref());
    picker.setDateValue(&date(asked.seconds));
    let size: NSSize = picker.fittingSize();
    picker.setFrame(NSRect::new(NSPoint::new(0.0, 0.0), size));

    let controller = NSViewController::new(mtm);
    controller.setView(&picker);
    let popover = NSPopover::new(mtm);
    popover.setContentViewController(Some(&controller));
    popover.setContentSize(size);
    popover.setBehavior(NSPopoverBehavior::Transient);

    let chosen = Chosen {
        picked,
        popover: popover.clone(),
        once: !asked.time,
    };
    let target = Target::alloc(mtm).set_ivars(chosen);
    // SAFETY: the initializer of NSObject.
    let target: Retained<Target> = unsafe { msg_send![super(target), init] };
    let object: &AnyObject = &target;
    // SAFETY: the target has the method and is kept as long as the picker shows.
    unsafe {
        picker.setTarget(Some(object));
        picker.setAction(Some(sel!(krateDate:)));
    }
    let field = NSRect::new(
        NSPoint::new(at.x.into(), at.y.into()),
        NSSize::new(at.width.into(), at.height.into()),
    );
    let before = OPEN.with(|open| open.replace(Some((popover.clone(), target))));
    if let Some((old, _)) = before {
        old.close();
    }
    // Below the field; the view counts from the top.
    popover.showRelativeToRect_ofView_preferredEdge(field, over, NSRectEdge::MaxY);
}
