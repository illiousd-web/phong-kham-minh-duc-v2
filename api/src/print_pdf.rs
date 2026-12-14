//! K21: deterministic, offline PDF from trusted server-only document lines.
use pdf_writer::{
    Content, Finish, Name, Pdf, Rect, Ref, Str, TextStr,
    types::{CidFontType, FontFlags, SystemInfo},
};
use std::collections::BTreeMap;
use store::auth::{Error, Result};
use store::clinic::printing::{Document, Paper};
use ttf_parser::{Face, GlyphId};
use unicode_normalization::UnicodeNormalization;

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

pub(crate) fn render(doc: &Document, paper: Paper, mark: Mark, issue: &str) -> Result<Vec<u8>> {
    let (w, h) = paper.size_mm();
    let (width, height) = (w * 72.0 / 25.4, h * 72.0 / 25.4);
    let first_line = FIRST_LINE + if doc.visit_cancelled { 16.0 } else { 0.0 };
    let lines_per_page = ((height - first_line - LAST_LINE) / LINE_HEIGHT).floor() as usize + 1;
    let f = Face::parse(FONT, 0).map_err(|_| Error::Unavailable)?;
    let lines = wrap(&f, &doc.lines, width, lines_per_page * MAX_PAGES)?;
    let title_width: f32 = doc.title.nfc().map(|ch| units(&f, glyph(&f, ch).0)).sum();
    let title_size = 17.0_f32.min((width - 2.0 * MARGIN) / title_width);
    let mut pdf = Pdf::new();
    let [root, pages, font, cid, descriptor, font_data, unicode] =
        [1, 2, 3, 4, 5, 6, 7].map(Ref::new);
    pdf.catalog(root).pages(pages).lang(TextStr("vi"));
    let n = lines.len().div_ceil(lines_per_page) as i32;
    pdf.pages(pages)
        .kids((0..n).map(|i| Ref::new(8 + 2 * i)))
        .count(n);
    let mut used = BTreeMap::new();
    for (i, rows) in lines.chunks(lines_per_page).enumerate() {
        let page = Ref::new(8 + 2 * i as i32);
        let body = Ref::new(9 + 2 * i as i32);
        pdf.page(page)
            .parent(pages)
            .media_box(Rect::new(0.0, 0.0, width, height))
            .contents(body)
            .resources()
            .fonts()
            .pair(TEXT, font);
        let mut c = Content::new();
        c.set_fill_rgb(0.04, 0.22, 0.28);
        text(&mut c, &f, &mut used, height - 45.0, title_size, &doc.title);
        text(&mut c, &f, &mut used, height - 64.0, BODY_SIZE, issue);
        if !mark.label().is_empty() {
            c.set_fill_rgb(0.58, 0.10, 0.12);
            text(&mut c, &f, &mut used, height - 83.0, 14.0, mark.label());
        }
        if doc.visit_cancelled {
            c.set_fill_rgb(0.58, 0.10, 0.12);
            text(&mut c, &f, &mut used, height - 102.0, 13.0, "LƯỢT ĐÃ HỦY");
        }
        c.set_fill_rgb(0.05, 0.08, 0.11);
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
