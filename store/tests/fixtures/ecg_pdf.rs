//! Generate only blank, synthetic ECG test pages. Whitespace pads the first
//! content stream (not trailing garbage) to exercise exact transport limits.
pub fn blank_pdf(pages: usize, size: usize) -> Vec<u8> {
    use std::fmt::Write;
    let mut padding = 0;
    for _ in 0..6 {
        let mut data = String::from("%PDF-1.7\n% ECG TEST GIẢ\n");
        let mut offsets = Vec::new();
        let kids: String = (4..4 + pages).map(|id| format!("{id} 0 R ")).collect();
        for body in [
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            format!("<< /Type /Pages /Count {pages} /Kids [ {kids}] >>"),
            format!("<< /Length {padding} >>\nstream\n{}\nendstream"," ".repeat(padding))
        ].into_iter().chain((0..pages).map(|_|"<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << >> /Contents 3 0 R >>".to_owned())){
            offsets.push(data.len());
            writeln!(data,"{} 0 obj\n{body}\nendobj",offsets.len()).unwrap();
        }
        let xref = data.len();
        let count = offsets.len() + 1;
        writeln!(data, "xref\n0 {count}\n0000000000 65535 f ").unwrap();
        for at in offsets {
            writeln!(data, "{at:010} 00000 n ").unwrap();
        }
        writeln!(
            data,
            "trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF"
        )
        .unwrap();
        if size == 0 || size == data.len() {
            return data.into_bytes();
        }
        padding = padding + size - data.len();
    }
    panic!("Fake PDF generation failed");
}
