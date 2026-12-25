//! Draws pages of PDF files. Runs only inside the sandbox. Scripts, links, forms and attached
//! files in them do nothing: the library only draws.
use hayro::{
    hayro_interpret::InterpreterSettings, hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE,
    PixmapSettings, RenderCache, RenderSettings,
};
use worker::Answer;

pub fn page(file: Vec<u8>, which: usize, side: u16) -> Answer {
    let pdf = Pdf::new(file).map_err(|_| "is damaged, or protected with a password")?;
    let pages = pdf.pages();
    let page = pages.get(which).ok_or("has no such page")?;
    let (w, h) = page.render_dimensions();
    let scale = f32::from(side) / w.max(h);
    // Also not if one of them is no number.
    if !(w * scale >= 1.0 && h * scale >= 1.0) {
        return Err("has a page without a size".into());
    }
    let how = PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: WHITE,
    };
    let (cache, all) = (RenderCache::new(), InterpreterSettings::default());
    let drawn = hayro::render(page, &cache, &all, &RenderSettings::default(), &how);
    let size = (drawn.width().into(), drawn.height().into());
    let count = u32::try_from(pages.len()).unwrap_or(u32::MAX);
    let whole = |n: f32| (n.round() as u32).max(1);
    worker::answer((whole(w), whole(h)), size, count, drawn.data_as_u8_slice())
}
