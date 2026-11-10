//! The wire types of the Portfolio Engine: what a caller passes in, and what
//! the engine hands back.
//!
//! Field names and units mirror the Portfolio Engine UI in
//! [xfina-labs](https://github.com/xfina-dev/xfina-labs), so a result can be
//! rendered without a translation layer. Money is whole rupees (`i64`); ratios,
//! weights and rates are fractions (`0.06` is 6%) except where a field name
//! ends in `Pct`, which is a percentage the way a user typed it (`6.0` is 6%).

use std::collections::BTreeMap;

use serde::{Deserialize, Deserializer, Serialize};

// ---------------------------------------------------------------------------
// Request
// ---------------------------------------------------------------------------

/// One backtest: a portfolio, an investment plan, the market data to run them
/// over, and the rebalancing strategies to compare.
///
/// The engine is deliberately **data-agnostic**: it never reads an AMFI, NSE,
/// MCX, Tiingo or WSJ file. The caller brings already-parsed series — from
/// [xfina](https://github.com/xfina-dev/xfina), from a fixture, from anywhere —
/// and hands them over as [`AssetInput::prices`] or [`AssetInput::returns`].
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioRequest {
    /// The run's first month, `"YYYY-MM"`. A `"YYYY-MM-DD"` date is accepted
    /// and its day ignored, so the UI's period can be passed straight through.
    pub start_month: String,

    /// How many months the run covers. Every asset's series must reach this
    /// far.
    pub months: u32,

    /// The portfolio: one entry per asset, in the order the UI lists them. All
    /// per-asset arrays in the result follow this order.
    pub assets: Vec<AssetInput>,

    /// The investment plan — the lumpsum, salary and savings rate that decide
    /// how much money arrives in each month.
    pub plan: InvestmentPlan,

    /// The rebalancing strategies to run. Each produces one [`StrategyRun`]
    /// over the same contributions and the same market data.
    pub strategies: Vec<Strategy>,

    /// Annual inflation, as a percentage. Drives every `…Today` and `…Real`
    /// figure. Defaults to 0, which makes real equal nominal.
    #[serde(default)]
    pub inflation_pct: f64,

    /// Long-term capital-gains tax, as a percentage of the gain. Applied to
    /// gains a rebalancing sale realises, and to the unrealised gain left at
    /// the end of the run.
    #[serde(default)]
    pub capital_gains_tax_pct: f64,

    /// The risk-free rate, annual percentage — the repo rate, typically. Used
    /// as the subtrahend in Sharpe and Sortino. Defaults to 0.
    #[serde(default)]
    pub risk_free_pct: f64,
}

/// One asset in the portfolio, with the market data to run it over.
///
/// Exactly one of [`prices`](AssetInput::prices) and
/// [`returns`](AssetInput::returns) must be supplied.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetInput {
    /// A stable identifier, e.g. `"India|Nifty 50"`. Used in error messages and
    /// to look an asset up in [`ThresholdSettings::range_own`].
    pub key: String,

    /// What to call the asset in a legend or a transaction row. Defaults to
    /// [`key`](AssetInput::key).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,

    /// The target weight, as a percentage. Weights are normalised across the
    /// assets that have a positive one, so they need not sum to exactly 100.
    pub weight: f64,

    /// The chart colour the UI picked, carried through untouched so a result
    /// can be drawn without consulting the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,

    /// Month-end levels — a NAV, an index level, a spot price. Needs
    /// `months + 1` points: the level at the start of the first month, then one
    /// for the end of each month. The engine derives monthly returns from them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prices: Option<Vec<f64>>,

    /// Monthly returns as fractions (`0.012` is +1.2%), `months` of them. Use
    /// this when the caller has already differenced a price series.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub returns: Option<Vec<f64>>,
}

// ---------------------------------------------------------------------------
// Investment plan
// ---------------------------------------------------------------------------

/// How a value travels from its start to its end over the contribution years.
///
/// `Compound` grows by the same percentage each year — a salary's natural
/// curve. `Linear` adds the same amount. `FastEarly` covers most of the ground
/// in the first years, `FastLate` in the last, and `SCurve` starts slow,
/// speeds up mid-way and settles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum Curve {
    /// The same percentage each year.
    #[default]
    Compound,
    /// The same amount each year.
    Linear,
    /// Most of the way in the first years.
    #[serde(rename = "Fast early")]
    FastEarly,
    /// Most of the way in the last years.
    #[serde(rename = "Fast late")]
    FastLate,
    /// Slow, then fast, then settling.
    #[serde(rename = "S-curve")]
    SCurve,
}

/// Whether the salary's end is given as a growth rate or as an ending salary.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum SalaryBy {
    /// [`InvestmentPlan::salary_growth`] decides where the salary ends.
    #[default]
    Growth,
    /// [`InvestmentPlan::salary_end`] is given, and the growth rate follows.
    Ending,
}

/// A lumpsum, then each month a share of take-home pay.
///
/// The salary (before tax) and the savings rate (a share of what is left after
/// tax) each travel from a starting value to an ending one along a
/// [`Curve`]. Both change **once a year**, not every month, so each
/// contribution year has one salary and one monthly investment:
/// `salary × (1 − tax) × rate`.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvestmentPlan {
    /// A one-off amount invested with the first instalment.
    #[serde(default)]
    pub lumpsum: f64,

    /// The starting salary for a whole year, before tax.
    #[serde(default)]
    pub salary_start: f64,

    /// Whether the end of the salary's travel is set by a growth rate or given
    /// outright.
    #[serde(default)]
    pub salary_by: SalaryBy,

    /// Yearly salary growth as a percentage, used when
    /// [`salary_by`](InvestmentPlan::salary_by) is [`SalaryBy::Growth`].
    #[serde(default)]
    pub salary_growth: f64,

    /// The ending yearly salary, used when
    /// [`salary_by`](InvestmentPlan::salary_by) is [`SalaryBy::Ending`].
    #[serde(default)]
    pub salary_end: f64,

    /// The curve the salary travels along.
    #[serde(default)]
    pub salary_curve: Curve,

    /// Income tax as an effective percentage of salary. Flat, for now.
    #[serde(default)]
    pub tax_rate: f64,

    /// The starting savings rate, as a percentage of take-home pay.
    #[serde(default)]
    pub rate_start: f64,

    /// The ending savings rate, as a percentage of take-home pay.
    #[serde(default)]
    pub rate_end: f64,

    /// The curve the savings rate travels along.
    #[serde(default)]
    pub rate_curve: Curve,

    /// The first month money goes in, `"YYYY-MM"`. May be later than the run's
    /// first month; months before it contribute nothing.
    pub start_month: String,

    /// The last month money goes in, `"YYYY-MM"`. May be earlier than the run's
    /// last month; months after it contribute nothing, and the portfolio simply
    /// compounds.
    pub end_month: String,
}

/// One contribution year of a plan: what the salary and the savings rate come
/// to, and what that leaves to invest each month.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanYear {
    /// Zero-based contribution year.
    pub year: u32,
    /// The year's first month, `"YYYY-MM"`.
    pub from: String,
    /// The salary for the whole year, before tax.
    pub salary_year: i64,
    /// A month's share of that salary, before tax.
    pub salary: i64,
    /// Income tax on a month's salary.
    pub tax: i64,
    /// The savings rate as a fraction of take-home pay (`0.3` is 30%).
    pub rate: f64,
    /// What goes in each month of this year, the lumpsum aside.
    pub monthly: i64,
    /// What is left to spend each month.
    pub spent: i64,
}

// ---------------------------------------------------------------------------
// Rebalancing strategies
// ---------------------------------------------------------------------------

/// How often a calendar rebalance comes round.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum CalendarFrequency {
    /// Once a year, in the named month.
    #[default]
    Annual,
    /// Twice a year: the named month and the one six months later.
    #[serde(rename = "Half-yearly", alias = "Semi-annual")]
    HalfYearly,
}

/// Restore the target weights on a schedule.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CalendarSettings {
    /// How often to rebalance.
    #[serde(default)]
    pub frequency: CalendarFrequency,
    /// The month to rebalance in, as a name (`"January"`) or a number.
    pub month: String,
}

/// Whether a threshold band is measured in percentage points or as a share of
/// the target weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
pub enum BandType {
    /// Percentage points away from the target: a 25% target with a ±5 band
    /// trades outside 20-30%.
    #[default]
    Absolute,
    /// A share of the target: a 25% target with a ±5 band trades outside
    /// 23.75-26.25%.
    Relative,
}

/// Trade only when an asset drifts past a band around its target.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThresholdSettings {
    /// How the band is measured.
    #[serde(default)]
    pub band_type: BandType,
    /// The band that applies to every asset without one of its own.
    pub band_all: f64,
    /// Per-asset bands, keyed by [`AssetInput::key`], overriding
    /// [`band_all`](ThresholdSettings::band_all).
    #[serde(default)]
    pub range_own: BTreeMap<String, f64>,
}

/// New money buys the underweights; sell only once the portfolio's total drift
/// passes a limit, and then only gradually.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PerpetualSettings {
    /// Total drift, in percentage points, that starts a selling programme.
    pub max_drift: f64,
    /// The total drift the programme sells down towards.
    pub min_drift: f64,
    /// How many months to spread that selling over.
    pub sell_months: u32,
    /// Sell only holdings at least twelve months old, so a sale is taxed as a
    /// long-term gain. Accepts `true`/`false` or the UI's `"Yes"`/`"No"`.
    #[serde(default, deserialize_with = "de_yes_no")]
    pub ltcg_only: bool,
}

/// One rebalancing strategy, tagged by `id` on the wire exactly as the UI's
/// `store.js` writes it.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "id", rename_all = "camelCase")]
pub enum Strategy {
    /// Set the weights once and never trade.
    Hold,
    /// Restore the targets on a schedule.
    Calendar(CalendarSettings),
    /// Trade when an asset leaves its band.
    Threshold(ThresholdSettings),
    /// Steer new money, and sell only past a drift limit.
    Perpetual(PerpetualSettings),
}

impl Strategy {
    /// The `id` the UI knows this strategy by.
    pub fn id(&self) -> &'static str {
        match self {
            Strategy::Hold => "hold",
            Strategy::Calendar(_) => "calendar",
            Strategy::Threshold(_) => "threshold",
            Strategy::Perpetual(_) => "perpetual",
        }
    }

    /// The strategy's full name, as the results header shows it.
    pub fn name(&self) -> &'static str {
        match self {
            Strategy::Hold => "No rebalancing (buy and hold)",
            Strategy::Calendar(_) => "Calendar rebalance",
            Strategy::Threshold(_) => "Threshold rebalance",
            Strategy::Perpetual(_) => "Perpetual rebalance",
        }
    }

    /// The strategy and its settings in a few words, e.g.
    /// `"Perpetual · 10% → 5% over 6 months, LTCG only"` — the same label
    /// `store.js`'s `labelOf` builds, so a history row reads the same whether
    /// the UI or the engine wrote it.
    pub fn label(&self) -> String {
        match self {
            Strategy::Hold => "Buy and hold".to_string(),
            Strategy::Calendar(s) => {
                let frequency = match s.frequency {
                    CalendarFrequency::Annual => "Annual",
                    CalendarFrequency::HalfYearly => "Half-yearly",
                };
                format!("Calendar · {frequency}, {}", s.month)
            }
            Strategy::Threshold(s) => {
                let band = match s.band_type {
                    BandType::Absolute => "Absolute",
                    BandType::Relative => "Relative",
                };
                let own = if s.range_own.is_empty() {
                    ""
                } else {
                    ", own ranges"
                };
                format!("Threshold · {band} ±{}%{own}", trim_pct(s.band_all))
            }
            Strategy::Perpetual(s) => {
                let ltcg = if s.ltcg_only { ", LTCG only" } else { "" };
                format!(
                    "Perpetual · {}% → {}% over {} months{ltcg}",
                    trim_pct(s.max_drift),
                    trim_pct(s.min_drift),
                    s.sell_months
                )
            }
        }
    }
}

/// Format a percentage the way a user typed it: `5` not `5.0`, `2.5` as `2.5`.
fn trim_pct(value: f64) -> String {
    if value.fract() == 0.0 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

/// Accept a boolean, or the `"Yes"`/`"No"` the UI's select writes.
fn de_yes_no<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum BoolOrWord {
        Bool(bool),
        Word(String),
    }

    Ok(match BoolOrWord::deserialize(deserializer)? {
        BoolOrWord::Bool(value) => value,
        BoolOrWord::Word(word) => matches!(
            word.trim().to_ascii_lowercase().as_str(),
            "yes" | "y" | "true" | "1"
        ),
    })
}

// ---------------------------------------------------------------------------
// Result
// ---------------------------------------------------------------------------

/// Everything one backtest produced: the shared contribution path, then one
/// [`StrategyRun`] per strategy, and a comparison across them.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortfolioResult {
    /// The run's first month, `"YYYY-MM"`.
    pub start_month: String,
    /// How many months the run covers.
    pub months: u32,
    /// The portfolio as the engine normalised it, in request order.
    pub assets: Vec<AssetSummary>,
    /// One row per contribution year of the plan.
    pub plan: Vec<PlanYear>,
    /// Every month's label, `"YYYY-MM"`, one per month of the run.
    pub month_labels: Vec<String>,
    /// What went in each month.
    pub contributions: Vec<i64>,
    /// Cumulative amount invested by the end of each month.
    pub invested: Vec<i64>,
    /// The same, with each month's contribution restated in the run's last
    /// month's rupees.
    pub invested_today: Vec<i64>,
    /// What a rupee in month *m* is worth in the run's last month's rupees:
    /// `(1 + inflation) ^ ((months − 1 − m) / 12)`. Multiply any nominal figure
    /// from month *m* by this to put it in today's rupees.
    pub to_today: Vec<f64>,
    /// One run per strategy, in request order.
    pub runs: Vec<StrategyRun>,
    /// The headline figures of every run side by side.
    pub comparison: Vec<ComparisonRow>,
}

/// An asset as the engine sees it, after normalising the weights.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AssetSummary {
    /// The identifier from the request.
    pub key: String,
    /// What to call it in a legend.
    pub name: String,
    /// The target weight as a fraction of the portfolio, normalised so the
    /// positive weights sum to exactly 1.
    pub target: f64,
    /// The chart colour the request carried, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// What one strategy did with the same money over the same market data.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StrategyRun {
    /// `"hold"`, `"calendar"`, `"threshold"` or `"perpetual"`.
    pub id: String,
    /// The strategy's full name, e.g. `"Perpetual rebalance"`.
    pub name: String,
    /// The strategy and its settings in a few words.
    pub label: String,
    /// The portfolio's value at the end of each month.
    pub value: Vec<i64>,
    /// The time-weighted return index, starting from 1 before the first month,
    /// so new money cannot flatter or hide a fall.
    pub index: Vec<f64>,
    /// Drawdown of that index: `0` at a high, `-0.42` forty-two percent below
    /// the previous peak.
    pub drawdown: Vec<f64>,
    /// The same drawdown after deflating the index by inflation.
    pub drawdown_real: Vec<f64>,
    /// Each month's actual weights, one array per month in asset order. They
    /// sum to 1 while the portfolio holds anything.
    pub allocation: Vec<AllocationRow>,
    /// Each month's distance from the target weights.
    pub drift: Vec<DriftRow>,
    /// Year-end rows for the 'By year' chart and table.
    pub yearly: Vec<YearRow>,
    /// One row per month for the detail table.
    pub monthly: Vec<MonthRow>,
    /// Every contribution, purchase and sale, in order.
    pub transactions: Vec<Transaction>,
    /// Each year's portfolio return, nominal and real.
    pub returns: Vec<YearReturn>,
    /// The months in which this strategy rebalanced, as indices into the run.
    pub rebalances: Vec<u32>,
    /// The headline figures.
    pub metrics: RunMetrics,
}

/// One month's actual weights.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AllocationRow {
    /// Zero-based month of the run.
    pub index: u32,
    /// The weight of each asset, in asset order.
    pub weights: Vec<f64>,
}

/// One month's distance from the target allocation.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DriftRow {
    /// Zero-based month of the run.
    pub index: u32,
    /// Each asset's weight minus its target, in asset order: positive is
    /// overweight.
    pub drift: Vec<f64>,
    /// The portfolio's total drift — the sum of the overweights, which is also
    /// the share of the portfolio that would have to move to restore the
    /// targets.
    pub total: f64,
}

/// A year-end row: what had gone in, what it was worth, and the difference.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearRow {
    /// The run year this row closes, counted from the run's first month.
    pub year: i32,
    /// The month the row is taken at, `"YYYY-MM"`.
    pub month: String,
    /// Cumulative amount invested.
    pub invested: i64,
    /// The same in the run's last month's rupees.
    pub invested_today: i64,
    /// The portfolio's value.
    pub value: i64,
    /// That value in the run's last month's rupees.
    pub value_today: i64,
    /// `value − invested`.
    pub growth: i64,
    /// `valueToday − investedToday`.
    pub growth_today: i64,
    /// What went in during this year.
    pub contribution: i64,
    /// The same in today's rupees.
    pub contribution_today: i64,
    /// What rebalancing sold during this year.
    pub sold: i64,
    /// The same in today's rupees.
    pub sold_today: i64,
}

/// One month of the run.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MonthRow {
    /// Zero-based month of the run.
    pub index: u32,
    /// The month's label, `"YYYY-MM"`.
    pub month: String,
    /// What went in this month.
    pub contribution: i64,
    /// The same in today's rupees.
    pub contribution_today: i64,
    /// What rebalancing sold this month.
    pub sold: i64,
    /// The same in today's rupees.
    pub sold_today: i64,
    /// Cumulative amount invested.
    pub invested: i64,
    /// The same in today's rupees.
    pub invested_today: i64,
    /// The portfolio's value at the end of the month.
    pub value: i64,
    /// That value in today's rupees.
    pub value_today: i64,
    /// `value − invested`.
    pub growth: i64,
    /// `valueToday − investedToday`.
    pub growth_today: i64,
}

/// What a transaction row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum TransactionEvent {
    /// Money arriving from the plan, before it is allocated.
    Contribution,
    /// Money going into an asset.
    Buy,
    /// An asset being sold.
    Sell,
}

/// One line of the transaction log.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Transaction {
    /// Zero-based month of the run, so a caller can deflate the amount with
    /// [`PortfolioResult::to_today`].
    pub index: u32,
    /// The month's label, `"YYYY-MM"`.
    pub month: String,
    /// Contribution, buy or sell.
    pub event: TransactionEvent,
    /// Which asset, by name. Absent on a contribution row, which is not yet
    /// allocated to anything.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub asset: Option<String>,
    /// The amount, positive for money in and negative for a sale.
    pub amount: i64,
    /// Why this happened, in a few words.
    pub note: String,
}

/// One year's portfolio return, time-weighted.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct YearReturn {
    /// The run year, counted from the run's first month.
    pub year: i32,
    /// The return over the year as a fraction (`0.124` is +12.4%).
    pub nominal: f64,
    /// The same return with inflation taken out.
    pub real: f64,
}

/// One drawdown episode: how far the portfolio fell, and how long it took to
/// get back.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Episode {
    /// The month of the peak the fall started from.
    pub peak: u32,
    /// The month of the deepest point.
    pub trough: u32,
    /// The month the portfolio got back to the peak, or absent if it had not
    /// by the end of the run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub recovered: Option<u32>,
    /// How far below the peak the trough was, as a negative fraction.
    pub depth: f64,
    /// Months from the peak to the trough.
    pub months_to_trough: u32,
    /// Months from the trough back to the peak, absent if it never got there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub months_to_recover: Option<u32>,
}

/// The figures that summarise a run.
///
/// Every `…Real` figure has inflation taken out, and every `…Today` figure is
/// restated in the run's last month's rupees.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunMetrics {
    /// The portfolio's value at the end of the run.
    pub final_value: i64,
    /// Everything that went in.
    pub invested: i64,
    /// The same, each contribution restated in today's rupees.
    pub invested_today: i64,
    /// `finalValue − invested`.
    pub growth: i64,
    /// The money-weighted return: the annual rate that makes the contributions
    /// add up to the final value.
    pub xirr: f64,
    /// The same rate with inflation taken out.
    pub xirr_real: f64,
    /// The time-weighted return, annualised from the return index — what the
    /// portfolio earned, independent of when money arrived.
    pub twr: f64,
    /// The same with inflation taken out.
    pub twr_real: f64,
    /// The deepest drawdown of the return index, as a negative fraction.
    pub mdd: f64,
    /// The deepest drawdown in real terms.
    pub mdd_real: f64,
    /// The three deepest drawdown episodes, deepest first.
    pub episodes: Vec<Episode>,
    /// The same in real terms.
    pub episodes_real: Vec<Episode>,
    /// Annualised standard deviation of the monthly portfolio return.
    pub vol: f64,
    /// The same computed on real monthly returns.
    pub vol_real: f64,
    /// Return above the risk-free rate, per unit of volatility, annualised.
    pub sharpe: f64,
    /// The same in real terms, deflating the portfolio and the risk-free rate
    /// alike.
    pub sharpe_real: f64,
    /// Return above the risk-free rate per unit of *downside* deviation.
    pub sortino: f64,
    /// The same in real terms.
    pub sortino_real: f64,
    /// Time-weighted return divided by the depth of the worst drawdown.
    pub calmar: f64,
    /// The same in real terms.
    pub calmar_real: f64,
    /// Gains that rebalancing sales realised over the run.
    pub realised_gains: i64,
    /// Tax on those gains.
    pub taxes_paid: i64,
    /// The same tax restated in today's rupees.
    pub taxes_paid_today: i64,
    /// The gain still unrealised at the end of the run.
    pub unrealised_gains: i64,
    /// Tax that would fall due on selling everything at the end.
    pub exit_tax: i64,
    /// `finalValue − exitTax`: what the portfolio is worth once that last tax
    /// bill is settled.
    pub post_tax: i64,
    /// Everything rebalancing sold, as a share of the average portfolio value,
    /// per year — the usual turnover figure.
    pub turnover: f64,
    /// How many buy and sell legs rebalancing generated. Contributions and the
    /// purchases they fund are not trades.
    pub trades: u32,
}

/// One strategy's headline figures, for the comparison table.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComparisonRow {
    /// Which run this is, matching [`StrategyRun::id`].
    pub id: String,
    /// The run's label.
    pub label: String,
    /// The scenario this run belongs to, when the result came from
    /// [`crate::portfolio::compute_scenarios`].
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scenario: Option<String>,
    /// The portfolio's final value.
    pub final_value: i64,
    /// What it is worth after the exit tax.
    pub post_tax: i64,
    /// Everything that went in.
    pub invested: i64,
    /// The money-weighted return.
    pub xirr: f64,
    /// The money-weighted return with inflation taken out.
    pub xirr_real: f64,
    /// The time-weighted return.
    pub twr: f64,
    /// The deepest drawdown.
    pub mdd: f64,
    /// Annualised volatility.
    pub vol: f64,
    /// Sharpe ratio.
    pub sharpe: f64,
    /// Sortino ratio.
    pub sortino: f64,
    /// Calmar ratio.
    pub calmar: f64,
    /// Tax paid on rebalancing sales.
    pub taxes_paid: i64,
    /// Turnover per year.
    pub turnover: f64,
    /// Trade legs.
    pub trades: u32,
}

// ---------------------------------------------------------------------------
// Scenarios
// ---------------------------------------------------------------------------

/// A sweep: one base request, and the variations to run against it.
///
/// This is what lets a caller ask the question the book chapters ask — what
/// changes if the equity share is higher, if the rebalancing rule is stricter,
/// if the savings rate climbs faster.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioRequest {
    /// The request every scenario starts from.
    pub base: PortfolioRequest,
    /// The variations. An empty list runs the base alone, named `"Base"`.
    #[serde(default)]
    pub scenarios: Vec<Scenario>,
}

/// One variation on the base request.
///
/// Every field is optional; what a scenario leaves out it inherits. A scenario
/// cannot change the market data, so every scenario in a sweep is run over the
/// same history — which is the point of comparing them.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Scenario {
    /// What to call this scenario, e.g. `"80/20 equity"`.
    pub name: String,

    /// New target weights, as percentages, keyed by [`AssetInput::key`]. Keys
    /// the map leaves out keep their base weight; a key the portfolio does not
    /// hold is an error, so a typo cannot silently do nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allocation: Option<BTreeMap<String, f64>>,

    /// Rebalancing strategies to run instead of the base's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub strategies: Option<Vec<Strategy>>,

    /// Changes to the investment plan — the salary and savings-rate levers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanOverride>,
}

/// The investment-plan fields a scenario may vary. Everything left `None` is
/// inherited from the base plan.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanOverride {
    /// A different lumpsum.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lumpsum: Option<f64>,
    /// A different starting salary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salary_start: Option<f64>,
    /// Whether the salary's end comes from a growth rate or a value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salary_by: Option<SalaryBy>,
    /// A different yearly salary growth, as a percentage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salary_growth: Option<f64>,
    /// A different ending salary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salary_end: Option<f64>,
    /// A different salary curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub salary_curve: Option<Curve>,
    /// A different effective income-tax percentage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tax_rate: Option<f64>,
    /// A different starting savings rate, as a percentage of take-home pay.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_start: Option<f64>,
    /// A different ending savings rate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_end: Option<f64>,
    /// A different savings-rate curve.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rate_curve: Option<Curve>,
}

/// The result of a sweep: every scenario's full result, and one comparison
/// table across all of them.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioResult {
    /// One entry per scenario, in request order.
    pub scenarios: Vec<ScenarioOutcome>,
    /// Every run of every scenario side by side, with
    /// [`ComparisonRow::scenario`] filled in.
    pub comparison: Vec<ComparisonRow>,
}

/// One scenario's result.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioOutcome {
    /// The scenario's name.
    pub name: String,
    /// The target weights this scenario ran with, as fractions, in asset order.
    pub targets: Vec<f64>,
    /// What the scenario produced.
    pub result: PortfolioResult,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strategies_round_trip_the_ui_shape() {
        let json = r#"[
            {"id":"hold"},
            {"id":"calendar","frequency":"Annual","month":"January"},
            {"id":"threshold","bandType":"Absolute","bandAll":5,"rangeOwn":{}},
            {"id":"perpetual","maxDrift":10,"minDrift":5,"sellMonths":6,"ltcgOnly":"Yes"}
        ]"#;
        let strategies: Vec<Strategy> = serde_json::from_str(json).unwrap();

        assert_eq!(strategies.len(), 4);
        assert_eq!(strategies[0].label(), "Buy and hold");
        assert_eq!(strategies[1].label(), "Calendar · Annual, January");
        assert_eq!(strategies[2].label(), "Threshold · Absolute ±5%");
        assert_eq!(
            strategies[3].label(),
            "Perpetual · 10% → 5% over 6 months, LTCG only"
        );

        // And back out again, unchanged.
        let again: Vec<Strategy> =
            serde_json::from_str(&serde_json::to_string(&strategies).unwrap()).unwrap();
        assert_eq!(strategies, again);
    }

    #[test]
    fn ltcg_only_takes_a_bool_too() {
        let from_word: PerpetualSettings =
            serde_json::from_str(r#"{"maxDrift":10,"minDrift":5,"sellMonths":6,"ltcgOnly":"No"}"#)
                .unwrap();
        let from_bool: PerpetualSettings =
            serde_json::from_str(r#"{"maxDrift":10,"minDrift":5,"sellMonths":6,"ltcgOnly":false}"#)
                .unwrap();
        assert_eq!(from_word, from_bool);
    }

    #[test]
    fn curves_use_the_ui_spelling() {
        let curves: Vec<Curve> =
            serde_json::from_str(r#"["Compound","Linear","Fast early","Fast late","S-curve"]"#)
                .unwrap();
        assert_eq!(
            curves,
            vec![
                Curve::Compound,
                Curve::Linear,
                Curve::FastEarly,
                Curve::FastLate,
                Curve::SCurve
            ]
        );
    }
}
