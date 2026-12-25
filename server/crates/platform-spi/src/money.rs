//! 商业财务级金额与币种值对象，在编译期与运行期杜绝跨币种混算及浮点误差。

use rust_decimal::prelude::ToPrimitive;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// 支持的跨境业务计价与结算币种。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency {
    Cny,
    Rub,
    Usd,
    Eur,
    Sar,
    Aed,
    Myr,
    Thb,
    Vnd,
    Idr,
    Gbp,
}

/// 金额计算错误。
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum MoneyError {
    #[error("币种不匹配：期望 {expected:?}，实际 {actual:?}")]
    CurrencyMismatch {
        expected: Currency,
        actual: Currency,
    },
    #[error("无效汇率或倍率：{0}")]
    InvalidRate(String),
    #[error("金额运算溢出")]
    Overflow,
}

/// 强类型金额值对象（十进制精确表示 + 显式币种）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    pub amount: Decimal,
    pub currency: Currency,
}

impl Money {
    /// 构造指定币种金额。
    #[must_use]
    pub const fn new(amount: Decimal, currency: Currency) -> Self {
        Self { amount, currency }
    }

    /// 构造零值金额。
    #[must_use]
    pub const fn zero(currency: Currency) -> Self {
        Self {
            amount: Decimal::ZERO,
            currency,
        }
    }

    /// 同币种安全加法。
    pub fn checked_add(self, other: Self) -> Result<Self, MoneyError> {
        self.ensure_same_currency(other.currency)?;
        let amount = self
            .amount
            .checked_add(other.amount)
            .ok_or(MoneyError::Overflow)?;
        Ok(Self::new(amount, self.currency))
    }

    /// 同币种安全减法。
    pub fn checked_sub(self, other: Self) -> Result<Self, MoneyError> {
        self.ensure_same_currency(other.currency)?;
        let amount = self
            .amount
            .checked_sub(other.amount)
            .ok_or(MoneyError::Overflow)?;
        Ok(Self::new(amount, self.currency))
    }

    /// 按正数倍率缩放当前金额（保持原币种）。
    pub fn scale(self, factor: Decimal) -> Result<Self, MoneyError> {
        let amount = self
            .amount
            .checked_mul(factor)
            .ok_or(MoneyError::Overflow)?;
        Ok(Self::new(amount, self.currency))
    }

    /// 使用正数汇率将当前金额换算为目标币种，并按指定小数位四舍五入。
    pub fn convert_to(self, target: Currency, rate: Decimal, dp: u32) -> Result<Self, MoneyError> {
        if rate <= Decimal::ZERO {
            return Err(MoneyError::InvalidRate(rate.to_string()));
        }
        if self.currency == target {
            return Ok(Self::new(self.amount.round_dp(dp), target));
        }
        let converted = self
            .amount
            .checked_mul(rate)
            .ok_or(MoneyError::Overflow)?
            .round_dp(dp);
        Ok(Self::new(converted, target))
    }

    /// 从有限浮点数值构造指定币种金额并按给定小数位四舍五入（桥接旧浮点输入）。
    pub fn from_f64_dp(amount: f64, currency: Currency, dp: u32) -> Result<Self, MoneyError> {
        if !amount.is_finite() {
            return Err(MoneyError::InvalidRate(amount.to_string()));
        }
        let dec = Decimal::from_f64_retain(amount)
            .ok_or(MoneyError::Overflow)?
            .round_dp(dp);
        Ok(Self::new(dec, currency))
    }

    /// 安全整除并按指定小数位四舍五入（用于销售额除以销量等场景）。
    pub fn checked_div_int(self, divisor: i64, dp: u32) -> Result<Self, MoneyError> {
        if divisor <= 0 {
            return Err(MoneyError::InvalidRate(divisor.to_string()));
        }
        let quotient = self
            .amount
            .checked_div(Decimal::from(divisor))
            .ok_or(MoneyError::Overflow)?
            .round_dp(dp);
        Ok(Self::new(quotient, self.currency))
    }

    /// 转换为 `f64`，仅用于向旧浮点接口或数据库实数列桥接输出。
    #[must_use]
    pub fn to_f64(self) -> f64 {
        self.amount.to_f64().unwrap_or(0.0)
    }

    fn ensure_same_currency(self, other: Currency) -> Result<(), MoneyError> {
        if self.currency != other {
            return Err(MoneyError::CurrencyMismatch {
                expected: self.currency,
                actual: other,
            });
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_same_currency_add_and_sub() {
        let a = Money::new(Decimal::new(43025, 2), Currency::Cny);
        let b = Money::new(Decimal::new(1050, 2), Currency::Cny);
        let sum = a.checked_add(b);
        assert_eq!(sum, Ok(Money::new(Decimal::new(44075, 2), Currency::Cny)));
        let diff = a.checked_sub(b);
        assert_eq!(diff, Ok(Money::new(Decimal::new(41975, 2), Currency::Cny)));
    }

    #[test]
    fn test_cross_currency_rejected() {
        let cny = Money::new(Decimal::new(100, 0), Currency::Cny);
        let rub = Money::new(Decimal::new(100, 0), Currency::Rub);
        assert_eq!(
            cny.checked_add(rub),
            Err(MoneyError::CurrencyMismatch {
                expected: Currency::Cny,
                actual: Currency::Rub
            })
        );
    }

    #[test]
    fn test_currency_conversion_and_invalid_rate() {
        let rub = Money::new(Decimal::new(4800, 0), Currency::Rub);
        let rate = Decimal::new(895, 4); // 0.0895
        let cny = rub.convert_to(Currency::Cny, rate, 2);
        assert_eq!(cny, Ok(Money::new(Decimal::new(42960, 2), Currency::Cny)));
        assert!(matches!(
            rub.convert_to(Currency::Cny, Decimal::ZERO, 2),
            Err(MoneyError::InvalidRate(_))
        ));
    }

    #[test]
    fn test_from_f64_dp_and_checked_div_int_and_to_f64() {
        let rev = Money::from_f64_dp(3_570_000.0, Currency::Rub, 2);
        assert_eq!(
            rev,
            Ok(Money::new(Decimal::new(357000000, 2), Currency::Rub))
        );
        assert!(matches!(
            Money::from_f64_dp(f64::NAN, Currency::Rub, 2),
            Err(MoneyError::InvalidRate(_))
        ));
        assert!(matches!(
            Money::from_f64_dp(f64::INFINITY, Currency::Rub, 2),
            Err(MoneyError::InvalidRate(_))
        ));

        if let Ok(r) = rev {
            let deal = r.checked_div_int(672, 2);
            assert_eq!(deal, Ok(Money::new(Decimal::new(531250, 2), Currency::Rub)));
            if let Ok(d) = deal {
                assert!((d.to_f64() - 5312.50).abs() < 1e-6);
            }
            assert!(matches!(
                r.checked_div_int(0, 2),
                Err(MoneyError::InvalidRate(_))
            ));
            assert!(matches!(
                r.checked_div_int(-3, 2),
                Err(MoneyError::InvalidRate(_))
            ));
        }
    }
}
