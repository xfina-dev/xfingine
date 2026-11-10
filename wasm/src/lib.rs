//! WebAssembly bindings for [`xfingine`].
//!
//! Every engine is exposed twice: once taking and returning a plain JavaScript
//! object, and once taking and returning a JSON string. The object form is what
//! you normally want; the JSON form avoids a round-trip when the caller already
//! holds a string.
//!
//! Both forms throw a readable string on invalid input.

use wasm_bindgen::prelude::*;
use wasm_bindgen::JsCast;

fn to_js_error<E: std::fmt::Display>(error: E) -> JsValue {
    JsValue::from_str(&error.to_string())
}

/// Decode a JavaScript value into a serde type, by way of JSON so that the
/// object and string entry points cannot drift apart.
fn from_js<T: serde::de::DeserializeOwned>(value: &JsValue) -> Result<T, JsValue> {
    let json = js_sys::JSON::stringify(value)
        .map_err(|_| JsValue::from_str("request could not be serialized to JSON"))?;
    let json: String = json
        .as_string()
        .ok_or_else(|| JsValue::from_str("request could not be serialized to JSON"))?;
    serde_json::from_str(&json).map_err(to_js_error)
}

/// Encode a serde type as a plain JavaScript object.
fn to_js<T: serde::Serialize>(value: &T) -> Result<JsValue, JsValue> {
    let json = serde_json::to_string(value).map_err(to_js_error)?;
    js_sys::JSON::parse(&json)
}

/// Generate the object and JSON entry points for one engine.
macro_rules! bind_engine {
    ($value_fn:ident, $json_fn:ident, $request:ty, $engine:path, $req_ts:ty, $res_ts:ty) => {
        /// Run the engine over a plain JavaScript object, returning a plain
        /// JavaScript object.
        #[wasm_bindgen]
        pub fn $value_fn(request: $req_ts) -> Result<$res_ts, JsValue> {
            let request: $request = from_js(request.as_ref())?;
            let result = $engine(&request).map_err(to_js_error)?;
            Ok(to_js(&result)?.unchecked_into())
        }

        /// Run the engine over a JSON request string, returning a JSON result
        /// string.
        #[wasm_bindgen]
        pub fn $json_fn(request_json: &str) -> Result<String, JsValue> {
            let request: $request = serde_json::from_str(request_json).map_err(to_js_error)?;
            let result = $engine(&request).map_err(to_js_error)?;
            serde_json::to_string(&result).map_err(to_js_error)
        }
    };
}

#[cfg(feature = "emi")]
mod emi {
    use super::*;

    /// Hand-written TypeScript declarations, so consumers get real types
    /// instead of `any`. These must be kept in step with `xfingine::emi`'s
    /// models — the snapshot tests pin the shape on the Rust side.
    #[wasm_bindgen(typescript_custom_section)]
    const EMI_TYPES: &'static str = r#"
/** Which of the three loan variables the engine should solve for. */
export type EmiMode = "emi" | "tenure" | "loanAmount";

export interface EmiRequest {
  /** The variable to solve for. The other two must be supplied. */
  mode: EmiMode;
  /** Principal borrowed, in rupees. Required unless mode is "loanAmount". */
  loanAmount?: number;
  /** Monthly payment, in rupees. Required unless mode is "emi". */
  emi?: number;
  /** Tenure in months, at most 600. Required unless mode is "tenure". */
  months?: number;
  /** Annual nominal interest rate as a percentage, e.g. 9 for 9%. */
  interestRate: number;
  /** Annual inflation rate as a percentage. Defaults to 0. */
  inflationRate?: number;
  /** Month of the first payment, "YYYY-MM". Omit for a dateless schedule. */
  start?: string;
}

/** One month of the schedule. All amounts are whole rupees. */
export interface EmiMonth {
  /** Zero-based position in the schedule. */
  index: number;
  /** Calendar year, present only when the request had a `start`. */
  year?: number;
  /** Calendar month 1-12, present only when the request had a `start`. */
  month?: number;
  /** Amount debited. Equals `principal + interest` exactly. */
  emi: number;
  principal: number;
  interest: number;
  /** Balance remaining after this payment. */
  outstanding: number;
  /** `emi` discounted to the value of money at the start of the loan. */
  realEmi: number;
  realPrincipal: number;
  realInterest: number;
  /** Sum of the `emi` of every later month. */
  remainingEmi: number;
  realRemainingEmi: number;
}

export interface EmiYearMonth {
  nominal: number;
  real: number;
}

/** One calendar year, laid out as twelve slots with January at index 0. */
export interface EmiYear {
  year: number;
  /** Twelve slots; `null` before the first payment and after the last. */
  months: (EmiYearMonth | null)[];
  nominalTotal: number;
  realTotal: number;
  closingOutstanding: number;
}

/**
 * Headline totals. The principal is not discounted — it is received on day
 * one, so it is already in start-of-loan rupees. Only the payments stretch
 * into the future, which is where inflation bites.
 */
export interface EmiTotals {
  nominalPaid: number;
  realPaid: number;
  nominalPrincipal: number;
  nominalInterest: number;
  realPrincipal: number;
  realInterest: number;
}

export interface EmiResult {
  mode: EmiMode;
  loanAmount: number;
  emi: number;
  /** Rows in `schedule`; can be one short of the requested tenure when the
   *  final payment clears the balance early. */
  months: number;
  interestRate: number;
  inflationRate: number;
  start?: string;
  totals: EmiTotals;
  schedule: EmiMonth[];
  /** Per-calendar-year breakdown. Empty unless the request had a `start`. */
  years: EmiYear[];
}
"#;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(typescript_type = "EmiRequest")]
        pub type JsEmiRequest;

        #[wasm_bindgen(typescript_type = "EmiResult")]
        pub type JsEmiResult;
    }

    bind_engine!(
        compute_emi,
        compute_emi_json,
        xfingine::emi::EmiRequest,
        xfingine::emi::compute,
        JsEmiRequest,
        JsEmiResult
    );
}

#[cfg(feature = "emi")]
pub use emi::{compute_emi, compute_emi_json};

#[cfg(feature = "categorizer")]
mod categorizer {
    use super::*;

    #[wasm_bindgen(typescript_custom_section)]
    const CATEGORIZER_TYPES: &'static str = r#"
export interface CategoryRule {
  pattern: string;
  category: string;
  merchant: string;
}

export interface MapInput {
  narration: string;
}

export interface MapOutput {
  category: string;
  merchant: string;
}

export interface CategorizeRequest {
  data: MapInput[];
  rules: CategoryRule[];
}

export interface CategorizeResponse {
  data: (MapOutput | null)[];
}

export interface DeriveInput {
  narration: string;
  category: string;
  merchant: string;
}

export interface DeriveRulesRequest {
  data: DeriveInput[];
}

export interface DeriveRulesResponse {
  rules: CategoryRule[];
}
"#;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(typescript_type = "CategorizeRequest")]
        pub type JsCategorizeRequest;

        #[wasm_bindgen(typescript_type = "CategorizeResponse")]
        pub type JsCategorizeResponse;

        #[wasm_bindgen(typescript_type = "DeriveRulesRequest")]
        pub type JsDeriveRulesRequest;

        #[wasm_bindgen(typescript_type = "DeriveRulesResponse")]
        pub type JsDeriveRulesResponse;
    }

    bind_engine!(
        categorize_transactions,
        categorize_transactions_json,
        xfingine::categorizer::CategorizeRequest,
        xfingine::categorizer::categorize_transactions,
        JsCategorizeRequest,
        JsCategorizeResponse
    );

    bind_engine!(
        derive_rules,
        derive_rules_json,
        xfingine::categorizer::DeriveRulesRequest,
        xfingine::categorizer::derive_rules,
        JsDeriveRulesRequest,
        JsDeriveRulesResponse
    );
}

#[cfg(feature = "categorizer")]
pub use categorizer::{
    categorize_transactions, categorize_transactions_json, derive_rules, derive_rules_json,
};

/// The version of the `xfingine` engine this bundle was built from.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

#[cfg(feature = "portfolio")]
mod portfolio {
    use super::*;

    /// Hand-written TypeScript declarations for the Portfolio Engine, so the
    /// xfina-labs UI gets real types instead of `any`. They must be kept in
    /// step with `xfingine::portfolio`'s models — the snapshot tests pin the
    /// shape on the Rust side, and `the_json_carries_everything_the_ui_renders`
    /// pins the field names.
    #[wasm_bindgen(typescript_custom_section)]
    const PORTFOLIO_TYPES: &'static str = r#"
/** How a value travels from its start to its end over the contribution years. */
export type Curve = "Compound" | "Linear" | "Fast early" | "Fast late" | "S-curve";

/** Whether a salary's end is given as a growth rate or as an ending salary. */
export type SalaryBy = "Growth" | "Ending";

/** A lumpsum, then each month a share of take-home pay. */
export interface InvestmentPlan {
  /** A one-off amount invested with the first instalment. */
  lumpsum?: number;
  /** The starting salary for a whole year, before tax. */
  salaryStart?: number;
  /** Whether `salaryGrowth` or `salaryEnd` sets where the salary ends. */
  salaryBy?: SalaryBy;
  /** Yearly salary growth, as a percentage. */
  salaryGrowth?: number;
  /** The ending yearly salary, used when `salaryBy` is "Ending". */
  salaryEnd?: number;
  salaryCurve?: Curve;
  /** Income tax as an effective percentage of salary. */
  taxRate?: number;
  /** The starting savings rate, as a percentage of take-home pay. */
  rateStart?: number;
  /** The ending savings rate, as a percentage of take-home pay. */
  rateEnd?: number;
  rateCurve?: Curve;
  /** The first month money goes in, "YYYY-MM". */
  startMonth: string;
  /** The last month money goes in, "YYYY-MM". */
  endMonth: string;
}

/** Restore the target weights on a schedule. */
export interface CalendarStrategy {
  id: "calendar";
  frequency?: "Annual" | "Half-yearly";
  /** The month to rebalance in, as a name ("January") or a number. */
  month: string;
}

/** Trade only when an asset drifts past a band around its target. */
export interface ThresholdStrategy {
  id: "threshold";
  /** "Absolute" is percentage points; "Relative" is a share of the target. */
  bandType?: "Absolute" | "Relative";
  /** The band for every asset without one of its own. */
  bandAll: number;
  /** Per-asset bands, keyed by the asset's `key`. */
  rangeOwn?: Record<string, number>;
}

/** New money buys the underweights; sell only past a drift limit. */
export interface PerpetualStrategy {
  id: "perpetual";
  /** Total drift, in percentage points, that starts a selling programme. */
  maxDrift: number;
  /** The total drift the programme sells down towards. */
  minDrift: number;
  /** How many months to spread that selling over. */
  sellMonths: number;
  /** Sell only holdings at least twelve months old. */
  ltcgOnly?: boolean | "Yes" | "No";
}

/** Set the weights once and never trade. */
export interface HoldStrategy {
  id: "hold";
}

export type Strategy = HoldStrategy | CalendarStrategy | ThresholdStrategy | PerpetualStrategy;

/**
 * One asset, with the market data to run it over. Supply exactly one of
 * `prices` (month-end levels, `months + 1` of them) and `returns` (monthly
 * fractions, `months` of them). The engine never reads a data file itself.
 */
export interface AssetInput {
  /** A stable identifier, e.g. "India|Nifty 50". */
  key: string;
  /** What to call it in a legend. Defaults to `key`. */
  name?: string;
  /** The target weight as a percentage; weights are normalised. */
  weight: number;
  /** The chart colour, carried through to the result untouched. */
  color?: string;
  /** Month-end levels: a NAV, an index level, a spot price. */
  prices?: number[];
  /** Monthly returns as fractions: 0.012 is +1.2%. */
  returns?: number[];
}

export interface PortfolioRequest {
  /** The run's first month, "YYYY-MM". A "YYYY-MM-DD" date is accepted. */
  startMonth: string;
  /** How many months the run covers, at most 1200. */
  months: number;
  /** The portfolio, in the order the result's per-asset arrays follow. */
  assets: AssetInput[];
  plan: InvestmentPlan;
  /** The rebalancing strategies to compare. */
  strategies: Strategy[];
  /** Annual inflation as a percentage. Defaults to 0. */
  inflationPct?: number;
  /** Long-term capital-gains tax as a percentage of the gain. */
  capitalGainsTaxPct?: number;
  /** The risk-free rate, annual percentage, for Sharpe and Sortino. */
  riskFreePct?: number;
}

/** An asset after the engine normalised the weights. */
export interface AssetSummary {
  key: string;
  name: string;
  /** The target as a fraction; the targets sum to exactly 1. */
  target: number;
  color?: string;
}

/** One contribution year of the plan. All amounts are whole rupees. */
export interface PlanYear {
  year: number;
  /** The year's first month, "YYYY-MM". */
  from: string;
  salaryYear: number;
  salary: number;
  tax: number;
  /** The savings rate as a fraction: 0.3 is 30%. */
  rate: number;
  monthly: number;
  spent: number;
}

export interface AllocationRow {
  index: number;
  /** One weight per asset, summing to 1 while anything is held. */
  weights: number[];
}

export interface DriftRow {
  index: number;
  /** Weight minus target, per asset: positive is overweight. */
  drift: number[];
  /** The sum of the overweights — what would have to move to restore target. */
  total: number;
}

export interface YearRow {
  year: number;
  month: string;
  invested: number;
  investedToday: number;
  value: number;
  valueToday: number;
  growth: number;
  growthToday: number;
  contribution: number;
  contributionToday: number;
  sold: number;
  soldToday: number;
}

export interface MonthRow {
  index: number;
  month: string;
  contribution: number;
  contributionToday: number;
  sold: number;
  soldToday: number;
  invested: number;
  investedToday: number;
  value: number;
  valueToday: number;
  growth: number;
  growthToday: number;
}

export interface Transaction {
  /** Zero-based month, for deflating `amount` with `toToday`. */
  index: number;
  month: string;
  event: "Contribution" | "Buy" | "Sell";
  /** Absent on a contribution row, which is not yet allocated. */
  asset?: string;
  /** Positive for money in, negative for a sale. */
  amount: number;
  note: string;
}

export interface YearReturn {
  year: number;
  /** The year's return as a fraction. */
  nominal: number;
  real: number;
}

export interface Episode {
  peak: number;
  trough: number;
  /** Absent if the portfolio had not recovered by the end of the run. */
  recovered?: number;
  /** How far below the peak, as a negative fraction. */
  depth: number;
  monthsToTrough: number;
  monthsToRecover?: number;
}

/**
 * The figures that summarise a run. Every `…Real` figure has inflation taken
 * out of a rate; every `…Today` figure is restated in the run's last month's
 * rupees.
 */
export interface RunMetrics {
  finalValue: number;
  invested: number;
  investedToday: number;
  growth: number;
  /** The money-weighted return, as a fraction. */
  xirr: number;
  xirrReal: number;
  /** The time-weighted return, annualised. */
  twr: number;
  twrReal: number;
  /** The deepest drawdown, as a negative fraction. */
  mdd: number;
  mddReal: number;
  episodes: Episode[];
  episodesReal: Episode[];
  vol: number;
  volReal: number;
  sharpe: number;
  sharpeReal: number;
  sortino: number;
  sortinoReal: number;
  calmar: number;
  calmarReal: number;
  realisedGains: number;
  taxesPaid: number;
  taxesPaidToday: number;
  unrealisedGains: number;
  exitTax: number;
  postTax: number;
  /** Everything sold, against the average value, per year. */
  turnover: number;
  trades: number;
}

export interface StrategyRun {
  id: "hold" | "calendar" | "threshold" | "perpetual";
  name: string;
  /** The strategy and its settings in a few words. */
  label: string;
  value: number[];
  /** The time-weighted return index, starting from 1. */
  index: number[];
  drawdown: number[];
  drawdownReal: number[];
  allocation: AllocationRow[];
  drift: DriftRow[];
  yearly: YearRow[];
  monthly: MonthRow[];
  transactions: Transaction[];
  returns: YearReturn[];
  /** The months this strategy rebalanced in. */
  rebalances: number[];
  metrics: RunMetrics;
}

export interface ComparisonRow {
  id: string;
  label: string;
  /** Present when the result came from `compute_portfolio_scenarios`. */
  scenario?: string;
  finalValue: number;
  postTax: number;
  invested: number;
  xirr: number;
  xirrReal: number;
  twr: number;
  mdd: number;
  vol: number;
  sharpe: number;
  sortino: number;
  calmar: number;
  taxesPaid: number;
  turnover: number;
  trades: number;
}

export interface PortfolioResult {
  startMonth: string;
  months: number;
  assets: AssetSummary[];
  plan: PlanYear[];
  monthLabels: string[];
  contributions: number[];
  invested: number[];
  investedToday: number[];
  /** What a rupee in month m is worth in the run's last month's rupees. */
  toToday: number[];
  runs: StrategyRun[];
  comparison: ComparisonRow[];
}

/** The investment-plan fields a scenario may vary; the rest is inherited. */
export interface PlanOverride {
  lumpsum?: number;
  salaryStart?: number;
  salaryBy?: SalaryBy;
  salaryGrowth?: number;
  salaryEnd?: number;
  salaryCurve?: Curve;
  taxRate?: number;
  rateStart?: number;
  rateEnd?: number;
  rateCurve?: Curve;
}

/** One variation on the base request. What it leaves out it inherits. */
export interface Scenario {
  name: string;
  /** New target weights as percentages, keyed by the asset's `key`. */
  allocation?: Record<string, number>;
  strategies?: Strategy[];
  plan?: PlanOverride;
}

export interface ScenarioRequest {
  base: PortfolioRequest;
  /** An empty list runs the base alone, named "Base". */
  scenarios?: Scenario[];
}

export interface ScenarioOutcome {
  name: string;
  /** The target weights this scenario ran with, as fractions. */
  targets: number[];
  result: PortfolioResult;
}

export interface ScenarioResult {
  scenarios: ScenarioOutcome[];
  /** Every run of every scenario, each tagged with its scenario. */
  comparison: ComparisonRow[];
}
"#;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(typescript_type = "PortfolioRequest")]
        pub type JsPortfolioRequest;

        #[wasm_bindgen(typescript_type = "PortfolioResult")]
        pub type JsPortfolioResult;

        #[wasm_bindgen(typescript_type = "ScenarioRequest")]
        pub type JsScenarioRequest;

        #[wasm_bindgen(typescript_type = "ScenarioResult")]
        pub type JsScenarioResult;
    }

    bind_engine!(
        compute_portfolio,
        compute_portfolio_json,
        xfingine::portfolio::PortfolioRequest,
        xfingine::portfolio::compute,
        JsPortfolioRequest,
        JsPortfolioResult
    );

    bind_engine!(
        compute_portfolio_scenarios,
        compute_portfolio_scenarios_json,
        xfingine::portfolio::ScenarioRequest,
        xfingine::portfolio::compute_scenarios,
        JsScenarioRequest,
        JsScenarioResult
    );
}

#[cfg(feature = "portfolio")]
pub use portfolio::{
    compute_portfolio, compute_portfolio_json, compute_portfolio_scenarios,
    compute_portfolio_scenarios_json,
};
