//! K22 giấy hẹn: take a current, minimal snapshot from the locked appointment.
use super::*;

const WEEKDAYS: [&str; 7] = [
    "Thứ hai",
    "Thứ ba",
    "Thứ tư",
    "Thứ năm",
    "Thứ sáu",
    "Thứ bảy",
    "Chủ nhật",
];

impl Session<'_> {
    pub(super) async fn appointment_print_source(&self, id: i64) -> Result<(Source, bool)> {
        let row = self
            .tx
            .query_opt(
                "SELECT a.visit_id,a.version,p.full_name,p.code,a.reason,a.preparation,
                to_char(a.scheduled_at AT TIME ZONE 'Asia/Ho_Chi_Minh','DD/MM/YYYY'),
                to_char(a.scheduled_at AT TIME ZONE 'Asia/Ho_Chi_Minh','HH24:MI'),
                extract(isodow FROM a.scheduled_at AT TIME ZONE 'Asia/Ho_Chi_Minh')::integer,
                a.status='cancelled', a.scheduled_at
             FROM v2.appointments a JOIN v2.patients p ON p.id=a.patient_id
             WHERE a.id=$1 FOR NO KEY UPDATE OF a",
                &[&id],
            )
            .await?
            .ok_or(Error::MissingRecord)?;
        if !row
            .try_get(10)
            .is_ok_and(super::super::appointments::supported_time)
        {
            return Err(Error::AppointmentField("scheduled_at"));
        }
        let version: i64 = row.get(1);
        let mut src = Source::without_visit(version.to_string());
        src.visit = row.get(0);
        let weekday: i32 = row.get(8);
        let weekday = WEEKDAYS
            .get(weekday.saturating_sub(1) as usize)
            .ok_or(Error::Unavailable)?;
        let day: &str = row.get(6);
        let time: &str = row.get(7);
        src.lines.push(format!("Số lịch hẹn: {id}"));
        src.lines
            .push(format!("Họ tên bệnh nhân: {}", row.get::<_, &str>(2)));
        src.lines
            .push(format!("Mã bệnh nhân: {}", row.get::<_, &str>(3)));
        src.lines.push(format!(
            "Ngày giờ hẹn: {weekday}, {day} lúc {time} (giờ Việt Nam)"
        ));
        src.lines
            .push(format!("Nội dung hẹn: {}", row.get::<_, &str>(4)));
        if let Some(note) = row.get::<_, Option<&str>>(5) {
            src.lines.push(format!("Chuẩn bị: {note}"));
        }
        src.lines.extend([
            String::new(),
            "Người lập giấy hẹn (Ký, ghi rõ họ tên)".into(),
            String::new(),
            String::new(),
            "................................................................".into(),
        ]);
        Ok((src, row.get(9)))
    }
}
