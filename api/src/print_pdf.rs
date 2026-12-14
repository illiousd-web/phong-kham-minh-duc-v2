//! K21: deterministic, offline PDF from trusted server-only document lines.
mod form03;

use pdf_writer::{
    Content, Filter, Finish, Name, Pdf, Rect, Ref, Str, TextStr,
    types::{CidFontType, FontFlags, SystemInfo},
};
use std::{collections::BTreeMap, io::Write, sync::OnceLock};
use store::auth::{Error, Result};
use store::clinic::printing::{Document, Paper};
use ttf_parser::{Face, GlyphId};
use unicode_normalization::UnicodeNormalization;

// The approved print logo from the Minh Đức project assets; never use a
// request-controlled image or the workstation's logo path.
const CLINIC_LOGO: &[u8] = include_bytes!("../assets/minh-duc-print-logo.png");
const LOGO_RESOURCE: Name<'static> = Name(b"ClinicLogo");
const LOGO_WIDTH: f32 = 68.0;
const LOGO_BOTTOM: f32 = 73.0;
const LOGO_GAP: f32 = 12.0;

struct PrintLogo {
    width: i32,
    height: i32,
    compressed: Vec<u8>,
}

fn print_logo() -> Result<&'static PrintLogo> {
    static LOGO: OnceLock<Option<PrintLogo>> = OnceLock::new();
    LOGO.get_or_init(|| {
        let pixels = image::load_from_memory_with_format(CLINIC_LOGO, image::ImageFormat::Png)
            .ok()?
            .into_rgba8();
        let mut rgb = Vec::with_capacity(pixels.len() / 4 * 3);
        for p in pixels.pixels() {
            let alpha = u32::from(p[3]);
            for channel in &p.0[..3] {
                // Composite transparent pixels on white paper, preserving
                // the approved colors of all opaque pixels.
                rgb.push(((u32::from(*channel) * alpha + 255 * (255 - alpha) + 127) / 255) as u8);
            }
        }
        let mut encoder =
            flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(&rgb).ok()?;
        Some(PrintLogo {
            width: pixels.width().try_into().ok()?,
            height: pixels.height().try_into().ok()?,
            compressed: encoder.finish().ok()?,
        })
    })
    .as_ref()
    .ok_or(Error::Unavailable)
}

const FONT: &[u8] = include_bytes!("../assets/clinic-print-latin.ttf");
const MARGIN: f32 = 35.0;
const TEXT: Name<'static> = Name(b"F1");
const FONT_NAME: Name<'static> = Name(b"NotoSans-Regular");
const CMAP: SystemInfo<'static> = SystemInfo {
    registry: Str(b"Adobe"),
    ordering: Str(b"Identity"),
    supplement: 0,
};
const MAX_PAGES: usize = 48;
const BODY_SIZE: f32 = 10.5;
const LINE_HEIGHT: f32 = 14.0;
const FIRST_LINE: f32 = 112.0;
const LAST_LINE: f32 = 51.0;

#[derive(Clone, Copy)]
pub(crate) enum Mark {
    Preview,
    Original,
    Reprint,
}
impl Mark {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Preview => "XEM TRƯỚC — KHÔNG PHẢI BẢN CẤP IN",
            Self::Original => "",
            Self::Reprint => "BẢN IN LẠI",
        }
    }
}

fn glyph(face: &Face<'_>, ch: char) -> (GlyphId, char) {
    face.glyph_index(ch)
        .map(|id| (id, ch))
        .or_else(|| face.glyph_index('?').map(|id| (id, '?')))
        .unwrap_or((GlyphId(0), '?'))
}

// Mẫu 03 contains identity-bearing names. Use the same embedded font and
// canonical normalization as `text`, but never its replacement glyph or
// dropped controls. This renderer does not shape residual combining marks.
pub(crate) fn validate_form03_text(doc: &Document) -> Result<()> {
    let font = Face::parse(FONT, 0).map_err(|_| Error::Unavailable)?;
    for ch in doc
        .title
        .nfc()
        .chain(doc.lines.iter().flat_map(|line| line.nfc()))
    {
        let printable = !ch.is_control()
            && !matches!(ch, '\u{00ad}' | '\u{fffd}')
            && !unicode_normalization::char::is_combining_mark(ch)
            && font.glyph_index(ch).is_some_and(|id| {
                id.0 != 0
                    && font.glyph_hor_advance(id).unwrap_or(0) > 0
                    && (ch == ' '
                        || font
                            .glyph_bounding_box(id)
                            .is_some_and(|b| b.x_min < b.x_max && b.y_min < b.y_max))
            });
        if !printable {
            return Err(Error::Print("KSK_FORM03_PRINT_TEXT"));
        }
    }
    Ok(())
}

fn units(face: &Face<'_>, g: GlyphId) -> f32 {
    f32::from(face.glyph_hor_advance(g).unwrap_or(face.units_per_em()))
        / f32::from(face.units_per_em())
}

fn wrap(face: &Face<'_>, lines: &[String], width: f32, max_lines: usize) -> Result<Vec<String>> {
    let mut out = Vec::new();
    let limit = (width - 2.0 * MARGIN) / BODY_SIZE;
    for source in lines {
        let mut line = String::new();
        let mut width = 0.0;
        for ch in source.nfc().chain(['\n']) {
            let advance = units(face, glyph(face, ch).0);
            if ch == '\n' || width + advance > limit {
                out.push(std::mem::take(&mut line));
                if out.len() > max_lines {
                    return Err(Error::Print("PRINT_TOO_LONG"));
                }
                width = 0.0;
            }
            if !ch.is_control() {
                line.push(ch);
                width += advance;
            } else if ch == '\t' {
                line.push(' ');
                width += advance;
            }
        }
    }
    if out.is_empty() {
        return Err(Error::Print("PRINT_NOT_READY"));
    }
    Ok(out)
}

fn text(
    c: &mut Content,
    face: &Face<'_>,
    used: &mut BTreeMap<u16, char>,
    y: f32,
    size: f32,
    line: &str,
) {
    let bytes: Vec<u8> = line
        .nfc()
        .flat_map(|ch| {
            let (id, ch) = glyph(face, ch);
            used.entry(id.0).or_insert(ch);
            id.0.to_be_bytes()
        })
        .collect();
    c.begin_text()
        .set_font(TEXT, size)
        .next_line(MARGIN, y)
        .show(Str(&bytes))
        .end_text();
}

pub(crate) fn render(
    doc: &Document,
    paper: Paper,
    mark: Mark,
    issue: &str,
    set_code: Option<&str>,
) -> Result<Vec<u8>> {
    render_with_page_input(doc, paper, mark, issue, set_code, |pages| pages)
}

fn render_with_page_input(
    doc: &Document,
    paper: Paper,
    mark: Mark,
    issue: &str,
    set_code: Option<&str>,
    page_input: impl FnOnce(Vec<form03::Page>) -> Vec<form03::Page>,
) -> Result<Vec<u8>> {
    if doc.provisional_ksk != set_code.is_some() || set_code.is_some_and(|c| !form03::valid_code(c))
    {
        return Err(form03::INVALID_SET);
    }
    let (w, h) = paper.size_mm();
    let (width, height) = (w * 72.0 / 25.4, h * 72.0 / 25.4);
    let cancelled = doc.visit_cancelled || doc.appointment_cancelled;
    let first_line = FIRST_LINE + 16.0 * (u8::from(cancelled) + u8::from(doc.self_approved)) as f32;
    let lines_per_page = ((height - first_line - LAST_LINE) / LINE_HEIGHT).floor() as usize + 1;
    let f = Face::parse(FONT, 0).map_err(|_| Error::Unavailable)?;
    let lines = wrap(&f, &doc.lines, width, lines_per_page * MAX_PAGES)?;
    let title_width: f32 = doc.title.nfc().map(|ch| units(&f, glyph(&f, ch).0)).sum();
    let header_width = width - 2.0 * MARGIN - LOGO_WIDTH - LOGO_GAP;
    let title_size = 17.0_f32.min(header_width / title_width);
    let issue_width: f32 = issue.nfc().map(|ch| units(&f, glyph(&f, ch).0)).sum();
    let issue_size = BODY_SIZE.min(header_width / issue_width);
    let logo = print_logo()?;
    let mut pdf = Pdf::new();
    let [root, pages, font, cid, descriptor, font_data, unicode] =
        [1, 2, 3, 4, 5, 6, 7].map(Ref::new);
    pdf.catalog(root).pages(pages).lang(TextStr("vi"));
    let n = if doc.provisional_ksk {
        if !matches!(paper, Paper::A4) || lines.len() > form03::MAX_ADMIN_LINES {
            return Err(Error::Print("PRINT_TOO_LONG"));
        }
        form03::PAGES as i32
    } else {
        lines.len().div_ceil(lines_per_page) as i32
    };
    let logo_id = Ref::new(8 + 2 * n);
    pdf.pages(pages)
        .kids((0..n).map(|i| Ref::new(8 + 2 * i)))
        .count(n);
    let mut used = BTreeMap::new();
    let mut form_pages = Vec::new();
    for i in 0..n as usize {
        let page = Ref::new(8 + 2 * i as i32);
        let body = Ref::new(9 + 2 * i as i32);
        let mut sheet = pdf.page(page);
        sheet
            .parent(pages)
            .media_box(Rect::new(0.0, 0.0, width, height))
            .contents(body);
        {
            let mut resources = sheet.resources();
            resources.fonts().pair(TEXT, font);
            resources.x_objects().pair(LOGO_RESOURCE, logo_id);
        }
        sheet.finish();
        let mut c = Content::new();
        c.save_state()
            .transform([
                LOGO_WIDTH,
                0.0,
                0.0,
                LOGO_WIDTH * logo.height as f32 / logo.width as f32,
                width - MARGIN - LOGO_WIDTH,
                height - LOGO_BOTTOM,
            ])
            .x_object(LOGO_RESOURCE)
            .restore_state();
        c.set_fill_rgb(0.04, 0.22, 0.28);
        text(&mut c, &f, &mut used, height - 45.0, title_size, &doc.title);
        text(&mut c, &f, &mut used, height - 64.0, issue_size, issue);
        if !mark.label().is_empty() {
            c.set_fill_rgb(0.58, 0.10, 0.12);
            text(&mut c, &f, &mut used, height - 83.0, 14.0, mark.label());
        }
        if cancelled {
            let label = if doc.appointment_cancelled {
                "LỊCH HẸN ĐÃ HỦY"
            } else {
                "LƯỢT ĐÃ HỦY"
            };
            c.set_fill_rgb(0.58, 0.10, 0.12);
            text(&mut c, &f, &mut used, height - 102.0, 13.0, label);
        }
        if doc.self_approved {
            let offset = if cancelled { 118.0 } else { 102.0 };
            c.set_fill_rgb(0.04, 0.22, 0.28);
            text(&mut c, &f, &mut used, height - offset, 13.0, "TỰ DUYỆT");
        }
        c.set_fill_rgb(0.05, 0.08, 0.11);
        if let Some(code) = set_code {
            form03::paint(&mut c, &f, &mut used, height, i, &lines)?;
            form_pages.push(form03::Page::finish(c, &f, &mut used, height, code, i));
        } else {
            let rows = &lines[i * lines_per_page..lines.len().min((i + 1) * lines_per_page)];
            for (row, line) in rows.iter().enumerate() {
                text(
                    &mut c,
                    &f,
                    &mut used,
                    height - first_line - row as f32 * LINE_HEIGHT,
                    BODY_SIZE,
                    line,
                );
            }
            text(
                &mut c,
                &f,
                &mut used,
                30.0,
                9.0,
                &format!("Trang {}/{} · {}", i + 1, n, paper.code()),
            );
            pdf.stream(body, &c.finish());
        }
    }
    if let Some(code) = set_code {
        for (i, body) in form03::assemble(code, page_input(form_pages))?
            .iter()
            .enumerate()
        {
            pdf.stream(Ref::new(9 + 2 * i as i32), body);
        }
    }
    let mut image = pdf.image_xobject(logo_id, &logo.compressed);
    image.filter(Filter::FlateDecode);
    image
        .width(logo.width)
        .height(logo.height)
        .bits_per_component(8);
    image.color_space().device_rgb();
    image.finish();
    pdf.type0_font(font)
        .base_font(FONT_NAME)
        .encoding_predefined(Name(b"Identity-H"))
        .descendant_font(cid)
        .to_unicode(unicode);
    {
        let mut info = pdf.cid_font(cid);
        info.subtype(CidFontType::Type2)
            .base_font(FONT_NAME)
            .system_info(CMAP)
            .font_descriptor(descriptor)
            .cid_to_gid_map_predefined(Name(b"Identity"));
        let mut widths = info.widths();
        widths.consecutive(
            0,
            (0..f.number_of_glyphs()).map(|id| 1000.0 * units(&f, GlyphId(id))),
        );
    }
    let scale = 1000.0 / f32::from(f.units_per_em());
    let b = f.global_bounding_box();
    pdf.font_descriptor(descriptor)
        .name(FONT_NAME)
        .flags(FontFlags::SYMBOLIC)
        .bbox(Rect::new(
            f32::from(b.x_min) * scale,
            f32::from(b.y_min) * scale,
            f32::from(b.x_max) * scale,
            f32::from(b.y_max) * scale,
        ))
        .italic_angle(0.0)
        .ascent(f32::from(f.ascender()) * scale)
        .descent(f32::from(f.descender()) * scale)
        .cap_height(f32::from(f.capital_height().unwrap_or(f.ascender())) * scale)
        .stem_v(80.0)
        .font_file2(font_data);
    pdf.stream(font_data, FONT)
        .pair(Name(b"Length1"), FONT.len() as i32)
        .finish();
    let mut cmap = pdf_writer::types::UnicodeCmap::new(Name(b"PrintUnicode"), CMAP);
    for (id, ch) in used {
        cmap.pair(id, ch);
    }
    pdf.cmap(unicode, &cmap.finish());
    Ok(pdf.finish())
}
