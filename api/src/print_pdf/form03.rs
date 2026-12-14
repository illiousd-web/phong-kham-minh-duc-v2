//! Provisional K26 paper worksheet, not a certificate. Only its first page
//! receives allowlisted K25 administrative lines. All writing cells and all
//! signatures are unpopulated vector boxes, never AcroForm inputs or images.
use super::*;

pub(super) const PAGES: usize = 4;
pub(super) const INVALID_SET: Error = Error::Print("KSK_FORM03_PAGE_SET");

#[cfg_attr(test, derive(Clone))]
pub(super) struct Page {
    set_code: String,
    index: usize,
    content: Vec<u8>,
}

impl Page {
    // A page's visible code/ordinal and its routing metadata are written
    // together. No caller can attach a different tag to finished bytes.
    pub(super) fn finish(
        mut c: Content,
        font: &Face<'_>,
        used: &mut BTreeMap<u16, char>,
        height: f32,
        set_code: &str,
        index: usize,
    ) -> Self {
        c.save_state()
            .transform([1., 0., 0., 1., 318. - MARGIN, 0.]);
        text(
            &mut c,
            font,
            used,
            height - 103.,
            8.5,
            &format!("Mã bộ: {set_code}"),
        );
        c.restore_state();
        text(
            &mut c,
            font,
            used,
            30.,
            9.,
            &format!("Trang {}/{PAGES} · A4", index + 1),
        );
        Self {
            set_code: set_code.into(),
            index,
            content: c.finish().into_vec(),
        }
    }
}

pub(super) fn valid_code(code: &str) -> bool {
    code.len() == 32 && code.bytes().all(|b| matches!(b, b'0'..=b'9' | b'A'..=b'F'))
}

// Verify against the server's expected code, never against a page supplied
// to the assembler. Move payloads together with their original code/index.
pub(super) fn assemble(expected: &str, pages: Vec<Page>) -> Result<[Vec<u8>; PAGES]> {
    if !valid_code(expected) || pages.len() != PAGES {
        return Err(INVALID_SET);
    }
    let mut slots: [Vec<u8>; PAGES] = Default::default();
    for page in pages {
        let slot = slots.get_mut(page.index).ok_or(INVALID_SET)?;
        if page.set_code != expected || page.content.is_empty() || !slot.is_empty() {
            return Err(INVALID_SET);
        }
        *slot = page.content;
    }
    Ok(slots)
}
pub(super) const MAX_ADMIN_LINES: usize = 17;
const WARNING: &str = "[CẦN ĐỐI CHIẾU] — bản tạm, chưa phải mẫu pháp lý đã duyệt";
const RIGHT: f32 = 560.0;

struct Sheet<'a, 'f> {
    c: &'a mut Content,
    font: &'a Face<'f>,
    glyphs: &'a mut BTreeMap<u16, char>,
    h: f32,
}

impl Sheet<'_, '_> {
    fn label(&mut self, x: f32, top: f32, size: f32, label: &str) {
        self.c
            .save_state()
            .transform([1., 0., 0., 1., x - MARGIN, 0.]);
        text(self.c, self.font, self.glyphs, self.h - top, size, label);
        self.c.restore_state();
    }

    fn rule(&mut self, x: f32, top: f32, end: f32) {
        self.c
            .move_to(x, self.h - top)
            .line_to(end, self.h - top)
            .stroke();
    }

    fn frame(&mut self, x: f32, top: f32, w: f32, h: f32) {
        self.c.rect(x, self.h - top - h, w, h).stroke();
    }

    fn section(&mut self, top: f32, title: &str) {
        self.c
            .set_fill_rgb(0.91, 0.96, 0.96)
            .rect(MARGIN, self.h - top - 22., RIGHT - MARGIN, 22.)
            .fill_nonzero();
        self.c.set_fill_rgb(0.03, 0.27, 0.31);
        self.label(42., top + 15., 11., title);
        self.c.set_fill_rgb(0.05, 0.08, 0.11);
    }

    fn field(&mut self, top: f32, label: &str, start: f32) {
        self.label(MARGIN, top, BODY_SIZE, label);
        self.rule(start, top + 2., RIGHT);
    }

    fn admin(&mut self, lines: &[String]) {
        self.section(116., "01   /   HÀNH CHÍNH   ·   Người từ đủ 18 tuổi");
        for (i, line) in lines.iter().enumerate() {
            self.label(MARGIN, 158. + i as f32 * 14., BODY_SIZE, line);
        }
        let start = 158. + lines.len() as f32 * 14. + 14.;
        self.field(start, "Giới tính", 95.);
        self.label(MARGIN, start + 32., BODY_SIZE, "CCCD (ghi tay)");
        for i in 0..12 {
            self.frame(134. + i as f32 * 24., start + 14., 24., 26.);
        }
        self.label(
            MARGIN,
            start + 60.,
            9.,
            "Ngày cấp: ......... / ......... / ...............                 Nơi cấp:",
        );
        self.rule(260., start + 62., RIGHT);
        for (i, (label, x)) in [
            ("Dân tộc", 89.),
            ("Đối tượng khám", 130.),
            ("Nguồn chi trả", 117.),
            ("Nhóm máu (nếu biết)", 151.),
            ("Nơi ở hiện tại", 120.),
            ("Nghề nghiệp", 115.),
            ("Nơi làm việc hoặc học tập", 176.),
            ("Lý do khám", 113.),
        ]
        .iter()
        .enumerate()
        {
            self.field(start + 89. + i as f32 * 26., label, *x);
        }
        let y = start + 295.;
        self.rule(MARGIN, y, RIGHT);
        self.label(
            MARGIN,
            y + 28.,
            9.,
            "Dòng trống dành cho ghi tay. Không điền thông tin định danh vào phần mềm.",
        );
        self.label(
            MARGIN,
            y + 46.,
            9.,
            "Chưa xác nhận kết quả khám. Không sử dụng bản tạm thay cho giấy khám sức khỏe.",
        );
    }

    fn history(&mut self) {
        self.section(116., "02   /   TIỀN SỬ   ·   Người được khám tự khai");
        self.field(159., "Tiền sử gia đình", 122.);
        self.rule(MARGIN, 181., RIGHT);
        self.label(42., 204., 10., "Tiền sử bản thân");
        self.label(452., 204., 10., "Có");
        self.label(499., 204., 10., "Không");
        self.rule(MARGIN, 211., RIGHT);
        for (i, label) in [
            "Bệnh hoặc chấn thương trong 5 năm gần đây",
            "Thần kinh hoặc chấn thương đầu",
            "Bệnh mắt, giảm thị lực (không kể đeo kính thuốc)",
            "Bệnh tai, nghe kém hoặc mất thăng bằng",
            "Bệnh tim mạch",
            "Tiền sử can thiệp tim mạch",
            "Huyết áp cao",
            "Khó thở",
            "Bệnh phổi, hen, khí phế thũng, viêm phế quản mạn",
            "Bệnh thận hoặc lọc máu",
            "Lệ thuộc rượu, bia",
            "Đái tháo đường, kiểm soát đường huyết",
            "Bệnh lý tâm thần",
            "Rối loạn hoặc mất ý thức",
            "Ngất, chóng mặt",
            "Bệnh đường tiêu hóa",
            "Bất thường giấc ngủ, ngừng thở khi ngủ, ngủ rũ, ngáy lớn",
            "Đột quỵ hoặc liệt",
            "Bệnh hoặc chấn thương cột sống",
            "Thường xuyên dùng rượu",
            "Ma túy hoặc chất gây nghiện",
            "Bệnh khác (ghi rõ):",
        ]
        .iter()
        .enumerate()
        {
            let y = 225. + i as f32 * 18.;
            self.label(42., y, 9.5, &format!("{:02}     {label}", i + 1));
            self.frame(453., y - 9., 10., 10.);
            self.frame(506., y - 9., 10., 10.);
            self.rule(MARGIN, y + 4., RIGHT);
        }
        self.field(630., "Đang điều trị, thuốc và liều (nếu có)", 230.);
        self.rule(MARGIN, 652., RIGHT);
        self.field(675., "Tiền sử thai sản (nếu có)", 176.);
        self.label(MARGIN,704.,10.,"Tôi xác nhận nội dung tự khai.                       Ngày ........... tháng ........... năm ................");
        self.label(317., 724., 10., "Người được khám (ký tay và ghi họ tên)");
        self.rule(318., 784., RIGHT);
    }

    fn table(&mut self, top: f32, row: f32, labels: &[&str]) {
        self.label(41., top - 6., 9., "Nội dung");
        self.label(221., top - 6., 9., "Ghi nhận / phân loại");
        self.label(441., top - 6., 9., "Bác sĩ ký tay");
        let end = top + labels.len() as f32 * row;
        self.frame(MARGIN, top, RIGHT - MARGIN, end - top);
        for x in [214., 432.] {
            self.c
                .move_to(x, self.h - top)
                .line_to(x, self.h - end)
                .stroke();
        }
        for (i, label) in labels.iter().enumerate() {
            let y = top + i as f32 * row;
            if i != 0 {
                self.rule(MARGIN, y, RIGHT);
            }
            self.label(42., y + row * 0.5 + 3., 9.5, label);
        }
    }

    fn physical(&mut self) {
        self.section(116., "03   /   THỂ LỰC");
        self.label(MARGIN,162.,10.,"Chiều cao: .................. cm            Cân nặng: .................. kg             BMI: .............................");
        self.label(MARGIN,188.,10.,"Mạch: ........................... lần/phút                     Huyết áp: ................ / ................ mmHg");
        self.section(207., "04   /   KHÁM LÂM SÀNG");
        self.table(
            257.,
            34.,
            &[
                "Nội • Tim mạch",
                "Nội • Hô hấp",
                "Nội • Tiêu hóa",
                "Nội • Thận, tiết niệu, sinh dục",
                "Nội • Nội tiết",
                "Nội • Cơ xương khớp",
                "Nội • Thần kinh",
                "Nội • Tâm thần",
                "Ngoại khoa",
                "Da liễu",
                "Sản phụ khoa",
                "Mắt • Có kính / không kính",
                "Tai mũi họng • Thính lực",
                "Răng hàm mặt • Hàm trên / dưới",
            ],
        );
        self.field(761., "Ghi nhận khác", 115.);
        self.rule(MARGIN, 784., RIGHT);
    }

    fn conclusion(&mut self) {
        self.section(116., "05   /   CẬN LÂM SÀNG");
        self.label(
            MARGIN,
            160.,
            10.,
            "Phân loại để đi học, đi làm (nếu áp dụng)",
        );
        self.table(
            186.,
            42.,
            &[
                "Huyết học",
                "Sinh hóa máu",
                "Xét nghiệm nước tiểu",
                "X-quang tim phổi",
                "Kết quả khác",
            ],
        );
        self.label(MARGIN, 422., 10., "Khám định kỳ (nếu áp dụng)");
        self.table(447., 60., &["Theo chỉ định của bác sĩ"]);
        self.section(529., "06   /   KẾT LUẬN");
        self.field(576., "Tình trạng sức khỏe, bệnh hoặc tật", 224.);
        self.rule(MARGIN, 602., RIGHT);
        self.field(628., "Phân loại sức khỏe", 147.);
        self.label(
            303.,
            662.,
            10.,
            "Ngày ........... tháng ........... năm ................",
        );
        self.label(303., 686., 10., "Người kết luận (ký tay và ghi họ tên)");
        self.rule(303., 756., RIGHT);
        self.label(MARGIN, 783., 9., "Con dấu: [CẦN ĐỐI CHIẾU]");
    }
}

pub(super) fn paint(
    c: &mut Content,
    font: &Face<'_>,
    glyphs: &mut BTreeMap<u16, char>,
    h: f32,
    page: usize,
    lines: &[String],
) -> Result<()> {
    let mut s = Sheet { c, font, glyphs, h };
    s.c.set_line_width(0.55).set_stroke_rgb(0.48, 0.6, 0.63);
    match page {
        0 => s.admin(lines),
        1 => s.history(),
        2 => s.physical(),
        3 => s.conclusion(),
        _ => return Err(INVALID_SET),
    }
    s.rule(MARGIN, 796., RIGHT);
    s.c.set_fill_rgb(0.58, 0.10, 0.12);
    s.label(140., 812., 9.5, WARNING);
    s.c.set_fill_rgb(0.05, 0.08, 0.11);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    const B: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB";

    fn document(who: &str) -> Document {
        Document {
            title: "MẪU 03".into(),
            lines: vec![format!("Họ và tên: {who}")],
            visit_cancelled: false,
            self_approved: false,
            appointment_cancelled: false,
            provisional_ksk: true,
        }
    }

    fn actual_pages(who: &str, code: &str) -> (Vec<u8>, Vec<Page>) {
        let mut captured = Vec::new();
        let pdf = render_with_page_input(
            &document(who),
            Paper::A4,
            Mark::Original,
            "GIẢ",
            Some(code),
            |pages| {
                captured.clone_from(&pages);
                pages
            },
        )
        .unwrap();
        (pdf, captured)
    }

    fn assert_rejected(result: Result<Vec<u8>>) {
        assert!(matches!(result, Err(Error::Print("KSK_FORM03_PAGE_SET"))));
    }

    #[test]
    fn two_fake_members_interleaved_pages_reassemble_in_order_or_reject() {
        let (pdf_a, a) = actual_pages("Người GIẢ A", A);
        let (pdf_b, b) = actual_pages("Người GIẢ B", B);
        let interleaved: Vec<Page> = a
            .iter()
            .rev()
            .zip(b.iter().rev())
            .flat_map(|(a, b)| [b.clone(), a.clone()])
            .collect();
        // Feed shuffled pages from the interleaved input into the actual
        // server PDF writer, once per verified member's expected set.
        for (code, who, expected_pdf) in [(A, "Người GIẢ A", pdf_a), (B, "Người GIẢ B", pdf_b)]
        {
            let grouped = render_with_page_input(
                &document(who),
                Paper::A4,
                Mark::Original,
                "GIẢ",
                Some(code),
                |_| {
                    interleaved
                        .iter()
                        .filter(|p| p.set_code == code)
                        .cloned()
                        .collect()
                },
            )
            .unwrap();
            assert_eq!(
                grouped, expected_pdf,
                "the exact four page streams and order must be unchanged"
            );
        }
        let mixed = |pages| {
            render_with_page_input(
                &document("Người GIẢ A"),
                Paper::A4,
                Mark::Original,
                "GIẢ",
                Some(A),
                |_| pages,
            )
        };
        // A foreign page has exactly the right ordinal but the wrong set.
        let mut swapped = a.clone();
        swapped[1] = b[1].clone();
        assert_rejected(mixed(swapped));
        assert_rejected(mixed(interleaved));
        assert_rejected(mixed(b));
        let mut duplicate = a.clone();
        duplicate[1] = a[0].clone();
        assert_rejected(mixed(duplicate));
        assert_rejected(mixed(a[..3].to_vec()));
        let mut out_of_range = a.clone();
        out_of_range[1].index = PAGES;
        assert_rejected(mixed(out_of_range));
        assert_rejected(render(
            &document("Người GIẢ A"),
            Paper::A4,
            Mark::Original,
            "GIẢ",
            None,
        ));
        assert_rejected(render(
            &document("Người GIẢ A"),
            Paper::A4,
            Mark::Original,
            "GIẢ",
            Some(""),
        ));
    }
}
