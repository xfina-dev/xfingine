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

#[cfg(feature = "funding")]
mod funding {
    use super::*;

    /// Hand-written TypeScript declarations, kept in step with
    /// `xfingine::funding`'s models.
    #[wasm_bindgen(typescript_custom_section)]
    const FUNDING_TYPES: &'static str = r#"
export type IncomeRange = "upto50l" | "50lto1cr" | "1crto2cr" | "above2cr";

/** How gains on an investment are taxed. */
export type TaxType = "slab" | "equity1y" | "nonEquity1y" | "other2y";

/** What a card gives back. Points count only for full blocks of `perSpend`. */
export type Reward =
  | { type: "points"; points: number; perSpend: number; pointValue: number }
  | { type: "percent"; percent: number };

/** A card's bill is due a month after the payment. */
export type PayVia = { type: "bank" } | { type: "card"; reward?: Reward };

/** The investment being sold. */
export interface Fund {
  taxType: TaxType;
  /** Held long enough for the long-term rate. If not, taken as halfway there. */
  longTerm: boolean;
  /** How much of its value is profit, as a percentage. */
  profitPct: number;
  /** Annual return as a percentage, had it been kept. */
  growthRate: number;
  /** Yearly exemption already used, in rupees. Only for "equity1y". */
  exemptionUsed?: number;
}

/** One complete way to pay. */
export type FundingSetup = {
  /** Your own name for it, returned untouched. Must be unique. */
  id: string;
  /** Discount or instant cashback off the price, in rupees. */
  discount?: number;
} & (
  | { type: "cashflow"; payVia: PayVia }
  | { type: "liquidate"; payVia: PayVia; fund: Fund }
  | {
      type: "emi";
      kind: "noCost" | "card";
      months: number;
      /** The bank's annual rate; a no-cost EMI has one too. */
      interestRate: number;
      /** Before GST. */
      processingFee?: number;
    }
  | {
      type: "loan";
      /** Months of repayment, not counting the moratorium. */
      months: number;
      /** For a floating loan, the rate on day one. */
      interestRate: number;
      /**
       * Makes the loan floating: how its rate is expected to move, in order.
       * `change` percentage points are added from the month after
       * `afterMonths`, counted from day one. Omit for a fixed rate.
       */
      rateChanges?: { afterMonths: number; change: number }[];
      /**
       * What gives way when the rate changes; `emi` if omitted. A kept EMI is
       * raised only when the loan would run more than `maxExtensionMonths`
       * past its tenure.
       */
      onRateChange?: "emi" | "tenure";
      /** Before GST. */
      processingFee?: number;
      /** Months before the EMIs start. */
      moratoriumMonths?: number;
      /**
       * What happens to the interest of those months: `added` to the loan every
       * month (if omitted), or `paid` every month on what is drawn, a pre-EMI.
       */
      moratoriumInterest?: "added" | "paid";
    }
);

export interface FundingRequest {
  /** What it costs in total, in rupees, before any discount. */
  price: number;
  /** The parts it is paid in, equal or not. Omit when paid all at once. */
  stages?: {
    /** Months from day one: 0 for the first part, and only for that. */
    afterMonths: number;
    /** In proportion to the other parts: 1 for each if equal, or percentages. */
    share: number;
  }[];
  /** Annual return on what the payer invests, as a percentage. Not taxed, since none of it is sold. */
  growthRate: number;
  incomeRange: IncomeRange;
  /**
   * Annual inflation rates, as percentages, to show amounts in day-one prices
   * at. They do not change the ranking.
   */
  inflationRates?: number[];
  /** The month to measure every setup at, when later than the end of the longest one. */
  horizonMonths?: number;
  /** Whether each result also has its `growthByMonth` and `owedByMonth`, for charts. */
  growthByMonth?: boolean;
  /** One or more ways to pay. */
  setups: FundingSetup[];
}

/** One EMI. `emi` equals `principal + interest` exactly; `gst` is on top. */
export interface FundingEmiRow {
  /** Months from day one. */
  month: number;
  emi: number;
  principal: number;
  interest: number;
  gst: number;
  outstanding: number;
}

/** What one way to pay really costs. All amounts are whole rupees. */
export interface FundingSetupResult {
  id: string;
  /** 1 for the cheapest. */
  rank: number;
  /** Every payment, brought back to day one at `growthRate`. */
  realCost: number;
  /** `realCost` above the cheapest. */
  extra: number;
  /** The gap to the cheapest is under 0.25% of the price. */
  nearlySame: boolean;
  /**
   * What the money paid would have grown to by the horizon. The gap between two
   * setups is how much more wealth one leaves than the other.
   */
  wealthGivenUp: number;
  /** `wealthGivenUp` in day-one prices, for each of `inflationRates`. Absent if none. */
  wealthGivenUpInTodaysPrices?: number[];
  /** Plain rupees paid. `youPay` is the sum of the rest, less `reward`. */
  lines: {
    principal: number;
    interest: number;
    interestGst: number;
    feeWithGst: number;
    taxOnSale: number;
    reward: number;
    youPay: number;
  };
  /** `youPay` in day-one prices, for each of `inflationRates`. Absent if none. */
  youPayInTodaysPrices?: number[];
  /** Present for "liquidate". */
  sale?: { sold: number; tax: number; valueAtHorizon: number };
  /** Present for "emi" and "loan". */
  repayment?: {
    /** For a floating loan, the first one. */
    monthly: number;
    /** Above `monthly` only for a floating loan. */
    highest: number;
    /** Interest added to the loan during the moratorium. */
    interestAdded: number;
    /** Interest paid as pre-EMIs, before the EMIs start. Not in `schedule`. */
    interestPaidBefore: number;
    /** What is owed when the EMIs start. */
    owed: number;
    schedule: FundingEmiRow[];
  };
  /**
   * Every month in which money moves; 0 is day one. `paidToday` is what the
   * payment gives up, as an amount on day one, and `paidInTodaysPrices` is the
   * payment in day-one prices, for each of `inflationRates`.
   */
  months: { month: number; paid: number; paidToday: number; paidInTodaysPrices?: number[] }[];
  /**
   * What the money paid so far would have grown to, for every month up to the
   * horizon, where it is `wealthGivenUp`. Absent unless asked for.
   */
  growthByMonth?: { month: number; worth: number; worthInTodaysPrices?: number[] }[];
  /** What an "emi" or a "loan" still owes after each of those months. Absent unless asked for. */
  owedByMonth?: { month: number; owed: number; owedInTodaysPrices?: number[] }[];
}

export interface FundingResult {
  taxYear: string;
  /** The month every setup is measured at: the end of the longest one, or the one asked for if later. */
  horizonMonths: number;
  /** The `id` of the cheapest setup. */
  cheapest: string;
  /** In the order the setups were given. */
  setups: FundingSetupResult[];
}

/** The tax rates and other rules the engine applies. Rates are percentages. */
export interface FundingRules {
  taxYear: string;
  checked: string;
  ltcgExemption: number;
  feeGstRate: number;
  emiInterestGstRate: number;
  cardDueMonths: number;
  /** How far past its tenure a floating loan may run. */
  maxExtensionMonths: number;
  incomeRanges: { key: IncomeRange; slabRate: number; stcgRate: number; ltcgRate: number }[];
  /** `longTermAfterMonths` is null when gains are never long term. */
  taxTypes: { key: TaxType; longTermAfterMonths: number | null; exempt: boolean }[];
}
"#;

    #[wasm_bindgen]
    extern "C" {
        #[wasm_bindgen(typescript_type = "FundingRequest")]
        pub type JsFundingRequest;

        #[wasm_bindgen(typescript_type = "FundingResult")]
        pub type JsFundingResult;

        #[wasm_bindgen(typescript_type = "FundingRules")]
        pub type JsFundingRules;
    }

    bind_engine!(
        compare_funding,
        compare_funding_json,
        xfingine::funding::FundingRequest,
        xfingine::funding::compare,
        JsFundingRequest,
        JsFundingResult
    );

    /// The tax rates and other rules the Funding engine applies.
    #[wasm_bindgen]
    pub fn funding_rules() -> Result<JsFundingRules, JsValue> {
        Ok(to_js(&xfingine::funding::rules())?.unchecked_into())
    }

    /// The same rules, as a JSON string.
    #[wasm_bindgen]
    pub fn funding_rules_json() -> Result<String, JsValue> {
        serde_json::to_string(&xfingine::funding::rules()).map_err(to_js_error)
    }
}

#[cfg(feature = "funding")]
pub use funding::{compare_funding, compare_funding_json, funding_rules, funding_rules_json};

/// The version of the `xfingine` engine this bundle was built from.
#[wasm_bindgen]
pub fn version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}
