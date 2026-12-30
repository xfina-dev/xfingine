//! Input and output data for the Funding engine.
//!
//! Every type here serializes to `camelCase` JSON, which is the wire format
//! shared by the Rust, WASM and Python surfaces.

use serde::{Deserialize, Serialize};

/// The input to [`crate::funding::compare`]: one thing to pay for, and the ways
/// to pay for it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingRequest {
    /// What it costs in total, in rupees, before any discount.
    pub price: f64,

    /// How the price falls due, when it is not all at once. It is the same for
    /// every setup, since it is the seller's choice and not the buyer's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stages: Vec<Stage>,

    /// Annual return, as a percentage, on what the payer invests. Cashflow, EMIs
    /// and loan payments are paid from income, which could have been invested
    /// at this rate instead. It is not taxed, since nothing is sold.
    pub growth_rate: f64,

    /// The payer's yearly income, which sets every tax rate used.
    pub income_range: IncomeRange,

    /// Annual inflation rates, as percentages, to show amounts in day-one prices
    /// at. They never change the ranking: every setup's wealth is measured at
    /// the same date, so inflation takes the same share of each.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inflation_rates: Vec<f64>,

    /// The month to measure every setup at, when it is later than the end of the
    /// longest one. Use it to give several requests one date, or to look
    /// further ahead.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub horizon_months: Option<u32>,

    /// Whether each result also has its `growth_by_month` and `owed_by_month`, for charts. Left out
    /// unless asked for, since it is a figure for every month.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub growth_by_month: bool,

    /// The ways to pay, one or more. There is no upper limit.
    pub setups: Vec<Setup>,
}

/// One move in the interest rate of a floating loan.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RateChange {
    /// Months from day one. The month after this is the first at the new rate.
    pub after_months: u32,
    /// Percentage points added to the rate until then; negative for a fall. A
    /// rate never falls below zero.
    pub change: f64,
}

/// What gives way when a floating rate changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OnRateChange {
    /// The EMI is worked out again, and the loan ends when it was going to.
    #[default]
    Emi,
    /// The EMI stays, and the loan ends sooner or later. It may run at most
    /// [`crate::funding::MAX_EXTENSION_MONTHS`] beyond its tenure: an EMI too
    /// small for that is raised to the least that is enough.
    Tenure,
}

/// One part of a price that is paid in stages, such as a fee per semester or a
/// home paid for as it is built.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    /// Months from day one. It is 0 for the first part, and only for that.
    pub after_months: u32,
    /// How much of the price it is, in proportion to the other parts: 1 for
    /// each when they are equal, or a percentage for each.
    pub share: f64,
}

/// Yearly income, in the bands that change the surcharge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum IncomeRange {
    /// Up to ₹50 lakh: no surcharge.
    #[serde(rename = "upto50l")]
    UpTo50L,
    /// ₹50 lakh to ₹1 crore.
    #[serde(rename = "50lto1cr")]
    From50LTo1Cr,
    /// ₹1 crore to ₹2 crore.
    #[serde(rename = "1crto2cr")]
    From1CrTo2Cr,
    /// Above ₹2 crore.
    #[serde(rename = "above2cr")]
    Above2Cr,
}

/// One complete way to pay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    /// The caller's own name for this setup, returned untouched. Must be unique
    /// within the request.
    pub id: String,

    /// Discount or instant cashback off the price, in rupees. Defaults to none.
    #[serde(default)]
    pub discount: f64,

    /// Where the money comes from.
    #[serde(flatten)]
    pub source: Source,
}

/// Where the money comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Source {
    /// Paid from income that would otherwise have been invested.
    Cashflow {
        /// How the seller is paid.
        pay_via: PayVia,
    },
    /// Paid by selling an investment.
    Liquidate {
        /// How the seller is paid.
        pay_via: PayVia,
        /// What is sold.
        fund: Fund,
    },
    /// A card EMI. GST is charged on its interest.
    Emi {
        /// Whether the interest comes back as a discount.
        kind: EmiKind,
        /// Tenure in months.
        months: u32,
        /// The bank's annual interest rate as a percentage. A no-cost EMI has
        /// one too, and GST is charged on it.
        interest_rate: f64,
        /// Processing fee in rupees, before GST.
        #[serde(default)]
        processing_fee: f64,
    },
    /// A bank loan. There is no GST on its interest.
    Loan {
        /// Months of repayment, not counting the moratorium.
        months: u32,
        /// Annual interest rate as a percentage. For a floating loan, the rate
        /// on day one.
        interest_rate: f64,
        /// How a floating loan's rate is expected to move, in order. Empty for
        /// a fixed rate.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        rate_changes: Vec<RateChange>,
        /// What gives way when the rate changes.
        #[serde(default)]
        on_rate_change: OnRateChange,
        /// Processing fee in rupees, before GST, paid on day one.
        #[serde(default)]
        processing_fee: f64,
        /// Months from day one before the EMIs start: the first falls one
        /// month after these. Interest runs from the day each part of the loan
        /// is drawn.
        #[serde(default)]
        moratorium_months: u32,
        /// What happens to the interest of those months.
        #[serde(default)]
        moratorium_interest: MoratoriumInterest,
    },
}

/// The two kinds of card EMI.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum EmiKind {
    /// The interest is given back as an upfront discount, so the EMIs add up to
    /// the price.
    NoCost,
    /// Interest is charged on top of the price.
    Card,
}

/// What happens to a loan's interest in the months before its EMIs start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MoratoriumInterest {
    /// It is added to the loan every month, and nothing is paid.
    #[default]
    Added,
    /// It is paid every month, on what has been drawn so far: a pre-EMI.
    Paid,
}

/// How the seller is paid when the price is paid in full.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum PayVia {
    /// UPI, or straight from the bank. The money leaves on the day.
    Bank,
    /// Credit card. The money leaves when the bill is due,
    /// [`crate::funding::CARD_DUE_MONTHS`] later.
    Card {
        /// What the card gives back, if anything.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reward: Option<Reward>,
    },
}

/// What a card gives back on a payment.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Reward {
    /// Points for each full block of spending. A part block earns nothing.
    Points {
        /// Points earned per block.
        points: f64,
        /// The size of a block, in rupees.
        per_spend: f64,
        /// What one point is worth, in rupees.
        point_value: f64,
    },
    /// A plain percentage of the payment.
    Percent {
        /// The percentage given back.
        percent: f64,
    },
}

/// The investment being sold.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fund {
    /// How its gains are taxed.
    pub tax_type: TaxType,
    /// Whether it has been held long enough for the long-term rate. When not,
    /// it is taken to be halfway there. Ignored for [`TaxType::Slab`].
    pub long_term: bool,
    /// How much of its value is profit, as a percentage, on the day of the
    /// first sale.
    pub profit_pct: f64,
    /// Annual return as a percentage, had it been kept.
    pub growth_rate: f64,
    /// How much of the yearly long-term gains exemption is already used, in
    /// rupees. Matters only to [`TaxType::Equity1Y`].
    #[serde(default)]
    pub exemption_used: f64,
}

/// How gains on an investment are taxed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TaxType {
    /// Always at the income slab rate: liquid and debt funds.
    #[serde(rename = "slab")]
    Slab,
    /// Long term after one year, with the yearly exemption: Indian equity and
    /// arbitrage funds.
    #[serde(rename = "equity1y")]
    Equity1Y,
    /// Long term after one year, no exemption: gold, silver and overseas ETFs
    /// listed in India.
    #[serde(rename = "nonEquity1y")]
    NonEquity1Y,
    /// Long term after two years, no exemption: gold funds, physical gold,
    /// foreign shares and overseas funds.
    #[serde(rename = "other2y")]
    Other2Y,
}

/// The output of [`crate::funding::compare`]. All money is in whole rupees.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingResult {
    /// The tax year whose rates were used, such as "FY 2026-27".
    pub tax_year: String,
    /// The one date every setup is measured at, in months from day one: when
    /// the last EMI of the longest setup is paid, or later if the request asked
    /// for it. Adding a longer loan therefore moves the wealth figures of every
    /// other setup too.
    pub horizon_months: u32,
    /// The `id` of the setup with the lowest real cost.
    pub cheapest: String,
    /// One result per setup, in the order they were given.
    pub setups: Vec<SetupResult>,
}

/// What one way to pay really costs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SetupResult {
    /// The setup's `id`.
    pub id: String,
    /// 1 for the cheapest. Equal costs rank in the order given.
    pub rank: u32,
    /// Every payment, brought back to day one at the growth rate. For a sale,
    /// what the units sold would have become, brought back the same way. This is
    /// what setups are ranked by.
    pub real_cost: i64,
    /// `real_cost` above the cheapest setup's.
    pub extra: i64,
    /// Whether the gap to the cheapest is too small to matter: under 0.25% of
    /// the price.
    pub nearly_same: bool,
    /// What the money paid would have grown to by the horizon, had it been
    /// invested instead. The gap between two setups is how much more wealth one
    /// leaves than the other.
    pub wealth_given_up: i64,
    /// `wealth_given_up` in day-one prices: one figure for each of the request's
    /// `inflation_rates`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wealth_given_up_in_todays_prices: Vec<i64>,
    /// The plain rupees paid, line by line.
    pub lines: Lines,
    /// What is paid, less the reward, in day-one prices: one figure for each of
    /// the request's `inflation_rates`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub you_pay_in_todays_prices: Vec<i64>,
    /// The sale, when an investment was sold.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sale: Option<Sale>,
    /// The repayment, for an EMI or a loan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repayment: Option<Repayment>,
    /// Every month in which money moves, in order.
    pub months: Vec<MonthPaid>,
    /// What the money paid so far would have grown to, for every month from 0 to
    /// the horizon, where it is `wealth_given_up`. Empty unless the request asks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub growth_by_month: Vec<MonthGrown>,
    /// What an EMI or a loan still owes after each month's payment, for the
    /// same months. Empty for the rest, or unless the request asks.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owed_by_month: Vec<MonthOwed>,
}

/// What is still owed at the end of a month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthOwed {
    /// Months from day one; 0 is day one.
    pub month: u32,
    /// The balance, with any interest added to it so far.
    pub owed: i64,
    /// `owed` in day-one prices: one figure for each of the request's
    /// `inflation_rates`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owed_in_todays_prices: Vec<i64>,
}

/// What money paid up to a month would be worth in it, had it been invested.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthGrown {
    /// Months from day one; 0 is day one.
    pub month: u32,
    /// Everything paid by then, less any reward, with its growth.
    pub worth: i64,
    /// `worth` in day-one prices: one figure for each of the request's
    /// `inflation_rates`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub worth_in_todays_prices: Vec<i64>,
}

/// Plain rupees paid, not adjusted for growth.
///
/// `you_pay` is exactly the sum of the other lines, with `reward` taken away.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Lines {
    /// The price after the discount. For a no-cost EMI it is also after the
    /// interest the bank gives back, which `interest` then adds again.
    pub principal: i64,
    /// Interest, including any from the months before the EMIs start.
    pub interest: i64,
    /// GST on the interest.
    pub interest_gst: i64,
    /// Processing fee with GST.
    pub fee_with_gst: i64,
    /// Tax on selling the investment.
    pub tax_on_sale: i64,
    /// What the card gives back.
    pub reward: i64,
    /// Everything paid, less the reward.
    pub you_pay: i64,
}

/// The sale of an investment, and what it would have become.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Sale {
    /// Worth of units sold, enough to pay both the price and the tax. A staged
    /// price is the sum of its sales.
    pub sold: i64,
    /// Tax due on those sales.
    pub tax: i64,
    /// What the same units would have been worth at the horizon.
    pub value_at_horizon: i64,
}

/// How an EMI or a loan is paid back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repayment {
    /// The monthly payment, before GST on interest. For a floating loan, the
    /// first one.
    pub monthly: i64,
    /// The highest monthly payment. It is above `monthly` only for a floating
    /// loan.
    pub highest: i64,
    /// Interest added to the loan during the moratorium.
    pub interest_added: i64,
    /// Interest paid before the EMIs start, as pre-EMIs. It is not in
    /// `schedule`.
    pub interest_paid_before: i64,
    /// What is owed when the EMIs start.
    pub owed: i64,
    /// One row per EMI.
    pub schedule: Vec<EmiRow>,
}

/// One EMI. `emi == principal + interest` holds exactly on every row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmiRow {
    /// Months from day one.
    pub month: u32,
    /// The amount paid, before GST.
    pub emi: i64,
    /// The part that reduces the balance.
    pub principal: i64,
    /// The part that is interest.
    pub interest: i64,
    /// GST on the interest, paid on top of the EMI.
    pub gst: i64,
    /// Balance left after this payment.
    pub outstanding: i64,
}

/// Money paid in one month.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthPaid {
    /// Months from day one; 0 is day one.
    pub month: u32,
    /// Rupees paid, less any reward.
    pub paid: i64,
    /// The payment, brought back to day one at the growth rate: the later it is
    /// paid, the less it gives up. For cashflow, an EMI and a loan
    /// these add up to the real cost.
    pub paid_today: i64,
    /// `paid` in day-one prices: one figure for each of the request's
    /// `inflation_rates`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paid_in_todays_prices: Vec<i64>,
}

/// The rules the engine applies, so that a caller can show them without keeping
/// a second copy.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FundingRules {
    /// The tax year these rates are for.
    pub tax_year: String,
    /// When they were last checked, such as "December 2026".
    pub checked: String,
    /// Tax-free long-term equity gains a year, in rupees.
    pub ltcg_exemption: i64,
    /// GST on a processing fee, as a percentage.
    pub fee_gst_rate: f64,
    /// GST on card and no-cost EMI interest, as a percentage.
    pub emi_interest_gst_rate: f64,
    /// Months from paying by card to paying its bill.
    pub card_due_months: u32,
    /// How far past its tenure a floating loan may run.
    pub max_extension_months: u32,
    /// Every income range with its tax rates.
    pub income_ranges: Vec<IncomeRangeRates>,
    /// Every way an investment can be taxed.
    pub tax_types: Vec<TaxTypeRule>,
}

/// Tax rates for one income range, as percentages with surcharge and cess
/// included.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncomeRangeRates {
    /// The range, as a request names it.
    pub key: IncomeRange,
    /// The rate on income, and on gains taxed as income. Assumes the 30% slab.
    pub slab_rate: f64,
    /// The rate on short-term equity gains.
    pub stcg_rate: f64,
    /// The rate on long-term gains.
    pub ltcg_rate: f64,
}

/// When an investment's gains turn long term.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxTypeRule {
    /// The type, as a request names it.
    pub key: TaxType,
    /// Gains are long term once held for more than this many months. `None`
    /// when they never are.
    pub long_term_after_months: Option<u32>,
    /// Whether the yearly exemption applies.
    pub exempt: bool,
}
