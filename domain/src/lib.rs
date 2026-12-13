//! Đồng Việt Nam nguyên. Không định nghĩa phép chia hay làm tròn.
pub mod billing;
pub mod clinic;
pub mod drugs;
use std::{fmt, str::FromStr};

/// ```compile_fail,E0616
/// let value = domain::Money::from_dong(1);
/// let _ = value.0;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Money(i64);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoneyError {
    Overflow,
    InvalidFormat,
}

impl Money {
    pub const fn from_dong(value: i64) -> Self {
        Self(value)
    }
    pub const fn zero() -> Self {
        Self::from_dong(0)
    }
    pub const fn dong(self) -> i64 {
        self.0
    }

    pub fn checked_add(self, other: Self) -> Result<Self, MoneyError> {
        self.0
            .checked_add(other.0)
            .map(Self)
            .ok_or(MoneyError::Overflow)
    }
    pub fn checked_sub(self, other: Self) -> Result<Self, MoneyError> {
        self.0
            .checked_sub(other.0)
            .map(Self)
            .ok_or(MoneyError::Overflow)
    }
    pub fn checked_mul(self, quantity: i64) -> Result<Self, MoneyError> {
        self.0
            .checked_mul(quantity)
            .map(Self)
            .ok_or(MoneyError::Overflow)
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0 < 0 {
            f.write_str("−")?;
        }
        let digits = self.0.unsigned_abs().to_string();
        for (i, digit) in digits.chars().enumerate() {
            if i != 0 && (digits.len() - i).is_multiple_of(3) {
                f.write_str(".")?;
            }
            write!(f, "{digit}")?;
        }
        f.write_str(" đ")
    }
}

impl FromStr for Money {
    type Err = MoneyError;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        let text = input.strip_suffix(" đ").ok_or(MoneyError::InvalidFormat)?;
        let value = Self(
            text.replace('.', "")
                .replace('−', "-")
                .parse()
                .map_err(|_| MoneyError::InvalidFormat)?,
        );
        if value.to_string() == input {
            Ok(value)
        } else {
            Err(MoneyError::InvalidFormat)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn exact(value: i128) -> Result<Money, MoneyError> {
        i64::try_from(value)
            .map(Money)
            .map_err(|_| MoneyError::Overflow)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(10_000))]
        #[test]
        fn laws(a:i64,b:i64,c:i64) {
            let (x,y,z)=(Money::from_dong(a),Money::from_dong(b),Money::from_dong(c));
            prop_assert_eq!(x.dong(),a);
            let (p,q,r)=(i128::from(a),i128::from(b),i128::from(c));
            prop_assert_eq!(x.checked_add(y),exact(p+q));
            prop_assert_eq!(x.checked_sub(y),exact(p-q));
            prop_assert_eq!(x.checked_mul(b),exact(p*q));
            prop_assert_eq!(x.checked_add(y),y.checked_add(x));
            prop_assert_eq!(x.checked_add(Money::zero()),Ok(x));
            prop_assert_eq!(x.checked_mul(0),Ok(Money::zero()));
            let left=x.checked_add(y).and_then(|s|s.checked_add(z));
            let right=y.checked_add(z).and_then(|s|x.checked_add(s));
            if exact(p+q).is_ok() && exact(q+r).is_ok(){
                prop_assert_eq!(left,right);
                prop_assert_eq!(left,exact(p+q+r));
            }
            prop_assert_eq!(x.to_string().parse(),Ok(x));
        }
    }

    #[test]
    fn boundaries() {
        for (n, s) in [
            (0, "0 đ"),
            (1250000, "1.250.000 đ"),
            (-1250000, "−1.250.000 đ"),
            (i64::MIN, "−9.223.372.036.854.775.808 đ"),
            (i64::MAX, "9.223.372.036.854.775.807 đ"),
        ] {
            assert_eq!(Money(n).to_string(), s);
            assert_eq!(s.parse(), Ok(Money(n)));
        }
        for s in [
            "",
            "−0 đ",
            "01 đ",
            "1.00 đ",
            "1000 đ",
            "-1 đ",
            "9.223.372.036.854.775.808 đ",
        ] {
            assert!(s.parse::<Money>().is_err());
        }
        assert_eq!(Money(i64::MIN).checked_mul(-1), Err(MoneyError::Overflow));
        assert_eq!(
            Money(i64::MAX).checked_add(Money(1)),
            Err(MoneyError::Overflow)
        );
        assert_eq!(
            Money(i64::MIN).checked_sub(Money(1)),
            Err(MoneyError::Overflow)
        );
    }
}
