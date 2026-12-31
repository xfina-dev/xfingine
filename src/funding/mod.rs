//! **Funding Engine** — sell, spend or borrow, compared in today's money.
//!
//! There are several ways to pay for the same thing: sell an investment, pay
//! from income, or take an EMI or a loan, each with its own tax, interest, fee,
//! discount and reward. The rupees paid do not compare, because they leave at
//! different times and give up different things. This engine puts them on one
//! footing: every payment, brought back to day one at the rate the payer's own
//! investments grow, and also as the wealth it gives up by one common date, so
//! that the gap between two ways is how much more wealth one leaves.
//!
//! # Example
//!
//! ```
//! use xfingine::funding::{compare, FundingRequest};
//!
//! // ₹17L of course fees over four semesters: from income, or a 10-year loan
//! // that starts being repaid after two years.
//! let request: FundingRequest = serde_json::from_str(r#"{
//!     "price": 1700000,
//!     "stages": [
//!         { "afterMonths": 0, "share": 1 }, { "afterMonths": 6, "share": 1 },
//!         { "afterMonths": 12, "share": 1 }, { "afterMonths": 18, "share": 1 }
//!     ],
//!     "growthRate": 14,
//!     "incomeRange": "upto50l",
//!     "setups": [
//!         { "id": "income", "type": "cashflow", "payVia": { "type": "bank" } },
//!         { "id": "loan", "type": "loan", "months": 120, "interestRate": 7.5,
//!           "moratoriumMonths": 24 }
//!     ]
//! }"#)?;
//!
//! let result = compare(&request)?;
//!
//! // Money growing at 14% is worth keeping when the bank asks for 7.5%.
//! assert_eq!(result.cheapest, "loan");
//! assert_eq!(result.horizon_months, 144);
//! # Ok::<(), xfingine::error::XfingineError>(())
//! ```

mod engine;
mod model;
mod rules;

pub use engine::compare;
pub use model::{
    EmiKind, EmiRow, Fund, FundingRequest, FundingResult, FundingRules, IncomeRange,
    IncomeRangeRates, Lines, MonthGrown, MonthOwed, MonthPaid, MoratoriumInterest, OnRateChange,
    PayVia, RateChange, Repayment, Reward, Sale, Setup, SetupResult, Source, Stage, TaxType,
    TaxTypeRule,
};
pub use rules::{rules, CARD_DUE_MONTHS, MAX_EXTENSION_MONTHS};
