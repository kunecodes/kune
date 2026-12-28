use std::{
    ffi::c_void,
    hash::{Hash, Hasher},
    ptr::NonNull,
    sync::OnceLock,
};

use objc2_application_services::{
    AXCopyMultipleAttributeOptions, AXError, AXUIElement, AXValue, AXValueType,
};
use objc2_core_foundation::{
    CFArray, CFBoolean, CFNumber, CFRetained, CFString, CFType, CGPoint, CGSize,
};

use super::area::Area;
use crate::{Access, Error};

/// How long an app gets to answer. One that hangs would hold up everything otherwise.
const ANSWER_LIMIT: f32 = 2.0;

/// Something in an app's window, or the app itself.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Element(CFRetained<AXUIElement>);

// Accessibility elements are immutable references to something in another process.
unsafe impl Send for Element {}
unsafe impl Sync for Element {}

impl Hash for Element {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

/// A property as the app gave it.
pub(super) struct Value(CFRetained<CFType>);

impl Value {
    pub fn text(&self) -> Option<String> {
        self.0
            .downcast_ref::<CFString>()
            .map(|text| text.to_string())
    }

    pub fn flag(&self) -> Option<bool> {
        if let Some(flag) = self.0.downcast_ref::<CFBoolean>() {
            return Some(flag.as_bool());
        }
        self.number().map(|number| number != 0.0)
    }

    pub fn number(&self) -> Option<f64> {
        self.0.downcast_ref::<CFNumber>()?.as_f64()
    }

    pub fn element(&self) -> Option<Element> {
        self.0.clone().downcast::<AXUIElement>().ok().map(Element)
    }

    pub fn elements(&self) -> Vec<Element> {
        let Some(array) = self.0.downcast_ref::<CFArray>() else {
            return Vec::new();
        };
        // What accessibility answers with only holds Core Foundation's own types.
        let array = unsafe { array.cast_unchecked::<CFType>() };
        (array.iter())
            .filter_map(|value| Value(value).element())
            .collect()
    }

    fn structure<T: Default>(&self, kind: AXValueType) -> Option<T> {
        let value = self.0.downcast_ref::<AXValue>()?;
        let mut into = T::default();
        let place = NonNull::from(&mut into).cast::<c_void>();
        unsafe { value.value(kind, place) }.then_some(into)
    }

    pub fn point(&self) -> Option<CGPoint> {
        self.structure(AXValueType::CGPoint)
    }

    pub fn size(&self) -> Option<CGSize> {
        self.structure(AXValueType::CGSize)
    }

    fn is_missing(&self) -> bool {
        (self.0.downcast_ref::<AXValue>())
            .is_some_and(|value| unsafe { value.r#type() } == AXValueType::AXError)
    }
}

impl Element {
    pub fn app(pid: i32) -> Self {
        static LIMITED: OnceLock<()> = OnceLock::new();
        LIMITED.get_or_init(|| unsafe {
            // On the system-wide element, it's for all of them.
            AXUIElement::new_system_wide().set_messaging_timeout(ANSWER_LIMIT);
        });
        Self(unsafe { AXUIElement::new_application(pid) })
    }

    /// Of an app, what's at a point of the screen if nothing of another app covered it.
    pub fn at(&self, x: f64, y: f64) -> Option<Self> {
        let mut found = std::ptr::null();
        let error = unsafe {
            (self.0).copy_element_at_position(x as f32, y as f32, NonNull::from(&mut found))
        };
        let found = NonNull::new(found.cast_mut()).filter(|_| error == AXError::Success)?;
        Some(Self(unsafe { CFRetained::from_raw(found) }))
    }

    pub fn pid(&self) -> Option<i32> {
        let mut pid = 0;
        let error = unsafe { self.0.pid(NonNull::from(&mut pid)) };
        (error == AXError::Success).then_some(pid)
    }

    pub fn get(&self, attribute: &'static str) -> Result<Value, Error> {
        let attribute = CFString::from_static_str(attribute);
        let mut value = std::ptr::null();
        let error = unsafe { (self.0).copy_attribute_value(&attribute, NonNull::from(&mut value)) };
        checked(error)?;
        match NonNull::new(value.cast_mut()) {
            Some(value) => Ok(Value(unsafe { CFRetained::from_raw(value) })),
            None => Err(Error::Os("the app gave no value".into())),
        }
    }

    /// Several at once, which is much quicker than one by one. Those it doesn't have are `None`.
    pub fn all(&self, attributes: &Attributes) -> Result<Vec<Option<Value>>, Error> {
        let mut values = std::ptr::null();
        let error = unsafe {
            self.0.copy_multiple_attribute_values(
                &attributes.0,
                AXCopyMultipleAttributeOptions::empty(),
                NonNull::from(&mut values),
            )
        };
        checked(error)?;
        let values = NonNull::new(values.cast_mut()).ok_or(Error::NotResponding)?;
        let values = unsafe { CFRetained::<CFArray>::from_raw(values) };
        let values = unsafe { values.cast_unchecked::<CFType>() };
        Ok((values.iter().map(Value))
            .map(|value| (!value.is_missing()).then_some(value))
            .collect())
    }

    pub fn text(&self, attribute: &'static str) -> Option<String> {
        self.get(attribute).ok()?.text()
    }

    pub fn flag(&self, attribute: &'static str) -> bool {
        (self.get(attribute).ok()).and_then(|value| value.flag()) == Some(true)
    }

    pub fn role(&self) -> String {
        self.text("AXRole").unwrap_or_default()
    }

    pub fn parent(&self) -> Option<Self> {
        self.get("AXParent").ok()?.element()
    }

    /// The element and what it's in, from the inside out.
    pub fn up(&self) -> impl Iterator<Item = Self> {
        const DEEPEST: usize = 80;
        std::iter::successors(Some(self.clone()), Self::parent).take(DEEPEST)
    }

    pub fn area(&self) -> Option<Area> {
        let at = self.get("AXPosition").ok()?.point()?;
        let size = self.get("AXSize").ok()?.size()?;
        Some(Area::new(at, size))
    }

    pub fn can(&self, action: &str) -> bool {
        self.actions().iter().any(|own| own == action)
    }

    pub fn actions(&self) -> Vec<String> {
        let mut names = std::ptr::null();
        let error = unsafe { self.0.copy_action_names(NonNull::from(&mut names)) };
        listed(error, names)
    }

    pub fn perform(&self, action: &'static str) -> Result<(), Error> {
        checked(unsafe { (self.0).perform_action(&CFString::from_static_str(action)) })
    }

    /// Whether it says itself that it has an attribute.
    pub fn has(&self, attribute: &str) -> bool {
        let mut names = std::ptr::null();
        let error = unsafe { self.0.copy_attribute_names(NonNull::from(&mut names)) };
        listed(error, names).iter().any(|name| name == attribute)
    }

    pub fn settable(&self, attribute: &'static str) -> bool {
        let mut settable = 0;
        let attribute = CFString::from_static_str(attribute);
        let error =
            unsafe { (self.0).is_attribute_settable(&attribute, NonNull::from(&mut settable)) };
        error == AXError::Success && settable != 0
    }

    /// Moves a window's top left there.
    pub fn set_place(&self, (x, y): (i32, i32)) -> Result<(), Error> {
        let point = CGPoint::new(x.into(), y.into());
        let point = NonNull::from(&point).cast::<c_void>();
        let value = unsafe { AXValue::new(AXValueType::CGPoint, point) };
        let value = value.ok_or(Error::NotResponding)?;
        self.set("AXPosition", &value)
    }

    pub fn set_flag(&self, attribute: &'static str, on: bool) -> Result<(), Error> {
        self.set(attribute, CFBoolean::new(on))
    }

    pub fn set_text(&self, attribute: &'static str, text: &str) -> Result<(), Error> {
        self.set(attribute, &CFString::from_str(text))
    }

    fn set(&self, attribute: &'static str, value: &CFType) -> Result<(), Error> {
        let attribute = CFString::from_static_str(attribute);
        checked(unsafe { self.0.set_attribute_value(&attribute, value) })
    }

    pub fn limit(&self, seconds: f32) {
        unsafe { self.0.set_messaging_timeout(seconds) };
    }
}

/// Names of properties, to ask for them in one go.
pub(super) struct Attributes(CFRetained<CFArray>);

unsafe impl Send for Attributes {}
unsafe impl Sync for Attributes {}

impl Attributes {
    pub fn new(names: &[&'static str]) -> Self {
        let names: Vec<_> = (names.iter())
            .map(|name| CFString::from_static_str(name))
            .collect();
        let names = CFArray::from_retained_objects(&names);
        Self(unsafe { CFRetained::cast_unchecked(names) })
    }
}

/// The names a call gave.
fn listed(error: AXError, names: *const CFArray) -> Vec<String> {
    let Some(names) = NonNull::new(names.cast_mut()).filter(|_| error == AXError::Success) else {
        return Vec::new();
    };
    let names = unsafe { CFRetained::<CFArray>::from_raw(names) };
    let names = unsafe { names.cast_unchecked::<CFType>() };
    (names.iter())
        .filter_map(|name| Value(name).text())
        .collect()
}

fn checked(error: AXError) -> Result<(), Error> {
    Err(match error {
        AXError::Success => return Ok(()),
        AXError::APIDisabled => Error::NoAccess(Access::Accessibility),
        AXError::CannotComplete => Error::NotResponding,
        error => Error::Os(format!(
            "the app refused that (accessibility error {})",
            error.0
        )),
    })
}
