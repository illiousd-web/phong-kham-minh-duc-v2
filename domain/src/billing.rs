//! K13: the one integer-only formula for both queue and receipt.
use crate::{Money, MoneyError};
use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};

/// Do not allow invisible-only transfer references/reasons or bidirectional
/// controls that could change the displayed order of a receipt. Use the
/// existing Unicode folding logic only as a visibility check, never as the
/// stored receipt text or as a transaction identifier.
pub fn receipt_text(value: &str, limit: usize) -> bool {
    (1..=limit).contains(&value.chars().count())
        && !value.chars().any(|c| {
            matches!(
                c.general_category(),
                GeneralCategory::Control | GeneralCategory::Format
            )
        })
        && !crate::drugs::drug_key(value).is_empty()
}

/// Prices come exclusively from a versioned catalogue, never from a payment.
pub fn total(prices: impl IntoIterator<Item = Money>) -> Result<Money, MoneyError> {
    prices.into_iter().try_fold(Money::zero(), |sum, price| {
        if price.dong() <= 0 {
            return Err(MoneyError::InvalidFormat);
        }
        sum.checked_add(price)
    })
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Balance {
    pub total: Money,
    pub discount: Money,
    pub due: Money,
    pub paid: Money,
    pub refund: Money,
}

/// None = inconsistent ledger. Do not render a guessed amount or finalize.
/// A cancellation voids the receipt, not the history of the payment.
pub fn balance(
    total: Money,
    discount: Option<(Money, Money)>,
    payment: Option<Money>,
    terminal: Option<(&str, Money, Money)>,
) -> Option<Balance> {
    let mut due = total;
    if let Some((before, after)) = discount {
        if before != total || after.dong() < 0 || after.dong() >= before.dong() {
            return None;
        }
        due = after;
    }
    let discount = total.checked_sub(due).ok()?;
    if total.dong() < 0 || payment.is_some_and(|p| p != due) {
        return None;
    }
    let refund = match terminal {
        Some(("refund", before, after))
            if Some(before) == payment && after.dong() >= 0 && after.dong() < before.dong() =>
        {
            before.checked_sub(after).ok()?
        }
        Some(("cancel", before, after)) if Some(before) == payment && after == Money::zero() => {
            Money::zero()
        }
        Some(("no_charge", before, after))
            if payment.is_none() && before == due && after == Money::zero() =>
        {
            Money::zero()
        }
        None => Money::zero(),
        Some(_) => return None,
    };
    Some(Balance {
        total,
        discount,
        due: if payment.is_some() || terminal.is_some() {
            Money::zero()
        } else {
            due
        },
        paid: payment.unwrap_or(Money::zero()),
        refund,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn receipt_text_rejects_blank_and_directional_controls() {
        for empty in [
            "",
            "   ",
            "\u{2060}",
            "\u{200E}",
            "\u{034F}",
            "\u{2800}",
            "1\u{202E}2",
        ] {
            assert!(!receipt_text(empty, 100));
        }
        assert!(receipt_text("Đối chiếu giả", 100));
        assert!(receipt_text("ABC-123", 100));
    }

    #[test]
    fn checked_whole_dong_and_fail_closed_inconsistent_ledger() {
        let m = Money::from_dong;
        assert_eq!(total([m(i64::MAX), m(1)]), Err(MoneyError::Overflow));
        assert!(total([m(-1)]).is_err());
        assert_eq!(total([m(i64::MAX)]), Ok(m(i64::MAX)));
        assert!(balance(m(50), Some((m(51), m(49))), None, None).is_none());
        assert!(balance(m(50), Some((m(50), m(-1))), None, None).is_none());
        assert!(balance(m(50), None, Some(m(49)), None).is_none());
        assert!(balance(m(50), None, Some(m(50)), Some(("no_charge", m(50), m(0)))).is_none());
        assert!(balance(m(50), None, Some(m(50)), Some(("refund", m(50), m(-1)))).is_none());
        let discount = Some((m(50), m(40)));
        assert_eq!(balance(m(50), discount, None, None).unwrap().due, m(40));
        let after = balance(m(50), discount, Some(m(40)), Some(("refund", m(40), m(1)))).unwrap();
        assert_eq!(
            (after.due, after.paid, after.refund, after.discount),
            (m(0), m(40), m(39), m(10))
        );
    }
}
