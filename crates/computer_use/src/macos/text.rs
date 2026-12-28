use std::cell::OnceCell;

use objc2_core_foundation::{
    CFAttributedString, CFData, CFDictionary, CFRetained, CFString, CFType,
};
use objc2_core_graphics::{CGBitmapContextCreate, CGColorSpace, CGContext, CGImageAlphaInfo};
use objc2_core_text::{
    CTFont, CTFontDescriptor, CTFontManagerCreateFontDescriptorFromData, CTLine,
    kCTFontAttributeName, kCTForegroundColorFromContextAttributeName,
};
use tiny_skia::{IntSize, Mask};

use crate::paint::FONT;

/// Drawn white on black, and its brightness taken for coverage.
pub(crate) fn draw_text(text: &str, size: f32) -> Option<Mask> {
    thread_local! {
        static GEIST: OnceCell<Option<CFRetained<CTFontDescriptor>>> = const { OnceCell::new() };
    }
    let geist = GEIST.with(|geist| {
        geist
            .get_or_init(|| unsafe {
                CTFontManagerCreateFontDescriptorFromData(&CFData::from_static_bytes(FONT))
            })
            .clone()
    })?;
    unsafe {
        let font = CTFont::with_font_descriptor(&geist, size.into(), std::ptr::null());
        let colored: &CFType = objc2_core_foundation::CFBoolean::new(true);
        let attributes = CFDictionary::<CFString, CFType>::from_slices(
            &[
                kCTFontAttributeName,
                kCTForegroundColorFromContextAttributeName,
            ],
            &[font.as_ref(), colored],
        );
        let string = CFAttributedString::new(
            None,
            Some(&CFString::from_str(text)),
            Some(attributes.as_opaque()),
        )?;
        let line = CTLine::with_attributed_string(&string);
        let (mut ascent, mut descent) = (0.0, 0.0);
        let width = line.typographic_bounds(&mut ascent, &mut descent, std::ptr::null_mut());
        let small = IntSize::from_wh(width.ceil() as u32, (ascent + descent).ceil() as u32)?;
        let (width, height) = (small.width() as usize, small.height() as usize);
        let mut coverage = vec![0_u8; width * height];
        let context = CGBitmapContextCreate(
            coverage.as_mut_ptr().cast(),
            width,
            height,
            8,
            width,
            CGColorSpace::new_device_gray().as_deref(),
            CGImageAlphaInfo::None.0,
        )?;
        CGContext::set_gray_fill_color(Some(&context), 1.0, 1.0);
        CGContext::set_text_position(Some(&context), 0.0, descent.ceil());
        line.draw(&context);
        drop(context);
        Mask::from_vec(coverage, small)
    }
}
