//! Tax rates and other rules. **Update after every Budget.**
//!
//! Rates are percentages. The effective rate is
//! `base × (1 + surcharge) × (1 + cess)`, and the surcharge on capital gains is
//! capped. The 30% slab is assumed throughout.

use super::model::{FundingRules, IncomeRange, IncomeRangeRates, TaxType, TaxTypeRule};
use crate::num::js_round;

pub(super) const TAX_YEAR: &str = "FY 2026-27";
const CHECKED: &str = "December 2026";

const SLAB: f64 = 30.0;
const STCG: f64 = 20.0;
const LTCG: f64 = 12.5;
const CESS: f64 = 4.0;
const GAIN_SURCHARGE_CAP: f64 = 15.0;

pub(super) const LTCG_EXEMPTION: f64 = 125_000.0;
pub(super) const FEE_GST: f64 = 18.0;
pub(super) const EMI_INTEREST_GST: f64 = 18.0;

/// Months from paying by credit card to paying its bill.
pub const CARD_DUE_MONTHS: u32 = 1;

/// How many months past its tenure a floating loan may run when its EMI is kept.
/// Banks set their own limit, often by the borrower's age; ten years is ours.
pub const MAX_EXTENSION_MONTHS: u32 = 120;

const INCOME_RANGES: [IncomeRange; 4] = [
    IncomeRange::UpTo50L,
    IncomeRange::From50LTo1Cr,
    IncomeRange::From1CrTo2Cr,
    IncomeRange::Above2Cr,
];

const TAX_TYPES: [TaxType; 4] = [
    TaxType::Slab,
    TaxType::Equity1Y,
    TaxType::NonEquity1Y,
    TaxType::Other2Y,
];

impl IncomeRange {
    fn surcharge(self) -> f64 {
        match self {
            Self::UpTo50L => 0.0,
            Self::From50LTo1Cr => 10.0,
            Self::From1CrTo2Cr => 15.0,
            Self::Above2Cr => 25.0,
        }
    }

    pub(super) fn rates(self) -> IncomeRangeRates {
        // Four decimals, so 34.32 is 34.32 and not 34.32000000000001.
        let apply = |base: f64, surcharge: f64| {
            js_round(base * (1.0 + surcharge / 100.0) * (1.0 + CESS / 100.0) * 1e4) / 1e4
        };
        let on_gains = self.surcharge().min(GAIN_SURCHARGE_CAP);
        IncomeRangeRates {
            key: self,
            slab_rate: apply(SLAB, self.surcharge()),
            stcg_rate: apply(STCG, on_gains),
            ltcg_rate: apply(LTCG, on_gains),
        }
    }
}

impl TaxType {
    pub(super) fn rule(self) -> TaxTypeRule {
        let (long_term_after_months, exempt) = match self {
            Self::Slab => (None, false),
            Self::Equity1Y => (Some(12), true),
            Self::NonEquity1Y => (Some(12), false),
            Self::Other2Y => (Some(24), false),
        };
        TaxTypeRule {
            key: self,
            long_term_after_months,
            exempt,
        }
    }
}

/// The tax rates and other rules [`crate::funding::compare`] applies.
pub fn rules() -> FundingRules {
    FundingRules {
        tax_year: TAX_YEAR.into(),
        checked: CHECKED.into(),
        ltcg_exemption: LTCG_EXEMPTION as i64,
        fee_gst_rate: FEE_GST,
        emi_interest_gst_rate: EMI_INTEREST_GST,
        card_due_months: CARD_DUE_MONTHS,
        max_extension_months: MAX_EXTENSION_MONTHS,
        income_ranges: INCOME_RANGES.iter().map(|range| range.rates()).collect(),
        tax_types: TAX_TYPES.iter().map(|kind| kind.rule()).collect(),
    }
}
