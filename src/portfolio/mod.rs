//! **Portfolio Engine** — what a savings plan, an allocation and a rebalancing
//! rule would have come to over a stretch of market history.
//!
//! The engine answers one question: given the money a plan puts aside each
//! month, a target allocation, and a rule for keeping the portfolio near that
//! allocation, what would have happened? It reports the value path, the
//! drawdowns, the drift, every trade, the tax, and the usual risk-adjusted
//! ratios — nominal and with inflation taken out.
//!
//! # Data in, arithmetic, data out
//!
//! The engine is **data-agnostic by design**. It never reads an AMFI NAV file,
//! an NSE bhavcopy, an MCX spot series, a Tiingo export or a WSJ download.
//! Parsing those belongs to [xfina](https://github.com/xfina-dev/xfina); the
//! engine takes already-parsed series, one per asset, as either month-end
//! [`prices`](AssetInput::prices) or monthly
//! [`returns`](AssetInput::returns). That keeps the two libraries independent:
//! the combined WASM bundle in
//! [xfina-labs](https://github.com/xfina-dev/xfina-labs) composes them, and
//! neither depends on the other.
//!
//! # Four rebalancing rules
//!
//! - [`Strategy::Hold`] — set the weights once and never trade. The baseline
//!   every other rule has to beat, and the one that shows how far a portfolio
//!   drifts when nobody touches it.
//! - [`Strategy::Calendar`] — restore the targets on a schedule.
//! - [`Strategy::Threshold`] — trade when an asset leaves a band around its
//!   target.
//! - [`Strategy::Perpetual`] — steer new money to the underweights, and sell
//!   only once the portfolio's total drift passes a limit, spreading that
//!   selling over several months. Usually the lightest on tax, because new
//!   money does most of the work.
//!
//! # Units
//!
//! Money comes out as whole rupees (`i64`), rounded at the boundary the way the
//! rest of the crate does it. Weights, drifts, drawdowns and returns are
//! fractions — `0.06` is 6% — except for request fields whose name ends in
//! `Pct`, which carry the percentage a user typed.
//!
//! Anything named `…Today` is restated in the run's **last** month's rupees, so
//! a twenty-year chart can be read in one unit. Anything named `…Real` has
//! inflation taken out of a *rate*.
//!
//! # No clock
//!
//! Every date comes from the request: the run's [`start_month`] and the plan's
//! own months. Two runs of the same request produce byte-identical output,
//! today and next year.
//!
//! # Example
//!
//! ```
//! use xfingine::portfolio::{
//!     compute, AssetInput, Curve, InvestmentPlan, PortfolioRequest, SalaryBy, Strategy,
//!     PerpetualSettings,
//! };
//!
//! // Two assets, two years, a steady 1% a month and a flat 0.5% a month.
//! let equity: Vec<f64> = (0..=24).map(|m| 100.0 * 1.01_f64.powi(m)).collect();
//! let debt: Vec<f64> = (0..=24).map(|m| 100.0 * 1.005_f64.powi(m)).collect();
//!
//! let request = PortfolioRequest {
//!     start_month: "2024-01".into(),
//!     months: 24,
//!     assets: vec![
//!         AssetInput {
//!             key: "Nifty 50".into(),
//!             name: None,
//!             weight: 60.0,
//!             color: None,
//!             prices: Some(equity),
//!             returns: None,
//!         },
//!         AssetInput {
//!             key: "Short duration".into(),
//!             name: None,
//!             weight: 40.0,
//!             color: None,
//!             prices: Some(debt),
//!             returns: None,
//!         },
//!     ],
//!     plan: InvestmentPlan {
//!         lumpsum: 100_000.0,
//!         salary_start: 1_200_000.0,
//!         salary_by: SalaryBy::Growth,
//!         salary_growth: 10.0,
//!         salary_end: 0.0,
//!         salary_curve: Curve::Compound,
//!         tax_rate: 20.0,
//!         rate_start: 30.0,
//!         rate_end: 40.0,
//!         rate_curve: Curve::Linear,
//!         start_month: "2024-01".into(),
//!         end_month: "2025-12".into(),
//!     },
//!     strategies: vec![
//!         Strategy::Hold,
//!         Strategy::Perpetual(PerpetualSettings {
//!             max_drift: 10.0,
//!             min_drift: 5.0,
//!             sell_months: 6,
//!             ltcg_only: true,
//!         }),
//!     ],
//!     inflation_pct: 6.0,
//!     capital_gains_tax_pct: 12.5,
//!     risk_free_pct: 6.5,
//! };
//!
//! let result = compute(&request)?;
//!
//! assert_eq!(result.runs.len(), 2);
//! assert_eq!(result.month_labels[0], "2024-01");
//! assert_eq!(result.months, 24);
//!
//! // Equity outruns debt, so buy-and-hold ends overweight equity.
//! let hold = &result.runs[0];
//! assert!(hold.drift.last().unwrap().drift[0] > 0.0);
//! assert!(hold.metrics.final_value > hold.metrics.invested);
//! # Ok::<(), xfingine::error::XfingineError>(())
//! ```
//!
//! [`start_month`]: PortfolioRequest::start_month

mod engine;
mod metrics;
mod model;
mod plan;
mod scenario;
mod ym;

pub use engine::{compute, MAX_RUN_MONTHS};
pub use model::{
    AllocationRow, AssetInput, AssetSummary, BandType, CalendarFrequency, CalendarSettings,
    ComparisonRow, Curve, DriftRow, Episode, InvestmentPlan, MonthRow, PerpetualSettings,
    PlanOverride, PlanYear, PortfolioRequest, PortfolioResult, RunMetrics, SalaryBy, Scenario,
    ScenarioOutcome, ScenarioRequest, ScenarioResult, Strategy, StrategyRun, ThresholdSettings,
    Transaction, TransactionEvent, YearReturn, YearRow,
};
pub use plan::along;
pub use scenario::compute_scenarios;
