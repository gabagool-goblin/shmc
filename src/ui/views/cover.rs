use super::draw_divider;
use super::widgets::{clean, placeholder, placeholder_box};
use crate::ui::app::App;
use crate::ui::{picker_cell, theme};
use image::DynamicImage;
use ratatui::buffer::CellDiffOption;
use ratatui::layout::{Rect, Size};
use ratatui::style::Modifier;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Borders, Paragraph};
use ratatui::Frame;
use ratatui_image::picker::{Picker, ProtocolType};
use ratatui_image::protocol::kitty::Kitty;
use ratatui_image::protocol::Protocol;
use ratatui_image::{Image, Resize};
use std::hash::{BuildHasher, Hasher, RandomState};
use std::time::Instant;

/// Top separator + title + artist + album.
const ART_META_ROWS: u16 = 4;

pub(super) fn art_meta_rows(height: u16, metadata: bool) -> u16 {
    if metadata && height >= ART_META_ROWS + 4 {
        ART_META_ROWS
    } else {
        0
    }
}

pub(super) fn square_art_width(height: u16, cell: (u16, u16)) -> u16 {
    if height == 0 || cell.0 == 0 || cell.1 == 0 {
        return 0;
    }
    ((height as f64 * cell.1 as f64 / cell.0 as f64).round() as u16).max(1)
}

/// True when the metadata footer was drawn.
pub(super) fn draw_art_pane(f: &mut Frame, app: &mut App, pane: Rect) -> bool {
    draw_divider(f, pane, Borders::RIGHT);
    let inset = theme::spacing().inset;
    let x = pane.x.saturating_sub(inset);
    let content = Rect {
        x,
        y: pane.y,
        width: (pane.x + pane.width).saturating_sub(1).saturating_sub(x),
        height: pane.height,
    };
    if content.width < 6 || content.height < 4 {
        return false;
    }

    let meta_h = art_meta_rows(content.height, app.ui.art_metadata);
    let art_h = content.height.saturating_sub(meta_h);
    draw_art_image(f, app, Rect { height: art_h, ..content });
    let meta_area = Rect { y: content.y + art_h, height: meta_h, ..content };
    meta_h > 0 && draw_art_meta(f, app, meta_area)
}

fn draw_art_image(f: &mut Frame, app: &mut App, content: Rect) {
    if content.width < 6 || content.height < 4 {
        return;
    }

    let playing = app.current_track().is_some();
    let covered = playing && app.art.img.is_some() && app.picker.is_some();
    let scaled_up = app.picker.as_ref().is_some_and(|p| p.protocol_type() == ProtocolType::Kitty);
    let placement = match (covered, app.art.img.as_ref(), app.picker.as_ref()) {
        (true, Some(img), Some(picker)) => cover_placement(
            (img.width(), img.height()),
            content,
            picker_cell(picker),
            app.ui.art_pad_px,
            if scaled_up { [0, 0] } else { app.art_max_px },
        ),
        _ => None,
    };
    let rect = if covered {
        placement.as_ref().map(|p| p.rect)
    } else {
        art_rect(content, app.picker.as_ref().map(picker_cell))
    };
    let Some(rect) = rect else {
        placeholder(f, content, "No cover");
        return;
    };
    if !playing {
        placeholder_box(f, rect, "No cover");
        app.art.shown_rect = None;
        return;
    }

    if app.art.protocol.is_some()
        && app.art.shown_rect == Some(rect)
        && app.art.prepared_rect == Some(rect)
    {
        let buf = f.buffer_mut();
        for y in rect.top()..rect.bottom() {
            for x in rect.left()..rect.right() {
                if let Some(cell) = buf.cell_mut((x, y)) {
                    cell.set_diff_option(CellDiffOption::Skip);
                }
            }
        }
        return;
    }

    if let Some(until) = app.art.hold_until {
        if covered && Instant::now() < until {
            return;
        }
        app.art.hold_until = None;
    }

    if app.art.protocol.is_none() || app.art.prepared_rect != Some(rect) {
        app.art.protocol = match (app.picker.as_ref(), app.art.img.as_ref(), placement) {
            (Some(picker), Some(img), Some(placement)) => {
                let placement =
                    if scaled_up { placement.capped(app.art_max_px) } else { placement };
                encode(picker, cover_canvas(img, &placement, art_padding_fill()), rect.into())
            }
            _ => None,
        };
        app.art.prepared_rect = app.art.protocol.as_ref().map(|_| rect);
        if covered && app.art.protocol.is_none() {
            app.art.img = None;
        }
    }
    if let Some(protocol) = app.art.protocol.as_ref() {
        f.render_widget(Image::new(protocol), rect);
        app.art.shown_rect = Some(rect);
        app.art.emitted = true;
    } else {
        placeholder_box(f, rect, "No cover");
        app.art.shown_rect = None;
    }
}

/// `canvas` can be smaller than `cells` only with Kitty, which scales it up.
fn encode(picker: &Picker, canvas: DynamicImage, cells: Size) -> Option<Protocol> {
    let encoded = if picker.protocol_type() == ProtocolType::Kitty {
        let id = RandomState::new().build_hasher().finish() as u32;
        Kitty::new(canvas, cells, id, picker.tmux_detected(), false, false).map(Protocol::Kitty)
    } else {
        picker.new_protocol(canvas, cells, Resize::Fit(None))
    };
    encoded.inspect_err(|e| tracing::warn!("cannot encode the cover: {e}")).ok()
}

fn draw_art_meta(f: &mut Frame, app: &App, area: Rect) -> bool {
    if area.width < 10 || area.height < 3 {
        return false;
    }
    let Some(t) = app.current_track() else { return false };
    draw_divider(f, area, Borders::TOP);
    let text_area = Rect {
        x: area.x + 1,
        y: area.y + 1,
        width: area.width.saturating_sub(2),
        height: area.height.saturating_sub(1),
    };
    if text_area.width == 0 || text_area.height == 0 {
        return false;
    }
    let title = theme::ellipsize(&clean(&t.title), text_area.width);
    let mut title_line =
        vec![Span::styled(title.clone(), theme::text().add_modifier(Modifier::BOLD))];
    // Without the header, this is the only place the playing track's rating shows.
    if let Some(rating) = app.rating_label().filter(|_| app.ui.header_compact) {
        if theme::str_width(&title) + 1 + theme::str_width(&rating) <= text_area.width as usize {
            title_line.push(Span::styled(format!(" {rating}"), theme::accent()));
        }
    }
    let lines = vec![
        Line::from(title_line),
        Line::from(Span::styled(
            theme::ellipsize(&clean(&t.artist), text_area.width),
            theme::secondary(),
        )),
        Line::from(Span::styled(
            theme::ellipsize(&clean(&t.album), text_area.width),
            theme::text(),
        )),
    ];
    f.render_widget(Paragraph::new(lines), text_area);
    true
}

fn art_padding_fill() -> image::Rgba<u8> {
    match theme::theme().background {
        Some(ratatui::style::Color::Rgb(r, g, b)) => image::Rgba([r, g, b, 255]),
        _ => image::Rgba([0, 0, 0, 0]),
    }
}

/// Where a cover sits in an art area: the cells it touches and its pixel offset inside them.
struct CoverPlacement {
    rect: Rect,
    offset: (u32, u32),
    size: (u32, u32),
    /// The pixels of `rect`.
    canvas: (u32, u32),
}

impl CoverPlacement {
    /// The same cells in fewer pixels, with the cover within `max_px`. One factor for both axes:
    /// Kitty keeps the aspect ratio of an image it scales.
    fn capped(self, max_px: [u32; 2]) -> Self {
        let ratio = |cap: u32, side: u32| if cap == 0 { 1.0 } else { cap as f64 / side as f64 };
        let scale = ratio(max_px[0], self.size.0).min(ratio(max_px[1], self.size.1)).min(1.0);
        let px = |v: u32| (v as f64 * scale).round() as u32;
        Self {
            rect: self.rect,
            offset: (px(self.offset.0), px(self.offset.1)),
            size: (px(self.size.0).max(1), px(self.size.1).max(1)),
            canvas: (px(self.canvas.0).max(1), px(self.canvas.1).max(1)),
        }
    }
}

/// The cover fitted and centred in `area` to the pixel, `pad_px` on the limiting axis.
fn cover_placement(
    img_size: (u32, u32),
    area: Rect,
    cell: (u16, u16),
    pad_px: u16,
    max_px: [u32; 2],
) -> Option<CoverPlacement> {
    let (cw, ch) = (area.width as u32 * cell.0 as u32, area.height as u32 * cell.1 as u32);
    if cw == 0 || ch == 0 {
        return None;
    }
    let iw = img_size.0.max(1) as f64;
    let ih = img_size.1.max(1) as f64;
    let pad = (pad_px as u32).min((cw.min(ch) - 1) / 2);
    let (fit_w, fit_h) = (cw - 2 * pad, ch - 2 * pad);
    let mut scale = (fit_w as f64 / iw).min(fit_h as f64 / ih);
    for (cap, side) in [(max_px[0], iw), (max_px[1], ih)] {
        if cap > 0 {
            scale = scale.min(cap as f64 / side);
        }
    }
    let w = ((iw * scale).round() as u32).clamp(1, fit_w);
    let h = ((ih * scale).round() as u32).clamp(1, fit_h);
    let (x, y) = ((cw - w) / 2, (ch - h) / 2);
    let (cell_w, cell_h) = (cell.0 as u32, cell.1 as u32);
    let (col0, row0) = (x / cell_w, y / cell_h);
    let (col1, row1) = ((x + w).div_ceil(cell_w), (y + h).div_ceil(cell_h));
    Some(CoverPlacement {
        rect: Rect::new(
            area.x + col0 as u16,
            area.y + row0 as u16,
            (col1 - col0) as u16,
            (row1 - row0) as u16,
        ),
        offset: (x - col0 * cell_w, y - row0 * cell_h),
        size: (w, h),
        canvas: ((col1 - col0) * cell_w, (row1 - row0) * cell_h),
    })
}

fn cover_canvas(
    img: &DynamicImage,
    placement: &CoverPlacement,
    fill: image::Rgba<u8>,
) -> DynamicImage {
    let (cw, ch) = placement.canvas;
    let (w, h) = placement.size;
    let cover = img.resize_exact(w, h, image::imageops::FilterType::Triangle).to_rgba8();
    let mut canvas = image::RgbaImage::from_pixel(cw, ch, fill);
    let (x, y) = placement.offset;
    image::imageops::overlay(&mut canvas, &cover, x as i64, y as i64);
    DynamicImage::ImageRgba8(canvas)
}

fn art_rect(content: Rect, cell: Option<(u16, u16)>) -> Option<Rect> {
    let (art_w, art_h) = match cell.filter(|c| c.0 > 0 && c.1 > 0) {
        Some(cell) => square_box(content, cell),
        None => two_to_one_box(content),
    };
    if art_w < 4 || art_h < 2 {
        return None;
    }
    Some(Rect {
        x: content.x + (content.width - art_w) / 2,
        y: content.y + (content.height - art_h) / 2,
        width: art_w,
        height: art_h,
    })
}

fn two_to_one_box(content: Rect) -> (u16, u16) {
    let mut art_w = content.width.min(content.height.saturating_mul(2));
    if (content.width - art_w) % 2 == 1 {
        art_w -= 1;
    }
    let mut art_h = art_w.div_ceil(2);
    if (content.height - art_h) % 2 == 1 {
        art_h += 1;
    }
    (art_w, art_h)
}

/// Closest to a pixel square of the shorter side with an even leftover; ties take the larger.
fn square_box(content: Rect, cell: (u16, u16)) -> (u16, u16) {
    let (cw, ch) = (cell.0 as u32, cell.1 as u32);
    let side = (content.width as u32 * cw).min(content.height as u32 * ch);
    let w0 = ((side + cw / 2) / cw).min(content.width as u32);
    let h0 = ((side + ch / 2) / ch).min(content.height as u32);
    let mut best: Option<(u32, u32, u32)> = None;
    for w in w0.saturating_sub(1)..=w0 + 1 {
        for h in h0.saturating_sub(1)..=h0 + 1 {
            if w == 0 || h == 0 || w > content.width as u32 || h > content.height as u32 {
                continue;
            }
            if (content.width as u32 - w) % 2 == 1 || (content.height as u32 - h) % 2 == 1 {
                continue;
            }
            let off = (w * cw).abs_diff(h * ch);
            if best.is_none_or(|(o, bw, bh)| off < o || (off == o && w * h > bw * bh)) {
                best = Some((off, w, h));
            }
        }
    }
    best.map_or((0, 0), |(_, w, h)| (w as u16, h as u16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn square_art_width_matches_the_cell_aspect() {
        assert_eq!(square_art_width(30, (10, 20)), 60);
        assert_eq!(square_art_width(30, (10, 10)), 30);
        assert_eq!(square_art_width(0, (10, 20)), 0);
    }

    #[test]
    fn placeholder_box_centred_in_cells() {
        let cells =
            [Some((8, 18)), Some((16, 36)), Some((22, 46)), Some((10, 20)), Some((9, 16)), None];
        for cell in cells {
            for width in 4..=80u16 {
                for height in 4..=40u16 {
                    let content = Rect { x: 3, y: 5, width, height };
                    let Some(r) = art_rect(content, cell) else { continue };
                    let what = format!("{cell:?} {width}x{height}");
                    assert_eq!(r.x - content.x, content.right() - r.right(), "{what}");
                    assert_eq!(r.y - content.y, content.bottom() - r.bottom(), "{what}");
                    assert!(r.width <= width && r.height <= height, "{what}");
                    let Some((cw, ch)) = cell else { continue };
                    let (pw, ph) = (r.width as u32 * cw as u32, r.height as u32 * ch as u32);
                    let one = cw.max(ch) as u32;
                    let side = (width as u32 * cw as u32).min(height as u32 * ch as u32);
                    assert!(pw.max(ph).abs_diff(side) <= one, "{what}: {pw}x{ph} vs {side}");
                    if r.width < width && r.height < height {
                        assert!(pw.abs_diff(ph) <= one, "{what}: {pw}x{ph}");
                    }
                }
            }
        }
        let r = art_rect(Rect { x: 0, y: 0, width: 40, height: 18 }, Some((16, 36))).expect("box");
        assert_eq!((r.width, r.height), (40, 18));

        for (w, h, want) in
            [(44, 28, (44, 22)), (45, 40, (45, 24)), (30, 10, (20, 10)), (21, 12, (21, 12))]
        {
            let r = art_rect(Rect { x: 0, y: 0, width: w, height: h }, None).expect("box");
            assert_eq!((r.width, r.height), want, "{w}x{h}");
        }

        assert_eq!(art_rect(Rect { x: 0, y: 0, width: 3, height: 10 }, None), None);
        assert_eq!(art_rect(Rect { x: 0, y: 0, width: 10, height: 1 }, None), None);
    }

    fn placed(
        (iw, ih): (u32, u32),
        area: Rect,
        cell: (u16, u16),
        pad: u16,
        cap: [u32; 2],
    ) -> (CoverPlacement, DynamicImage) {
        let img =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(iw, ih, image::Rgb([9, 9, 9])));
        let placement = cover_placement((iw, ih), area, cell, pad, cap).expect("placement");
        let canvas = cover_canvas(&img, &placement, image::Rgba([0, 0, 0, 0]));
        (placement, canvas)
    }

    fn cover_gaps(canvas: &DynamicImage) -> ([u32; 4], (u32, u32)) {
        let rgba = canvas.to_rgba8();
        let (w, h) = rgba.dimensions();
        let (mut x0, mut x1, mut y0, mut y1) = (w, 0, h, 0);
        for (x, y, p) in rgba.enumerate_pixels() {
            if p[3] > 0 {
                x0 = x0.min(x);
                x1 = x1.max(x);
                y0 = y0.min(y);
                y1 = y1.max(y);
            }
        }
        assert!(x0 <= x1 && y0 <= y1, "the cover is on the canvas");
        ([x0, w - 1 - x1, y0, h - 1 - y1], (x1 - x0 + 1, y1 - y0 + 1))
    }

    #[test]
    fn cover_centred_in_pixels_at_every_size() {
        let covers = [(300u32, 300u32), (400, 200), (200, 400), (300, 290)];
        for cell in [(8u16, 18u16), (16, 36), (22, 46)] {
            let pads: &[u16] = if cell == (16, 36) { &[1, 3] } else { &[1] };
            for &pad in pads {
                for width in [20u16, 25, 31, 36, 42, 47, 53, 58, 64, 69] {
                    for height in [8u16, 11, 15, 18, 22, 25, 29, 32] {
                        for (iw, ih) in covers {
                            for cap in [[0u32, 0u32], [200, 300]] {
                                let tag = format!(
                                    "cell {cell:?} pad {pad} pane {width}x{height} cover {iw}x{ih} cap {cap:?}"
                                );
                                let area = Rect::new(3, 2, width, height);
                                let (placement, canvas) = placed((iw, ih), area, cell, pad, cap);
                                let ([cl, cr, ct, cb], (w, h)) = cover_gaps(&canvas);
                                let (cw, ch) = (cell.0 as u32, cell.1 as u32);
                                let (dx, dy) = (
                                    (placement.rect.x - area.x) as u32,
                                    (placement.rect.y - area.y) as u32,
                                );
                                let l = dx * cw + cl;
                                let t = dy * ch + ct;
                                let r = width as u32 * cw - (dx * cw + canvas.width() - cr);
                                let b = height as u32 * ch - (dy * ch + canvas.height() - cb);
                                assert!(l.abs_diff(r) <= 1, "horizontal {l}/{r}: {tag}");
                                assert!(t.abs_diff(b) <= 1, "vertical {t}/{b}: {tag}");
                                if cap == [0, 0] {
                                    let pad = pad as u32;
                                    let wide = l.abs_diff(pad) <= 1 && r.abs_diff(pad) <= 1;
                                    let tall = t.abs_diff(pad) <= 1 && b.abs_diff(pad) <= 1;
                                    assert!(wide || tall, "limiting axis has the padding: {tag}");
                                } else {
                                    assert!(
                                        w <= cap[0] && h <= cap[1],
                                        "{w}x{h} over the cap: {tag}"
                                    );
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn a_capped_cover_keeps_its_place() {
        for cell in [(8u16, 18u16), (17, 35), (22, 46)] {
            for (width, height) in [(66u16, 40u16), (30, 25), (90, 21)] {
                for (iw, ih) in [(900u32, 900u32), (1200, 700), (700, 1200)] {
                    for cap in [[300u32, 300u32], [150, 0], [0, 200]] {
                        let tag =
                            format!("cell {cell:?} pane {width}x{height} {iw}x{ih} cap {cap:?}");
                        let area = Rect::new(3, 2, width, height);
                        let place =
                            || cover_placement((iw, ih), area, cell, 1, [0, 0]).expect("placement");
                        let (full, capped) = (place(), place().capped(cap));
                        assert_eq!(capped.rect, full.rect, "{tag}");
                        for (cap, side) in [(cap[0], capped.size.0), (cap[1], capped.size.1)] {
                            assert!(cap == 0 || side <= cap, "{side} over the cap: {tag}");
                        }
                        let (cw, ch) = (capped.canvas.0 as f64, capped.canvas.1 as f64);
                        let (fw, fh) = (full.canvas.0 as f64, full.canvas.1 as f64);
                        let fit = (fw / cw).min(fh / ch);
                        let (left, top) = ((fw - cw * fit) / 2.0, (fh - ch * fit) / 2.0);
                        for (got, want) in [
                            (left + capped.offset.0 as f64 * fit, full.offset.0),
                            (top + capped.offset.1 as f64 * fit, full.offset.1),
                            (capped.size.0 as f64 * fit, full.size.0),
                            (capped.size.1 as f64 * fit, full.size.1),
                        ] {
                            let off = (got - want as f64).abs();
                            assert!(off <= 1.5 * fit, "{got} for {want}: {tag}");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn cover_canvas_is_only_the_cells_the_cover_touches() {
        let cell = (19u16, 42u16);
        for (width, height) in [(66u16, 71u16), (30, 12), (21, 40)] {
            let area = Rect::new(0, 0, width, height);
            let (placement, canvas) = placed((300, 300), area, cell, 1, [0, 0]);
            let rgba = canvas.to_rgba8();
            let (cw, ch) = (cell.0 as u32, cell.1 as u32);
            let opaque = |xs: std::ops::Range<u32>, ys: std::ops::Range<u32>| {
                ys.flat_map(|y| xs.clone().map(move |x| (x, y)))
                    .any(|(x, y)| rgba.get_pixel(x, y)[3] > 0)
            };
            let (w, h) = (canvas.width(), canvas.height());
            assert!(opaque(0..w, 0..ch), "top cell row is covered: {width}x{height}");
            assert!(opaque(0..w, h - ch..h), "bottom cell row is covered: {width}x{height}");
            assert!(opaque(0..cw, 0..h), "left cell column is covered: {width}x{height}");
            assert!(opaque(w - cw..w, 0..h), "right cell column is covered: {width}x{height}");
            assert!(
                h <= placement.size.1 + 2 * ch && w <= placement.size.0 + 2 * cw,
                "{w}x{h} canvas for a {}x{} cover",
                placement.size.0,
                placement.size.1
            );
            assert!(
                placement.rect.right() <= area.right() && placement.rect.bottom() <= area.bottom()
            );
        }
    }

    #[test]
    fn cover_padding_takes_theme_background() {
        let _palette = theme::palette_test_lock();
        let img =
            DynamicImage::ImageRgb8(image::RgbImage::from_pixel(100, 50, image::Rgb([9, 9, 9])));
        let area = Rect::new(0, 0, 10, 10);
        let canvas = |fill| {
            let placement = cover_placement((100, 50), area, (8, 16), 1, [0, 0]).unwrap();
            cover_canvas(&img, &placement, fill).to_rgba8()
        };
        assert_eq!(canvas(art_padding_fill()).get_pixel(0, 0).0[3], 0);
        let mut palette = theme::theme();
        palette.background = Some(ratatui::style::Color::Rgb(0xef, 0xf1, 0xf5));
        let previous = theme::theme();
        theme::set_theme(palette);
        let fill = art_padding_fill();
        theme::set_theme(previous);
        assert_eq!(fill.0, [0xef, 0xf1, 0xf5, 255]);
        let with = canvas(fill);
        assert_eq!(with.get_pixel(0, 0).0, [0xef, 0xf1, 0xf5, 255]);
        assert_eq!(with.get_pixel(40, 32).0, [9, 9, 9, 255], "the cover itself is untouched");
    }
}
